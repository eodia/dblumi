use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use chrono::Utc;
use dblumi_base::{config::Config, db::Db, jwt, params, AppState};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

const MISSING: &str = "6f9619ff-8b86-d011-b42d-00c04fc964ff";

struct Ctx {
    app: Router,
    db: Db,
}

fn setup() -> Ctx {
    let db = Db::open_test();
    let app = dblumi_saved::routes().with_state(AppState::new(Config::for_tests(), db.clone()));
    Ctx { app, db }
}

impl Ctx {
    /// A user and a token for them.
    async fn user(&self, id: &str, name: &str) -> String {
        let (id2, name2) = (id.to_string(), name.to_string());
        self.db
            .call(move |c| {
                c.execute(
                    "INSERT INTO users (id, email, name, role) VALUES (?, ?, ?, 'editor')",
                    params![id2.as_str(), format!("{id2}@example.com"), name2],
                )
            })
            .await
            .unwrap();
        jwt::sign(&Config::for_tests().jwt_secret, id, &format!("{id}@example.com"), "editor", Utc::now())
    }

    async fn sql(&self, sql: &'static str, values: Vec<dblumi_base::db::Value>) {
        self.db.call(move |c| c.execute(sql, &values)).await.unwrap();
    }

    async fn call(&self, method: Method, uri: &str, token: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(token) = token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let req = match body {
            Some(body) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(body.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let json = serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into()));
        (status, json)
    }

    async fn create(&self, token: &str, body: Value) -> Value {
        let (status, body) = self.call(Method::POST, "/api/v1/saved-queries", Some(token), Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["savedQuery"].clone()
    }
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

/// Versions and messages are ordered by their millisecond timestamps.
async fn tick() {
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
}

#[tokio::test]
async fn crud_and_listing() {
    let ctx = setup();
    let alice = ctx.user("u-alice", "Alice").await;

    let (status, _) = ctx.call(Method::GET, "/api/v1/saved-queries", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let created = ctx.create(&alice, json!({ "name": "Q1", "sql": "select 1", "folder": null, "sortOrder": 2 })).await;
    assert_eq!(keys(&created), ["id", "name", "sql", "sortOrder", "createdBy", "createdAt", "updatedAt"]);
    assert_eq!(created["sortOrder"], 2);
    assert_eq!(created["createdBy"], "u-alice");
    assert_eq!(created["createdAt"], created["updatedAt"]);
    let id = created["id"].as_str().unwrap().to_string();

    let second = ctx.create(&alice, json!({ "name": "Q2", "sql": "select 2", "description": "d", "folder": "F", "sortOrder": 1 })).await;
    assert_eq!(keys(&second), ["id", "name", "sql", "description", "folder", "sortOrder", "createdBy", "createdAt", "updatedAt"]);

    let (status, list) = ctx.call(Method::GET, "/api/v1/saved-queries", Some(&alice), None).await;
    assert_eq!(status, StatusCode::OK);
    let list = list["savedQueries"].as_array().unwrap();
    assert_eq!(list.iter().map(|q| q["name"].as_str().unwrap()).collect::<Vec<_>>(), ["Q2", "Q1"]);
    assert_eq!(list[1]["collaborative"], false);
    assert!(list[1].get("shared").is_none());

    let (status, got) = ctx.call(Method::GET, &format!("/api/v1/saved-queries/{id}"), Some(&alice), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(got["savedQuery"], created);

    let (status, updated) = ctx
        .call(Method::PUT, &format!("/api/v1/saved-queries/{id}"), Some(&alice), Some(json!({ "name": "Q1b", "sortOrder": null })))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["savedQuery"]["name"], "Q1b");
    assert!(updated["savedQuery"].get("sortOrder").is_none());

    let (status, _) = ctx
        .call(
            Method::PATCH,
            "/api/v1/saved-queries/reorder",
            Some(&alice),
            Some(json!({ "items": [{ "id": id, "sortOrder": 7 }] })),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, got) = ctx.call(Method::GET, &format!("/api/v1/saved-queries/{id}"), Some(&alice), None).await;
    assert_eq!(got["savedQuery"]["sortOrder"], 7);

    // `/reorder` with another method is the `/:id` route.
    let (status, body) = ctx.call(Method::GET, "/api/v1/saved-queries/reorder", Some(&alice), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({ "type": "https://dblumi.dev/errors/404", "title": "Requête sauvegardée introuvable.", "status": 404 }));
    let (status, body) = ctx.call(Method::POST, &format!("/api/v1/saved-queries/{id}"), Some(&alice), None).await;
    assert_eq!((status, body), (StatusCode::NOT_FOUND, json!("404 Not Found")));
    let (status, _) = ctx.call(Method::POST, &format!("/api/v1/saved-queries/{id}"), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = ctx.call(Method::DELETE, &format!("/api/v1/saved-queries/{id}"), Some(&alice), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = ctx.call(Method::DELETE, &format!("/api/v1/saved-queries/{id}"), Some(&alice), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn validation_errors_read_like_zod() {
    let ctx = setup();
    let alice = ctx.user("u-alice", "Alice").await;
    let (status, body) = ctx
        .call(Method::POST, "/api/v1/saved-queries", Some(&alice), Some(json!({ "name": "", "connectionId": "x", "sortOrder": 1.5 })))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({ "success": false, "error": { "issues": [
            { "code": "too_small", "minimum": 1, "type": "string", "inclusive": true, "exact": false,
              "message": "String must contain at least 1 character(s)", "path": ["name"] },
            { "code": "invalid_type", "expected": "string", "received": "undefined", "path": ["sql"], "message": "Required" },
            { "validation": "uuid", "code": "invalid_string", "message": "Invalid uuid", "path": ["connectionId"] },
            { "code": "invalid_type", "expected": "integer", "received": "float",
              "message": "Expected integer, received float", "path": ["sortOrder"] },
        ], "name": "ZodError" } })
    );

    let (status, body) = ctx.call(Method::PUT, &format!("/api/v1/saved-queries/{MISSING}/shares"), Some(&alice), Some(json!([]))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["error"]["issues"],
        json!([{ "code": "invalid_type", "expected": "object", "received": "array", "path": [], "message": "Expected object, received array" }])
    );

    // The body is checked before the query is looked for.
    let (status, body) =
        ctx.call(Method::PATCH, &format!("/api/v1/saved-queries/{MISSING}/versions/v1"), Some(&alice), Some(json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["issues"][0]["path"], json!(["label"]));
}

#[tokio::test]
async fn sharing_collaboration_and_versions() {
    let ctx = setup();
    let alice = ctx.user("u-alice", "Alice").await;
    let bob = ctx.user("u-bob", "Bob").await;
    let carol = ctx.user("u-carol", "Carol").await;
    let group = "11111111-1111-1111-1111-111111111111";
    ctx.sql("INSERT INTO groups (id, name, color) VALUES (?, 'Team', '#fff')", vec![group.into()]).await;
    ctx.sql("INSERT INTO user_groups (user_id, group_id) VALUES ('u-carol', ?)", vec![group.into()]).await;

    let q = ctx.create(&alice, json!({ "name": "Shared", "sql": "select 1" })).await;
    let id = q["id"].as_str().unwrap().to_string();

    let (status, body) = ctx
        .call(
            Method::PUT,
            &format!("/api/v1/saved-queries/{id}/shares"),
            Some(&alice),
            Some(json!({ "groupIds": [group], "userIds": [], "collabGroupIds": [group] })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "groupIds": [], "userIds": [], "collabGroupIds": [group], "collabUserIds": [] }));
    // User ids must be uuids in the body: Bob is shared with through SQL.
    ctx.sql("INSERT INTO query_users (query_id, user_id, collaborative) VALUES (?, 'u-bob', 0)", vec![id.as_str().into()]).await;

    let (_, shares) = ctx.call(Method::GET, &format!("/api/v1/saved-queries/{id}/shares"), Some(&alice), None).await;
    assert_eq!(
        shares,
        json!({
            "groups": [{ "id": group, "name": "Team", "color": "#fff", "collaborative": true }],
            "users": [{ "id": "u-bob", "name": "Bob", "email": "u-bob@example.com", "collaborative": false }],
        })
    );
    let (status, _) = ctx.call(Method::GET, &format!("/api/v1/saved-queries/{id}/shares"), Some(&bob), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, list) = ctx.call(Method::GET, "/api/v1/saved-queries", Some(&alice), None).await;
    assert_eq!(list["savedQueries"][0]["shared"], true);
    assert_eq!(list["savedQueries"][0]["collaborative"], true);
    let (_, list) = ctx.call(Method::GET, "/api/v1/saved-queries", Some(&bob), None).await;
    let shared = &list["savedQueries"][0];
    assert_eq!(
        keys(shared),
        ["id", "name", "sql", "shared", "isCollaborator", "createdBy", "createdByName", "createdAt", "updatedAt"]
    );
    assert_eq!((shared["isCollaborator"].clone(), shared["createdByName"].clone()), (json!(false), json!("Alice")));
    let (_, list) = ctx.call(Method::GET, "/api/v1/saved-queries", Some(&carol), None).await;
    assert_eq!(list["savedQueries"][0]["isCollaborator"], true);

    // A reader cannot edit; a collaborator (through a group) can, and the
    // previous SQL becomes a version.
    let uri = format!("/api/v1/saved-queries/{id}");
    let (status, _) = ctx.call(Method::PUT, &uri, Some(&bob), Some(json!({ "sql": "select 2" }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = ctx.call(Method::PUT, &uri, Some(&carol), Some(json!({ "sql": "select 2" }))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["savedQuery"]["shared"], true);
    assert_eq!(body["savedQuery"]["sql"], "select 2");
    tick().await;
    ctx.call(Method::PUT, &uri, Some(&alice), Some(json!({ "sql": "select 2", "name": "Same SQL" }))).await;
    ctx.call(Method::PUT, &uri, Some(&alice), Some(json!({ "sql": "select 3" }))).await;

    let (status, page) = ctx.call(Method::GET, &format!("{uri}/versions?limit=1"), Some(&alice), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["versions"].as_array().unwrap().len(), 1);
    let version = page["versions"][0].clone();
    assert_eq!(keys(&version), ["id", "queryId", "sql", "label", "editedBy", "createdAt"]);
    assert_eq!(version["sql"], "select 2");
    assert_eq!(version["editedBy"], json!({ "id": "u-alice", "name": "Alice" }));
    assert_eq!(page["nextCursor"], version["createdAt"]);

    let cursor = page["nextCursor"].as_str().unwrap();
    let (_, next) = ctx.call(Method::GET, &format!("{uri}/versions?cursor={cursor}&limit=5"), Some(&alice), None).await;
    assert_eq!(next["versions"].as_array().unwrap().len(), 1);
    assert_eq!(next["versions"][0]["sql"], "select 1");
    assert_eq!(next["versions"][0]["editedBy"]["name"], "Carol");
    assert_eq!(next["nextCursor"], Value::Null);
    let (status, _) = ctx.call(Method::GET, &format!("{uri}/versions?limit=abc"), Some(&alice), None).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let (status, _) = ctx.call(Method::GET, &format!("{uri}/versions"), Some(&carol), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let version_id = version["id"].as_str().unwrap();
    let (status, _) =
        ctx.call(Method::PATCH, &format!("{uri}/versions/{version_id}"), Some(&alice), Some(json!({ "label": "v2" }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, page) = ctx.call(Method::GET, &format!("{uri}/versions"), Some(&alice), None).await;
    assert_eq!(page["versions"][0]["label"], "v2");

    // Messages: owner and collaborators only, oldest first.
    for (n, (user, content)) in [("u-alice", "hello"), ("u-carol", "hi"), ("u-alice", "bye")].into_iter().enumerate() {
        ctx.sql(
            "INSERT INTO collab_messages (id, query_id, user_id, content, created_at) VALUES (?, ?, ?, ?, ?)",
            vec![format!("m{n}").into(), id.as_str().into(), user.into(), content.into(), format!("2026-01-01T00:00:0{n}.000Z").into()],
        )
        .await;
    }
    let (status, msgs) = ctx.call(Method::GET, &format!("{uri}/messages?limit=2"), Some(&carol), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(msgs["hasMore"], true);
    assert_eq!(
        msgs["messages"][0],
        json!({ "id": "m1", "userId": "u-carol", "userName": "Carol", "avatarUrl": null, "content": "hi", "createdAt": "2026-01-01T00:00:01.000Z" })
    );
    assert_eq!(msgs["messages"][1]["content"], "bye");
    let (_, msgs) = ctx.call(Method::GET, &format!("{uri}/messages?before=2026-01-01T00:00:01.000Z"), Some(&alice), None).await;
    assert_eq!((msgs["messages"].as_array().unwrap().len(), msgs["hasMore"].clone()), (1, json!(false)));
    let (status, _) = ctx.call(Method::GET, &format!("{uri}/messages"), Some(&bob), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
