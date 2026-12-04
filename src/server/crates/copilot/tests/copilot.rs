//! End-to-end tests of the copilot routes against fake AI providers (axum on
//! an ephemeral port), with SQLite connections for the schema context.

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use axum::{
    body::Body,
    extract::State,
    http::{header, HeaderMap, Method, Request, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Router,
};
use chrono::Utc;
use dblumi_base::{config::AiProviderName, config::Config, crypto, db::Db, jwt, params, AppState};
use dblumi_copilot::prompt::{build_system_prompt, TabContext};
use dblumi_engine::dblumi_driver::{DbDriver, Row, SchemaColumn, SchemaItem, SchemaItemType};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

// ── Prompt parity with Node (`tests/fixtures/prompts.json`) ──

fn schema_items(v: &Value) -> Vec<SchemaItem> {
    if v == "BIG" {
        return (0..900)
            .map(|i| SchemaItem {
                name: format!("table_{i}_with_a_rather_long_name"),
                kind: SchemaItemType::Table,
                comment: String::new(),
                columns: vec![
                    SchemaColumn {
                        name: "identifier_column".into(),
                        data_type: "bigint".into(),
                        nullable: false,
                        primary_key: true,
                    },
                    SchemaColumn {
                        name: "description_column".into(),
                        data_type: "character varying(255)".into(),
                        nullable: true,
                        primary_key: false,
                    },
                ],
                indexes: vec![],
                foreign_keys: vec![],
                schema: None,
            })
            .collect();
    }
    v.as_array()
        .unwrap()
        .iter()
        .map(|t| SchemaItem {
            name: t["name"].as_str().unwrap().into(),
            kind: SchemaItemType::Table,
            comment: t["comment"].as_str().unwrap_or_default().into(),
            columns: serde_json::from_value(t["columns"].clone()).unwrap(),
            indexes: vec![],
            foreign_keys: vec![],
            schema: None,
        })
        .collect()
}

#[test]
fn system_prompts_match_node() {
    let fixture: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/prompts.json")).expect("valid fixture");
    assert!(!fixture.is_empty());
    for case in fixture {
        let args = case["args"].as_array().unwrap();
        let schema = schema_items(&args[0]);
        let functions: Vec<Row> =
            args[1].as_array().unwrap().iter().map(|f| f.as_object().unwrap().clone()).collect();
        let driver: DbDriver = serde_json::from_value(args[2].clone()).unwrap();
        let database = args[3].as_str().unwrap();
        let lang = args[4].as_str();
        let context = args[5].as_object().map(|c| TabContext {
            tab_kind: c["tabKind"].as_str().unwrap().into(),
            tab_name: c["tabName"].as_str().unwrap().into(),
            sql: c["sql"].as_str().unwrap().into(),
        });
        let got = build_system_prompt(&schema, &functions, driver, database, lang, context.as_ref());
        let want = case["prompt"].as_str().unwrap();
        if got != want {
            let at = got.chars().zip(want.chars()).take_while(|(a, b)| a == b).count();
            let near: String = want.chars().skip(at.saturating_sub(40)).take(120).collect();
            let got_near: String = got.chars().skip(at.saturating_sub(40)).take(120).collect();
            panic!("case {}: differs at char {at}\nwant: {near:?}\n got: {got_near:?}", case["id"]);
        }
    }
}

// ── Fake provider ──

/// One programmed answer of the fake provider.
#[derive(Clone)]
struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: String,
}

impl Reply {
    fn sse(events: &[(&str, Value)]) -> Self {
        let body = events
            .iter()
            .map(|(e, d)| if e.is_empty() { format!("data: {d}\n\n") } else { format!("event: {e}\ndata: {d}\n\n") })
            .collect();
        Self { status: 200, headers: vec![("content-type", "text/event-stream".into())], body }
    }

    fn json(status: u16, body: Value) -> Self {
        Self { status, headers: vec![("content-type", "application/json".into())], body: body.to_string() }
    }

    fn with(mut self, name: &'static str, value: &str) -> Self {
        self.headers.push((name, value.to_string()));
        self
    }
}

#[derive(Clone, Default)]
struct Fake {
    replies: Arc<Mutex<VecDeque<Reply>>>,
    seen: Arc<Mutex<Vec<(String, HeaderMap, Value)>>>,
}

async fn fake_handler(State(fake): State<Fake>, req: Request<Body>) -> Response {
    let path = req.uri().path().to_string();
    let headers = req.headers().clone();
    let bytes = req.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    fake.seen.lock().unwrap().push((path, headers, body));
    let reply = fake.replies.lock().unwrap().pop_front().expect("an unexpected provider call");
    let mut res = (StatusCode::from_u16(reply.status).unwrap(), reply.body).into_response();
    for (k, v) in reply.headers {
        res.headers_mut().insert(k, v.parse().unwrap());
    }
    res
}

impl Fake {
    /// Serves the replies on `127.0.0.1:<ephemeral>`; the base URL.
    async fn start(replies: Vec<Reply>) -> (Self, String) {
        let fake = Fake { replies: Arc::new(Mutex::new(replies.into())), seen: Default::default() };
        let app = Router::new()
            .route("/v1/messages", post(fake_handler))
            .route("/v1/chat/completions", post(fake_handler))
            .with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (fake, format!("http://{addr}"))
    }

    fn seen(&self) -> Vec<(String, HeaderMap, Value)> {
        self.seen.lock().unwrap().clone()
    }
}

// ── App ──

fn scratch_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("copilot-tests")
        .join(format!("{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Ctx {
    app: Router,
    state: AppState,
    user_id: String,
    token: String,
    connection_id: String,
}

impl Drop for Ctx {
    fn drop(&mut self) {
        dblumi_engine::release(&self.connection_id);
    }
}

async fn setup(name: &str, configure: impl FnOnce(&mut Config)) -> Ctx {
    let db = Db::open_test();
    let dir = scratch_dir(name);
    let mut config = Config::for_tests();
    config.database_path = dir.join("dblumi.db").to_string_lossy().to_string();
    config.sqlite_allowed_dir = None;
    config.ai_provider = None;
    config.ai_api_key = None;
    config.ai_base_url = None;
    config.ai_model = None;
    config.ai_hourly_quota = None;
    config.anthropic_api_key = None;
    config.openai_api_key = None;
    configure(&mut config);
    let state = AppState::new(config, db);
    let app = dblumi_engine::routes().merge(dblumi_copilot::routes()).with_state(state.clone());

    let user_id = uuid::Uuid::new_v4().to_string();
    let email = format!("{name}@example.com");
    let (uid, mail) = (user_id.clone(), email.clone());
    state
        .db
        .call(move |c| {
            c.execute(
                "INSERT INTO users (id, email, name, role, language) VALUES (?, ?, ?, ?, ?)",
                params![uid.as_str(), mail.as_str(), "User", "user", "en"],
            )
        })
        .await
        .unwrap();
    let token = jwt::sign(&state.config.jwt_secret, &user_id, &email, Utc::now());

    let file = dir.join("shop.db");
    {
        let c = sqlite::open(&file).unwrap();
        c.execute("CREATE TABLE customers (id INTEGER PRIMARY KEY, email TEXT NOT NULL)").unwrap();
    }
    let mut ctx = Ctx { app, state, user_id, token, connection_id: String::new() };
    let (status, body) = ctx
        .call(
            "/api/v1/connections",
            json!({ "name": "shop", "driver": "sqlite", "filePath": file.to_string_lossy() }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    ctx.connection_id = body["connection"]["id"].as_str().unwrap().to_string();
    ctx
}

impl Ctx {
    async fn raw(&self, uri: &str, body: Value) -> (StatusCode, HeaderMap, String) {
        let req = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {}", self.token))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, headers, String::from_utf8_lossy(&bytes).to_string())
    }

    async fn call(&self, uri: &str, body: Value) -> (StatusCode, Value) {
        let (status, _, text) = self.raw(uri, body).await;
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    /// A request with any method, as `token`'s user.
    async fn send(&self, method: Method, uri: &str, token: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"));
        if body.is_some() {
            req = req.header(header::CONTENT_TYPE, "application/json");
        }
        let req = req.body(body.map(|b| Body::from(b.to_string())).unwrap_or_else(Body::empty)).unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    /// The SSE events of `POST /api/v1/copilot`, without the saved conversation's.
    async fn ask(&self, question: &str) -> Vec<(String, Value)> {
        let mut events = self
            .chat(json!({
                "connectionId": self.connection_id,
                "messages": [{ "role": "user", "content": question }],
                "context": { "tabKind": "query", "tabName": "Q1", "sql": "SELECT 1" },
            }))
            .await;
        if events.first().is_some_and(|(e, _)| e == "conversation") {
            events.remove(0);
        }
        events
    }

    /// All the SSE events of `POST /api/v1/copilot`.
    async fn chat(&self, body: Value) -> Vec<(String, Value)> {
        let (status, headers, text) = self.raw("/api/v1/copilot", body).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(headers[header::CONTENT_TYPE], "text/event-stream");
        text.split("\n\n")
            .filter(|b| !b.is_empty())
            .map(|block| {
                let mut event = String::new();
                let mut data = Value::Null;
                for line in block.lines() {
                    if let Some(e) = line.strip_prefix("event: ") {
                        event = e.to_string();
                    } else if let Some(d) = line.strip_prefix("data: ") {
                        data = serde_json::from_str(d).unwrap();
                    }
                }
                (event, data)
            })
            .collect()
    }
}

fn anthropic(base: &str) -> impl FnOnce(&mut Config) + '_ {
    move |c| {
        c.ai_provider = Some(AiProviderName::Anthropic);
        c.ai_api_key = Some("sk-ant-instance".into());
        c.ai_base_url = Some(base.to_string());
    }
}

fn openai(base: &str) -> impl FnOnce(&mut Config) + '_ {
    move |c| {
        c.ai_provider = Some(AiProviderName::OpenAi);
        c.ai_api_key = Some("sk-openai".into());
        c.ai_base_url = Some(format!("{base}/v1"));
        c.ai_model = Some("gpt-test".into());
    }
}

fn anthropic_stream(texts: &[&str]) -> Reply {
    let mut events = vec![
        ("message_start", json!({ "type": "message_start", "message": { "id": "msg_1", "type": "message", "role": "assistant", "content": [], "model": "claude", "stop_reason": null, "usage": { "input_tokens": 1, "output_tokens": 0 } } })),
        ("content_block_start", json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } })),
        ("ping", json!({ "type": "ping" })),
    ];
    for t in texts {
        events.push((
            "content_block_delta",
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": t } }),
        ));
    }
    events.push(("content_block_stop", json!({ "type": "content_block_stop", "index": 0 })));
    events.push(("message_delta", json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" }, "usage": { "output_tokens": 3 } })));
    events.push(("message_stop", json!({ "type": "message_stop" })));
    Reply::sse(&events)
}

// ── Anthropic ──

#[tokio::test]
async fn anthropic_stream_is_relayed() {
    let (fake, base) = Fake::start(vec![anthropic_stream(&["SELECT", " * FROM customers"])]).await;
    let ctx = setup("anthropic-stream", anthropic(&base)).await;

    let events = ctx.ask("list customers").await;
    assert_eq!(
        events,
        vec![
            ("text".to_string(), json!({ "text": "SELECT" })),
            ("text".to_string(), json!({ "text": " * FROM customers" })),
            ("done".to_string(), json!({})),
        ]
    );

    let seen = fake.seen();
    assert_eq!(seen.len(), 1);
    let (path, headers, body) = &seen[0];
    assert_eq!(path, "/v1/messages");
    assert_eq!(headers["x-api-key"], "sk-ant-instance");
    assert_eq!(headers["anthropic-version"], "2023-06-01");
    assert_eq!(headers["x-stainless-helper-method"], "stream");
    assert_eq!(body["model"], "claude-sonnet-5-5");
    assert_eq!(body["max_tokens"], 4096);
    assert_eq!(body["stream"], true);
    assert_eq!(body["messages"], json!([{ "role": "user", "content": "list customers" }]));
    let system = body["system"].as_str().unwrap();
    assert!(system.contains("customers"), "{system}");
    assert!(system.contains("SELECT 1"), "the tab context is part of the prompt");
}

#[tokio::test]
async fn anthropic_key_errors_are_translated() {
    let (_fake, base) = Fake::start(vec![Reply::json(
        401,
        json!({ "type": "error", "error": { "type": "authentication_error", "message": "invalid x-api-key" } }),
    )])
    .await;
    let ctx = setup("anthropic-401", anthropic(&base)).await;
    let events = ctx.ask("hi").await;
    assert_eq!(events, vec![("error".to_string(), json!({ "message": "Clé API invalide ou expirée." }))]);
}

#[tokio::test]
async fn anthropic_errors_keep_the_sdk_message() {
    let body = json!({ "type": "error", "error": { "type": "invalid_request_error", "message": "bad model" } });
    let (_fake, base) = Fake::start(vec![Reply::json(400, body.clone())]).await;
    let ctx = setup("anthropic-400", anthropic(&base)).await;
    let events = ctx.ask("hi").await;
    assert_eq!(events, vec![("error".to_string(), json!({ "message": format!("400 {body}") }))]);
}

#[tokio::test]
async fn anthropic_overload_is_retried() {
    let overloaded = Reply::json(529, json!({ "type": "error", "error": { "type": "overloaded_error", "message": "busy" } }))
        .with("retry-after-ms", "1");
    let (fake, base) = Fake::start(vec![overloaded, anthropic_stream(&["ok"])]).await;
    let ctx = setup("anthropic-retry", anthropic(&base)).await;
    let events = ctx.ask("hi").await;
    assert_eq!(events, vec![("text".to_string(), json!({ "text": "ok" })), ("done".to_string(), json!({}))]);
    let seen = fake.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].1["x-stainless-retry-count"], "0");
    assert_eq!(seen[1].1["x-stainless-retry-count"], "1");
}

#[tokio::test]
async fn anthropic_uses_the_users_own_key() {
    let (fake, base) = Fake::start(vec![anthropic_stream(&["ok"])]).await;
    let ctx = setup("anthropic-byok", anthropic(&base)).await;
    let blob = crypto::encrypt(&ctx.state.config.encryption_key, "sk-ant-mine");
    let id = ctx.user_id.clone();
    ctx.state
        .db
        .call(move |c| c.execute("UPDATE users SET anthropic_api_key = ? WHERE id = ?", params![blob, id.as_str()]))
        .await
        .unwrap();
    ctx.ask("hi").await;
    assert_eq!(fake.seen()[0].1["x-api-key"], "sk-ant-mine");
}

// ── OpenAI family ──

fn openai_chunk(content: Option<&str>) -> (&'static str, Value) {
    let delta = match content {
        Some(c) => json!({ "content": c }),
        None => json!({ "role": "assistant" }),
    };
    ("", json!({ "id": "c1", "object": "chat.completion.chunk", "choices": [{ "index": 0, "delta": delta, "finish_reason": null }] }))
}

#[tokio::test]
async fn openai_stream_is_relayed() {
    let mut reply = Reply::sse(&[openai_chunk(None), openai_chunk(Some("SELECT")), openai_chunk(Some(" 1"))]);
    reply.body.push_str("data: [DONE]\n\n");
    let (fake, base) = Fake::start(vec![reply]).await;
    let ctx = setup("openai-stream", openai(&base)).await;

    let events = ctx.ask("one").await;
    assert_eq!(
        events,
        vec![
            ("text".to_string(), json!({ "text": "SELECT" })),
            ("text".to_string(), json!({ "text": " 1" })),
            ("done".to_string(), json!({})),
        ]
    );

    let seen = fake.seen();
    let (path, headers, body) = &seen[0];
    assert_eq!(path, "/v1/chat/completions");
    assert_eq!(headers[header::AUTHORIZATION], "Bearer sk-openai");
    assert_eq!(body["model"], "gpt-test");
    assert_eq!(body["max_tokens"], 4096);
    assert_eq!(body["stream"], true);
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["role"], "system");
    assert!(messages[0]["content"].as_str().unwrap().contains("customers"));
    assert_eq!(messages[1], json!({ "role": "user", "content": "one" }));
}

#[tokio::test]
async fn openai_errors_are_mapped() {
    let (_fake, base) = Fake::start(vec![
        Reply::json(401, json!({ "error": { "message": "Incorrect API key provided", "code": "invalid_api_key" } })),
        Reply::json(400, json!({ "error": { "message": "context too long" } })),
        Reply::json(500, json!({ "error": { "message": "boom" } })).with("x-should-retry", "false"),
    ])
    .await;
    let ctx = setup("openai-errors", openai(&base)).await;
    assert_eq!(ctx.ask("a").await, vec![("error".to_string(), json!({ "message": "Clé API invalide ou expirée." }))]);
    assert_eq!(ctx.ask("b").await, vec![("error".to_string(), json!({ "message": "400 context too long" }))]);
    assert_eq!(ctx.ask("c").await, vec![("error".to_string(), json!({ "message": "500 boom" }))]);
}

#[tokio::test]
async fn openai_stream_errors_end_the_stream() {
    let reply = Reply::sse(&[openai_chunk(Some("partial")), ("", json!({ "error": { "message": "rate limited mid-stream" } }))]);
    let (_fake, base) = Fake::start(vec![reply]).await;
    let ctx = setup("openai-mid-error", openai(&base)).await;
    let events = ctx.ask("a").await;
    assert_eq!(events[0], ("text".to_string(), json!({ "text": "partial" })));
    assert_eq!(events[1].0, "error");
    assert_eq!(events.len(), 2, "no done after an error");
}

// ── Configuration, quota, validation ──

#[tokio::test]
async fn unconfigured_copilot_sends_an_error_event() {
    let ctx = setup("unconfigured", |_| {}).await;
    let events = ctx.ask("hi").await;
    assert_eq!(
        events,
        vec![(
            "error".to_string(),
            json!({ "message": "Le copilot IA n'est pas configuré : AI_PROVIDER is none (or no ANTHROPIC_API_KEY / OPENAI_API_KEY is set)." })
        )]
    );
}

#[tokio::test]
async fn hourly_quota_answers_429() {
    let ctx = setup("quota", |c| c.ai_hourly_quota = Some(1)).await;
    ctx.ask("first").await;
    let (status, headers, text) = ctx
        .raw(
            "/api/v1/copilot",
            json!({ "connectionId": ctx.connection_id, "messages": [{ "role": "user", "content": "second" }] }),
        )
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let retry: u64 = headers[header::RETRY_AFTER].to_str().unwrap().parse().unwrap();
    assert!((3590..=3600).contains(&retry), "{retry}");
    let body: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        body,
        json!({
            "type": "error",
            "code": "AI_QUOTA_EXCEEDED",
            "message": "Quota du copilot atteint (1 messages par heure). Réessayez dans 60 min.",
        })
    );
}

#[tokio::test]
async fn bodies_are_validated_like_zod() {
    let ctx = setup("validation", |_| {}).await;
    let (status, body) = ctx
        .call(
            "/api/v1/copilot",
            json!({ "connectionId": "nope", "messages": [{ "role": "system", "content": "" }], "context": null }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({ "success": false, "error": { "name": "ZodError", "issues": [
            { "validation": "uuid", "code": "invalid_string", "message": "Invalid uuid", "path": ["connectionId"] },
            { "received": "system", "code": "invalid_enum_value", "options": ["user", "assistant"], "path": ["messages", 0, "role"],
              "message": "Invalid enum value. Expected 'user' | 'assistant', received 'system'" },
            { "code": "too_small", "minimum": 1, "type": "string", "inclusive": true, "exact": false,
              "message": "String must contain at least 1 character(s)", "path": ["messages", 0, "content"] },
            { "code": "invalid_type", "expected": "object", "received": "null", "path": ["context"], "message": "Expected object, received null" },
        ] } })
    );

    let (status, body) = ctx.call("/api/v1/copilot", json!({ "connectionId": ctx.connection_id, "messages": [] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["issues"][0]["message"], "Array must contain at least 1 element(s)");

    let (status, body) = ctx
        .call(
            "/api/v1/copilot",
            json!({ "connectionId": uuid::Uuid::new_v4().to_string(), "messages": [{ "role": "user", "content": "x" }] }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({ "type": "error", "message": "Connexion introuvable." }));
}

// ── Attachments ──

fn with_files(connection_id: &str) -> Value {
    json!({
        "connectionId": connection_id,
        "messages": [
            { "role": "user", "content": "", "attachments": [
                { "name": "notes.csv", "type": "text/csv", "data": "aWQsbmFtZQoxLEFkYQ==" },
                { "name": "shot.png", "type": "image/png", "data": "iVBORw0KGgo=" },
            ] },
            { "role": "assistant", "content": "Vu." },
            { "role": "user", "content": "Et donc ?" },
        ],
    })
}

#[tokio::test]
async fn attachments_reach_the_provider_as_blocks() {
    let (fake, base) = Fake::start(vec![anthropic_stream(&["ok"])]).await;
    let ctx = setup("attachments-anthropic", anthropic(&base)).await;
    let (status, _, text) = ctx.raw("/api/v1/copilot", with_files(&ctx.connection_id)).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let messages = fake.seen()[0].2["messages"].clone();
    assert_eq!(
        messages[0]["content"],
        json!([
            { "type": "text", "text": "<piece_jointe nom=\"notes.csv\" format=\"texte\">\nid,name\n1,Ada\n</piece_jointe>" },
            { "type": "text", "text": "<piece_jointe nom=\"shot.png\" format=\"image\"></piece_jointe>" },
            { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo=" } },
        ])
    );
    assert_eq!(messages[2], json!({ "role": "user", "content": "Et donc ?" }));

    let mut reply = Reply::sse(&[openai_chunk(Some("ok"))]);
    reply.body.push_str("data: [DONE]\n\n");
    let (fake, base) = Fake::start(vec![reply]).await;
    let ctx = setup("attachments-openai", openai(&base)).await;
    let (status, _, text) = ctx.raw("/api/v1/copilot", with_files(&ctx.connection_id)).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let user = fake.seen()[0].2["messages"][1].clone();
    assert_eq!(user["content"][2], json!({ "type": "image_url", "image_url": { "url": "data:image/png;base64,iVBORw0KGgo=" } }));
}

#[tokio::test]
async fn unsupported_attachments_answer_400() {
    let ctx = setup("attachments-rejected", |_| {}).await;
    let (status, body) = ctx
        .call(
            "/api/v1/copilot",
            json!({ "connectionId": ctx.connection_id, "messages": [
                { "role": "user", "content": "x", "attachments": [{ "name": "virus.exe", "data": "" }] },
            ] }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["message"].as_str().unwrap().starts_with("Format non pris en charge : virus.exe."), "{body}");
}

// ── POST /api/v1/import/map-columns ──

#[tokio::test]
async fn map_columns_parses_the_fenced_answer() {
    let answer = "```json\n[{\"sourceColumn\":\"nom\",\"targetColumn\":\"name\"}]\n```";
    let (fake, base) = Fake::start(vec![Reply::json(
        200,
        json!({ "id": "m", "type": "message", "role": "assistant", "content": [{ "type": "text", "text": answer }] }),
    )])
    .await;
    let ctx = setup("map-columns", anthropic(&base)).await;
    let (status, body) = ctx
        .call(
            "/api/v1/import/map-columns",
            json!({ "sourceColumns": ["nom"], "targetColumns": [{ "name": "name", "dataType": "text" }] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "mapping": [{ "sourceColumn": "nom", "targetColumn": "name" }] }));

    let seen = fake.seen();
    let (_, headers, sent) = &seen[0];
    assert!(headers.get("x-stainless-helper-method").is_none());
    assert_eq!(sent["max_tokens"], 2048);
    assert!(sent.get("stream").is_none());
    assert!(sent["system"].as_str().unwrap().starts_with("You are a data mapping assistant."));
    assert_eq!(
        sent["messages"],
        json!([{ "role": "user", "content": "Source columns: [\"nom\"]\n\nTarget columns: [{\"name\":\"name\",\"type\":\"text\"}]" }])
    );
}

#[tokio::test]
async fn map_columns_errors_answer_500() {
    let (_fake, base) = Fake::start(vec![Reply::json(
        200,
        json!({ "id": "c", "object": "chat.completion", "choices": [{ "index": 0, "message": { "role": "assistant", "content": "not json" } }] }),
    )])
    .await;
    let ctx = setup("map-columns-error", openai(&base)).await;
    let input = json!({ "sourceColumns": ["a"], "targetColumns": [{ "name": "a", "dataType": "int" }] });
    let (status, body) = ctx.call("/api/v1/import/map-columns", input.clone()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["type"], "error");
    assert!(body["message"].as_str().unwrap().contains("is not valid JSON"), "{body}");

    let unconfigured = setup("map-columns-off", |_| {}).await;
    let (status, body) = unconfigured.call("/api/v1/import/map-columns", input).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        body["message"],
        "Le copilot IA n'est pas configuré : AI_PROVIDER is none (or no ANTHROPIC_API_KEY / OPENAI_API_KEY is set)."
    );

    let (status, body) = unconfigured
        .call("/api/v1/import/map-columns", json!({ "sourceColumns": [], "targetColumns": [{ "name": 1 }] }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["issues"].as_array().unwrap().len(), 3);
}

// ── Saved conversations ──

/// A second user of the same app, and their token.
async fn other_user(ctx: &Ctx, name: &str) -> String {
    let user_id = uuid::Uuid::new_v4().to_string();
    let email = format!("{name}@example.com");
    let (uid, mail) = (user_id.clone(), email.clone());
    ctx.state
        .db
        .call(move |c| {
            c.execute(
                "INSERT INTO users (id, email, name, role, language) VALUES (?, ?, ?, ?, ?)",
                params![uid.as_str(), mail.as_str(), "Other", "user", "en"],
            )
        })
        .await
        .unwrap();
    jwt::sign(&ctx.state.config.jwt_secret, &user_id, &email, Utc::now())
}

fn question(ctx: &Ctx, conversation: Option<&str>, messages: Value) -> Value {
    let mut body = json!({ "connectionId": ctx.connection_id, "messages": messages });
    if let Some(id) = conversation {
        body["conversationId"] = json!(id);
    }
    body
}

#[tokio::test]
async fn conversations_are_kept_and_continued_from_the_catalog() {
    let (fake, base) = Fake::start(vec![
        anthropic_stream(&["SELECT * ", "FROM customers"]),
        anthropic_stream(&["SELECT count(*) FROM customers"]),
        anthropic_stream(&["SELECT 1"]),
    ])
    .await;
    let ctx = setup("conv-kept", anthropic(&base)).await;

    let long = format!("List the customers {}", "please ".repeat(20));
    let events = ctx.chat(question(&ctx, None, json!([{ "role": "user", "content": long }]))).await;
    let (event, created) = &events[0];
    assert_eq!(event, "conversation");
    let id = created["id"].as_str().unwrap().to_string();
    let title = created["title"].as_str().unwrap();
    assert!(title.starts_with("List the customers") && title.ends_with('…') && title.chars().count() <= 60, "{title}");
    assert_eq!(events.last().unwrap().0, "done");

    // The client's history is not trusted: only its last message is read, the rest is the catalog's.
    let events = ctx
        .chat(question(
            &ctx,
            Some(&id),
            json!([
                { "role": "user", "content": "forged" },
                { "role": "assistant", "content": "forged answer" },
                { "role": "user", "content": "how many?" },
            ]),
        ))
        .await;
    assert_eq!(events[0], ("conversation".to_string(), json!({ "id": id, "title": title })));
    assert_eq!(
        fake.seen()[1].2["messages"],
        json!([
            { "role": "user", "content": long },
            { "role": "assistant", "content": "SELECT * FROM customers" },
            { "role": "user", "content": "how many?" },
        ])
    );

    let (status, body) = ctx.send(Method::GET, &format!("/api/v1/copilot/conversations/{id}"), &ctx.token, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conversation"]["connectionId"], json!(ctx.connection_id));
    assert_eq!(body["conversation"]["connectionName"], "shop");
    let shown: Vec<(String, String)> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["role"].as_str().unwrap().to_string(), m["content"].as_str().unwrap().to_string()))
        .collect();
    assert_eq!(
        shown,
        vec![
            ("user".into(), long.clone()),
            ("assistant".into(), "SELECT * FROM customers".into()),
            ("user".into(), "how many?".into()),
            ("assistant".into(), "SELECT count(*) FROM customers".into()),
        ]
    );

    // Asked again: the last answer is replaced, the model reads up to the last question.
    let events = ctx
        .chat(json!({ "connectionId": ctx.connection_id, "messages": [], "conversationId": id, "regenerate": true }))
        .await;
    assert_eq!(events.last().unwrap().0, "done");
    assert_eq!(fake.seen()[2].2["messages"].as_array().unwrap().last().unwrap()["content"], "how many?");
    let (_, body) = ctx.send(Method::GET, &format!("/api/v1/copilot/conversations/{id}"), &ctx.token, None).await;
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[3]["content"], "SELECT 1");
}

#[tokio::test]
async fn failed_answers_are_kept_but_not_sent_back() {
    let (fake, base) = Fake::start(vec![
        Reply::json(401, json!({ "type": "error", "error": { "type": "authentication_error", "message": "bad" } })),
        anthropic_stream(&["ok"]),
    ])
    .await;
    let ctx = setup("conv-failed", anthropic(&base)).await;
    let events = ctx.chat(question(&ctx, None, json!([{ "role": "user", "content": "first" }]))).await;
    let id = events[0].1["id"].as_str().unwrap().to_string();
    assert_eq!(events[1], ("error".to_string(), json!({ "message": "Clé API invalide ou expirée." })));

    let (_, body) = ctx.send(Method::GET, &format!("/api/v1/copilot/conversations/{id}"), &ctx.token, None).await;
    assert_eq!(body["messages"][1]["role"], "assistant");
    assert_eq!(body["messages"][1]["error"], "Clé API invalide ou expirée.");

    ctx.chat(question(&ctx, Some(&id), json!([{ "role": "user", "content": "second" }]))).await;
    assert_eq!(fake.seen()[1].2["messages"], json!([{ "role": "user", "content": "first\n\nsecond" }]));
}

#[tokio::test]
async fn attachments_are_kept_by_name_without_images() {
    let (fake, base) = Fake::start(vec![anthropic_stream(&["ok"]), anthropic_stream(&["ok"])]).await;
    let ctx = setup("conv-files", anthropic(&base)).await;
    let events = ctx
        .chat(question(
            &ctx,
            None,
            json!([{ "role": "user", "content": "", "attachments": [
                { "name": "data.csv", "type": "text/csv", "size": 7, "data": "YSxiCjEsMg==" },
                { "name": "shot.png", "type": "image/png", "data": "iVBORw0KGgo=" },
            ] }]),
        ))
        .await;
    let (event, created) = &events[0];
    assert_eq!(event, "conversation");
    assert_eq!(created["title"], "data.csv, shot.png");
    let id = created["id"].as_str().unwrap().to_string();

    let (_, body) = ctx.send(Method::GET, &format!("/api/v1/copilot/conversations/{id}"), &ctx.token, None).await;
    assert_eq!(
        body["messages"][0]["files"],
        json!([{ "name": "data.csv", "size": 7, "type": "text/csv" }, { "name": "shot.png", "type": "image/png" }])
    );
    let conv = id.clone();
    let blocks: String = ctx
        .state
        .db
        .call(move |c| {
            c.query_opt("SELECT blocks FROM copilot_messages WHERE conversation_id = ? AND role = 'user'", params![conv], |s| {
                s.read::<String, _>(0)
            })
        })
        .await
        .unwrap()
        .unwrap();
    assert!(!blocks.contains("iVBORw0KGgo"), "{blocks}");

    // The csv is read again by the model on the next turn; the image is only named.
    ctx.chat(question(&ctx, Some(&id), json!([{ "role": "user", "content": "and?" }]))).await;
    let sent = fake.seen()[1].2["messages"][0]["content"].to_string();
    assert!(sent.contains("a,b") && sent.contains("shot.png") && !sent.contains("iVBORw0KGgo"), "{sent}");
}

#[tokio::test]
async fn conversations_are_listed_renamed_and_deleted() {
    let (_fake, base) = Fake::start((0..3).map(|_| anthropic_stream(&["ok"])).collect()).await;
    let ctx = setup("conv-crud", anthropic(&base)).await;
    let mut ids = Vec::new();
    for q in ["orders by month", "top customers", "50% discount_codes"] {
        let events = ctx.chat(question(&ctx, None, json!([{ "role": "user", "content": q }]))).await;
        ids.push(events[0].1["id"].as_str().unwrap().to_string());
    }

    let list = |q: &str| format!("/api/v1/copilot/conversations{q}");
    let (status, body) = ctx.send(Method::GET, &list(""), &ctx.token, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 3);
    let titles: Vec<&str> = body["conversations"].as_array().unwrap().iter().map(|c| c["title"].as_str().unwrap()).collect();
    assert_eq!(titles, vec!["50% discount_codes", "top customers", "orders by month"]);

    let (_, body) = ctx.send(Method::GET, &list("?limit=1&offset=1"), &ctx.token, None).await;
    assert_eq!(body["total"], 3);
    assert_eq!(body["conversations"].as_array().unwrap().len(), 1);
    assert_eq!(body["conversations"][0]["title"], "top customers");

    // Wildcards are searched as text; answers are searched too.
    let (_, body) = ctx.send(Method::GET, &list("?q=0%25"), &ctx.token, None).await;
    assert_eq!(body["total"], 1);
    let (_, body) = ctx.send(Method::GET, &list("?q=CUSTOMERS"), &ctx.token, None).await;
    assert_eq!(body["total"], 1);
    let (_, body) = ctx.send(Method::GET, &list("?q=_"), &ctx.token, None).await;
    assert_eq!(body["total"], 1);
    let (_, body) = ctx.send(Method::GET, &list("?q=ok"), &ctx.token, None).await;
    assert_eq!(body["total"], 3);

    let one = format!("/api/v1/copilot/conversations/{}", ids[0]);
    let (status, body) = ctx.send(Method::PATCH, &one, &ctx.token, Some(json!({ "title": "  Monthly orders  " }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conversation"]["title"], "Monthly orders");
    let (status, _) = ctx.send(Method::PATCH, &one, &ctx.token, Some(json!({ "title": "   " }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = ctx.send(Method::DELETE, &one, &ctx.token, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = ctx.send(Method::GET, &one, &ctx.token, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let gone = ids[0].clone();
    let left: i64 = ctx
        .state
        .db
        .call(move |c| c.query_opt("SELECT count(*) FROM copilot_messages WHERE conversation_id = ?", params![gone], |s| s.read::<i64, _>(0)))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(left, 0, "the messages go with their conversation");

    let (status, body) = ctx.send(Method::DELETE, &list(""), &ctx.token, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["deleted"], 2);
    let (_, body) = ctx.send(Method::GET, &list(""), &ctx.token, None).await;
    assert_eq!(body["total"], 0);
}

#[tokio::test]
async fn conversations_belong_to_their_user() {
    let (fake, base) = Fake::start(vec![anthropic_stream(&["ok"])]).await;
    let ctx = setup("conv-owner", anthropic(&base)).await;
    let events = ctx.chat(question(&ctx, None, json!([{ "role": "user", "content": "mine" }]))).await;
    let id = events[0].1["id"].as_str().unwrap().to_string();
    let other = other_user(&ctx, "conv-owner-other").await;

    let one = format!("/api/v1/copilot/conversations/{id}");
    let (_, body) = ctx.send(Method::GET, "/api/v1/copilot/conversations", &other, None).await;
    assert_eq!(body["total"], 0);
    assert_eq!(ctx.send(Method::GET, &one, &other, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(ctx.send(Method::PATCH, &one, &other, Some(json!({ "title": "x" }))).await.0, StatusCode::NOT_FOUND);
    assert_eq!(ctx.send(Method::DELETE, &one, &other, None).await.0, StatusCode::NOT_FOUND);
    let (_, body) = ctx.send(Method::DELETE, "/api/v1/copilot/conversations", &other, None).await;
    assert_eq!(body["deleted"], 0);

    // Another user's conversation is refused by the chat too, before the model is asked.
    let file = scratch_dir("conv-owner-other").join("other.db");
    sqlite::open(&file).unwrap();
    let (status, body) = ctx
        .send(
            Method::POST,
            "/api/v1/connections",
            &other,
            Some(json!({ "name": "other", "driver": "sqlite", "filePath": file.to_string_lossy() })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let other_connection = body["connection"]["id"].as_str().unwrap().to_string();
    let (status, body) = ctx
        .send(
            Method::POST,
            "/api/v1/copilot",
            &other,
            Some(json!({
                "connectionId": other_connection,
                "messages": [{ "role": "user", "content": "x" }],
                "conversationId": id,
            })),
        )
        .await;
    dblumi_engine::release(&other_connection);
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], "Conversation introuvable.");
    assert_eq!(fake.seen().len(), 1, "a refused turn never reaches the model");

    let (status, body) = ctx.send(Method::GET, &one, &ctx.token, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn deleting_a_connection_keeps_its_conversations() {
    let (_fake, base) = Fake::start(vec![anthropic_stream(&["ok"])]).await;
    let ctx = setup("conv-connection", anthropic(&base)).await;
    let events = ctx.chat(question(&ctx, None, json!([{ "role": "user", "content": "hi" }]))).await;
    let id = events[0].1["id"].as_str().unwrap().to_string();
    let conn = ctx.connection_id.clone();
    ctx.state.db.call(move |c| c.execute("DELETE FROM connections WHERE id = ?", params![conn])).await.unwrap();
    let (status, body) = ctx.send(Method::GET, &format!("/api/v1/copilot/conversations/{id}"), &ctx.token, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conversation"]["connectionId"], Value::Null);
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);
}

// ── POST /api/v1/copilot/fix and /explain ──

fn anthropic_message(text: &str) -> Reply {
    Reply::json(200, json!({ "id": "m", "type": "message", "role": "assistant", "content": [{ "type": "text", "text": text }] }))
}

#[tokio::test]
async fn fix_returns_the_parsed_correction_with_the_schema_as_context() {
    let answer = "```json\n{\"sql\": \"SELECT email FROM customers\", \"explanation\": \"La colonne s'appelle email.\"}\n```";
    let (fake, base) = Fake::start(vec![anthropic_message(answer)]).await;
    let ctx = setup("assist-fix", anthropic(&base)).await;
    let (status, body) = ctx
        .call(
            "/api/v1/copilot/fix",
            json!({ "connectionId": ctx.connection_id, "sql": "SELECT emial FROM customers", "error": "no such column: emial", "locale": "fr" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "sql": "SELECT email FROM customers", "explanation": "La colonne s'appelle email." }));

    let seen = fake.seen();
    let sent = &seen[0].2;
    assert!(sent.get("stream").is_none());
    let system = sent["system"].as_str().unwrap();
    assert!(system.contains("Dialect: SQLite"), "{system}");
    assert!(system.contains("in French"), "{system}");
    let user = sent["messages"][0]["content"].as_str().unwrap();
    assert!(user.contains("TABLE customers (\n  id integer PRIMARY KEY"), "{user}");
    assert!(user.contains("no such column: emial"), "{user}");
}

#[tokio::test]
async fn fix_answers_502_when_the_answer_holds_no_statement() {
    let (_fake, base) = Fake::start(vec![anthropic_message("Sorry, I can't.")]).await;
    let ctx = setup("assist-fix-garbage", anthropic(&base)).await;
    let (status, body) = ctx
        .call("/api/v1/copilot/fix", json!({ "connectionId": ctx.connection_id, "sql": "SELEC 1", "error": "syntax error" }))
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
}

#[tokio::test]
async fn explain_streams_the_answer() {
    let (fake, base) = Fake::start(vec![anthropic_stream(&["### In short", "\nIt lists."])]).await;
    let ctx = setup("assist-explain", anthropic(&base)).await;
    let (status, headers, text) =
        ctx.raw("/api/v1/copilot/explain", json!({ "connectionId": ctx.connection_id, "sql": "SELECT * FROM customers", "locale": "en" })).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(headers[header::CONTENT_TYPE], "text/event-stream");
    assert!(text.contains("event: text\ndata: {\"text\":\"### In short\"}"), "{text}");
    assert!(text.ends_with("event: done\ndata: {}\n\n"), "{text}");
    let system = fake.seen()[0].2["system"].as_str().unwrap().to_string();
    assert!(system.contains("Answer in English"), "{system}");
}

#[tokio::test]
async fn assist_routes_need_auth_ai_access_and_quota() {
    let ctx = setup("assist-guards", |c| c.ai_hourly_quota = Some(1)).await;
    let body = json!({ "connectionId": ctx.connection_id, "sql": "SELECT 1", "error": "boom" });

    // No session.
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/copilot/fix")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    assert_eq!(ctx.app.clone().oneshot(req).await.unwrap().status(), StatusCode::UNAUTHORIZED);

    // AI not configured: refused before anything else.
    for uri in ["/api/v1/copilot/fix", "/api/v1/copilot/explain"] {
        let (status, body) = ctx.call(uri, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["title"].as_str().unwrap().contains("n'est pas configuré"), "{body}");
    }

    // Validation.
    let (status, _) = ctx.call("/api/v1/copilot/fix", json!({ "connectionId": ctx.connection_id, "sql": "SELECT 1" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = ctx.call("/api/v1/copilot/explain", json!({ "connectionId": "nope", "sql": "SELECT 1" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Another user's connection, then the shared hourly quota.
    let (fake, base) = Fake::start(vec![anthropic_stream(&["ok"])]).await;
    let ctx = setup("assist-access", |c| {
        anthropic(&base)(c);
        c.ai_hourly_quota = Some(1);
    })
    .await;
    let other = other_user(&ctx, "assist-access-other").await;
    let (status, _) = ctx
        .send(Method::POST, "/api/v1/copilot/explain", &other, Some(json!({ "connectionId": ctx.connection_id, "sql": "SELECT 1" })))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let explain = json!({ "connectionId": ctx.connection_id, "sql": "SELECT 1" });
    let (status, _, _) = ctx.raw("/api/v1/copilot/explain", explain.clone()).await;
    assert_eq!(status, StatusCode::OK);
    let fix = json!({ "connectionId": ctx.connection_id, "sql": "SELECT 1", "error": "boom" });
    let (status, body) = ctx.call("/api/v1/copilot/fix", fix).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["code"], "AI_QUOTA_EXCEEDED");
    assert_eq!(fake.seen().len(), 1, "only the allowed call reached the model");
}