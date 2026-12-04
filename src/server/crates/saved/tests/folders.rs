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

const CONN: &str = "11111111-2222-4333-8444-555555555555";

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
    async fn user(&self, id: &str) -> String {
        let id2 = id.to_string();
        self.db
            .call(move |c| {
                c.execute(
                    "INSERT INTO users (id, email, name, role) VALUES (?, ?, ?, 'editor')",
                    params![id2.as_str(), format!("{id2}@example.com"), id2.as_str()],
                )
            })
            .await
            .unwrap();
        jwt::sign(&Config::for_tests().jwt_secret, id, &format!("{id}@example.com"), Utc::now())
    }

    async fn call(&self, method: Method, uri: &str, token: &str, body: Option<Value>) -> (StatusCode, Value) {
        let req = Request::builder().method(method).uri(uri).header(header::AUTHORIZATION, format!("Bearer {token}"));
        let req = match body {
            Some(body) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(body.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn folder(&self, token: &str, body: Value) -> Value {
        let (status, body) = self.call(Method::POST, "/api/v1/connection-folders", token, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["folder"].clone()
    }
}

#[tokio::test]
async fn files_connections_in_personal_folders() {
    let ctx = setup();
    let alice = ctx.user("u-alice").await;
    let bob = ctx.user("u-bob").await;
    ctx.db
        .call(|c| c.execute("INSERT INTO connections (id, name, driver, created_by) VALUES (?, 'C', 'sqlite', 'u-alice')", params![CONN]))
        .await
        .unwrap();

    let prod = ctx.folder(&alice, json!({ "name": " Prod ", "color": "red", "icon": "server" })).await;
    assert_eq!(prod["name"], "Prod");
    assert_eq!(prod["color"], "red");
    assert_eq!(prod["sortOrder"], 0);
    let eu = ctx.folder(&alice, json!({ "name": "EU", "parentId": prod["id"] })).await;
    assert_eq!(eu["parentId"], prod["id"]);

    let (status, _) = ctx.call(Method::POST, "/api/v1/connection-folders", &alice, Some(json!({ "name": "X", "color": "plaid" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A folder can't go inside itself, nor inside one of its own.
    let uri = format!("/api/v1/connection-folders/{}", prod["id"].as_str().unwrap());
    let (status, _) = ctx.call(Method::PATCH, &uri, &alice, Some(json!({ "parentId": eu["id"] }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = ctx.call(Method::PATCH, &uri, &alice, Some(json!({ "icon": "emoji:🚀", "color": null }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["folder"]["icon"], "emoji:🚀");
    assert_eq!(body["folder"]["color"], Value::Null);

    let place = format!("/api/v1/connection-folders/items/{CONN}");
    let (status, _) = ctx.call(Method::PUT, &place, &alice, Some(json!({ "folderId": eu["id"] }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    // Someone else's folder is not found.
    let (status, _) = ctx.call(Method::PUT, &place, &bob, Some(json!({ "folderId": eu["id"] }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, list) = ctx.call(Method::GET, "/api/v1/connection-folders", &alice, None).await;
    assert_eq!(list["folders"].as_array().unwrap().len(), 2);
    assert_eq!(list["items"][CONN], eu["id"]);
    let (_, list) = ctx.call(Method::GET, "/api/v1/connection-folders", &bob, None).await;
    assert_eq!(list, json!({ "folders": [], "items": {} }));

    // Deleting a folder hands what it held to its parent.
    let (status, _) =
        ctx.call(Method::DELETE, &format!("/api/v1/connection-folders/{}", eu["id"].as_str().unwrap()), &alice, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, list) = ctx.call(Method::GET, "/api/v1/connection-folders", &alice, None).await;
    assert_eq!(list["items"][CONN], prod["id"]);
    let (status, _) = ctx.call(Method::DELETE, &uri, &alice, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, list) = ctx.call(Method::GET, "/api/v1/connection-folders", &alice, None).await;
    assert_eq!(list, json!({ "folders": [], "items": {} }));
}

#[tokio::test]
async fn shared_folders_file_connections_for_everyone() {
    const OTHER: &str = "11111111-2222-4333-8444-666666666666";
    let ctx = setup();
    let admin = ctx.user("u-admin").await;
    let bob = ctx.user("u-bob").await;
    ctx.db
        .call(|c| {
            c.execute("INSERT INTO user_groups (user_id, group_id) VALUES ('u-admin', 'grp-admin')", &[])?;
            c.execute("INSERT INTO connections (id, name, driver, created_by) VALUES (?, 'C', 'sqlite', 'u-admin')", params![CONN])?;
            c.execute("INSERT INTO connections (id, name, driver, created_by) VALUES (?, 'D', 'sqlite', 'u-admin')", params![OTHER])?;
            c.execute("INSERT INTO connection_users (connection_id, user_id) VALUES (?, 'u-bob')", params![CONN])
        })
        .await
        .unwrap();

    let (status, _) = ctx.call(Method::POST, "/api/v1/connection-folders", &bob, Some(json!({ "name": "T", "shared": true }))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let team = ctx.folder(&admin, json!({ "name": "Team", "shared": true })).await;
    assert_eq!(team["shared"], true);
    // A sub-folder is of its parent's kind.
    let prod = ctx.folder(&admin, json!({ "name": "Prod", "parentId": team["id"] })).await;
    assert_eq!(prod["shared"], true);
    ctx.folder(&admin, json!({ "name": "Empty", "shared": true })).await;
    let place = |conn: &str| format!("/api/v1/connection-folders/items/{conn}");
    assert_eq!(ctx.call(Method::PUT, &place(CONN), &admin, Some(json!({ "folderId": prod["id"] }))).await.0, StatusCode::NO_CONTENT);
    assert_eq!(ctx.call(Method::PUT, &place(OTHER), &admin, Some(json!({ "folderId": team["id"] }))).await.0, StatusCode::NO_CONTENT);

    // Bob sees the shared folders leading to a connection of his, not the others.
    let (_, list) = ctx.call(Method::GET, "/api/v1/connection-folders", &bob, None).await;
    let names: Vec<&str> = list["folders"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Prod", "Team"]);
    assert_eq!(list["items"], json!({ CONN: prod["id"] }));
    let (_, list) = ctx.call(Method::GET, "/api/v1/connection-folders", &admin, None).await;
    assert_eq!(list["folders"].as_array().unwrap().len(), 3);

    // He can't change them, but his own filing wins for him.
    let uri = format!("/api/v1/connection-folders/{}", prod["id"].as_str().unwrap());
    assert_eq!(ctx.call(Method::PATCH, &uri, &bob, Some(json!({ "name": "X" }))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(ctx.call(Method::DELETE, &uri, &bob, None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(ctx.call(Method::PUT, &place(CONN), &bob, Some(json!({ "folderId": team["id"] }))).await.0, StatusCode::FORBIDDEN);
    let mine = ctx.folder(&bob, json!({ "name": "Mine" })).await;
    let (status, _) = ctx.call(Method::PATCH, &format!("/api/v1/connection-folders/{}", mine["id"].as_str().unwrap()), &bob, Some(json!({ "parentId": team["id"] }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(ctx.call(Method::PUT, &place(CONN), &bob, Some(json!({ "folderId": mine["id"] }))).await.0, StatusCode::NO_CONTENT);
    let (_, list) = ctx.call(Method::GET, "/api/v1/connection-folders", &bob, None).await;
    assert_eq!(list["items"][CONN], mine["id"]);
    let (_, list) = ctx.call(Method::GET, "/api/v1/connection-folders", &admin, None).await;
    assert_eq!(list["items"][CONN], prod["id"]);

    // Deleting a shared folder hands its connections to its parent; null takes them out.
    assert_eq!(ctx.call(Method::DELETE, &uri, &admin, None).await.0, StatusCode::NO_CONTENT);
    let (_, list) = ctx.call(Method::GET, "/api/v1/connection-folders", &admin, None).await;
    assert_eq!(list["items"][CONN], team["id"]);
    assert_eq!(ctx.call(Method::PUT, &place(CONN), &admin, Some(json!({ "folderId": null }))).await.0, StatusCode::NO_CONTENT);
    let (_, list) = ctx.call(Method::GET, "/api/v1/connection-folders", &admin, None).await;
    assert_eq!(list["items"], json!({ OTHER: team["id"] }));
}
