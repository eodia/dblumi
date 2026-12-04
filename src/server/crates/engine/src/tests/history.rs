//! The query history: recording from the query routes, and `/api/v1/history`.

use std::time::Duration;

use axum::http::{Method, StatusCode};
use dblumi_base::{config::Config, db::Db, AppState};
use serde_json::{json, Value};

use super::{scratch_dir, sse, Ctx};
use crate::history::{self, HistoryEntry, HistoryStatus};

fn setup_with_limit(name: &str, limit: u32) -> Ctx {
    let db = Db::open_test();
    let dir = scratch_dir(name);
    let mut config = Config::for_tests();
    config.database_path = dir.join("dblumi.db").to_string_lossy().to_string();
    config.sqlite_allowed_dir = None;
    config.query_history_limit = limit;
    let state = AppState::new(config, db);
    let app = crate::routes().with_state(state.clone());
    Ctx { app, state, dir, pools: Default::default() }
}

impl Ctx {
    async fn history(&self, token: &str, query: &str) -> Value {
        let (status, body) = self.call(Method::GET, &format!("/api/v1/history{query}"), token, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    /// The entries once `n` are there (recording runs in the background).
    async fn wait_history(&self, token: &str, n: usize) -> Vec<Value> {
        for _ in 0..100 {
            let entries = self.history(token, "?limit=200").await["entries"].as_array().unwrap().clone();
            if entries.len() >= n {
                return entries;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the history never reached {n} entries");
    }

    /// Records directly (one call per entry, in order: the last is the newest).
    async fn seed(&self, user_id: &str, connection_id: &str, sqls: &[(&str, HistoryStatus)]) {
        let limit = self.state.config.query_history_limit;
        for (sql, status) in sqls {
            let entry = HistoryEntry {
                user_id: user_id.to_string(),
                connection_id: connection_id.to_string(),
                database: None,
                sql: sql.to_string(),
                status: *status,
                error: (*status == HistoryStatus::Error).then(|| "boom".to_string()),
                duration_ms: 3,
                row_count: Some(1),
                source: "editor",
            };
            self.state.db.call(move |c| history::insert(c, &entry, limit)).await.unwrap();
            // Distinct timestamps (milliseconds) keep the order deterministic.
            tokio::time::sleep(Duration::from_millis(3)).await;
        }
    }
}

fn sqls(entries: &[Value]) -> Vec<&str> {
    entries.iter().map(|e| e["sql"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn records_the_runs_of_the_query_routes() {
    let ctx = super::setup("history-record");
    let (_, a) = ctx.user("a@x.io", "editor").await;
    let id = ctx.sqlite_connection(&a).await;

    let (_, _, text) = ctx.raw(Method::POST, "/api/v1/query", &a, Some(json!({ "connectionId": id, "sql": "SELECT * FROM items" }))).await;
    assert_eq!(sse(&text).last().unwrap().0, "done");
    let entries = ctx.wait_history(&a, 1).await;
    let e = &entries[0];
    assert_eq!(e["sql"], "SELECT * FROM items");
    assert_eq!(e["status"], "success");
    assert_eq!(e["rowCount"], 3);
    assert_eq!(e["source"], "editor");
    assert_eq!(e["connectionId"], id.as_str());
    assert_eq!(e["connectionName"], "Local");
    assert_eq!(e["driver"], "sqlite");
    assert!(e["error"].is_null());

    // Not recorded: next pages, grid sorts, table browsing, guardrail refusals.
    for body in [
        json!({ "connectionId": id, "sql": "SELECT * FROM items", "offset": 2 }),
        json!({ "connectionId": id, "sql": "SELECT * FROM items", "sort": [{ "column": "name", "direction": "desc" }] }),
        json!({ "connectionId": id, "sql": "SELECT * FROM items", "source": "table" }),
        json!({ "connectionId": id, "sql": "DELETE FROM items" }),
    ] {
        ctx.raw(Method::POST, "/api/v1/query", &a, Some(body)).await;
    }
    // A failure is recorded with its message.
    ctx.raw(Method::POST, "/api/v1/query", &a, Some(json!({ "connectionId": id, "sql": "SELECT * FROM nope", "source": "action" }))).await;
    let entries = ctx.wait_history(&a, 2).await;
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert_eq!(entries[0]["status"], "error");
    assert_eq!(entries[0]["source"], "action");
    assert!(entries[0]["error"].as_str().unwrap().contains("no such table"));
    assert!(entries[0]["rowCount"].is_null());

    // Batch: one entry per statement that ran, the failing one included.
    let batch = json!({ "connectionId": id, "statements": ["SELECT 1 AS one", "SELECT * FROM missing", "SELECT 2"] });
    ctx.raw(Method::POST, "/api/v1/query/batch", &a, Some(batch)).await;
    let entries = ctx.wait_history(&a, 4).await;
    assert_eq!(entries.len(), 4, "{entries:?}");
    let batch: Vec<&Value> = entries.iter().filter(|e| e["source"] == "batch").collect();
    assert_eq!(batch.len(), 2);
    assert!(batch.iter().any(|e| e["sql"] == "SELECT 1 AS one" && e["status"] == "success" && e["rowCount"] == 1));
    assert!(batch.iter().any(|e| e["sql"] == "SELECT * FROM missing" && e["status"] == "error"));

    // A deleted connection keeps its history, under its last name.
    let (status, _) = ctx.call(Method::DELETE, &format!("/api/v1/connections/{id}"), &a, None).await;
    assert!(status.is_success());
    let entries = ctx.wait_history(&a, 4).await;
    assert_eq!(entries.len(), 4);
    assert!(entries.iter().all(|e| e["connectionId"].is_null() && e["connectionName"] == "Local"));
    ctx.finish().await;
}

#[tokio::test]
async fn lists_searches_pages_and_deletes_only_own_entries() {
    let ctx = super::setup("history-list");
    let (a_id, a) = ctx.user("a@x.io", "editor").await;
    let (b_id, b) = ctx.user("b@x.io", "editor").await;
    let conn = ctx.sqlite_connection(&a).await;
    ctx.seed(
        &a_id,
        &conn,
        &[
            ("SELECT 1", HistoryStatus::Success),
            ("SELECT * FROM items", HistoryStatus::Success),
            ("SELECT '100%' FROM items", HistoryStatus::Error),
            ("UPDATE items SET price = 1", HistoryStatus::Cancelled),
            ("select name from ITEMS", HistoryStatus::Success),
        ],
    )
    .await;
    ctx.seed(&b_id, &conn, &[("SELECT 'b'", HistoryStatus::Success)]).await;

    // Pages of 2, newest first, the cursor walking the whole history once.
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let query = match &cursor {
            Some(c) => format!("?limit=2&before={}", url::form_urlencoded::byte_serialize(c.as_bytes()).collect::<String>()),
            None => "?limit=2".to_string(),
        };
        let page = ctx.history(&a, &query).await;
        let entries = page["entries"].as_array().unwrap();
        assert!(entries.len() <= 2);
        seen.extend(sqls(entries).into_iter().map(str::to_string));
        match page["nextCursor"].as_str() {
            Some(c) => cursor = Some(c.to_string()),
            None => break,
        }
    }
    assert_eq!(
        seen,
        ["select name from ITEMS", "UPDATE items SET price = 1", "SELECT '100%' FROM items", "SELECT * FROM items", "SELECT 1"]
    );

    // Search (case-insensitive, wildcards literal), status and connection filters.
    let found = ctx.history(&a, "?q=items").await;
    assert_eq!(found["entries"].as_array().unwrap().len(), 4);
    let found = ctx.history(&a, "?q=100%25").await;
    assert_eq!(sqls(found["entries"].as_array().unwrap()), ["SELECT '100%' FROM items"]);
    let found = ctx.history(&a, "?q=_").await;
    assert!(found["entries"].as_array().unwrap().is_empty());
    let found = ctx.history(&a, "?status=error").await;
    assert_eq!(sqls(found["entries"].as_array().unwrap()), ["SELECT '100%' FROM items"]);
    assert_eq!(found["entries"][0]["error"], "boom");
    let found = ctx.history(&a, &format!("?connectionId={}", uuid::Uuid::new_v4())).await;
    assert!(found["entries"].as_array().unwrap().is_empty());
    for bad in ["?status=nope", "?limit=0", "?limit=201", "?before=nocursor"] {
        let (status, _) = ctx.call(Method::GET, &format!("/api/v1/history{bad}"), &a, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }

    // B sees only B's entry, and cannot delete A's.
    let b_entries = ctx.history(&b, "").await;
    assert_eq!(sqls(b_entries["entries"].as_array().unwrap()), ["SELECT 'b'"]);
    let a_entries = ctx.history(&a, "").await;
    let first = a_entries["entries"][0]["id"].as_str().unwrap().to_string();
    let (status, _) = ctx.call(Method::DELETE, &format!("/api/v1/history/{first}"), &b, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = ctx.call(Method::DELETE, &format!("/api/v1/history/{first}"), &a, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(ctx.history(&a, "").await["entries"].as_array().unwrap().len(), 4);

    // Clearing another connection's history leaves this one; clearing all leaves B's.
    let (_, body) = ctx.call(Method::DELETE, &format!("/api/v1/history?connectionId={}", uuid::Uuid::new_v4()), &a, None).await;
    assert_eq!(body, json!({ "deleted": 0 }));
    let (_, body) = ctx.call(Method::DELETE, &format!("/api/v1/history?connectionId={conn}"), &a, None).await;
    assert_eq!(body, json!({ "deleted": 4 }));
    let (_, body) = ctx.call(Method::DELETE, "/api/v1/history", &a, None).await;
    assert_eq!(body, json!({ "deleted": 0 }));
    assert_eq!(ctx.history(&b, "").await["entries"].as_array().unwrap().len(), 1);
    ctx.finish().await;
}

#[tokio::test]
async fn keeps_at_most_the_limit_per_user() {
    let ctx = setup_with_limit("history-prune", 3);
    let (a_id, a) = ctx.user("a@x.io", "editor").await;
    let (b_id, b) = ctx.user("b@x.io", "editor").await;
    let conn = ctx.sqlite_connection(&a).await;
    let six: Vec<String> = (1..=6).map(|i| format!("SELECT {i}")).collect();
    let six: Vec<(&str, HistoryStatus)> = six.iter().map(|s| (s.as_str(), HistoryStatus::Success)).collect();
    ctx.seed(&a_id, &conn, &six).await;
    ctx.seed(&b_id, &conn, &six[..2]).await;
    assert_eq!(sqls(ctx.history(&a, "").await["entries"].as_array().unwrap()), ["SELECT 6", "SELECT 5", "SELECT 4"]);
    assert_eq!(ctx.history(&b, "").await["entries"].as_array().unwrap().len(), 2);
    ctx.finish().await;
}

#[tokio::test]
async fn a_zero_limit_records_nothing() {
    let ctx = setup_with_limit("history-off", 0);
    let (_, a) = ctx.user("a@x.io", "editor").await;
    let id = ctx.sqlite_connection(&a).await;
    let (_, _, text) = ctx.raw(Method::POST, "/api/v1/query", &a, Some(json!({ "connectionId": id, "sql": "SELECT 1" }))).await;
    assert_eq!(sse(&text).last().unwrap().0, "done");
    let (_, body) = ctx
        .call(Method::POST, "/api/v1/history/import", &a, Some(json!({ "entries": [{ "sql": "SELECT 2", "executedAt": "2026-01-01T00:00:00Z" }] })))
        .await;
    assert_eq!(body, json!({ "imported": 0 }));
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(ctx.history(&a, "").await["entries"].as_array().unwrap().is_empty());
    ctx.finish().await;
}

#[tokio::test]
async fn imports_the_browser_history_once() {
    let ctx = super::setup("history-import");
    let (_, a) = ctx.user("a@x.io", "editor").await;
    let (_, b) = ctx.user("b@x.io", "editor").await;
    let mine = ctx.sqlite_connection(&a).await;
    let (status, body) = ctx
        .call(Method::POST, "/api/v1/connections", &b, Some(json!({ "name": "B only", "driver": "sqlite", "filePath": ctx.db_file("b.db") })))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let theirs = body["connection"]["id"].as_str().unwrap().to_string();

    let entries = json!({ "entries": [
        { "sql": "SELECT 1", "connectionId": mine, "executedAt": "2026-01-02T10:00:00.000Z", "durationMs": 12 },
        { "sql": "SELECT 2", "connectionId": theirs, "executedAt": "2026-01-01T10:00:00.000Z" },
        { "sql": "  ", "executedAt": "2026-01-01T09:00:00.000Z" },
    ] });
    let (status, body) = ctx.call(Method::POST, "/api/v1/history/import", &a, Some(entries.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "imported": 2 }));
    let list = ctx.history(&a, "").await;
    let got = list["entries"].as_array().unwrap();
    assert_eq!(sqls(got), ["SELECT 1", "SELECT 2"]);
    assert_eq!(got[0]["connectionId"], mine.as_str());
    assert_eq!(got[0]["connectionName"], "Local");
    assert_eq!(got[0]["durationMs"], 12);
    assert_eq!(got[0]["source"], "import");
    // Not accessible to A: no link, no name.
    assert!(got[1]["connectionId"].is_null() && got[1]["connectionName"].is_null());

    // Twice: nothing new.
    let (_, body) = ctx.call(Method::POST, "/api/v1/history/import", &a, Some(entries)).await;
    assert_eq!(body, json!({ "imported": 0 }));

    let too_many: Vec<Value> =
        (0..=history::MAX_IMPORT).map(|i| json!({ "sql": format!("SELECT {i}"), "executedAt": "2026-01-01T00:00:00Z" })).collect();
    for bad in [json!({ "entries": too_many }), json!({ "entries": [{ "sql": "SELECT 1", "executedAt": "yesterday" }] }), json!({})] {
        let (status, _) = ctx.call(Method::POST, "/api/v1/history/import", &a, Some(bad)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    assert!(ctx.history(&b, "").await["entries"].as_array().unwrap().is_empty());
    ctx.pools.lock().unwrap().push(theirs);
    ctx.finish().await;
}
