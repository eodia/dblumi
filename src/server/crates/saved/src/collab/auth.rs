//! `collab/collab-auth.ts`: a valid, unrevoked token whose user owns the
//! query or collaborates on it, directly or through a group.

use chrono::Utc;
use dblumi_base::{jwt, params, AppState};

use crate::service;

/// The id of the user allowed to collaborate, if any.
pub async fn authenticate(state: &AppState, token: &str, query_id: &str) -> Option<String> {
    let claims = jwt::verify(&state.config.jwt_secret, token, Utc::now()).ok()?;
    let user_id = claims.sub;
    let jti = claims.jti.filter(|j| !j.is_empty());
    let query_id = query_id.to_string();
    let allowed = state
        .db
        .call(move |c| {
            if let Some(jti) = &jti {
                if c.query_opt("SELECT 1 FROM revoked_tokens WHERE jti = ?", params![jti.as_str()], |_| Ok(()))?.is_some() {
                    return Ok(None);
                }
            }
            let owner = c.query_opt("SELECT created_by FROM saved_queries WHERE id = ? LIMIT 1", params![query_id.as_str()], |s| {
                s.read::<String, _>(0)
            })?;
            let Some(owner) = owner else { return Ok(None) };
            if owner == user_id || service::is_collaborator(c, &query_id, &user_id)? {
                return Ok(Some(user_id));
            }
            Ok(None)
        })
        .await;
    match allowed {
        Ok(user) => user,
        Err(e) => {
            log::error!("Collab authentication failed: {e:?}");
            None
        }
    }
}
