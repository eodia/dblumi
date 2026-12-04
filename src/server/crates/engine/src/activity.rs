//! Server activity ("Supervision" of the overview): `GET /:id/activity`,
//! `POST /:id/activity/:session/cancel` and `.../kill`.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use dblumi_base::{auth::AuthUser, ApiError, AppState};
use dblumi_driver::activity::SessionAction;
use dblumi_driver::DriverError;

use crate::exec::error_message;
use crate::problem;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/connections/{id}/activity", get(list))
        .route("/api/v1/connections/{id}/activity/{session}/cancel", post(cancel))
        .route("/api/v1/connections/{id}/activity/{session}/kill", post(kill))
}

type HandlerResult = Result<Response, ApiError>;

#[derive(serde::Deserialize, Default)]
struct DatabaseQuery {
    database: Option<String>,
}

fn driver_problem(e: &DriverError, fallback: &str) -> Response {
    let status = match e.code.as_deref() {
        Some("INVALID_ID" | "OWN_SESSION" | "UNSUPPORTED") => 400,
        Some("FORBIDDEN") => 403,
        Some("NOT_FOUND") => 404,
        _ => 502,
    };
    problem(status, &error_message(e, fallback))
}

/// Anyone who may use the connection (see [`crate::guard::GuardedPool`] for
/// restricted access).
async fn list(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, Query(q): Query<DatabaseQuery>) -> HandlerResult {
    let Ok(conn) = crate::exec::resolve_in(&state, &id, &user.id, q.database).await else {
        return Ok(problem(404, "Connexion introuvable."));
    };
    let result = async {
        let pool = crate::exec::pool_of(&state, &conn).await?;
        pool.activity().await
    }
    .await;
    match result {
        Ok(activity) => Ok(Json(activity).into_response()),
        Err(e) => Ok(driver_problem(&e, "Activity unavailable")),
    }
}

async fn cancel(
    State(state): State<AppState>,
    user: AuthUser,
    Path((id, session)): Path<(String, String)>,
    Query(q): Query<DatabaseQuery>,
) -> HandlerResult {
    end(state, user, id, session, q.database, SessionAction::Cancel).await
}

async fn kill(
    State(state): State<AppState>,
    user: AuthUser,
    Path((id, session)): Path<(String, String)>,
    Query(q): Query<DatabaseQuery>,
) -> HandlerResult {
    end(state, user, id, session, q.database, SessionAction::Kill).await
}

/// Same rule as dropping / renaming a database: the owner, or a holder of
/// `manage_connections` with full access on it.
async fn end(state: AppState, user: AuthUser, id: String, session: String, database: Option<String>, action: SessionAction) -> HandlerResult {
    let Ok(conn) = crate::exec::resolve_in(&state, &id, &user.id, database).await else {
        return Ok(problem(404, "Connexion introuvable."));
    };
    if !conn.access.can_manage() || !conn.access.unrestricted() {
        return Ok(problem(404, "Connexion introuvable."));
    }
    let caps = dblumi_driver::activity::capabilities(conn.driver());
    let allowed = match action {
        SessionAction::Cancel => caps.can_cancel,
        SessionAction::Kill => caps.can_kill,
    };
    if !allowed {
        return Ok(problem(400, &format!("Action non supportée par {}.", conn.driver().label())));
    }
    // Validated before any pool is touched.
    if let Err(e) = dblumi_driver::activity::parse_session_id(conn.driver(), &session) {
        return Ok(driver_problem(&e, "Invalid session id"));
    }
    let result = async {
        let pool = crate::exec::pool_of(&state, &conn).await?;
        pool.end_session(&session, action).await
    }
    .await;
    match result {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => Ok(driver_problem(&e, "Failed to end the session")),
    }
}
