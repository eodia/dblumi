//! Integration tokens (`dbl_…`): personal, long-lived tokens a user creates to
//! call the REST API or the MCP server as themselves. Only their SHA-256 is
//! stored; each one lists the surfaces (`api`, `mcp`) it may be used on.

use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::db::{Conn, SqlResult, Statement};
use crate::{params, time};

pub const TOKEN_PREFIX: &str = "dbl_";
pub const SURFACE_API: &str = "api";
pub const SURFACE_MCP: &str = "mcp";
pub const SURFACES: [&str; 2] = [SURFACE_API, SURFACE_MCP];
/// How many characters of a token are kept to tell it apart in the list.
const DISPLAY_PREFIX: usize = 12;
/// `last_used_at` is written at most this often.
const LAST_USED_EVERY_SECS: i64 = 60;

pub fn is_integration_token(token: &str) -> bool {
    token.starts_with(TOKEN_PREFIX)
}

/// The integration token of `Authorization: Bearer dbl_…`, if any (never read
/// from the session cookie).
pub fn bearer(headers: &axum::http::HeaderMap) -> Option<String> {
    let auth = headers.get(axum::http::header::AUTHORIZATION)?.to_str().ok()?;
    let token = auth.strip_prefix("Bearer ")?.trim();
    is_integration_token(token).then(|| token.to_string())
}

pub fn hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// A new token: the prefix then 32 random bytes, base64url.
pub fn generate() -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!("{TOKEN_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes))
}

fn surfaces_of(text: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(text).unwrap_or_default()
}

/// The user's tokens still valid or expired (revoked ones are gone), newest first.
pub fn list(c: &Conn, user_id: &str) -> SqlResult<Vec<Value>> {
    c.query_all(
        "SELECT id, name, prefix, surfaces, created_at, last_used_at, expires_at FROM api_tokens
         WHERE user_id = ? AND revoked_at IS NULL ORDER BY created_at DESC",
        params![user_id],
        |s| {
            let expires_at: Option<String> = s.read(6)?;
            let expired = expires_at.as_deref().and_then(time::parse).is_some_and(|t| t <= Utc::now());
            Ok(json!({
                "id": s.read::<String, _>(0)?,
                "name": s.read::<String, _>(1)?,
                "prefix": s.read::<String, _>(2)?,
                "surfaces": surfaces_of(&s.read::<String, _>(3)?),
                "createdAt": s.read::<String, _>(4)?,
                "lastUsedAt": s.read::<Option<String>, _>(5)?,
                "expiresAt": expires_at,
                "expired": expired,
            }))
        },
    )
}

/// Creates a token; `(id, token)`, the token itself never stored.
pub fn create(c: &Conn, user_id: &str, name: &str, surfaces: &[String], expires_days: Option<i64>) -> SqlResult<(String, String)> {
    let id = uuid::Uuid::new_v4().to_string();
    let token = generate();
    let now = Utc::now();
    let expires_at = expires_days.map(|d| time::iso(now + Duration::days(d)));
    let surfaces = serde_json::to_string(surfaces).unwrap_or_else(|_| "[]".into());
    c.execute(
        "INSERT INTO api_tokens (id, user_id, name, prefix, token_hash, surfaces, created_at, expires_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        params![
            id.as_str(),
            user_id,
            name,
            &token[..DISPLAY_PREFIX],
            hash(&token),
            surfaces,
            time::iso(now),
            expires_at
        ],
    )?;
    Ok((id, token))
}

/// Revokes one of the user's tokens; `false` when there is none.
pub fn revoke(c: &Conn, user_id: &str, id: &str) -> SqlResult<bool> {
    let n = c.execute(
        "UPDATE api_tokens SET revoked_at = ? WHERE id = ? AND user_id = ? AND revoked_at IS NULL",
        params![time::now_iso(), id, user_id],
    )?;
    Ok(n > 0)
}

/// Why a token was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Unknown, revoked, expired, or its user is gone.
    Invalid,
    /// Valid, but not for this surface.
    Surface,
}

/// The user behind a token used on `surface`: `(user_id, email)`. Records
/// the use (at most once a minute).
pub fn authenticate(c: &Conn, token: &str, surface: &str, now: DateTime<Utc>) -> SqlResult<Result<(String, String), Refusal>> {
    let row = c.query_opt(
        "SELECT t.id, t.user_id, u.email, t.surfaces, t.expires_at, t.last_used_at FROM api_tokens t
         INNER JOIN users u ON u.id = t.user_id WHERE t.token_hash = ? AND t.revoked_at IS NULL",
        params![hash(token)],
        |s: &Statement| {
            Ok((
                s.read::<String, _>(0)?,
                s.read::<String, _>(1)?,
                s.read::<String, _>(2)?,
                s.read::<String, _>(3)?,
                s.read::<Option<String>, _>(4)?,
                s.read::<Option<String>, _>(5)?,
            ))
        },
    )?;
    let Some((id, user_id, email, surfaces, expires_at, last_used_at)) = row else { return Ok(Err(Refusal::Invalid)) };
    if let Some(expires) = expires_at.as_deref() {
        // An unreadable date fails closed.
        if time::parse(expires).is_none_or(|t| t <= now) {
            return Ok(Err(Refusal::Invalid));
        }
    }
    if !surfaces_of(&surfaces).iter().any(|s| s == surface) {
        return Ok(Err(Refusal::Surface));
    }
    let stale = last_used_at.as_deref().and_then(time::parse).is_none_or(|t| (now - t).num_seconds() >= LAST_USED_EVERY_SECS);
    if stale {
        c.execute("UPDATE api_tokens SET last_used_at = ? WHERE id = ?", params![time::iso(now), id])?;
    }
    Ok(Ok((user_id, email)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    fn db_with_user() -> Db {
        let db = Db::open_in_memory().unwrap();
        db.migrate().unwrap();
        db.run_blocking(|c| c.execute("INSERT INTO users (id, email, name, role) VALUES ('u', 'a@b.c', 'A', 'viewer')", &[]))
            .unwrap();
        db
    }

    #[test]
    fn tokens_are_prefixed_and_hashed() {
        let t = generate();
        assert!(t.starts_with("dbl_") && t.len() > 40);
        assert_ne!(t, generate());
        assert_eq!(hash("x"), "2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881");
        let mut h = axum::http::HeaderMap::new();
        h.insert("authorization", "Bearer eyJhbGciOi".parse().unwrap());
        assert_eq!(bearer(&h), None);
        h.insert("authorization", format!("Bearer {t}").parse().unwrap());
        assert_eq!(bearer(&h), Some(t));
    }

    #[test]
    fn authenticates_on_its_surfaces_until_revoked_or_expired() {
        let db = db_with_user();
        db.run_blocking(|c| {
            let now = Utc::now();
            let (id, token) = create(c, "u", "CI", &["api".into()], Some(30))?;
            assert_eq!(authenticate(c, &token, "api", now)?, Ok(("u".into(), "a@b.c".into())));
            assert_eq!(authenticate(c, &token, "mcp", now)?, Err(Refusal::Surface));
            assert_eq!(authenticate(c, &token, "api", now + Duration::days(31))?, Err(Refusal::Invalid));
            assert_eq!(authenticate(c, "dbl_nope", "api", now)?, Err(Refusal::Invalid));
            let listed = list(c, "u")?;
            assert_eq!(listed[0]["prefix"], json!(&token[..12]));
            assert_eq!(listed[0]["surfaces"], json!(["api"]));
            assert!(listed[0]["lastUsedAt"].is_string());
            assert!(!revoke(c, "someone else", &id)?);
            assert!(revoke(c, "u", &id)?);
            assert_eq!(authenticate(c, &token, "api", now)?, Err(Refusal::Invalid));
            assert!(list(c, "u")?.is_empty());
            Ok(())
        })
        .unwrap();
    }
}
