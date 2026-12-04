//! `POST /api/v1/api-collections/{id}/generate`: a request written by the AI
//! from a description, with the collection as context.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use dblumi_base::{auth::AuthUser, error::problem, validate::JsonBody, ApiError, AppState};
use dblumi_copilot::service::{api_error_message, parse_json_answer, provider_for, require_ai};
use serde_json::{json, Value};

use crate::{routes, spec, store};

const SYSTEM_PROMPT: &str = r#"You write HTTP requests for an API client.
From the user's description, answer with ONLY a JSON object, no explanation, no markdown fences:
{"name": "<short request name>", "spec": {"method": "GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS", "url": "...",
 "params": [{"name": "...", "value": "...", "enabled": true}],
 "headers": [{"name": "...", "value": "...", "enabled": true}],
 "body": {"mode": "none"} | {"mode": "json"|"text"|"xml", "content": "..."} | {"mode": "form", "fields": [{"name": "...", "value": "...", "enabled": true}]} | {"mode": "graphql", "query": "...", "variables": "{}"},
 "auth": {"type": "inherit"} | {"type": "none"} | {"type": "bearer", "token": "..."} | {"type": "basic", "username": "...", "password": "..."} | {"type": "apikey", "key": "...", "value": "...", "in": "header"|"query"},
 "vars": {"post": [{"name": "...", "value": "res.body.access_token", "enabled": true}]},
 "asserts": [{"expr": "res.status", "op": "eq", "value": "200", "enabled": true}],
 "script": {"pre": "...", "post": "..."},
 "tests": "...",
 "docs": "..."}}
vars, asserts, script, tests and docs are optional: add them only when the description asks for them (extract a token, check the status, test the body, document the request).
- vars.post: value is an expression on the response (res.status, res.body.a[0].b, res.headers['x-total']); kept as a variable for the next requests.
- asserts: expr is such an expression; op is one of eq, neq, gt, gte, lt, lte, contains, notContains, matches, startsWith, endsWith, length, isDefined, isUndefined, isNull, isTruthy, isFalsy, isNumber, isString, isBoolean, isArray, isObject, isEmpty, isNotEmpty (the is* take no value).
- script and tests are JavaScript run in a sandbox without network access, using the dblumi object:
  dblumi.vars.get/set/has/unset(name), dblumi.env.get/set(name), dblumi.interpolate(text), await dblumi.sleep(ms),
  dblumi.request.getUrl/setUrl/getMethod/setMethod/getHeader/setHeader/deleteHeader/getBody/setBody,
  dblumi.response.status, .body (parsed JSON), .headers, .responseTime (only in script.post and tests, never in script.pre),
  dblumi.test(name, fn) and dblumi.expect(value) with Chai assertions (to.equal, to.eql, to.have.property, to.include, to.be.a...).
  Prefer vars.post and asserts for simple cases; use scripts and tests for logic they cannot express.
Rules:
- Start the url with {{baseUrl}} when the collection has a base URL and the request targets it.
- Use the existing variables as {{name}} where they fit (tokens, ids, hosts); never invent secret values.
- Keep auth {"type": "inherit"} unless the description asks for a specific one.
- Query parameters go in params, not in the url."#;

fn user_message(prompt: &str, lang: &str, base_url: Option<&str>, variables: &[String], requests: &[String]) -> String {
    let language = if lang == "en" { "English" } else { "French" };
    let mut msg = format!("Description: {prompt}\n\nWrite the request name in {language}.\n");
    msg.push_str(&format!("Collection base URL ({{{{baseUrl}}}}): {}\n", base_url.unwrap_or("(none)")));
    if !variables.is_empty() {
        msg.push_str(&format!("Available variables: {}\n", variables.join(", ")));
    }
    if !requests.is_empty() {
        msg.push_str("Existing requests:\n");
        for r in requests {
            msg.push_str(&format!("- {r}\n"));
        }
    }
    msg
}

pub async fn generate(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let coll = routes::open(&state, &user, &id).await?;
    let prompt = body.get("prompt").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if prompt.is_empty() {
        return Err(ApiError::new(400, "La description est requise."));
    }
    let lang = body.get("lang").and_then(Value::as_str).unwrap_or("fr");
    let settings = require_ai(&state.config).map_err(|m| ApiError::new(400, m))?;
    if let Some(res) = dblumi_copilot::take_quota(&state, &user.id) {
        return Ok(res);
    }

    let cid = id.clone();
    let (collection, environments, requests) = state
        .db
        .call(move |c| Ok((store::collection_spec(c, &cid)?, store::environments(c, &cid)?, store::requests(c, &cid)?)))
        .await?;
    let variables = routes::variable_names(&collection, &environments);
    let lines: Vec<String> = requests.iter().take(100).map(|r| format!("{} {}", r.method, r.url)).collect();
    let base_url = coll.base_url();
    let message = user_message(prompt, lang, base_url.as_deref(), &variables, &lines);

    let provider = provider_for(&state, &user.id, &settings).await.map_err(|e| ApiError::new(400, api_error_message(e)))?;
    let answer = match provider.complete(SYSTEM_PROMPT, &[("user".to_string(), message)]).await {
        Ok(a) => a,
        Err(e) => return Ok(problem(StatusCode::BAD_GATEWAY, &format!("Erreur du fournisseur IA : {}", e.0))),
    };
    let parsed = match parse_json_answer(&answer) {
        Ok(v) if v.is_object() => v,
        _ => return Ok(problem(StatusCode::BAD_GATEWAY, "La réponse de l'IA n'est pas une requête valide.")),
    };
    let name = parsed.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Nouvelle requête");
    let name: String = name.chars().take(200).collect();
    let spec = spec::request_spec(parsed.get("spec").unwrap_or(&parsed));
    Ok(Json(json!({ "name": name, "spec": spec })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_context_names_variables_never_values() {
        let msg = user_message("list users", "en", Some("https://api.x"), &["token".into()], &["GET {{baseUrl}}/a".into()]);
        assert!(msg.contains("Collection base URL ({{baseUrl}}): https://api.x"));
        assert!(msg.contains("Available variables: token"));
        assert!(msg.contains("- GET {{baseUrl}}/a"));
        assert!(msg.contains("in English"));
    }
}
