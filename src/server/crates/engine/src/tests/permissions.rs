//! Group permissions on a shared SQLite connection: grants, column rules, row
//! policies and what restricted users are refused.

use axum::http::{Method, StatusCode};
use dblumi_base::params;
use serde_json::{json, Value};

use super::{setup, sse, Ctx};

async fn sql(ctx: &Ctx, statements: &'static str) {
    ctx.state.db.call(move |c| c.batch(statements)).await.unwrap();
}

/// `(rows, error)` of `POST /query`.
async fn query(ctx: &Ctx, token: &str, id: &str, sql: &str) -> (Vec<Value>, Option<String>) {
    let (status, _, text) =
        ctx.raw(Method::POST, "/api/v1/query", token, Some(json!({ "connectionId": id, "sql": sql, "force": true }))).await;
    if status != StatusCode::OK {
        return (vec![], Some(format!("{status} {text}")));
    }
    let mut rows = Vec::new();
    for (event, data) in sse(&text) {
        match event.as_str() {
            "rows" => rows.extend(data.as_array().unwrap().iter().cloned()),
            "error" => return (rows, Some(data.to_string())),
            _ => {}
        }
    }
    (rows, None)
}

fn denied(r: (Vec<Value>, Option<String>)) -> String {
    let e = r.1.unwrap_or_else(|| panic!("allowed: {:?}", r.0));
    assert!(e.contains("droit") || e.contains("refus") || e.contains("non autoris"), "{e}");
    e
}

async fn table_names(ctx: &Ctx, token: &str, id: &str) -> Value {
    let (status, body) = ctx.call(Method::GET, &format!("/api/v1/connections/{id}/schema"), token, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["tables"].as_array().unwrap().iter().map(|t| t["name"].clone()).collect()
}

#[tokio::test]
async fn group_grants_column_rules_and_row_policies() {
    let ctx = setup("perms");
    let (_, alice) = ctx.user("alice@x.io", "editor").await;
    let (bob, b) = ctx.user("bob@x.io", "viewer").await;
    let (_, root) = ctx.user("root@x.io", "admin").await;
    let id = ctx.sqlite_connection(&alice).await;
    {
        let conn = sqlite::open(ctx.db_file("data.db")).unwrap();
        conn.execute(
            "CREATE TABLE people (id INTEGER PRIMARY KEY, name TEXT, salary REAL, region TEXT);
             INSERT INTO people (name, salary, region) VALUES ('Ann', 10, 'north'), ('Ben', 20, 'south'), ('Cid', 30, 'north');",
        )
        .unwrap();
    }
    let (cid, uid) = (id.clone(), bob.clone());
    ctx.state
        .db
        .call(move |c| {
            c.batch("INSERT INTO groups (id, name, kind, created_at, updated_at) VALUES ('g1', 'Sales', 'custom', '', ''), ('g2', 'HR', 'custom', '', '')")?;
            c.execute("INSERT INTO user_groups (user_id, group_id) VALUES (?, 'g1')", params![uid.as_str()])?;
            c.execute("INSERT INTO user_attributes (user_id, key, value) VALUES (?, 'region', 'north')", params![uid.as_str()])?;
            c.execute(
                "INSERT INTO data_permissions (id, group_id, connection_id, access, updated_at) VALUES ('d1', 'g1', ?, 'read', '')",
                params![cid.as_str()],
            )
        })
        .await
        .unwrap();

    // Connection-wide read: reads pass unchanged, writes and DDL are refused.
    let (status, _) = ctx.call(Method::GET, &format!("/api/v1/connections/{id}"), &b, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(query(&ctx, &b, &id, "SELECT count(*) AS n FROM items").await.0, [json!({ "n": 3 })]);
    denied(query(&ctx, &b, &id, "DELETE FROM items").await);
    denied(query(&ctx, &b, &id, "DROP TABLE items").await);
    denied(query(&ctx, &b, &id, "SELECT 1; DELETE FROM items").await);
    denied(query(&ctx, &b, &id, "SELEC garbage").await);
    denied(query(&ctx, &b, &id, "SELECT * FROM ghost").await);
    denied(query(&ctx, &b, &id, "WITH items AS (SELECT * FROM people) SELECT * FROM items").await);
    // The connection is shared: an administrator has full access.
    assert_eq!(query(&ctx, &root, &id, "SELECT count(*) AS n FROM items").await.0, [json!({ "n": 3 })]);

    // The most specific grant wins within a group.
    let cid = id.clone();
    let names = ["cheap", "items", "people"];
    assert_eq!(table_names(&ctx, &b, &id).await, json!(names));
    ctx.state
        .db
        .call(move |c| {
            c.execute(
                "INSERT INTO data_permissions (id, group_id, connection_id, table_name, access, updated_at) VALUES ('d2', 'g1', ?, 'items', 'none', '')",
                params![cid.as_str()],
            )?;
            c.execute(
                "INSERT INTO data_permissions (id, group_id, connection_id, table_name, access, updated_at) VALUES ('d3', 'g1', ?, 'people', 'restricted', '')",
                params![cid.as_str()],
            )?;
            c.execute(
                "INSERT INTO column_permissions (id, group_id, connection_id, table_name, column_name, access, mask, updated_at) VALUES \
                 ('c1', 'g1', ?, 'people', 'salary', 'hidden', NULL, ''), ('c2', 'g1', ?, 'people', 'name', 'masked', 'substr(name, 1, 1) || ''***''', '')",
                params![cid.as_str(), cid.as_str()],
            )?;
            c.execute(
                "INSERT INTO row_policies (id, group_id, connection_id, table_name, match, conditions, updated_at) VALUES \
                 ('r1', 'g1', ?, 'people', 'all', '[{\"column\":\"region\",\"op\":\"eq\",\"values\":[\"{{user.region}}\"]}]', '')",
                params![cid.as_str()],
            )
        })
        .await
        .unwrap();
    let e = denied(query(&ctx, &b, &id, "SELECT * FROM items").await);
    assert!(e.contains("items"), "{e}");
    assert_eq!(table_names(&ctx, &b, &id).await, json!(["cheap", "people"]));
    let (status, body) = ctx.call(Method::GET, &format!("/api/v1/connections/{id}/tables/people/structure"), &b, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let columns: Vec<_> = body["structure"]["columns"].as_array().unwrap().iter().map(|c| c["name"].clone()).collect();
    assert_eq!(columns, ["id", "name", "region"], "hidden columns are not listed");

    // Hidden column omitted, masked one replaced, rows filtered by the user's attribute.
    let (rows, err) = query(&ctx, &b, &id, "SELECT * FROM people ORDER BY id").await;
    assert_eq!(err, None);
    assert_eq!(rows, [json!({ "id": 1, "name": "A***", "region": "north" }), json!({ "id": 3, "name": "C***", "region": "north" })]);
    let (rows, _) = query(&ctx, &b, &id, "SELECT count(*) AS n FROM people p WHERE p.region <> 'x'").await;
    assert_eq!(rows, [json!({ "n": 2 })]);
    // A hidden column does not exist for the user.
    assert!(query(&ctx, &b, &id, "SELECT salary FROM people").await.1.unwrap().contains("no such column: salary"));
    denied(query(&ctx, &b, &id, "UPDATE people SET region = 'south'").await);
    denied(query(&ctx, &b, &id, "SELECT upper(name) FROM people UNION SELECT name FROM items").await);

    // Across groups the most permissive wins: HR reads people in full.
    let (cid, uid) = (id.clone(), bob.clone());
    ctx.state
        .db
        .call(move |c| {
            c.execute("INSERT INTO user_groups (user_id, group_id) VALUES (?, 'g2')", params![uid.as_str()])?;
            c.execute(
                "INSERT INTO data_permissions (id, group_id, connection_id, table_name, access, updated_at) VALUES ('d4', 'g2', ?, 'people', 'read', '')",
                params![cid.as_str()],
            )
        })
        .await
        .unwrap();
    let (rows, _) = query(&ctx, &b, &id, "SELECT name, salary FROM people ORDER BY id").await;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1], json!({ "name": "Ben", "salary": 20 }));

    // A row policy cites an attribute the user lacks: no row.
    sql(&ctx, "DELETE FROM user_groups WHERE group_id = 'g2'; DELETE FROM user_attributes").await;
    assert_eq!(query(&ctx, &b, &id, "SELECT id FROM people").await.0, Vec::<Value>::new());

    // Owners are never restricted; connection-level none hides the connection.
    assert_eq!(query(&ctx, &alice, &id, "SELECT count(*) AS n FROM people").await.0, [json!({ "n": 3 })]);
    sql(&ctx, "UPDATE data_permissions SET access = 'none' WHERE id = 'd1'; DELETE FROM data_permissions WHERE id <> 'd1'").await;
    let (status, _) = ctx.call(Method::GET, &format!("/api/v1/connections/{id}"), &b, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    crate::release(&id);
    ctx.finish().await;
}

#[tokio::test]
async fn write_and_ddl_levels() {
    let ctx = setup("perms-levels");
    let (_, alice) = ctx.user("alice@x.io", "editor").await;
    let (bob, b) = ctx.user("bob@x.io", "viewer").await;
    let id = ctx.sqlite_connection(&alice).await;
    let (cid, uid) = (id.clone(), bob.clone());
    ctx.state
        .db
        .call(move |c| {
            c.batch("INSERT INTO groups (id, name, kind, created_at, updated_at) VALUES ('g1', 'Ops', 'custom', '', '')")?;
            c.execute("INSERT INTO user_groups (user_id, group_id) VALUES (?, 'g1')", params![uid.as_str()])?;
            c.execute(
                "INSERT INTO data_permissions (id, group_id, connection_id, table_name, access, updated_at) VALUES ('d1', 'g1', ?, 'items', 'write', '')",
                params![cid.as_str()],
            )
        })
        .await
        .unwrap();
    assert_eq!(query(&ctx, &b, &id, "UPDATE items SET price = 3 WHERE name = 'plum'").await.1, None);
    denied(query(&ctx, &b, &id, "ALTER TABLE items ADD COLUMN x INT").await);
    denied(query(&ctx, &b, &id, "SELECT * FROM cheap").await);

    // A connection-wide DDL grant without finer rules is unrestricted: no parsing.
    sql(&ctx, "UPDATE data_permissions SET table_name = '', access = 'ddl'").await;
    assert_eq!(query(&ctx, &b, &id, "SELECT 1; SELECT 2").await.1, None);
    assert_eq!(query(&ctx, &b, &id, "ALTER TABLE items ADD COLUMN x INT").await.1, None);
    crate::release(&id);
    ctx.finish().await;
}
