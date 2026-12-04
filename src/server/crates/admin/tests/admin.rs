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

struct App {
    router: Router,
    db: Db,
    secret: String,
}

fn app() -> App {
    let db = Db::open_test();
    let config = Config::for_tests();
    let secret = config.jwt_secret.clone();
    App { router: dblumi_admin::routes().with_state(AppState::new(config, db.clone())), db, secret }
}

impl App {
    /// Inserts a user and returns a token for them.
    async fn user(&self, id: &str, name: &str, role: &str, created_at: &str) -> String {
        let (i, n, r, c) = (id.to_string(), name.to_string(), role.to_string(), created_at.to_string());
        self.db
            .call(move |conn| {
                conn.execute(
                    "INSERT INTO users (id, email, name, role, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
                    params![i.as_str(), format!("{i}@example.com"), n, r.as_str(), c.as_str(), c.as_str()],
                )?;
                dblumi_base::decide::grant_legacy_role(conn, &i, &r)
            })
            .await
            .unwrap();
        jwt::sign(&self.secret, id, &format!("{id}@example.com"), Utc::now())
    }

    async fn sql_text(&self, sql: &'static str) -> String {
        self.db.call(move |c| c.query_opt(sql, &[], |s| s.read::<String, _>(0))).await.unwrap().unwrap()
    }

    async fn sql_count(&self, sql: &'static str) -> i64 {
        self.db.call(move |c| c.query_opt(sql, &[], |s| s.read::<i64, _>(0))).await.unwrap().unwrap()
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
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }
}

#[tokio::test]
async fn admin_routes_require_an_administrator() {
    let app = app();
    let viewer = app.user("v", "Viv", "viewer", "2026-01-01 00:00:00").await;

    let (status, body) = app.call(Method::GET, "/api/v1/admin/users", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["title"], "Authentication required");

    // The role check comes before body validation.
    let (status, body) = app.call(Method::POST, "/api/v1/admin/groups", Some(&viewer), Some(json!({}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, json!({ "type": "https://dblumi.dev/errors/403", "title": "Admin access required", "status": 403 }));
}

#[tokio::test]
async fn manages_users() {
    let app = app();
    let admin = app.user("a", "Ada", "admin", "2026-01-01 00:00:00").await;
    app.user("b", "Bob", "viewer", "2025-01-01 00:00:00").await;

    let (status, body) = app.call(Method::GET, "/api/v1/admin/users", Some(&admin), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["users"][0],
        json!({
            "id": "b", "email": "b@example.com", "name": "Bob", "isAdmin": false, "avatarUrl": null,
            "language": "fr", "createdAt": "2025-01-01 00:00:00", "updatedAt": "2025-01-01 00:00:00",
        })
    );
    assert_eq!(body["users"][1]["id"], "a");
    assert_eq!(body["users"][1]["isAdmin"], true);

    let (status, body) = app
        .call(Method::PATCH, "/api/v1/admin/users/b", Some(&admin), Some(json!({ "role": "admin", "name": "Robert" })))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["user"]["isAdmin"], false, "the former role field is ignored");
    assert_eq!(body["user"]["name"], "Robert");
    assert_eq!(body["user"]["email"], "b@example.com");
    assert!(body["user"]["updatedAt"].as_str().unwrap().ends_with('Z'));

    let (status, body) = app
        .call(Method::PATCH, "/api/v1/admin/users/b", Some(&admin), Some(json!({ "name": "", "email": "x" })))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["issues"].as_array().unwrap().len(), 2);

    let (status, body) = app.call(Method::PATCH, "/api/v1/admin/users/zzz", Some(&admin), Some(json!({}))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({ "type": "error", "message": "Utilisateur introuvable." }));

    let (status, body) = app.call(Method::DELETE, "/api/v1/admin/users/a", Some(&admin), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], "Vous ne pouvez pas supprimer votre propre compte.");

    let (status, _) = app.call(Method::DELETE, "/api/v1/admin/users/zzz", Some(&admin), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Memberships go with the user (ON DELETE CASCADE).
    let (_, group) = app.call(Method::POST, "/api/v1/admin/groups", Some(&admin), Some(json!({ "name": "G" }))).await;
    let gid = group["group"]["id"].as_str().unwrap().to_string();
    app.call(Method::POST, &format!("/api/v1/admin/groups/{gid}/members"), Some(&admin), Some(json!({ "userIds": ["b"] })))
        .await;
    assert_eq!(app.sql_count("SELECT count(*) FROM user_groups WHERE group_id <> 'grp-admin'").await, 1);
    let (status, body) = app.call(Method::DELETE, "/api/v1/admin/users/b", Some(&admin), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(body, Value::Null);
    assert_eq!(app.sql_count("SELECT count(*) FROM users").await, 1);
    assert_eq!(app.sql_count("SELECT count(*) FROM user_groups WHERE group_id <> 'grp-admin'").await, 0);
}

#[tokio::test]
async fn demoted_admin_loses_access_immediately() {
    let app = app();
    let admin = app.user("a", "Ada", "admin", "2026-01-01 00:00:00").await;
    let other = app.user("z", "Zoe", "admin", "2026-01-01 00:00:00").await;
    let viewer = app.user("v", "Viv", "viewer", "2026-01-01 00:00:00").await;
    let admins = "/api/v1/admin/groups/grp-admin/members";

    // System groups cannot be deleted, "all" has implicit members.
    let (status, _) = app.call(Method::DELETE, "/api/v1/admin/groups/grp-admin", Some(&admin), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) =
        app.call(Method::POST, "/api/v1/admin/groups/grp-all/members", Some(&admin), Some(json!({ "userIds": ["v"] }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, body) = app.call(Method::GET, "/api/v1/admin/groups/grp-all/members", Some(&admin), None).await;
    assert_eq!(body["members"].as_array().unwrap().len(), 3);

    // A user manager who is not an administrator cannot promote anyone.
    app.call(Method::POST, "/api/v1/admin/groups", Some(&admin), Some(json!({ "name": "Ops" }))).await;
    let ops: String = app.sql_text("SELECT id FROM groups WHERE name = 'Ops'").await;
    app.call(Method::PUT, "/api/v1/permissions/admin", Some(&admin), Some(json!({ "group": ops, "right": "manage_users", "on": true })))
        .await;
    app.call(Method::POST, &format!("/api/v1/admin/groups/{ops}/members"), Some(&admin), Some(json!({ "userIds": ["v"] }))).await;
    let (status, _) = app.call(Method::GET, "/api/v1/admin/users", Some(&viewer), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = app.call(Method::POST, admins, Some(&viewer), Some(json!({ "userIds": ["v"] }))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, _) = app.call(Method::DELETE, "/api/v1/admin/users/a", Some(&viewer), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = app.call(Method::DELETE, &format!("{admins}/a"), Some(&admin), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = app.call(Method::GET, "/api/v1/admin/users", Some(&admin), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, body) = app.call(Method::DELETE, &format!("{admins}/z"), Some(&other), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], "Il doit rester au moins un administrateur.");
}

#[tokio::test]
async fn manages_groups_and_members() {
    let app = app();
    let admin = app.user("a", "Ada", "admin", "2026-01-01 00:00:00").await;
    app.user("b", "Bob", "viewer", "2026-01-01 00:00:00").await;

    let (status, body) = app.call(Method::POST, "/api/v1/admin/groups", Some(&admin), Some(json!({ "name": "" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["issues"][0]["message"], "String must contain at least 1 character(s)");

    let (status, body) =
        app.call(Method::POST, "/api/v1/admin/groups", Some(&admin), Some(json!({ "name": "Dev", "color": "#f00" }))).await;
    assert_eq!(status, StatusCode::CREATED);
    let group = &body["group"];
    let keys: Vec<_> = group.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["id", "name", "description", "color", "createdAt", "updatedAt", "kind"]);
    assert_eq!(group["kind"], "custom");
    assert_eq!(group["description"], Value::Null);
    assert_eq!(group["color"], "#f00");
    let gid = group["id"].as_str().unwrap().to_string();

    let members = format!("/api/v1/admin/groups/{gid}/members");
    let (status, body) = app.call(Method::POST, &members, Some(&admin), Some(json!({ "userIds": [] }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["issues"][0]["message"], "Array must contain at least 1 element(s)");

    // Unknown users are skipped, duplicates ignored.
    let (status, body) =
        app.call(Method::POST, &members, Some(&admin), Some(json!({ "userIds": ["b", "a", "ghost", "b"] }))).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body, json!({ "success": true }));

    let (_, body) = app.call(Method::GET, &members, Some(&admin), None).await;
    let names: Vec<_> = body["members"].as_array().unwrap().iter().map(|m| m["name"].clone()).collect();
    assert_eq!(names, ["Ada", "Bob"]);
    assert_eq!(
        body["members"][1],
        json!({ "id": "b", "email": "b@example.com", "name": "Bob", "avatarUrl": null })
    );

    let (_, body) = app.call(Method::GET, "/api/v1/admin/groups", Some(&admin), None).await;
    let kinds: Vec<_> = body["groups"].as_array().unwrap().iter().map(|g| g["kind"].clone()).collect();
    assert_eq!(kinds, ["admin", "all", "custom"]);
    assert_eq!(body["groups"][0]["memberCount"], 1);
    assert_eq!(body["groups"][1]["memberCount"], 2);
    assert_eq!(body["groups"][2]["memberCount"], 2);
    app.call(Method::POST, "/api/v1/admin/groups", Some(&admin), Some(json!({ "name": "Empty" }))).await;
    let (_, body) = app.call(Method::GET, "/api/v1/admin/groups", Some(&admin), None).await;
    assert_eq!(body["groups"][3]["memberCount"], 0);

    let (status, body) = app
        .call(Method::PATCH, &format!("/api/v1/admin/groups/{gid}"), Some(&admin), Some(json!({ "description": "d" })))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["group"]["description"], "d");
    assert_eq!(body["group"]["name"], "Dev");

    let (status, body) = app.call(Method::GET, "/api/v1/admin/groups/nope/members", Some(&admin), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], "Groupe introuvable.");

    let (status, _) = app.call(Method::DELETE, &format!("{members}/b"), Some(&admin), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = app.call(Method::DELETE, &format!("{members}/b"), Some(&admin), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], "Membre introuvable dans ce groupe.");

    let (status, _) = app.call(Method::DELETE, &format!("/api/v1/admin/groups/{gid}"), Some(&admin), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(app.sql_count("SELECT count(*) FROM user_groups WHERE group_id <> 'grp-admin'").await, 0);
    let (status, _) = app.call(Method::DELETE, &format!("/api/v1/admin/groups/{gid}"), Some(&admin), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn replaces_user_groups() {
    let app = app();
    let admin = app.user("a", "Ada", "admin", "2026-01-01 00:00:00").await;
    app.user("b", "Bob", "viewer", "2026-01-01 00:00:00").await;
    let mut ids = Vec::new();
    for name in ["One", "Two"] {
        let (_, body) = app.call(Method::POST, "/api/v1/admin/groups", Some(&admin), Some(json!({ "name": name }))).await;
        ids.push(body["group"]["id"].as_str().unwrap().to_string());
    }

    let (status, body) = app
        .call(Method::PUT, "/api/v1/admin/users/b/groups", Some(&admin), Some(json!({ "groupIds": [ids[0], ids[1], ids[0]] })))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "groupIds": [ids[0], ids[1], ids[0]] }));
    let (_, body) = app.call(Method::GET, "/api/v1/admin/users/b/groups", Some(&admin), None).await;
    assert_eq!(body["groups"].as_array().unwrap().len(), 2);
    assert_eq!(body["groups"][0].as_object().unwrap().keys().collect::<Vec<_>>(), ["id", "name", "color", "kind"]);

    let (_, body) =
        app.call(Method::PUT, "/api/v1/admin/users/b/groups", Some(&admin), Some(json!({ "groupIds": [ids[1]] }))).await;
    assert_eq!(body["groupIds"], json!([ids[1]]));
    let (_, body) = app.call(Method::GET, "/api/v1/admin/users/b/groups", Some(&admin), None).await;
    assert_eq!(body["groups"], json!([{ "id": ids[1], "name": "Two", "color": null, "kind": "custom" }]));

    // An unknown group fails on its foreign key, after the memberships were cleared.
    let (status, _) =
        app.call(Method::PUT, "/api/v1/admin/users/b/groups", Some(&admin), Some(json!({ "groupIds": ["ghost"] }))).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(app.sql_count("SELECT count(*) FROM user_groups WHERE group_id <> 'grp-admin'").await, 0);
}

#[tokio::test]
async fn sharing_lists_groups_and_users() {
    let app = app();
    let admin = app.user("a", "Zed", "admin", "2026-01-01 00:00:00").await;
    let viewer = app.user("b", "Bob", "viewer", "2026-01-01 00:00:00").await;
    let mut ids = Vec::new();
    for name in ["One", "Two"] {
        let (_, body) = app.call(Method::POST, "/api/v1/admin/groups", Some(&admin), Some(json!({ "name": name }))).await;
        ids.push(body["group"]["id"].as_str().unwrap().to_string());
    }
    app.call(Method::PUT, "/api/v1/admin/users/b/groups", Some(&admin), Some(json!({ "groupIds": [ids[1]] }))).await;

    let (status, _) = app.call(Method::GET, "/api/v1/sharing/groups", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (_, body) = app.call(Method::GET, "/api/v1/sharing/groups", Some(&admin), None).await;
    assert_eq!(body["groups"].as_array().unwrap().len(), 3, "every group but the administrators");
    let (status, body) = app.call(Method::GET, "/api/v1/sharing/groups", Some(&viewer), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "groups": [{ "id": "grp-all", "name": "Tous", "color": null }, { "id": ids[1], "name": "Two", "color": null }] })
    );

    let (_, body) = app.call(Method::GET, "/api/v1/sharing/users", Some(&viewer), None).await;
    assert_eq!(
        body,
        json!({ "users": [
            { "id": "b", "name": "Bob", "email": "b@example.com" },
            { "id": "a", "name": "Zed", "email": "a@example.com" },
        ] })
    );
}

#[tokio::test]
async fn permissions_api() {
    let app = app();
    let admin = app.user("a", "Ada", "admin", "2026-01-01 00:00:00").await;
    let owner = app.user("o", "Oli", "viewer", "2026-01-01 00:00:00").await;
    let viewer = app.user("v", "Viv", "viewer", "2026-01-01 00:00:00").await;
    app.db
        .call(|c| {
            c.batch(
                "INSERT INTO connections (id, name, driver, created_by) VALUES ('c1', 'Shop', 'sqlite', 'o'), ('m1', 'Cache', 'redis', 'o');
                 INSERT INTO groups (id, name, kind, created_at, updated_at) VALUES ('ops', 'Ops', 'custom', '', '');",
            )
        })
        .await
        .unwrap();
    let put = |path: &'static str, token: String, body: Value| {
        let app = &app;
        async move { app.call(Method::PUT, &format!("/api/v1/permissions/{path}"), Some(&token), Some(body)).await }
    };

    // Only who may grant on the connection: its owner, here.
    let grant = json!({ "group": "ops", "connection": "c1", "access": "read" });
    let (status, _) = put("data", viewer.clone(), grant.clone()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = put("data", owner.clone(), grant).await;
    assert_eq!((status, body), (StatusCode::OK, json!({ "success": true })));
    let (status, body) =
        put("data", owner.clone(), json!({ "group": "ops", "connection": "c1", "table": "people", "access": "restricted" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = put("data", owner.clone(), json!({ "group": "ops", "connection": "c1", "access": "all" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = put("data", owner.clone(), json!({ "group": "grp-admin", "connection": "c1", "access": "none" })).await;
    assert_eq!((status, body["title"].clone()), (StatusCode::BAD_REQUEST, json!("Les administrateurs ont déjà tous les droits.")));
    let (status, _) = put("data", owner.clone(), json!({ "group": "ops", "connection": "m1", "table": "t", "access": "read" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "finer grants on a non-SQL connection");

    let (status, body) = put(
        "column",
        owner.clone(),
        json!({ "group": "ops", "connection": "c1", "table": "people", "column": "name", "access": "masked", "mask": "substr(name, 1, 1)" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = put(
        "column",
        owner.clone(),
        json!({ "group": "ops", "connection": "c1", "table": "people", "column": "name", "access": "masked", "mask": "1; DROP TABLE x" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let rule = json!({ "group": "ops", "connection": "c1", "table": "people", "match": "any",
        "conditions": [{ "column": "region", "op": "in", "values": ["{{user.region}}", "all"] }, { "column": "x", "op": "empty" }] });
    let (status, body) = put("rows", owner.clone(), rule).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let policy = body["policy"]["id"].as_str().unwrap().to_string();
    assert_eq!(body["policy"]["conditions"][1], json!({ "column": "x", "op": "empty", "values": [] }));
    let (status, _) = put("rows", owner.clone(), json!({ "group": "ops", "connection": "c1", "table": "t", "conditions": [{ "column": "x", "op": "like", "values": ["a"] }] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // The matrix, seen by the owner.
    let (status, body) = app.call(Method::GET, "/api/v1/permissions", Some(&owner), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["connections"], json!([{ "id": "m1", "name": "Cache", "driver": "redis", "isSql": false }, { "id": "c1", "name": "Shop", "driver": "sqlite", "isSql": true }]));
    assert_eq!(
        body["data"],
        json!([
            { "group": "ops", "connection": "c1", "database": null, "schema": null, "table": null, "access": "read" },
            { "group": "ops", "connection": "c1", "database": null, "schema": null, "table": "people", "access": "restricted" },
        ])
    );
    assert_eq!(body["columns"][0]["mask"], "substr(name, 1, 1)");
    assert_eq!(body["rows"][0]["id"], policy.as_str());
    assert_eq!(body["rights"], json!([]), "admin rights are for permission managers");
    assert_eq!(body["accessLevels"], json!(["none", "restricted", "read", "write", "ddl"]));
    let (_, body) = app.call(Method::GET, "/api/v1/permissions", Some(&viewer), None).await;
    assert_eq!(body["connections"], json!([]));
    // Administrators see the shared connections only.
    let (_, body) = app.call(Method::GET, "/api/v1/permissions", Some(&admin), None).await;
    assert_eq!(body["connections"].as_array().unwrap().len(), 1);
    assert_eq!(body["rights"], json!([{ "group": "grp-all", "right": "create_connections" }]));

    // inherit removes a grant; none on the whole connection clears the finer rules.
    put("data", owner.clone(), json!({ "group": "ops", "connection": "c1", "table": "people", "access": "inherit" })).await;
    assert_eq!(app.sql_count("SELECT count(*) FROM data_permissions").await, 1);
    let (status, _) = app.call(Method::DELETE, &format!("/api/v1/permissions/rows/{policy}"), Some(&viewer), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    put("data", owner.clone(), json!({ "group": "ops", "connection": "c1", "access": "none" })).await;
    assert_eq!(app.sql_count("SELECT count(*) FROM column_permissions").await, 0);
    assert_eq!(app.sql_count("SELECT count(*) FROM row_policies").await, 0);

    // Admin rights.
    let right = json!({ "group": "ops", "right": "manage_permissions", "on": true });
    let (status, _) = put("admin", owner.clone(), right.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = put("admin", admin.clone(), json!({ "group": "ops", "right": "root", "on": true })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = put("admin", admin.clone(), json!({ "group": "grp-admin", "right": "manage_users", "on": false })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = put("admin", admin.clone(), right).await;
    assert_eq!(status, StatusCode::OK);
    app.call(Method::POST, "/api/v1/admin/groups/ops/members", Some(&admin), Some(json!({ "userIds": ["v"] }))).await;
    // A permission manager may not hand out what makes an administrator.
    let (status, _) = put("admin", viewer.clone(), json!({ "group": "ops", "right": "manage_users", "on": true })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = put("admin", viewer.clone(), json!({ "group": "ops", "right": "generate_data", "on": true })).await;
    assert_eq!(status, StatusCode::OK);

    // User attributes for row policies.
    let uri = "/api/v1/admin/users/v/attributes";
    let (status, _) = app.call(Method::PUT, uri, Some(&admin), Some(json!({ "attributes": { "email": "x" } }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = app.call(Method::PUT, uri, Some(&admin), Some(json!({ "attributes": { "region": "north", "level": 3 } }))).await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = app.call(Method::GET, uri, Some(&admin), None).await;
    assert_eq!(
        body["attributes"],
        json!([{ "key": "level", "value": "3", "source": "manual" }, { "key": "region", "value": "north", "source": "manual" }])
    );
    let (status, _) = app.call(Method::GET, uri, Some(&owner), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
