//! `POST /api/v1/api-collections/fetch-spec`: the text of an OpenAPI / Swagger
//! document fetched by the server (the browser cannot, because of CORS), for
//! the import and the resync of a collection.

use std::time::Duration;

use axum::{
    response::{IntoResponse, Response},
    Json,
};
use dblumi_base::{auth::AuthUser, validate::JsonBody, ApiError};
use serde_json::{json, Value};

use crate::send;

/// The document read at most.
pub const MAX_SPEC: usize = 10 * 1024 * 1024;
const TIMEOUT_MS: u64 = 30_000;

/// The URL to fetch: `http` or `https` only.
pub fn spec_url(v: Option<&Value>) -> Result<reqwest::Url, String> {
    let raw = v.and_then(Value::as_str).map(str::trim).unwrap_or("");
    if raw.is_empty() {
        return Err("L'URL est requise.".into());
    }
    match reqwest::Url::parse(raw) {
        Ok(u) if matches!(u.scheme(), "http" | "https") && u.host().is_some() => Ok(u),
        Ok(u) if !matches!(u.scheme(), "http" | "https") => Err(format!("Protocole non pris en charge : {}.", u.scheme())),
        Ok(_) => Err("URL invalide : hÃ´te manquant.".into()),
        Err(e) => Err(format!("URL invalide : {e}.")),
    }
}

pub async fn fetch_spec(_user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let url = spec_url(body.get("url")).map_err(|e| ApiError::new(400, e))?;
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_millis(TIMEOUT_MS))
        .redirect(reqwest::redirect::Policy::limited(10));
    if send::is_loopback(&url) {
        builder = builder.no_proxy();
    }
    let client = builder.build().map_err(|e| ApiError::new(400, send::french_error(&e, TIMEOUT_MS)))?;
    let mut res = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json, application/yaml, text/yaml, application/x-yaml, */*;q=0.5")
        .send()
        .await
        .map_err(|e| ApiError::new(400, send::french_error(&e, TIMEOUT_MS)))?;
    let status = res.status();
    if !status.is_success() {
        return Err(ApiError::new(400, format!("Le serveur a rÃ©pondu {} {}.", status.as_u16(), status.canonical_reason().unwrap_or("")).trim_end().to_string()));
    }
    if res.content_length().is_some_and(|n| n as usize > MAX_SPEC) {
        return Err(ApiError::new(413, "Le document dÃ©passe 10 Mo."));
    }
    let content_type = res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
        .unwrap_or_default();
    let final_url = res.url().to_string();
    let mut bytes: Vec<u8> = Vec::new();
    loop {
        match res.chunk().await {
            Ok(Some(chunk)) => {
                if bytes.len() + chunk.len() > MAX_SPEC {
                    return Err(ApiError::new(413, "Le document dÃ©passe 10 Mo."));
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(e) => return Err(ApiError::new(400, send::french_error(&e, TIMEOUT_MS))),
        }
    }
    let text = String::from_utf8(bytes).map_err(|_| ApiError::new(400, "Ce document n'est pas du texte (JSON ou YAML attendu)."))?;
    Ok(Json(json!({ "contentType": content_type, "text": text.trim_start_matches('\u{FEFF}'), "url": final_url })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_http_urls_are_fetched() {
        assert_eq!(spec_url(Some(&json!(" https://petstore3.swagger.io/api/v3/openapi.json "))).unwrap().host_str(), Some("petstore3.swagger.io"));
        assert!(spec_url(Some(&json!("http://localhost:8080/spec.yaml"))).is_ok());
        assert_eq!(spec_url(None), Err("L'URL est requise.".into()));
        assert_eq!(spec_url(Some(&json!("file:///etc/passwd"))), Err("Protocole non pris en charge : file.".into()));
        assert!(spec_url(Some(&json!("ftp://x/spec.json"))).is_err());
        assert!(spec_url(Some(&json!("not a url"))).is_err());
    }
}
