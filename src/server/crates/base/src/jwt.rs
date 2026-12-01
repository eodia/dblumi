//! The session token: HS256, signed and checked like `jose` in
//! `src/api/src/lib/jwt.ts` — a token of one server is valid on the other.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

pub const COOKIE_NAME: &str = "dblumi_token";
pub const LIFETIME_DAYS: i64 = 7;

/// The claims, in the order jose writes them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    pub email: String,
    pub role: String,
    pub sub: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jti: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iat: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exp: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nbf: Option<i64>,
}

fn mac(secret: &str) -> Hmac<Sha256> {
    Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length")
}

pub fn sign(secret: &str, sub: &str, email: &str, role: &str, now: DateTime<Utc>) -> String {
    let iat = now.timestamp();
    let claims = Claims {
        email: email.into(),
        role: role.into(),
        sub: sub.into(),
        jti: Some(uuid::Uuid::new_v4().to_string()),
        iat: Some(iat),
        exp: Some(iat + LIFETIME_DAYS * 24 * 3600),
        nbf: None,
    };
    let header = B64.encode(br#"{"alg":"HS256"}"#);
    let payload = B64.encode(serde_json::to_vec(&claims).expect("claims serialize"));
    let input = format!("{header}.{payload}");
    let mut m = mac(secret);
    m.update(input.as_bytes());
    let signature = B64.encode(m.finalize().into_bytes());
    format!("{input}.{signature}")
}

#[derive(Debug, PartialEq, Eq)]
pub struct InvalidToken;

pub fn verify(secret: &str, token: &str, now: DateTime<Utc>) -> Result<Claims, InvalidToken> {
    let mut parts = token.split('.');
    let (Some(header), Some(payload), Some(signature), None) = (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(InvalidToken);
    };
    let header: serde_json::Value =
        serde_json::from_slice(&B64.decode(header).map_err(|_| InvalidToken)?).map_err(|_| InvalidToken)?;
    if header.get("alg").and_then(|a| a.as_str()) != Some("HS256") {
        return Err(InvalidToken);
    }
    if header.get("crit").is_some() {
        return Err(InvalidToken);
    }
    let signature = B64.decode(signature).map_err(|_| InvalidToken)?;
    let mut m = mac(secret);
    m.update(format!("{}.{}", token.split('.').next().unwrap(), payload).as_bytes());
    m.verify_slice(&signature).map_err(|_| InvalidToken)?;

    let claims: Claims =
        serde_json::from_slice(&B64.decode(payload).map_err(|_| InvalidToken)?).map_err(|_| InvalidToken)?;
    let now = now.timestamp();
    if claims.exp.is_some_and(|exp| exp <= now) {
        return Err(InvalidToken);
    }
    if claims.nbf.is_some_and(|nbf| nbf > now) {
        return Err(InvalidToken);
    }
    Ok(claims)
}

pub fn expires_at(now: DateTime<Utc>) -> DateTime<Utc> {
    now + Duration::days(LIFETIME_DAYS)
}

pub fn token_cookie(token: &str, expires: DateTime<Utc>) -> String {
    format!(
        "{COOKIE_NAME}={token}; HttpOnly; SameSite=Lax; Path=/; Expires={}",
        crate::time::utc_string(expires)
    )
}

pub fn clear_cookie() -> String {
    format!("{COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0")
}

/// `Authorization: Bearer …`, else the `dblumi_token` cookie.
pub fn extract_token(headers: &axum::http::HeaderMap) -> Option<String> {
    if let Some(auth) = headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(token) = auth.strip_prefix("Bearer ") {
            return Some(token.to_string());
        }
    }
    let cookies = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok())?;
    let start = cookies.find("dblumi_token=")? + "dblumi_token=".len();
    let value = cookies[start..].split(';').next()?;
    (!value.is_empty()).then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "0123456789abcdef0123456789abcdef-parity";
    /// Signed by jose (`src/api`), expires in 2100.
    const NODE_TOKEN: &str = "eyJhbGciOiJIUzI1NiJ9.eyJlbWFpbCI6ImFAYi5jbyIsInJvbGUiOiJhZG1pbiIsInN1YiI6InUxIiwianRpIjoiajEiLCJpYXQiOjE3MDAwMDAwMDAsImV4cCI6NDEwMjQ0NDgwMH0.sKsTuFscxBSA1C9iTxZ8ZBk5cvdL7W4JyO_R-KgDmZc";

    #[test]
    fn accepts_a_token_signed_by_node() {
        let c = verify(SECRET, NODE_TOKEN, Utc::now()).unwrap();
        assert_eq!((c.sub.as_str(), c.email.as_str(), c.role.as_str()), ("u1", "a@b.co", "admin"));
        assert_eq!(c.jti.as_deref(), Some("j1"));
        assert_eq!(c.iat, Some(1_700_000_000));
        assert!(verify("another secret, long enough to be accepted", NODE_TOKEN, Utc::now()).is_err());
    }

    #[test]
    fn signs_the_jose_layout() {
        let now = Utc::now();
        let token = sign(SECRET, "u1", "a@b.co", "viewer", now);
        assert!(token.starts_with("eyJhbGciOiJIUzI1NiJ9."));
        let c = verify(SECRET, &token, now).unwrap();
        assert_eq!(c.exp.unwrap() - c.iat.unwrap(), 7 * 24 * 3600);
        assert!(verify(SECRET, &token, now + Duration::days(8)).is_err());
    }

    #[test]
    fn extracts_bearer_then_cookie() {
        let mut h = axum::http::HeaderMap::new();
        h.insert("cookie", "a=1; dblumi_token=abc; b=2".parse().unwrap());
        assert_eq!(extract_token(&h).as_deref(), Some("abc"));
        h.insert("authorization", "Bearer xyz".parse().unwrap());
        assert_eq!(extract_token(&h).as_deref(), Some("xyz"));
    }
}
