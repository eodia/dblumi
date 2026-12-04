//! `{BASE}/personal-vars`: a user's personal values of the collection and
//! environment variables. Each overrides the shared value of the same-named
//! variable of its scope for that user only; always stored encrypted, never
//! returned, masked like secrets. Reading the collection is enough to set one.

use axum::{
    extract::{Path, State},
    response::{IntoResponse, Response},
    Json,
};
use dblumi_base::{
    auth::AuthUser,
    db::{Conn, SqlResult},
    params,
    time::now_iso,
    validate::JsonBody,
    ApiError, AppState,
};
use serde_json::{json, Value};

use crate::{
    routes::open,
    spec::{self, Secrets},
    store,
};

type ApiResult<T> = Result<T, ApiError>;

/// A personal value, at most (characters).
pub const MAX_VALUE: usize = 64 * 1024;

/// A personal value as stored: `environment_id` is `""` for a collection variable.
#[derive(Clone, Debug)]
pub struct PersonalVar {
    pub environment_id: String,
    pub name: String,
    pub value_enc: String,
    pub updated_at: String,
}

impl PersonalVar {
    /// As returned: never the value.
    pub fn to_json(&self) -> Value {
        json!({
            "environmentId": if self.environment_id.is_empty() { Value::Null } else { self.environment_id.clone().into() },
            "name": self.name,
            "hasValue": !self.value_enc.is_empty(),
            "updatedAt": self.updated_at,
        })
    }
}

/// The personal values of user `user_id` in collection `cid`.
pub fn list(c: &Conn, user_id: &str, cid: &str) -> SqlResult<Vec<PersonalVar>> {
    c.query_all(
        "SELECT environment_id, name, value_enc, updated_at FROM api_personal_vars \
         WHERE user_id = ? AND collection_id = ? ORDER BY environment_id, name",
        params![user_id, cid],
        |s| Ok(PersonalVar { environment_id: s.read(0)?, name: s.read(1)?, value_enc: s.read(2)?, updated_at: s.read(3)? }),
    )
}

/// The `(name, stored value)` overrides of a user for the collection
/// variables and for those of environment `env_id`.
pub struct Overrides {
    pub collection: Vec<(String, String)>,
    pub environment: Vec<(String, String)>,
}

impl Overrides {
    pub fn none() -> Self {
        Overrides { collection: Vec::new(), environment: Vec::new() }
    }
}

pub fn overrides(c: &Conn, user_id: &str, cid: &str, env_id: Option<&str>) -> SqlResult<Overrides> {
    let mut out = Overrides::none();
    for p in list(c, user_id, cid)? {
        if p.environment_id.is_empty() {
            out.collection.push((p.name, p.value_enc));
        } else if Some(p.environment_id.as_str()) == env_id {
            out.environment.push((p.name, p.value_enc));
        }
    }
    Ok(out)
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(400, message)
}

pub async fn get(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    open(&state, &user, &id).await?;
    let user_id = user.id.clone();
    let rows = state.db.call(move |c| list(c, &user_id, &id)).await?;
    Ok(Json(json!({ "personalVars": rows.iter().map(PersonalVar::to_json).collect::<Vec<_>>() })).into_response())
}

/// `{ environmentId: string | null, name, value: string | null }`; a `null`
/// or empty value deletes the personal value.
pub async fn put(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> ApiResult<Response> {
    open(&state, &user, &id).await?;
    let name = spec::name(body.get("name")).map_err(bad)?;
    let env_id = match body.get("environmentId") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(_) => return Err(bad("environmentId : identifiant attendu.")),
    };
    let value = match body.get("value") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err(bad("value : texte attendu.")),
    };
    if value.chars().count() > MAX_VALUE {
        return Err(bad(format!("La valeur ne doit pas dépasser {MAX_VALUE} caractères.")));
    }
    let stored = if value.is_empty() { String::new() } else { Secrets { key: &state.config.encryption_key }.encrypt(&value) };
    let user_id = user.id.clone();
    let rows = state
        .db
        .call(move |c| {
            if !env_id.is_empty() && store::environment(c, &id, &env_id)?.is_none() {
                return Ok(None);
            }
            if stored.is_empty() {
                c.execute(
                    "DELETE FROM api_personal_vars WHERE user_id = ? AND collection_id = ? AND environment_id = ? AND name = ?",
                    params![user_id.as_str(), id.as_str(), env_id.as_str(), name.as_str()],
                )?;
            } else {
                c.execute(
                    "INSERT INTO api_personal_vars (user_id, collection_id, environment_id, name, value_enc, updated_at) VALUES (?, ?, ?, ?, ?, ?) \
                     ON CONFLICT (user_id, collection_id, environment_id, name) DO UPDATE SET value_enc = excluded.value_enc, updated_at = excluded.updated_at",
                    params![user_id.as_str(), id.as_str(), env_id.as_str(), name.as_str(), stored, now_iso()],
                )?;
            }
            list(c, &user_id, &id).map(Some)
        })
        .await?;
    match rows {
        Some(rows) => Ok(Json(json!({ "personalVars": rows.iter().map(PersonalVar::to_json).collect::<Vec<_>>() })).into_response()),
        None => Err(ApiError::new(404, "Environnement introuvable.")),
    }
}
