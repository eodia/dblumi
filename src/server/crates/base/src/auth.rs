//! The authentication of `src/api/src/middleware/auth.ts`, as extractors:
//! token, revocation, account still present, groups and rights read from the
//! catalog, tokens issued before a password change refused.

use axum::{extract::FromRequestParts, http::request::Parts};
use chrono::Utc;

use crate::decide::{self, Principal};
use crate::{api_tokens, jwt, params, time, ApiError, AppState};

#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: String,
    pub email: String,
    pub jti: Option<String>,
    /// The token the request came with (`/auth/ws-token` hands it back).
    pub token: String,
    /// Groups and admin rights, read on each request.
    pub principal: Principal,
    /// Authenticated by an integration token (`dbl_…`), not a session.
    pub via_token: bool,
}

impl AuthUser {
    /// Member of the `Administrateurs` group.
    pub fn is_admin(&self) -> bool {
        self.principal.is_admin
    }

    /// Holds an admin right (administrators hold them all).
    pub fn has(&self, right: &str) -> bool {
        self.principal.has(right)
    }

    /// 403 unless the user holds `right`.
    pub fn require(&self, right: &str) -> Result<(), ApiError> {
        if self.has(right) {
            Ok(())
        } else {
            Err(ApiError::new(403, "Droit insuffisant."))
        }
    }

    /// The owner of an integration token used on `surface` (`api`, `mcp`),
    /// with the same groups and rights as when they sign in.
    pub async fn from_integration_token(state: &AppState, token: &str, surface: &'static str) -> Result<Self, ApiError> {
        let secret = token.to_string();
        let found = state
            .db
            .call(move |c| match api_tokens::authenticate(c, &secret, surface, Utc::now())? {
                Ok((user_id, email)) => Ok(Ok((decide::principal(c, &user_id)?, user_id, email))),
                Err(refusal) => Ok(Err(refusal)),
            })
            .await?;
        match found {
            Ok((Some(principal), id, email)) => {
                Ok(AuthUser { id, email, jti: None, token: token.to_string(), principal, via_token: true })
            }
            Ok((None, ..)) | Err(api_tokens::Refusal::Invalid) => {
                Err(ApiError::unauthorized("Invalid, expired or revoked integration token"))
            }
            Err(api_tokens::Refusal::Surface) => {
                Err(ApiError::new(403, "Ce jeton d’intégration n’est pas autorisé sur cette surface."))
            }
        }
    }
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        if let Some(token) = api_tokens::bearer(&parts.headers) {
            let surface = if parts.uri.path().starts_with("/mcp") { api_tokens::SURFACE_MCP } else { api_tokens::SURFACE_API };
            return Self::from_integration_token(state, &token, surface).await;
        }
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
                let changed = c.query_opt("SELECT password_changed_at FROM users WHERE id = ?", params![sub.as_str()], |s| {
                    s.read::<Option<String>, _>(0)
                })?;
                let user = match changed {
                    Some(changed) => decide::principal(c, &sub)?.map(|p| (p, changed)),
                    None => None,
                };
                Ok((revoked, user))
            })
            .await?;

        if revoked {
            return Err(ApiError::unauthorized("Token has been revoked"));
        }
        let (principal, password_changed_at) = user.ok_or_else(|| ApiError::unauthorized("Invalid or expired token"))?;
        if let (Some(iat), Some(changed)) = (claims.iat, password_changed_at.as_deref().and_then(time::parse)) {
            if iat * 1000 < changed.timestamp_millis() {
                return Err(ApiError::unauthorized("Password has been changed, please log in again"));
            }
        }

        Ok(AuthUser { id: claims.sub, email: claims.email, jti: claims.jti, token, principal, via_token: false })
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

/// A user holding `manage_users` (users and groups) — 403 otherwise.
pub struct UserManager(pub AuthUser);

impl FromRequestParts<AppState> for UserManager {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let user = AuthUser::from_request_parts(parts, state).await?;
        if !user.has(decide::MANAGE_USERS) {
            return Err(ApiError::new(403, "Admin access required"));
        }
        Ok(UserManager(user))
    }
}
