use axum::{extract::State, Json};
use dblumi_base::{ai, auth::AuthUser, AppState};
use serde_json::{json, Value};

/// Public: the login page shows the OAuth buttons and the forgotten-password link.
pub async fn auth_providers(State(state): State<AppState>) -> Json<Value> {
    let c = &state.config;
    Json(json!({
        "keycloak": c.keycloak_issuer.is_some() && c.keycloak_client_id.is_some() && c.keycloak_client_secret.is_some(),
        "github": c.github_client_id.is_some() && c.github_client_secret.is_some(),
        "google": c.google_client_id.is_some() && c.google_client_secret.is_some(),
        "smtpConfigured": c.smtp_configured(),
    }))
}

pub async fn copilot_info(State(state): State<AppState>, _user: AuthUser) -> Json<Value> {
    let s = ai::settings(&state.config);
    Json(json!({
        "provider": s.provider.as_str(),
        "model": s.model,
        "enabled": s.enabled,
        "hourlyQuota": s.hourly_quota,
    }))
}
