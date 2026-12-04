//! The Keycloak flow against a fake OpenID provider started on an ephemeral port.

use std::sync::{Arc, Mutex};

use axum::{
    body::Body,
    extract::State,
    http::{header, HeaderMap, Request, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use dblumi_base::{config::Config, db::Db, jwt, params, AppState};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

#[derive(Default)]
struct Provider {
    token_status: Option<u16>,
    userinfo_status: Option<u16>,
    profile: Value,
    /// The last token request body and the last userinfo `Authorization`.
    token_form: Option<String>,
    authorization: Option<String>,
}

type Shared = Arc<Mutex<Provider>>;

async fn fake_provider(profile: Value) -> (String, Shared) {
    let shared: Shared = Arc::new(Mutex::new(Provider { profile, ..Default::default() }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let issuer = format!("{base}/realms/test");
    let disc = json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/protocol/openid-connect/auth"),
        "token_endpoint": format!("{issuer}/protocol/openid-connect/token"),
        "userinfo_endpoint": format!("{issuer}/protocol/openid-connect/userinfo"),
    });
    let app = Router::new()
        .route("/realms/test/.well-known/openid-configuration", get(move || async move { Json(disc) }))
        .route(
            "/realms/test/protocol/openid-connect/token",
            post(|State(s): State<Shared>, headers: HeaderMap, body: String| async move {
                let mut p = s.lock().unwrap();
                assert_eq!(headers[header::CONTENT_TYPE], "application/x-www-form-urlencoded");
                p.token_form = Some(body);
                match p.token_status {
                    Some(code) => StatusCode::from_u16(code).unwrap().into_response(),
                    None => Json(json!({ "access_token": "at-123", "token_type": "Bearer" })).into_response(),
                }
            }),
        )
        .route(
            "/realms/test/protocol/openid-connect/userinfo",
            get(|State(s): State<Shared>, headers: HeaderMap| async move {
                let mut p = s.lock().unwrap();
                p.authorization = headers.get(header::AUTHORIZATION).map(|v| v.to_str().unwrap().to_string());
                match p.userinfo_status {
                    Some(code) => StatusCode::from_u16(code).unwrap().into_response(),
                    None => Json(p.profile.clone()).into_response(),
                }
            }),
        )
        .with_state(shared.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (issuer, shared)
}

fn app_with(issuer: Option<&str>) -> (Router, Db) {
    let db = Db::open_test();
    let mut config = Config::for_tests();
    config.base_url = "http://app.test".into();
    if let Some(issuer) = issuer {
        config.keycloak_issuer = Some(issuer.into());
        config.keycloak_client_id = Some("dblumi".into());
        config.keycloak_client_secret = Some("s3cret".into());
    }
    (dblumi_oauth::routes().with_state(AppState::new(config, db.clone())), db)
}

struct Reply {
    status: StatusCode,
    location: Option<String>,
    cookies: Vec<String>,
    body: Value,
}

async fn get_uri(app: &Router, uri: &str, cookie: Option<&str>) -> Reply {
    let mut req = Request::get(uri);
    if let Some(cookie) = cookie {
        req = req.header(header::COOKIE, cookie);
    }
    let res = app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    let status = res.status();
    let location = res.headers().get(header::LOCATION).map(|v| v.to_str().unwrap().to_string());
    let cookies = res.headers().get_all(header::SET_COOKIE).iter().map(|v| v.to_str().unwrap().to_string()).collect();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    Reply { status, location, cookies, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null) }
}

async fn callback(app: &Router) -> Reply {
    get_uri(app, "/api/v1/auth/keycloak/callback?code=the+code&state=st-1", Some("kc_state=st-1")).await
}

async fn user_row(db: &Db, email: &str) -> Option<(String, String, String, Option<String>, Option<String>, Option<String>)> {
    let email = email.to_string();
    db.call(move |c| {
            c.query_opt(
                "SELECT id, name, role, oauth_provider, oauth_provider_id, language FROM users WHERE email = ?",
                params![email],
                |s| Ok((s.read(0)?, s.read(1)?, s.read(2)?, s.read(3)?, s.read(4)?, s.read(5)?)),
            )
        })
    .await
    .unwrap()
}

async fn insert_user(db: &Db, id: &str, email: &str, role: &str, provider: Option<&str>, provider_id: Option<&str>) {
    let (id, email, role) = (id.to_string(), email.to_string(), role.to_string());
    let (provider, provider_id) = (provider.map(String::from), provider_id.map(String::from));
    db.call(move |c| {
            c.execute(
                "INSERT INTO users (id, email, name, password_hash, role, oauth_provider, oauth_provider_id) VALUES (?, ?, 'Existing', 'x', ?, ?, ?)",
                params![id, email, role, provider, provider_id],
            )
        })
    .await
    .unwrap();
}

fn session_claims(reply: &Reply) -> jwt::Claims {
    let token = reply.cookies[0].strip_prefix("dblumi_token=").unwrap().split(';').next().unwrap();
    jwt::verify(&Config::for_tests().jwt_secret, token, chrono::Utc::now()).unwrap()
}

#[tokio::test]
async fn not_configured_is_404() {
    let (app, _) = app_with(None);
    for uri in ["/api/v1/auth/keycloak", "/api/v1/auth/keycloak/callback?code=x&state=y"] {
        let r = get_uri(&app, uri, None).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
        assert_eq!(r.body, json!({ "error": "Keycloak not configured" }));
    }
}

#[tokio::test]
async fn start_redirects_to_the_authorization_endpoint() {
    let (issuer, _) = fake_provider(Value::Null).await;
    let (app, _) = app_with(Some(&issuer));
    let r = get_uri(&app, "/api/v1/auth/keycloak", None).await;
    assert_eq!(r.status, StatusCode::FOUND);
    assert_eq!(r.cookies.len(), 1);
    let state = r.cookies[0].strip_prefix("kc_state=").unwrap().split(';').next().unwrap().to_string();
    assert_eq!(state.len(), 36);
    assert_eq!(r.cookies[0], format!("kc_state={state}; HttpOnly; SameSite=Lax; Path=/api/v1/auth/keycloak; Max-Age=300"));
    assert_eq!(
        r.location.unwrap(),
        format!(
            "{issuer}/protocol/openid-connect/auth?response_type=code&client_id=dblumi\
             &redirect_uri=http%3A%2F%2Fapp.test%2Fapi%2Fv1%2Fauth%2Fkeycloak%2Fcallback\
             &scope=openid+email+profile&state={state}"
        )
    );
}

#[tokio::test]
async fn callback_rejections() {
    let (issuer, _) = fake_provider(Value::Null).await;
    let (app, _) = app_with(Some(&issuer));
    let cases = [
        ("/api/v1/auth/keycloak/callback?error=access_denied&state=s", Some("kc_state=s"), "keycloak_denied"),
        ("/api/v1/auth/keycloak/callback?code=c&state=s", None, "invalid_state"),
        ("/api/v1/auth/keycloak/callback?code=c&state=s", Some("kc_state=other"), "invalid_state"),
        ("/api/v1/auth/keycloak/callback?code=c", Some("kc_state=s"), "invalid_state"),
    ];
    for (uri, cookie, error) in cases {
        let r = get_uri(&app, uri, cookie).await;
        assert_eq!(r.status, StatusCode::FOUND, "{uri}");
        assert_eq!(r.location.as_deref(), Some(format!("http://app.test/?error={error}").as_str()), "{uri}");
        assert!(r.cookies.is_empty());
    }
}

#[tokio::test]
async fn new_user_is_created_as_viewer_and_signed_in() {
    let profile = json!({ "sub": "kc-1", "email": "Jane@Corp.com", "given_name": "Jane", "family_name": "Doe" });
    let (issuer, provider) = fake_provider(profile).await;
    let (app, db) = app_with(Some(&issuer));
    // Even the first account is a viewer: only register makes the first user admin.
    let r = callback(&app).await;
    assert_eq!(r.status, StatusCode::FOUND);
    assert_eq!(r.location.as_deref(), Some("http://app.test/"));
    assert_eq!(r.cookies.len(), 2);
    assert!(r.cookies[0].starts_with("dblumi_token=") && r.cookies[0].contains("; HttpOnly; SameSite=Lax; Path=/; Expires="));
    assert_eq!(r.cookies[1], "kc_state=; HttpOnly; SameSite=Lax; Path=/api/v1/auth/keycloak; Max-Age=0");

    {
        let p = provider.lock().unwrap();
        assert_eq!(
            p.token_form.as_deref(),
            Some(
                "grant_type=authorization_code&client_id=dblumi&client_secret=s3cret\
                 &redirect_uri=http%3A%2F%2Fapp.test%2Fapi%2Fv1%2Fauth%2Fkeycloak%2Fcallback&code=the+code"
            )
        );
        assert_eq!(p.authorization.as_deref(), Some("Bearer at-123"));
    }

    let (id, name, role, provider_name, provider_id, language) = user_row(&db, "jane@corp.com").await.unwrap();
    assert_eq!((name.as_str(), role.as_str()), ("Jane Doe", "viewer"));
    assert_eq!((provider_name.as_deref(), provider_id.as_deref(), language.as_deref()), (Some("keycloak"), Some("kc-1"), Some("fr")));
    let claims = session_claims(&r);
    assert_eq!((claims.sub, claims.email), (id.clone(), "jane@corp.com".into()));

    // Signing in again finds the account by its Keycloak id.
    let r = callback(&app).await;
    assert_eq!(session_claims(&r).sub, id);
}

#[tokio::test]
async fn existing_account_is_linked_only_with_a_verified_email() {
    let (issuer, provider) = fake_provider(json!({ "sub": "kc-2", "email": "admin@corp.com", "name": "Boss" })).await;
    let (app, db) = app_with(Some(&issuer));
    insert_user(&db, "u-admin", "admin@corp.com", "admin", None, None).await;

    let r = callback(&app).await;
    assert_eq!(r.location.as_deref(), Some("http://app.test/?error=keycloak_email_unverified"));

    provider.lock().unwrap().profile["email_verified"] = json!(true);
    let r = callback(&app).await;
    assert_eq!(r.location.as_deref(), Some("http://app.test/"));
    let claims = session_claims(&r);
    assert_eq!(claims.sub.as_str(), "u-admin");
    let (_, name, _, provider_name, provider_id, _) = user_row(&db, "admin@corp.com").await.unwrap();
    assert_eq!((name.as_str(), provider_name.as_deref(), provider_id.as_deref()), ("Existing", Some("keycloak"), Some("kc-2")));
}

#[tokio::test]
async fn account_linked_to_another_identity_is_refused() {
    let (issuer, _) = fake_provider(json!({ "sub": "kc-new", "email": "bob@corp.com", "email_verified": true })).await;
    let (app, db) = app_with(Some(&issuer));
    insert_user(&db, "u-bob", "bob@corp.com", "editor", Some("keycloak"), Some("kc-old")).await;
    let r = callback(&app).await;
    assert_eq!(r.location.as_deref(), Some("http://app.test/?error=keycloak_account_conflict"));
}

#[tokio::test]
async fn provider_failures_redirect_with_an_error() {
    let (issuer, provider) = fake_provider(json!({ "sub": "kc-3" })).await;
    let (app, _) = app_with(Some(&issuer));

    let r = callback(&app).await;
    assert_eq!(r.location.as_deref(), Some("http://app.test/?error=keycloak_missing_claims"));

    provider.lock().unwrap().userinfo_status = Some(401);
    let r = callback(&app).await;
    assert_eq!(r.location.as_deref(), Some("http://app.test/?error=keycloak_userinfo"));

    provider.lock().unwrap().token_status = Some(400);
    let r = callback(&app).await;
    assert_eq!(r.location.as_deref(), Some("http://app.test/?error=keycloak_token"));
}

#[tokio::test]
async fn unreachable_discovery_is_a_500() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let issuer = format!("http://{}/realms/none", listener.local_addr().unwrap());
    drop(listener);
    let (app, _) = app_with(Some(&issuer));
    let r = get_uri(&app, "/api/v1/auth/keycloak", None).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(r.body["title"], "Internal server error");
}

#[tokio::test]
async fn groups_claim_maps_idp_groups_by_name() {
    let (issuer, provider) =
        fake_provider(json!({ "sub": "kc-9", "email": "g@corp.com", "email_verified": true, "groups": ["/Sales", "Unknown"] })).await;
    let db = Db::open_test();
    let mut config = Config::for_tests();
    config.base_url = "http://app.test".into();
    config.keycloak_issuer = Some(issuer);
    config.keycloak_client_id = Some("dblumi".into());
    config.keycloak_client_secret = Some("s3cret".into());
    config.oidc_groups_claim = Some("groups".into());
    let app = dblumi_oauth::routes().with_state(AppState::new(config, db.clone()));
    db.call(|c| {
        for (id, name) in [("g-sales", "Sales"), ("g-ops", "Ops")] {
            c.execute(
                "INSERT INTO groups (id, name, kind, created_at, updated_at) VALUES (?, ?, 'custom', '', '')",
                params![id, name],
            )?;
        }
        Ok(())
    })
    .await
    .unwrap();
    let groups = |db: Db| async move {
        db.call(|c| {
            c.query_all(
                "SELECT ug.group_id FROM user_groups ug JOIN users u ON u.id = ug.user_id WHERE u.email = 'g@corp.com' ORDER BY 1",
                &[],
                |s| s.read::<String, _>(0),
            )
        })
        .await
        .unwrap()
    };

    let r = callback(&app).await;
    assert_eq!(r.location.as_deref(), Some("http://app.test/"));
    assert_eq!(groups(db.clone()).await, ["g-sales"]);

    provider.lock().unwrap().profile["groups"] = json!(["Ops"]);
    callback(&app).await;
    assert_eq!(groups(db.clone()).await, ["g-ops"]);
}
