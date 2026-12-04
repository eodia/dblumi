//! The built-in MCP server: `POST /mcp`, JSON-RPC 2.0 over the streamable
//! HTTP transport (plain JSON answers, no SSE stream), for AI assistants
//! authenticated with an integration token allowed on the `mcp` surface.
//! Every tool acts as the token's owner, with their permissions.

mod tools;

use axum::{
    body::Bytes,
    extract::State,
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::any,
    Json, Router,
};
use dblumi_base::{api_tokens, auth::AuthUser, ApiError, AppState};
use serde_json::{json, Value};

/// Newest first; an unknown version asked by a client gets the newest.
pub const PROTOCOL_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const UNAUTHORIZED: i64 = -32001;

const INSTRUCTIONS: &str = "dblumi gives access to the databases the user can use in dblumi, with their permissions. \
Start with list_connections, then list_tables / describe_table, then run_query (read-only statements only).";

pub fn routes() -> Router<AppState> {
    Router::new().route("/mcp", any(handle)).route("/mcp/", any(handle))
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn refused(status: StatusCode, message: &str) -> Response {
    let mut res = (status, Json(rpc_error(Value::Null, UNAUTHORIZED, message))).into_response();
    if status == StatusCode::UNAUTHORIZED {
        res.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer realm=\"dblumi\""));
    }
    res
}

async fn handle(State(state): State<AppState>, method: Method, headers: HeaderMap, body: Bytes) -> Response {
    if method == Method::OPTIONS {
        return (StatusCode::NO_CONTENT, [(header::ALLOW, "POST, OPTIONS")]).into_response();
    }
    if method != Method::POST {
        return (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST, OPTIONS")]).into_response();
    }
    // Only integration tokens: a browser session never reaches the MCP server.
    let Some(token) = api_tokens::bearer(&headers) else {
        return refused(StatusCode::UNAUTHORIZED, "An integration token is required: Authorization: Bearer dbl_…");
    };
    let user = match AuthUser::from_integration_token(&state, &token, api_tokens::SURFACE_MCP).await {
        Ok(user) => user,
        Err(ApiError::Problem(status, title)) => return refused(status, &title),
        Err(e) => return e.into_response(),
    };

    let message: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return (StatusCode::BAD_REQUEST, Json(rpc_error(Value::Null, PARSE_ERROR, "Parse error"))).into_response(),
    };
    match message {
        Value::Array(batch) => {
            if batch.is_empty() {
                return (StatusCode::BAD_REQUEST, Json(rpc_error(Value::Null, INVALID_REQUEST, "Empty batch"))).into_response();
            }
            let mut answers = Vec::new();
            for m in batch {
                if let Some(answer) = dispatch(&state, &user, m).await {
                    answers.push(answer);
                }
            }
            if answers.is_empty() {
                StatusCode::ACCEPTED.into_response()
            } else {
                Json(Value::Array(answers)).into_response()
            }
        }
        m => match dispatch(&state, &user, m).await {
            Some(answer) => Json(answer).into_response(),
            None => StatusCode::ACCEPTED.into_response(),
        },
    }
}

/// The answer to one message; `None` for notifications and client responses.
async fn dispatch(state: &AppState, user: &AuthUser, message: Value) -> Option<Value> {
    let Value::Object(m) = message else {
        return Some(rpc_error(Value::Null, INVALID_REQUEST, "Invalid request"));
    };
    let id = m.get("id").cloned();
    let Some(method) = m.get("method").and_then(Value::as_str) else {
        // A response to a server request (none are sent) or garbage.
        return if m.contains_key("result") || m.contains_key("error") {
            None
        } else {
            Some(rpc_error(id.unwrap_or(Value::Null), INVALID_REQUEST, "Invalid request"))
        };
    };
    if m.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(rpc_error(id.unwrap_or(Value::Null), INVALID_REQUEST, "jsonrpc must be \"2.0\""));
    }
    let Some(id) = id else {
        // Notifications (initialized, cancelled…) need no answer.
        return None;
    };
    let params = m.get("params").cloned().unwrap_or(Value::Null);
    Some(match method {
        "initialize" => rpc_result(id, initialize(&params)),
        "ping" => rpc_result(id, json!({})),
        "tools/list" => rpc_result(id, json!({ "tools": tools::definitions() })),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(rpc_error(id, INVALID_PARAMS, "params.name is required"));
            };
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            if !tools::exists(name) {
                return Some(rpc_error(id, INVALID_PARAMS, &format!("Unknown tool: {name}")));
            }
            rpc_result(id, tools::call(state, user, name, &args).await)
        }
        "resources/list" => rpc_result(id, json!({ "resources": [] })),
        "prompts/list" => rpc_result(id, json!({ "prompts": [] })),
        _ => rpc_error(id, METHOD_NOT_FOUND, &format!("Method not found: {method}")),
    })
}

fn initialize(params: &Value) -> Value {
    let asked = params.get("protocolVersion").and_then(Value::as_str);
    let version = asked.filter(|v| PROTOCOL_VERSIONS.contains(v)).unwrap_or(PROTOCOL_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "dblumi", "version": env!("CARGO_PKG_VERSION") },
        "instructions": INSTRUCTIONS,
    })
}
