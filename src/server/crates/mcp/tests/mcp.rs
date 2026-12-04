use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use chrono::Utc;
use dblumi_base::{api_tokens, config::Config, db::Db, jwt, params, AppState};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

struct Env {
    app: Router,
    /// Session JWT of the admin, for the REST setup calls.
    jwt: String,
    /// Integration tokens (`mcp` surface) of the admin and of a user without any connection.
    admin: String,
    nobody: String,
    connection_id: String,
}

async fn send(app: &Router, method: Method, uri: &str, token: &str, body: Option<Value>) -> (StatusCode, Value) {
    let req = Request::builder().method(method).uri(uri).header(header::AUTHORIZATION, format!("Bearer {token}"));
    let req = match body {
        Some(b) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(b.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn setup() -> Env {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("mcp-tests")
        .join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = Config::for_tests();
    config.database_path = dir.join("dblumi.db").to_string_lossy().to_string();
    config.sqlite_allowed_dir = None;
    let state = AppState::new(config, Db::open_test());
    let app = dblumi_engine::routes().merge(dblumi_saved::routes()).merge(dblumi_mcp::routes()).with_state(state.clone());

    let (admin_id, nobody_id) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    let (a, n) = (admin_id.clone(), nobody_id.clone());
    let (admin, nobody) = state
        .db
        .call(move |c| {
            c.execute("INSERT INTO users (id, email, name, role) VALUES (?, ?, ?, ?)", params![a.as_str(), "a@x.io", "Admin", "admin"])?;
            dblumi_base::decide::grant_legacy_role(c, &a, "admin")?;
            c.execute("INSERT INTO users (id, email, name, role) VALUES (?, ?, ?, ?)", params![n.as_str(), "n@x.io", "Nobody", "user"])?;
            let mcp = vec!["mcp".to_string()];
            let (_, admin) = api_tokens::create(c, &a, "assistant", &mcp, None)?;
            let (_, nobody) = api_tokens::create(c, &n, "assistant", &mcp, None)?;
            Ok((admin, nobody))
        })
        .await
        .unwrap();
    let jwt = jwt::sign(&state.config.jwt_secret, &admin_id, "a@x.io", Utc::now());

    let file = dir.join("data.db").to_string_lossy().to_string();
    let c = sqlite::open(&file).unwrap();
    c.execute(
        "CREATE TABLE teams (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
         CREATE TABLE players (id INTEGER PRIMARY KEY, team_id INTEGER REFERENCES teams (id), name TEXT NOT NULL);
         CREATE INDEX players_team ON players (team_id);
         INSERT INTO teams VALUES (1, 'Lions'), (2, 'Tigers');
         INSERT INTO players VALUES (1, 1, 'Ann|e'), (2, 1, 'Bob'), (3, 2, 'Cid');",
    )
    .unwrap();
    drop(c);
    let (status, body) = send(
        &app,
        Method::POST,
        "/api/v1/connections",
        &jwt,
        Some(json!({ "name": "Sports", "driver": "sqlite", "filePath": file })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let connection_id = body["connection"]["id"].as_str().unwrap().to_string();
    Env { app, jwt, admin, nobody, connection_id }
}

async fn rpc(env: &Env, token: &str, method: &str, params: Value) -> Value {
    let (status, body) =
        send(&env.app, Method::POST, "/mcp", token, Some(json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["id"], 7);
    body
}

/// The text of a `tools/call` result, and whether it is an error.
async fn tool(env: &Env, token: &str, name: &str, arguments: Value) -> (String, bool) {
    let body = rpc(env, token, "tools/call", json!({ "name": name, "arguments": arguments })).await;
    let result = &body["result"];
    (result["content"][0]["text"].as_str().unwrap_or_default().to_string(), result["isError"].as_bool().unwrap())
}

#[tokio::test]
async fn protocol() {
    let env = setup().await;
    let init = rpc(&env, &env.admin, "initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } })).await;
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "dblumi");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    let init = rpc(&env, &env.admin, "initialize", json!({ "protocolVersion": "1999-01-01" })).await;
    assert_eq!(init["result"]["protocolVersion"], dblumi_mcp::PROTOCOL_VERSIONS[0]);

    let (status, _) =
        send(&env.app, Method::POST, "/mcp", &env.admin, Some(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))).await;
    assert_eq!(status, StatusCode::ACCEPTED);

    let list = rpc(&env, &env.admin, "tools/list", json!({})).await;
    let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        ["list_connections", "list_databases", "list_tables", "describe_table", "run_query", "list_saved_queries", "run_saved_query"]
    );
    assert!(list["result"]["tools"].as_array().unwrap().iter().all(|t| t["inputSchema"]["type"] == "object"));

    let unknown = rpc(&env, &env.admin, "nope", json!({})).await;
    assert_eq!(unknown["error"]["code"], -32601);

    let (status, batch) = send(
        &env.app,
        Method::POST,
        "/mcp",
        &env.admin,
        Some(json!([{ "jsonrpc": "2.0", "id": 1, "method": "ping" }, { "jsonrpc": "2.0", "method": "notifications/initialized" }])),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(batch.as_array().unwrap().len(), 1);

    let (status, _) = send(&env.app, Method::GET, "/mcp", &env.admin, None).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    let (status, _) = send(&env.app, Method::POST, "/mcp", &env.jwt, Some(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn tools_follow_the_users_permissions() {
    let env = setup().await;
    let id = env.connection_id.clone();

    let (text, err) = tool(&env, &env.admin, "list_connections", json!({})).await;
    assert!(!err, "{text}");
    let list: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(list[0]["id"], id.as_str());
    assert_eq!(list[0]["driver"], "sqlite");

    let (text, err) = tool(&env, &env.admin, "list_tables", json!({ "connectionId": id })).await;
    assert!(!err, "{text}");
    assert!(text.contains("\"players\"") && text.contains("\"teams\""), "{text}");

    let (text, err) = tool(&env, &env.admin, "describe_table", json!({ "connectionId": id, "table": "PLAYERS" })).await;
    assert!(!err, "{text}");
    let table: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(table["name"], "players");
    assert_eq!(table["columns"][0]["primaryKey"], true);
    assert_eq!(table["foreignKeys"][0]["referencedTable"], "teams");

    let (text, err) =
        tool(&env, &env.admin, "run_query", json!({ "connectionId": id, "sql": "SELECT name FROM players ORDER BY id", "limit": 2 })).await;
    assert!(!err, "{text}");
    assert!(text.starts_with("| name |\n| --- |\n| Ann\\|e |\n| Bob |"), "{text}");
    assert!(text.contains("2 row(s). Limited to 2 rows"), "{text}");

    for sql in ["DELETE FROM players WHERE id = 1", "DROP TABLE players", "SELECT 1; DELETE FROM players"] {
        let (text, err) = tool(&env, &env.admin, "run_query", json!({ "connectionId": id, "sql": sql })).await;
        assert!(err, "{sql} → {text}");
        assert!(text.starts_with("Refused"), "{text}");
    }
    let (text, _) = tool(&env, &env.admin, "run_query", json!({ "connectionId": id, "sql": "SELECT count(*) AS n FROM players" })).await;
    assert!(text.contains("| 3 |"), "{text}");

    let (status, body) = send(
        &env.app,
        Method::POST,
        "/api/v1/saved-queries",
        &env.jwt,
        Some(json!({ "name": "Teams", "sql": "SELECT name FROM teams ORDER BY id", "connectionId": id })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (text, err) = tool(&env, &env.admin, "list_saved_queries", json!({ "connectionId": id })).await;
    assert!(!err, "{text}");
    let saved: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(saved[0]["name"], "Teams");
    let (text, err) = tool(&env, &env.admin, "run_saved_query", json!({ "id": saved[0]["id"] })).await;
    assert!(!err, "{text}");
    assert!(text.contains("| Lions |") && text.contains("| Tigers |"), "{text}");

    // The user without access sees no connection and cannot query it.
    let (text, err) = tool(&env, &env.nobody, "list_connections", json!({})).await;
    assert!(!err);
    assert_eq!(text, "No connection available to this user.");
    let (text, err) = tool(&env, &env.nobody, "run_query", json!({ "connectionId": id, "sql": "SELECT 1" })).await;
    assert!(err);
    assert!(text.contains("not found or not allowed"), "{text}");
    let (text, err) = tool(&env, &env.nobody, "run_saved_query", json!({ "id": saved[0]["id"] })).await;
    assert!(err, "{text}");

    let (text, err) = tool(&env, &env.admin, "run_query", json!({ "connectionId": id })).await;
    assert!(err);
    assert_eq!(text, "Missing argument: sql");

    // Statements run through MCP land in the query history.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_, history) = send(&env.app, Method::GET, "/api/v1/history", &env.jwt, None).await;
    assert!(history.to_string().contains("\"mcp\""), "{history}");

    dblumi_engine::release(&id);
}
