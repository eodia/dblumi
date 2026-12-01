//! The authentication of `src/api/src/middleware/auth.ts`, as extractors:
//! token, revocation, account still present, role read from the catalog,
//! tokens issued before a password change refused.

use axum::{extract::FromRequestParts, http::request::Parts};
use chrono::Utc;

use crate::{jwt, params, time, ApiError, AppState};

#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: String,
    pub email: String,
    pub role: String,
    pub jti: Option<String>,
    /// The token the request came with (`/auth/ws-token` hands it back).
    pub token: String,
}

impl AuthUser {
    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let token = jwt::extract_token(&parts.headers).ok_or_else(|| ApiError::unauthorized("Authentication required"))?;
        let claims = jwt::verify(&state.config.jwt_secret, &token, Utc::now())
            .map_err(|_| ApiError::unauthorized("Invalid or expired token"))?;

        let sub = claims.sub.clone();
        let jti = claims.jti.clone().filter(|j| !j.is_empty());
        let (revoked, user) = state
            .db
            .call(move |c| {
                let revoked = match &jti {
                    Some(jti) => c.query_opt("SELECT 1 FROM revoked_tokens WHERE jti = ?", params![jti.as_str()], |_| Ok(()))?.is_some(),
                    None => false,
                };
                let user = c.query_opt("SELECT role, password_changed_at FROM users WHERE id = ?", params![sub], |s| {
                    Ok((s.read::<String, _>(0)?, s.read::<Option<String>, _>(1)?))
                })?;
                Ok((revoked, user))
            })
            .await?;

        if revoked {
            return Err(ApiError::unauthorized("Token has been revoked"));
        }
        let (role, password_changed_at) = user.ok_or_else(|| ApiError::unauthorized("Invalid or expired token"))?;
        if let (Some(iat), Some(changed)) = (claims.iat, password_changed_at.as_deref().and_then(time::parse)) {
            if iat * 1000 < changed.timestamp_millis() {
                return Err(ApiError::unauthorized("Password has been changed, please log in again"));
            }
        }

        Ok(AuthUser { id: claims.sub, email: claims.email, role, jti: claims.jti, token })
    }
}

/// An authenticated administrator — 403 otherwise.
pub struct AdminUser(pub AuthUser);

impl FromRequestParts<AppState> for AdminUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let user = AuthUser::from_request_parts(parts, state).await?;
        if !user.is_admin() {
            return Err(ApiError::new(403, "Admin access required"));
        }
        Ok(AdminUser(user))
    }
}
