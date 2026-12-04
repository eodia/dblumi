//! `/api/v1/me/tokens`: the user's integration tokens (REST API and MCP).

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use dblumi_base::{api_tokens, auth::AuthUser, error::ApiResult, validate::JsonBody, ApiError, AppState};
use dblumi_engine::zod::Zod;
use serde_json::{json, Value};

pub async fn list(State(state): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    let tokens = state.db.call(move |c| api_tokens::list(c, &user.id)).await?;
    Ok(Json(json!({ "tokens": tokens })))
}

/// `{ name, surfaces: ["api", "mcp"], expiresDays?: number | null }` → `{ id, token }`,
/// the only time the token is shown.
pub async fn create(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> ApiResult<Response> {
    let mut z = Zod::new(&body);
    let name = z.string("name", Some(1), Some(100));
    let surfaces = z.string_array("surfaces", None, None, Some(1), Some(api_tokens::SURFACES.len()));
    let expires_days = match z.get("expiresDays") {
        Some(Value::Null) => None,
        _ => z.opt_int("expiresDays", Some(1), Some(3650)),
    };
    if let Some(list) = &surfaces {
        if list.iter().any(|s| !api_tokens::SURFACES.contains(&s.as_str())) {
            z.custom("surfaces", "Surfaces attendues : api, mcp.");
        }
    }
    z.finish()?;
    if user.via_token {
        return Err(ApiError::new(403, "Un jeton d’intégration ne peut pas créer de jeton."));
    }
    let name = match name.unwrap_or_default().trim() {
        "" => "Token".to_string(),
        n => n.to_string(),
    };
    let mut surfaces = surfaces.unwrap_or_default();
    surfaces.sort();
    surfaces.dedup();
    let expires_days = expires_days.map(|d| d as i64);
    let (id, token) = state
        .db
        .call(move |c| api_tokens::create(c, &user.id, &name, &surfaces, expires_days))
        .await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id, "token": token }))).into_response())
}

pub async fn revoke(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<StatusCode> {
    if user.via_token {
        return Err(ApiError::new(403, "Un jeton d’intégration ne peut pas révoquer de jeton."));
    }
    let revoked = state.db.call(move |c| api_tokens::revoke(c, &user.id, &id)).await?;
    if !revoked {
        return Err(ApiError::new(404, "Jeton introuvable."));
    }
    Ok(StatusCode::NO_CONTENT)
}
