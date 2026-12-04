//! `/api/v1/auth` (minus Keycloak): `src/api/src/routes/auth.ts` and
//! `services/auth.service.ts`.

use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use chrono::{Duration, Utc};
use dblumi_base::{
    auth::AuthUser,
    db::{SqlResult, Statement},
    decide,
    error::ApiResult,
    jwt, mailer, params, password, time,
    validate::{JsonBody, Validator},
    ApiError, AppState,
};
use rand::RngCore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const PASSWORD_TOO_SHORT: &str = "Le mot de passe doit faire au moins 8 caractères.";

struct UserRow {
    id: String,
    email: String,
    name: String,
    password_hash: Option<String>,
    avatar_url: Option<String>,
    language: Option<String>,
    created_at: String,
}

impl UserRow {
    const COLUMNS: &'static str = "id, email, name, password_hash, avatar_url, language, created_at";

    fn from_row(s: &Statement) -> SqlResult<Self> {
        Ok(Self {
            id: s.read(0)?,
            email: s.read(1)?,
            name: s.read(2)?,
            password_hash: s.read(3)?,
            avatar_url: s.read(4)?,
            language: s.read(5)?,
            created_at: s.read(6)?,
        })
    }

    fn json(&self, rights: Value) -> Value {
        let mut out = json!({
            "id": self.id,
            "email": self.email,
            "name": self.name,
            "avatarUrl": self.avatar_url,
            "language": self.language.as_deref().unwrap_or("fr"),
            "createdAt": self.created_at,
            "hasPassword": self.password_hash.is_some(),
        });
        if let (Some(o), Value::Object(r)) = (out.as_object_mut(), rights) {
            o.extend(r);
        }
        out
    }
}

async fn find_user(state: &AppState, column: &'static str, value: String) -> ApiResult<Option<UserRow>> {
    state
        .db
        .call(move |c| {
            c.query_opt(&format!("SELECT {} FROM users WHERE {column} = ?", UserRow::COLUMNS), params![value], UserRow::from_row)
        })
        .await
}

fn with_cookie(status: StatusCode, cookie: String, body: Value) -> Response {
    (status, [(header::SET_COOKIE, cookie)], Json(body)).into_response()
}

/// `{ isAdmin, rights, groups }`: what the user's groups give them.
async fn rights_json(state: &AppState, user_id: &str) -> ApiResult<Value> {
    let uid = user_id.to_string();
    state
        .db
        .call(move |c| {
            let principal = decide::principal(c, &uid)?.unwrap_or_default();
            let groups = c
                .query_all("SELECT id, name, kind FROM groups", &[], |s| {
                    Ok((s.read::<String, _>(0)?, (s.read::<String, _>(1)?, s.read::<String, _>(2)?)))
                })?
                .into_iter()
                .collect();
            Ok(decide::principal_json(&principal, &groups))
        })
        .await
}

async fn session(state: &AppState, user: &UserRow, status: StatusCode) -> ApiResult<Response> {
    let now = Utc::now();
    let token = jwt::sign(&state.config.jwt_secret, &user.id, &user.email, now);
    let cookie = jwt::token_cookie(&token, jwt::expires_at(now));
    let rights = rights_json(state, &user.id).await?;
    Ok(with_cookie(status, cookie, json!({ "user": user.json(rights), "token": token })))
}

fn sha256_hex(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

// ── POST /register ────────────────────────────

pub async fn register(State(state): State<AppState>, JsonBody(body): JsonBody) -> ApiResult<Response> {
    let mut v = Validator::new(&body);
    let email = v.email("email");
    let pw = v.string("password", 8, None, Some(PASSWORD_TOO_SHORT));
    let name = v.string("name", 1, Some(100), None);
    let language = v.one_of("language", &["fr", "en"], true);
    v.finish()?;
    let (email, pw, name) = (email.unwrap().to_lowercase(), pw.unwrap(), name.unwrap());
    let language = language.unwrap_or_else(|| "fr".into());

    if find_user(&state, "email", email.clone()).await?.is_some() {
        return Err(ApiError::new(409, "Cette adresse email est déjà utilisée."));
    }

    let password_hash = password::hash_async(pw).await;
    let user = UserRow {
        id: uuid::Uuid::new_v4().to_string(),
        email,
        name,
        password_hash: Some(password_hash),
        avatar_url: None,
        language: Some(language),
        created_at: time::now_iso(),
    };
    let (id, email, name, hash, lang, now) = (
        user.id.clone(),
        user.email.clone(),
        user.name.clone(),
        user.password_hash.clone(),
        user.language.clone(),
        user.created_at.clone(),
    );
    // The first account joins the administrators.
    state
        .db
        .call(move |c| {
            c.transaction(|tx| {
                let total = tx.query_opt("SELECT count(*) FROM users", &[], |s| s.read::<i64, _>(0))?.unwrap_or(0);
                tx.execute(
                    "INSERT INTO users (id, email, name, password_hash, language, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                    params![id.as_str(), email, name, hash, lang, now],
                )?;
                if total == 0 {
                    tx.execute(
                        "INSERT INTO user_groups (user_id, group_id) VALUES (?, ?) ON CONFLICT DO NOTHING",
                        params![id.as_str(), decide::ADMIN_GROUP],
                    )?;
                }
                Ok(())
            })
        })
        .await?;
    session(&state, &user, StatusCode::CREATED).await
}

// ── POST /login ───────────────────────────────

pub async fn login(State(state): State<AppState>, JsonBody(body): JsonBody) -> ApiResult<Response> {
    let mut v = Validator::new(&body);
    let email = v.email("email");
    let pw = v.string("password", 1, None, None);
    v.finish()?;
    let invalid = || ApiError::unauthorized("Email ou mot de passe incorrect.");

    let user = find_user(&state, "email", email.unwrap().to_lowercase()).await?.ok_or_else(invalid)?;
    let hash = user.password_hash.clone().ok_or_else(invalid)?;
    if !password::verify_async(hash, pw.unwrap()).await {
        return Err(invalid());
    }
    session(&state, &user, StatusCode::OK).await
}

// ── POST /logout ──────────────────────────────

pub async fn logout(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(token) = jwt::extract_token(&headers) {
        // An invalid token is already logged out.
        if let Ok(claims) = jwt::verify(&state.config.jwt_secret, &token, Utc::now()) {
            if let (Some(jti), Some(exp)) = (claims.jti.filter(|j| !j.is_empty()), claims.exp.filter(|e| *e != 0)) {
                let expires = chrono::DateTime::from_timestamp(exp, 0).map(time::iso).unwrap_or_default();
                state
                    .db
                    .call(move |c| {
                        c.execute(
                            "INSERT INTO revoked_tokens (jti, expires_at) VALUES (?, ?) ON CONFLICT DO NOTHING",
                            params![jti, expires],
                        )
                    })
                    .await?;
            }
        }
    }
    Ok(with_cookie(StatusCode::OK, jwt::clear_cookie(), json!({ "success": true })))
}

// ── GET /me ───────────────────────────────────

pub async fn me(State(state): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    let row = find_user(&state, "id", user.id.clone())
        .await?
        .ok_or_else(|| ApiError::new(404, "Utilisateur introuvable."))?;
    let rights = rights_json(&state, &user.id).await?;
    Ok(Json(json!({ "user": row.json(rights) })))
}

// ── PATCH /language ───────────────────────────

pub async fn language(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> ApiResult<Json<Value>> {
    let mut v = Validator::new(&body);
    let language = v.one_of("language", &["fr", "en"], false);
    v.finish()?;
    let language = language.unwrap();
    let value = language.clone();
    state
        .db
        .call(move |c| c.execute("UPDATE users SET language = ? WHERE id = ?", params![value, user.id]))
        .await?;
    Ok(Json(json!({ "language": language })))
}

// ── PATCH /password ──────────────────────────

pub async fn password(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> ApiResult<Json<Value>> {
    let mut v = Validator::new(&body);
    let current = v.string("currentPassword", 1, None, None);
    let new = v.string("newPassword", 8, None, Some(PASSWORD_TOO_SHORT));
    v.finish()?;

    let row = find_user(&state, "id", user.id.clone())
        .await?
        .ok_or_else(|| ApiError::new(404, "Utilisateur introuvable."))?;
    let hash = row
        .password_hash
        .ok_or_else(|| ApiError::new(400, "Password managed by external provider."))?;
    if !password::verify_async(hash, current.unwrap()).await {
        return Err(ApiError::unauthorized("Mot de passe actuel incorrect."));
    }
    set_password(&state, user.id, new.unwrap()).await?;
    Ok(Json(json!({ "success": true })))
}

async fn set_password(state: &AppState, user_id: String, new_password: String) -> ApiResult<String> {
    let hash = password::hash_async(new_password).await;
    let now = time::now_iso();
    let at = now.clone();
    state
        .db
        .call(move |c| {
            c.execute(
                "UPDATE users SET password_hash = ?1, password_changed_at = ?2, updated_at = ?2 WHERE id = ?3",
                params![hash, at, user_id],
            )
        })
        .await?;
    Ok(now)
}

// ── POST /forgot-password ────────────────────

pub async fn forgot_password(State(state): State<AppState>, JsonBody(body): JsonBody) -> ApiResult<Json<Value>> {
    if !state.config.smtp_configured() {
        return Err(ApiError::new(400, "SMTP is not configured."));
    }
    let mut v = Validator::new(&body);
    let email = v.email("email");
    v.finish()?;
    let email = email.unwrap();

    // Unknown and OAuth-only accounts get the same answer (anti-enumeration).
    if let Some(user) = find_user(&state, "email", email.to_lowercase()).await? {
        if user.password_hash.is_some() {
            let mut bytes = [0u8; 32];
            rand::thread_rng().fill_bytes(&mut bytes);
            let token = hex::encode(bytes);
            let token_hash = sha256_hex(&token);
            let now = Utc::now();
            let (created, expires) = (time::iso(now), time::iso(now + Duration::hours(1)));
            let user_id = user.id.clone();
            state
                .db
                .call(move |c| {
                    c.transaction(|tx| {
                        tx.execute("DELETE FROM password_reset_tokens WHERE user_id = ?", params![user_id.as_str()])?;
                        tx.execute(
                            "INSERT INTO password_reset_tokens (id, user_id, token_hash, expires_at, created_at) VALUES (?, ?, ?, ?, ?)",
                            params![uuid::Uuid::new_v4().to_string(), user_id, token_hash, expires, created],
                        )
                    })
                })
                .await?;

            let link = format!("{}?view=reset-password&token={token}", state.config.base_url);
            let (html, text) = reset_password_email(&user.name, &link, 60);
            mailer::send(&state.config, &email, "Réinitialiser votre mot de passe — dblumi", html, text)
                .await
                .map_err(ApiError::internal)?;
        }
    }
    Ok(Json(json!({ "success": true })))
}

// ── POST /reset-password ─────────────────────

pub async fn reset_password(State(state): State<AppState>, JsonBody(body): JsonBody) -> ApiResult<Json<Value>> {
    let mut v = Validator::new(&body);
    let token = v.string("token", 1, None, None);
    let new = v.string("newPassword", 8, None, Some(PASSWORD_TOO_SHORT));
    v.finish()?;

    let token_hash = sha256_hex(&token.unwrap());
    let row = state
        .db
        .call(move |c| {
            c.query_opt(
                "SELECT id, user_id, expires_at, used_at FROM password_reset_tokens WHERE token_hash = ?",
                params![token_hash],
                |s| Ok((s.read::<String, _>(0)?, s.read::<String, _>(1)?, s.read::<String, _>(2)?, s.read::<Option<String>, _>(3)?)),
            )
        })
        .await?;
    let (id, user_id, expires_at, used_at) = row.ok_or_else(|| ApiError::new(400, "Lien invalide ou expiré."))?;
    if used_at.is_some() {
        return Err(ApiError::new(400, "Ce lien a déjà été utilisé."));
    }
    if time::parse(&expires_at).is_some_and(|t| t < Utc::now()) {
        return Err(ApiError::new(400, "Ce lien a expiré."));
    }

    let now = set_password(&state, user_id, new.unwrap()).await?;
    state
        .db
        .call(move |c| c.execute("UPDATE password_reset_tokens SET used_at = ? WHERE id = ?", params![now, id]))
        .await?;
    Ok(Json(json!({ "success": true })))
}

// ── GET /ws-token ────────────────────────────
// The cookie is HttpOnly: the web app asks for the token to open the collab WebSocket.

pub async fn ws_token(user: AuthUser) -> Json<Value> {
    Json(json!({ "token": user.token }))
}

/// `src/api/src/templates/reset-password.ts`.
fn reset_password_email(user_name: &str, reset_link: &str, expires_in_minutes: u32) -> (String, String) {
    let html = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"></head>
<body style="margin:0;padding:0;background:#0a0a0a;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif">
  <table width="100%" cellpadding="0" cellspacing="0" style="background:#0a0a0a;padding:40px 0">
    <tr><td align="center">
      <table width="480" cellpadding="0" cellspacing="0" style="background:#141414;border:1px solid #262626;border-radius:12px;padding:40px">
        <tr><td>
          <h1 style="color:#e5e5e5;font-size:20px;margin:0 0 8px">dblumi</h1>
          <p style="color:#a3a3a3;font-size:14px;line-height:1.6;margin:0 0 24px">
            Bonjour {user_name},
          </p>
          <p style="color:#a3a3a3;font-size:14px;line-height:1.6;margin:0 0 24px">
            Vous avez demandé la réinitialisation de votre mot de passe. Cliquez sur le bouton ci-dessous pour en choisir un nouveau.
          </p>
          <table cellpadding="0" cellspacing="0" style="margin:0 0 24px">
            <tr><td style="background:#41cd2a;border-radius:8px;padding:12px 24px">
              <a href="{reset_link}" style="color:#0a0a0a;font-size:14px;font-weight:600;text-decoration:none">
                Réinitialiser le mot de passe
              </a>
            </td></tr>
          </table>
          <p style="color:#737373;font-size:12px;line-height:1.5;margin:0 0 16px">
            Ce lien expire dans {expires_in_minutes} minutes. Si vous n'avez pas demandé cette réinitialisation, ignorez cet email.
          </p>
          <p style="color:#525252;font-size:11px;line-height:1.5;margin:0;word-break:break-all">
            Si le bouton ne fonctionne pas, copiez ce lien :<br>{reset_link}
          </p>
        </td></tr>
      </table>
    </td></tr>
  </table>
</body>
</html>"#
    );
    let text = format!(
        "Bonjour {user_name},\n\nVous avez demandé la réinitialisation de votre mot de passe.\n\nCliquez sur ce lien pour en choisir un nouveau :\n{reset_link}\n\nCe lien expire dans {expires_in_minutes} minutes.\n\nSi vous n'avez pas demandé cette réinitialisation, ignorez cet email.\n\n— dblumi"
    );
    (html, text)
}
