use super::*;
use serde_json::json;

#[test]
fn function_params_keep_in_arguments() {
    assert_eq!(
        function_params("a integer, OUT b text, INOUT c numeric, IN d character varying, e"),
        vec![
            json!({"name": "a", "type": "integer"}),
            json!({"name": "c", "type": "numeric"}),
            json!({"name": "d", "type": "character varying"}),
            json!({"name": "e", "type": "text"}),
        ]
    );
    assert_eq!(function_params(""), Vec::<Value>::new());
}

/// `postgres://user:pass@host:port/db?sslmode=require` from `DBLUMI_TEST_PG_URL`.
fn test_options() -> Option<PoolOptions> {
    let raw = std::env::var("DBLUMI_TEST_PG_URL").ok().filter(|s| !s.is_empty())?;
    let url = url::Url::parse(&raw).expect("DBLUMI_TEST_PG_URL must be a postgres:// URL");
    let mut opts = PoolOptions::new(DbDriver::Postgresql);
    opts.host = url.host_str().map(str::to_string);
    opts.port = url.port().map(i64::from);
    opts.database = Some(url.path().trim_start_matches('/').to_string()).filter(|d| !d.is_empty());
    opts.username = Some(url.username().to_string()).filter(|u| !u.is_empty());
    opts.password = url.password().map(|p| p.to_string());
    opts.ssl = url.query_pairs().any(|(k, v)| k == "sslmode" && v != "disable");
    Some(opts)
}

async fn pool() -> Option<PgPool> {
    let opts = test_options()?;
    Some(PgPool::new(&opts).unwrap())
}

fn run_opts(limit: u32) -> RunOptions {
    RunOptions { limit, offset: 0, sort: vec![], target: None }
}

async fn run(pool: &PgPool, sql: &str) -> DriverResult<ExecutionResult> {
    pool.run_statement(&Statement::Sql(sql.to_string()), &run_opts(1000)).await
}

#[tokio::test]
async fn pg_values_match_node_pg() {
    let Some(pool) = pool().await else { return };
    pool.ping(None).await.unwrap();
    let r = run(
        &pool,
        "SELECT 1::int2 AS a, 2::int4 AS b, 3::int8 AS c, 1.50::numeric AS d, 2.5::float8 AS e, true AS f,
                'x'::text AS g, NULL::text AS h, '{\"k\": [1, 2]}'::jsonb AS i, '\\x6869'::bytea AS j,
                ARRAY[1, 2]::int4[] AS k, ARRAY['a', NULL]::text[] AS l,
                '2024-01-02 03:04:05.678+00'::timestamptz AS m, '1 day 02:00:00'::interval AS n,
                'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::uuid AS o",
    )
    .await
    .unwrap();
    let types: Vec<&str> = r.columns.iter().map(|c| c.data_type.as_str()).collect();
    assert_eq!(
        types,
        [
            "smallint", "integer", "bigint", "numeric", "float8", "boolean", "text", "text", "jsonb", "bytea", "oid(1007)",
            "oid(1009)", "timestamptz", "oid(1186)", "uuid"
        ]
    );
    let row = Value::Object(r.rows[0].clone());
    assert_eq!(
        row,
        json!({
            "a": 1, "b": 2, "c": "3", "d": "1.50", "e": 2.5, "f": true, "g": "x", "h": null,
            "i": {"k": [1, 2]}, "j": {"type": "Buffer", "data": [104, 105]}, "k": [1, 2], "l": ["a", null],
            "m": "2024-01-02T03:04:05.678Z", "n": {"days": 1, "hours": 2},
            "o": "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11",
        })
    );
    assert_eq!(r.row_count, 1);

    // Errors: message, SQLSTATE, the client is destroyed.
    let err = run(&pool, "SELECT * FROM dblumi_missing_table").await.unwrap_err();
    assert_eq!(err.message, "relation \"dblumi_missing_table\" does not exist");
    assert_eq!(err.code.as_deref(), Some("42P01"));

    // Several statements: node-pg answers an array (no columns, rowCount 0).
    let r = run(&pool, "SELECT 1; SELECT 2").await.unwrap();
    assert!(r.columns.is_empty() && r.rows.is_empty());
    pool.end();
}

#[tokio::test]
async fn pg_sessions_and_introspection() {
    let Some(pool) = pool().await else { return };
    let table = format!("dblumi_t_{}", std::process::id());
    let func = format!("dblumi_f_{}", std::process::id());
    run(&pool, &format!("DROP TABLE IF EXISTS {table}")).await.unwrap();
    run(
        &pool,
        &format!("CREATE TABLE {table} (id serial PRIMARY KEY, name varchar(20) NOT NULL, note text)"),
    )
    .await
    .unwrap();
    run(&pool, &format!("CREATE INDEX {table}_name ON {table} (name)")).await.unwrap();
    run(
        &pool,
        &format!("CREATE OR REPLACE FUNCTION {func}(a integer, OUT b text) AS $$ SELECT a::text $$ LANGUAGE sql"),
    )
    .await
    .unwrap();

    // Session with parameters.
    let mut session = pool.session().await.unwrap();
    let r = session
        .query(&format!("INSERT INTO {table} (name, note) VALUES ($1, $2), ($3, NULL) RETURNING id"), &[json!("it's"), json!(5), json!("b")])
        .await
        .unwrap();
    assert_eq!(r.row_count, 2);
    session.close(false).await;

    // Pagination and count.
    let r = pool
        .run_statement(&Statement::Sql(format!("SELECT name FROM {table} ORDER BY id")), &RunOptions { limit: 1, offset: 1, sort: vec![], target: None })
        .await
        .unwrap();
    assert_eq!(Value::Array(r.rows.into_iter().map(Value::Object).collect()), json!([{"name": "b"}]));
    assert_eq!(pool.count(&format!("SELECT * FROM {table}"), None).await.unwrap(), Some(2.0));
    assert_eq!(pool.table_count(&table, None).await.unwrap(), 2.0);

    // A session-altering statement destroys its client.
    let idle_before = pool.idle_count();
    run(&pool, "SET statement_timeout = 1234").await.unwrap();
    assert!(pool.idle_count() <= idle_before);
    let r = run(&pool, "SHOW statement_timeout").await.unwrap();
    assert_ne!(r.rows[0]["statement_timeout"], json!("1234ms"));

    let schema = pool.schema(None).await.unwrap();
    let t = schema.tables.iter().find(|t| t.name == table).expect("table in schema");
    assert_eq!(t.columns[0].name, "id");
    assert!(t.columns[0].primary_key);
    assert_eq!(t.columns[1].data_type, "character varying");
    assert_eq!(t.indexes[0].unique, json!(false));
    assert!(schema.functions.iter().any(|f| f["name"] == json!(func)));

    let f = pool.function_info(&func).await.unwrap().unwrap();
    assert_eq!(f["params"], json!([{"name": "a", "type": "integer"}]));
    assert!(pool.function_info("dblumi_nope").await.unwrap().is_none());

    let dump = pool.dump_table(&table, true, None).await.unwrap();
    assert!(dump.starts_with(&format!("-- Table: {table}\nCREATE TABLE \"{table}\" (\n  \"id\" integer DEFAULT nextval(")), "{dump}");
    assert!(dump.contains("\"name\" character varying(20) NOT NULL"), "{dump}");
    assert!(dump.contains(&format!("  PRIMARY KEY (\"id\")\n);\nINSERT INTO \"{table}\" (\"id\", \"name\", \"note\") VALUES (1, 'it''s', '5');")), "{dump}");

    let stats = pool.stats(None).await.unwrap();
    assert!(stats["version"].as_str().unwrap().starts_with("PostgreSQL"));
    assert!(stats["sizeBytes"].as_f64().unwrap() > 0.0);
    assert!(!pool.list_databases(None).await.unwrap().is_empty());

    run(&pool, &format!("DROP FUNCTION {func}")).await.unwrap();
    run(&pool, &format!("DROP TABLE {table}")).await.unwrap();
    pool.end();
}

/// Runs only with `DBLUMI_TEST_PG_URL`.
#[tokio::test]
async fn pg_activity_lists_and_ends_sessions() {
    use dblumi_driver::activity::SessionAction;
    let Some(pool) = pool().await else { return };
    let mut other = pool.session().await.unwrap();
    let pid = other.query("SELECT pg_backend_pid() AS id", &[]).await.unwrap().rows[0]["id"].to_string();
    let activity = pool.activity().await.unwrap();
    assert!(activity.supported && activity.can_cancel && activity.can_kill);
    assert!(activity.sessions.iter().any(|s| s.id == pid), "{activity:?}");
    assert_eq!(pool.end_session("1;SELECT 1", SessionAction::Kill).await.unwrap_err().code.as_deref(), Some("INVALID_ID"));
    pool.end_session(&pid, SessionAction::Cancel).await.unwrap();
    pool.end_session(&pid, SessionAction::Kill).await.unwrap();
    assert!(other.query("SELECT 1", &[]).await.is_err());
    other.close(true).await;
    pool.end();
}
