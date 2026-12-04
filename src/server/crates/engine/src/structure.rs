//! `GET /api/v1/connections/{id}/tables/{table}/structure`: the detailed
//! structure (columns, primary key, indexes, foreign keys, triggers) the table
//! structure editor works on.

use axum::{
    extract::{Path, Query, State},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use dblumi_base::{auth::AuthUser, ApiError, AppState};
use dblumi_driver::DbDriver;
use serde_json::json;

use crate::exec::error_message;
use crate::problem;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/v1/connections/{id}/tables/{table}/structure", get(structure))
}

#[derive(serde::Deserialize, Default)]
struct StructureQuery {
    database: Option<String>,
    /// Defaults to the driver's own (pg `public`, mssql `dbo`, the Oracle user,
    /// the MySQL current database).
    schema: Option<String>,
}

const SUPPORTED: [DbDriver; 5] = [DbDriver::Postgresql, DbDriver::Mysql, DbDriver::Mssql, DbDriver::Oracle, DbDriver::Sqlite];

async fn structure(
    State(state): State<AppState>,
    user: AuthUser,
    Path((id, table)): Path<(String, String)>,
    Query(q): Query<StructureQuery>,
) -> Result<Response, ApiError> {
    let conn = match crate::exec::resolve_in(&state, &id, &user.id, q.database).await {
        Ok(c) => c,
        Err(_) => return Ok(problem(404, "Connexion introuvable.")),
    };
    let driver = conn.driver();
    if !SUPPORTED.contains(&driver) {
        return Ok(problem(501, &format!("Structure de table non supportée par {}.", driver.label())));
    }
    let schema = q.schema.filter(|s| !s.is_empty());
    let result = async {
        let pool = crate::exec::pool_of(&state, &conn).await?;
        let target = conn.target();
        pool.table_structure(schema.as_deref(), &table, target.as_deref()).await
    }
    .await;
    match result {
        Ok(s) => Ok(Json(json!({ "structure": s })).into_response()),
        Err(e) if e.code.as_deref() == Some("NOT_FOUND") => Ok(problem(404, &e.message)),
        Err(e) => Ok(problem(502, &error_message(&e, "Failed to read the table structure"))),
    }
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use chrono::Utc;
    use dblumi_base::{config::Config, db::Db, jwt, params, AppState};
    use http_body_util::BodyExt;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    #[tokio::test]
    async fn serves_the_sqlite_table_structure() {
        let db = Db::open_test();
        let dir = crate::tests::scratch_dir("structure");
        let mut config = Config::for_tests();
        config.database_path = dir.join("dblumi.db").to_string_lossy().to_string();
        config.sqlite_allowed_dir = None;
        let state = AppState::new(config, db);
        let app = crate::routes().with_state(state.clone());

        let uid = uuid::Uuid::new_v4().to_string();
        let u = uid.clone();
        state
            .db
            .call(move |c| {
                c.execute(
                    "INSERT INTO users (id, email, name, role) VALUES (?, ?, ?, ?)",
                    params![u.as_str(), "s@x.io", "User", "admin"],
                )?;
                dblumi_base::decide::grant_legacy_role(c, &u, "admin")
            })
            .await
            .unwrap();
        let token = jwt::sign(&state.config.jwt_secret, &uid, "s@x.io", Utc::now());

        let file = dir.join("data.db").to_string_lossy().to_string();
        let c = sqlite::open(&file).unwrap();
        c.execute(
            "CREATE TABLE p (id INTEGER PRIMARY KEY);
             CREATE TABLE items (id INTEGER PRIMARY KEY, p_id INTEGER REFERENCES p (id) ON DELETE SET NULL, name TEXT NOT NULL);
             CREATE UNIQUE INDEX items_name ON items (name);",
        )
        .unwrap();
        drop(c);

        let call = |method: Method, uri: String, body: Option<Value>| {
            let app = app.clone();
            let token = token.clone();
            async move {
                let req = Request::builder().method(method).uri(uri).header(header::AUTHORIZATION, format!("Bearer {token}"));
                let req = match body {
                    Some(b) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(b.to_string())),
                    None => req.body(Body::empty()),
                }
                .unwrap();
                let res = app.oneshot(req).await.unwrap();
                let status = res.status();
                let bytes = res.into_body().collect().await.unwrap().to_bytes();
                (status, serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null))
            }
        };

        let (status, body) = call(
            Method::POST,
            "/api/v1/connections".into(),
            Some(json!({ "name": "Local", "driver": "sqlite", "filePath": file })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let id = body["connection"]["id"].as_str().unwrap().to_string();

        let (status, body) = call(Method::GET, format!("/api/v1/connections/{id}/tables/items/structure"), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let s = &body["structure"];
        assert_eq!(s["columns"].as_array().unwrap().len(), 3);
        assert_eq!(s["primaryKey"]["columns"], json!(["id"]));
        assert_eq!(s["foreignKeys"][0]["referencedTable"], "p");
        assert_eq!(s["foreignKeys"][0]["onDelete"], "SET NULL");
        assert_eq!(s["indexes"][0]["name"], "items_name");
        assert_eq!(s["indexes"][0]["unique"], true);

        let (status, _) = call(Method::GET, format!("/api/v1/connections/{id}/tables/nope/structure"), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = call(Method::GET, "/api/v1/connections/missing/tables/items/structure".into(), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        crate::release(&id);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
