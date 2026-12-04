//! Table looks: set by the connection's managers, seen by its users.

use axum::http::{Method, StatusCode};
use serde_json::json;

use super::setup;

#[tokio::test]
async fn table_looks_are_shared_and_reset() {
    let ctx = setup("looks");
    let (_alice, a) = ctx.user("alice@x.io", "editor").await;
    let (bob_id, b) = ctx.user("bob@x.io", "editor").await;
    let id = ctx.sqlite_connection(&a).await;
    let uri = format!("/api/v1/connections/{id}/table-looks");

    let (status, body) = ctx.call(Method::PUT, &uri, &a, Some(json!({ "table": "items", "color": "amber", "icon": "lucide:star" }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = ctx.call(Method::GET, &uri, &a, None).await;
    assert_eq!(body["looks"], json!([{ "database": null, "table": "items", "color": "amber", "icon": "lucide:star" }]));

    // Not shared with Bob: he neither sees nor sets them.
    assert_eq!(ctx.call(Method::GET, &uri, &b, None).await.0, StatusCode::NOT_FOUND);
    let (status, _) = ctx.call(Method::PUT, &format!("/api/v1/connections/{id}/shares"), &a, Some(json!({ "groupIds": [], "userIds": [bob_id] }))).await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = ctx.call(Method::GET, &uri, &b, None).await;
    assert_eq!(body["looks"].as_array().unwrap().len(), 1);
    assert_eq!(ctx.call(Method::PUT, &uri, &b, Some(json!({ "table": "items", "color": null, "icon": null }))).await.0, StatusCode::NOT_FOUND);

    // A database's look has no table; one of the two is needed.
    let (status, body) = ctx.call(Method::PUT, &uri, &a, Some(json!({ "database": "main", "color": "sky", "icon": null }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(ctx.call(Method::PUT, &uri, &a, Some(json!({ "color": "sky" }))).await.0, StatusCode::BAD_REQUEST);
    let (_, body) = ctx.call(Method::GET, &uri, &a, None).await;
    assert_eq!(body["looks"][1], json!({ "database": "main", "table": "", "color": "sky", "icon": null }));
    ctx.call(Method::PUT, &uri, &a, Some(json!({ "database": "main", "table": null, "color": null, "icon": null }))).await;

    // Neither colour nor pictogram: back to the default look.
    ctx.call(Method::PUT, &uri, &a, Some(json!({ "database": null, "table": "items", "color": null, "icon": null }))).await;
    let (_, body) = ctx.call(Method::GET, &uri, &a, None).await;
    assert_eq!(body["looks"], json!([]));
    ctx.finish().await;
}