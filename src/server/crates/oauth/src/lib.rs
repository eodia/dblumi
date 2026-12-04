//! External sign-in: `/api/v1/auth/keycloak` (`src/api/src/routes/keycloak.ts`).
//!
//! Keycloak (OpenID Connect, authorization code flow with a `state` cookie) is
//! the only external provider the Node API implements. The GitHub and Google
//! keys of the configuration are only reported by
//! `GET /api/v1/settings/auth-providers`; there is no GitHub or Google flow.

use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

use axum::{
    extract::{RawQuery, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use chrono::Utc;
use base64::Engine;
use dblumi_base::{db::Statement, error::ApiResult, jwt, params, time, ApiError, AppState};
use serde::Deserialize;
use serde_json::{json, Value};

const STATE_COOKIE_PATH: &str = "/api/v1/auth/keycloak";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/auth/keycloak", get(start))
        .route("/api/v1/auth/keycloak/callback", get(callback))
}

fn is_enabled(state: &AppState) -> bool {
    let c = &state.config;
    c.keycloak_issuer.is_some() && c.keycloak_client_id.is_some() && c.keycloak_client_secret.is_some()
}

fn not_configured() -> Response {
    (StatusCode::NOT_FOUND, Json(json!({ "error": "Keycloak not configured" }))).into_response()
}

fn redirect_uri(state: &AppState) -> String {
    format!("{}/api/v1/auth/keycloak/callback", state.config.base_url)
}

/// Node's global `fetch` ignores the proxy environment variables.
fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| reqwest::Client::builder().no_proxy().build().expect("HTTP client"))
}

// ── OIDC discovery ───────────────────────────────

#[derive(Debug, Clone, Deserialize)]
struct Discovery {
    authorization_endpoint: String,
    token_endpoint: String,
    userinfo_endpoint: String,
}

/// The discovery document, fetched once and kept for the life of the process
/// (Node caches it in module scope). Keyed by issuer so that tests can point
/// several applications at different providers.
async fn discovery(issuer: &str) -> ApiResult<Discovery> {
    static CACHE: OnceLock<Mutex<HashMap<String, Discovery>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(d) = cache.lock().unwrap_or_else(|p| p.into_inner()).get(issuer) {
        return Ok(d.clone());
    }
    let url = format!("{issuer}/.well-known/openid-configuration");
    let res = client().get(&url).send().await.map_err(ApiError::internal)?;
    if !res.status().is_success() {
        return Err(ApiError::internal(format!("OIDC discovery failed: {}", res.status().as_u16())));
    }
    let d: Discovery = res.json().await.map_err(ApiError::internal)?;
    cache.lock().unwrap_or_else(|p| p.into_inner()).insert(issuer.to_string(), d.clone());
    Ok(d)
}

// ── Responses ────────────────────────────────────

/// `c.redirect(location)`: 302; a location with characters beyond Latin-1 is
/// passed through `encodeURI`.
fn redirect(location: &str, cookies: &[String]) -> ApiResult<Response> {
    let location = if location.chars().any(|c| c as u32 > 0xFF) {
        HeaderValue::from_str(&encode_uri(location))
    } else {
        HeaderValue::from_bytes(&location.chars().map(|c| c as u8).collect::<Vec<_>>())
    }
    .map_err(ApiError::internal)?;
    let mut res = StatusCode::FOUND.into_response();
    for cookie in cookies {
        res.headers_mut().append(header::SET_COOKIE, HeaderValue::from_str(cookie).map_err(ApiError::internal)?);
    }
    res.headers_mut().insert(header::LOCATION, location);
    Ok(res)
}

fn error_redirect(state: &AppState, code: &str) -> ApiResult<Response> {
    redirect(&format!("{}/?error={code}", state.config.base_url), &[])
}

/// JavaScript's `encodeURI`.
fn encode_uri(s: &str) -> String {
    const KEEP: &[u8] = b";,/?:@&=+$-_.!~*'()#";
    let mut out = String::with_capacity(s.len());
    let mut buf = [0u8; 4];
    for c in s.chars() {
        for &b in c.encode_utf8(&mut buf).as_bytes() {
            if b.is_ascii_alphanumeric() || KEEP.contains(&b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

// ── GET /api/v1/auth/keycloak ────────────────────

/// Redirect to the Keycloak authorization URL.
async fn start(State(state): State<AppState>) -> ApiResult<Response> {
    if !is_enabled(&state) {
        return Ok(not_configured());
    }
    let issuer = state.config.keycloak_issuer.clone().unwrap_or_default();
    let disc = discovery(&issuer).await?;
    let csrf = uuid::Uuid::new_v4().to_string();

    let params = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("response_type", "code")
        .append_pair("client_id", state.config.keycloak_client_id.as_deref().unwrap_or_default())
        .append_pair("redirect_uri", &redirect_uri(&state))
        .append_pair("scope", "openid email profile")
        .append_pair("state", &csrf)
        .finish();

    // Store state in a short-lived cookie for CSRF protection
    let cookie = format!("kc_state={csrf}; HttpOnly; SameSite=Lax; Path={STATE_COOKIE_PATH}; Max-Age=300");
    redirect(&format!("{}?{params}", disc.authorization_endpoint), &[cookie])
}

// ── GET /api/v1/auth/keycloak/callback ───────────

/// `c.req.query()`: the first value of each parameter, `+` read as a space.
fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    url::form_urlencoded::parse(query?.as_bytes()).find(|(k, _)| k == name).map(|(_, v)| v.into_owned())
}

/// `cookies.match(/kc_state=([^;]+)/)?.[1]`.
fn stored_state(cookies: &str) -> Option<&str> {
    const NAME: &str = "kc_state=";
    let mut from = 0;
    while let Some(i) = cookies[from..].find(NAME) {
        let start = from + i + NAME.len();
        let value = cookies[start..].split(';').next().unwrap_or_default();
        if !value.is_empty() {
            return Some(value);
        }
        from = from + i + 1;
    }
    None
}

/// JavaScript truthiness of a JSON value.
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `String(value)` for the scalars an identity provider may send.
fn js_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(|v| if v.is_null() { String::new() } else { js_string(v) }).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// `x ?? ''`, then `String(x)`.
fn or_empty(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(v) => js_string(v),
    }
}

/// The display name of a new account:
/// `(name ?? `${given_name ?? ''} ${family_name ?? ''}`.trim()) || preferred_username || email.split('@')[0]`.
fn display_name(profile: &Value, email: &str) -> String {
    let name = match profile.get("name") {
        None | Some(Value::Null) => Value::String(
            format!("{} {}", or_empty(profile.get("given_name")), or_empty(profile.get("family_name")))
                .trim_matches(is_js_whitespace)
                .to_string(),
        ),
        Some(v) => v.clone(),
    };
    if truthy(Some(&name)) {
        return js_string(&name);
    }
    if let Some(p) = profile.get("preferred_username").filter(|p| truthy(Some(p))) {
        return js_string(p);
    }
    email.split('@').next().unwrap_or_default().to_string()
}

/// The characters `String.prototype.trim` removes.
fn is_js_whitespace(c: char) -> bool {
    c.is_whitespace() || c == '\u{FEFF}'
}

struct User {
    id: String,
    email: String,
    oauth_provider: Option<String>,
    oauth_provider_id: Option<String>,
}

impl User {
    const COLUMNS: &'static str = "id, email, oauth_provider, oauth_provider_id";

    fn from_row(s: &Statement) -> dblumi_base::db::SqlResult<Self> {
        Ok(Self {
            id: s.read(0)?,
            email: s.read(1)?,
            oauth_provider: s.read(2)?,
            oauth_provider_id: s.read(3)?,
        })
    }
}

async fn find_user(state: &AppState, column: &'static str, value: String) -> ApiResult<Option<User>> {
    state
        .db
        .call(move |c| c.query_opt(&format!("SELECT {} FROM users WHERE {column} = ?", User::COLUMNS), params![value], User::from_row))
        .await
}

/// Exchange the code, upsert the user, set the session cookie.
async fn callback(State(state): State<AppState>, RawQuery(query): RawQuery, headers: HeaderMap) -> ApiResult<Response> {
    if !is_enabled(&state) {
        return Ok(not_configured());
    }
    let query = query.as_deref();
    let code = query_param(query, "code");
    let csrf = query_param(query, "state");

    if let Some(oidc_error) = query_param(query, "error").filter(|e| !e.is_empty()) {
        log::warn!("Keycloak callback error: {oidc_error}");
        return error_redirect(&state, "keycloak_denied");
    }

    // Validate state
    let cookies = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    match stored_state(cookies) {
        Some(stored) if Some(stored) == csrf.as_deref() => {}
        _ => return error_redirect(&state, "invalid_state"),
    }

    let issuer = state.config.keycloak_issuer.clone().unwrap_or_default();
    let disc = discovery(&issuer).await?;

    // Exchange code for tokens
    let form = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", "authorization_code")
        .append_pair("client_id", state.config.keycloak_client_id.as_deref().unwrap_or_default())
        .append_pair("client_secret", state.config.keycloak_client_secret.as_deref().unwrap_or_default())
        .append_pair("redirect_uri", &redirect_uri(&state))
        .append_pair("code", code.as_deref().unwrap_or_default())
        .finish();
    let token_res = client()
        .post(&disc.token_endpoint)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(form)
        .send()
        .await
        .map_err(ApiError::internal)?;
    if !token_res.status().is_success() {
        log::warn!("Keycloak token exchange failed: {}", token_res.status().as_u16());
        return error_redirect(&state, "keycloak_token");
    }
    let tokens: Value = token_res.json().await.map_err(ApiError::internal)?;
    if tokens.is_null() {
        return Err(ApiError::internal("Keycloak token response is null"));
    }
    let access_token = tokens.get("access_token").map(js_string).unwrap_or_else(|| "undefined".into());

    // Fetch userinfo
    let user_res = client()
        .get(&disc.userinfo_endpoint)
        .header(header::AUTHORIZATION, format!("Bearer {access_token}"))
        .send()
        .await
        .map_err(ApiError::internal)?;
    if !user_res.status().is_success() {
        log::warn!("Keycloak userinfo failed: {}", user_res.status().as_u16());
        return error_redirect(&state, "keycloak_userinfo");
    }
    let profile: Value = user_res.json().await.map_err(ApiError::internal)?;
    if profile.is_null() {
        return Err(ApiError::internal("Keycloak userinfo is null"));
    }

    if !truthy(profile.get("sub")) || !truthy(profile.get("email")) {
        return error_redirect(&state, "keycloak_missing_claims");
    }
    let sub = match &profile["sub"] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return Err(ApiError::internal("Keycloak sub is not a string")),
    };
    let email = match &profile["email"] {
        Value::String(s) => s.to_lowercase(),
        _ => return Err(ApiError::internal("Keycloak email is not a string")),
    };
    let name = display_name(&profile, &email);

    // Upsert user
    let mut user = find_user(&state, "oauth_provider_id", sub.clone()).await?;

    if user.is_none() {
        // Try matching by email (user may have registered before) — only with an
        // email the realm has verified: a self-service profile could otherwise claim
        // admin@corp and receive that account's session.
        if let Some(by_email) = find_user(&state, "email", email.clone()).await? {
            if profile.get("email_verified") != Some(&Value::Bool(true)) {
                return error_redirect(&state, "keycloak_email_unverified");
            }
            // Already linked to another Keycloak identity: never re-link silently.
            if by_email.oauth_provider_id.as_deref().is_some_and(|id| !id.is_empty() && id != sub) {
                return error_redirect(&state, "keycloak_account_conflict");
            }
            user = Some(by_email);
        }
    }

    let user = match user {
        Some(user) => {
            // Update OAuth link if not yet set
            if user.oauth_provider.as_deref().unwrap_or_default().is_empty() {
                let (id, sub, now) = (user.id.clone(), sub.clone(), time::now_iso());
                state
                    .db
                    .call(move |c| {
                        c.execute(
                            "UPDATE users SET oauth_provider = 'keycloak', oauth_provider_id = ?, updated_at = ? WHERE id = ?",
                            params![sub, now, id],
                        )
                    })
                    .await?;
            }
            Some(user)
        }
        None => {
            // New user: only the implicit "all" group (first user = admin handled by register only)
            let id = uuid::Uuid::new_v4().to_string();
            let now = time::now_iso();
            let (new_id, sub) = (id.clone(), sub.clone());
            state
                .db
                .call(move |c| {
                    c.execute(
                        "INSERT INTO users (id, email, name, oauth_provider, oauth_provider_id, language, created_at, updated_at)
                         VALUES (?1, ?2, ?3, 'keycloak', ?4, 'fr', ?5, ?5)",
                        params![new_id, email, name, sub, now],
                    )
                })
                .await?;
            find_user(&state, "id", id).await?
        }
    };

    let Some(user) = user else {
        return error_redirect(&state, "keycloak_upsert");
    };

    if let Some(claim) = state.config.oidc_groups_claim.clone() {
        let from_token = id_token_claims(&tokens);
        let names = group_names(profile.get(&claim).or_else(|| from_token.as_ref().and_then(|c| c.get(&claim))));
        sync_groups(&state, &user.id, names).await?;
    }

    let now = Utc::now();
    let token = jwt::sign(&state.config.jwt_secret, &user.id, &user.email, now);
    let cookies = [
        jwt::token_cookie(&token, jwt::expires_at(now)),
        // Clear state cookie
        format!("kc_state=; HttpOnly; SameSite=Lax; Path={STATE_COOKIE_PATH}; Max-Age=0"),
    ];
    redirect(&format!("{}/", state.config.base_url), &cookies)
}

/// The payload of the ID token, received straight from the token endpoint.
fn id_token_claims(tokens: &Value) -> Option<Value> {
    let payload = tokens.get("id_token")?.as_str()?.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Group names of a claim: an array (or a single string), Keycloak's leading `/` removed.
fn group_names(claim: Option<&Value>) -> Vec<String> {
    let values: Vec<&Value> = match claim {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(v @ Value::String(_)) => vec![v],
        _ => vec![],
    };
    values
        .into_iter()
        .filter(|v| !v.is_null())
        .map(js_string)
        .map(|g| g.strip_prefix('/').map(str::to_string).unwrap_or(g))
        .filter(|g| !g.is_empty())
        .collect()
}

/// Mirrors the provider's groups: custom memberships are replaced by the groups
/// named in the claim; the admin group is granted by name but never withdrawn.
async fn sync_groups(state: &AppState, user_id: &str, names: Vec<String>) -> ApiResult<()> {
    let uid = user_id.to_string();
    state
        .db
        .call(move |c| {
            c.transaction(|tx| {
                tx.execute(
                    "DELETE FROM user_groups WHERE user_id = ? AND group_id IN (SELECT id FROM groups WHERE kind = 'custom')",
                    params![uid.as_str()],
                )?;
                for name in &names {
                    tx.execute(
                        "INSERT INTO user_groups (user_id, group_id) SELECT ?, id FROM groups \
                         WHERE name = ? AND kind IN ('custom', 'admin') ON CONFLICT DO NOTHING",
                        params![uid.as_str(), name.as_str()],
                    )?;
                }
                Ok(())
            })
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_state_cookie_like_the_node_regex() {
        assert_eq!(stored_state("a=1; kc_state=abc; b=2"), Some("abc"));
        assert_eq!(stored_state("kc_state=; kc_state=second"), Some("second"));
        assert_eq!(stored_state("xkc_state=v"), Some("v"));
        assert_eq!(stored_state("kc_state="), None);
        assert_eq!(stored_state(""), None);
    }

    #[test]
    fn query_takes_the_first_value_and_decodes_plus() {
        assert_eq!(query_param(Some("code=a+b%2F&code=z"), "code").as_deref(), Some("a b/"));
        assert_eq!(query_param(Some("error"), "error").as_deref(), Some(""));
        assert_eq!(query_param(None, "code"), None);
    }

    #[test]
    fn display_name_fallbacks() {
        let email = "jane.doe@corp.com";
        assert_eq!(display_name(&json!({ "name": "Jane D" }), email), "Jane D");
        assert_eq!(display_name(&json!({ "given_name": "Jane", "family_name": "Doe" }), email), "Jane Doe");
        assert_eq!(display_name(&json!({ "given_name": "Jane" }), email), "Jane");
        // `??` keeps an empty name, then `||` falls through.
        assert_eq!(display_name(&json!({ "name": "", "given_name": "Jane", "preferred_username": "jd" }), email), "jd");
        assert_eq!(display_name(&json!({ "name": null, "preferred_username": "jd" }), email), "jd");
        assert_eq!(display_name(&json!({}), email), "jane.doe");
    }

    #[test]
    fn encode_uri_matches_javascript() {
        assert_eq!(encode_uri("https://h/a b?x=é&y=日#f"), "https://h/a%20b?x=%C3%A9&y=%E6%97%A5#f");
    }
}
