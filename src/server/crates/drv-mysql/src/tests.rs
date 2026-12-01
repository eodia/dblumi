use super::*;
use serde_json::json;

fn obj(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

#[test]
fn execution_results_follow_run_mysql_on() {
    let select = QueryOutput {
        fields: Some(vec![Field { name: "a".into(), column_type: 8, charset: 63 }]),
        rows: vec![obj(json!({"a": 1})), obj(json!({"a": 2}))],
        affected_rows: 0,
    };
    let r = select.into_execution(3);
    assert_eq!(serde_json::to_value(&r.columns).unwrap(), json!([{"name": "a", "dataType": "8"}]));
    assert_eq!((r.row_count, r.duration_ms), (2, 3));
    // A DML statement answers a ResultSetHeader: no columns, affectedRows.
    let dml = QueryOutput { fields: None, rows: vec![], affected_rows: 7 };
    let r = dml.into_execution(0);
    assert!(r.columns.is_empty() && r.rows.is_empty());
    assert_eq!(r.row_count, 7);
}

#[test]
fn pagination_uses_the_mysql_dialect() {
    assert_eq!(inject_limit("SELECT * FROM t;", 50, 100, KIND), "SELECT * FROM t\nLIMIT 50 OFFSET 100");
    assert_eq!(inject_limit("UPDATE t SET a = 1", 50, 0, KIND), "UPDATE t SET a = 1");
}

#[test]
fn stats_like_get_db_stats() {
    assert_eq!(
        stats_body(json!("8.0.36"), json!("utf8mb4"), json!("SYSTEM"), json!("2097152")),
        json!({"version": "8.0.36", "encoding": "utf8mb4", "timezone": "SYSTEM", "sizePretty": "2.0 MB", "sizeBytes": 2097152})
    );
    assert_eq!(
        stats_body(Value::Null, Value::Null, Value::Null, Value::Null),
        json!({"version": null, "encoding": null, "timezone": null, "sizePretty": null, "sizeBytes": null})
    );
}

#[test]
fn dump_inserts_escape_like_node() {
    let rows = vec![
        obj(json!({"id": 1, "name": "it's \\", "bin": {"type": "Buffer", "data": [104, 105]}, "d": "2024-01-02T03:04:05.000Z"})),
        obj(json!({"id": 2, "name": null, "bin": null, "d": null})),
    ];
    assert_eq!(
        dump_inserts("t`x", &rows),
        "INSERT INTO `t``x` (`id`, `name`, `bin`, `d`) VALUES (1, 'it''s \\\\', 'hi', '2024-01-02T03:04:05.000Z');\n\
         INSERT INTO `t``x` (`id`, `name`, `bin`, `d`) VALUES (2, NULL, NULL, NULL);\n"
    );
    assert_eq!(dump_inserts("t", &[]), "");
}

#[test]
fn database_names_take_the_first_value() {
    assert_eq!(database_names(&[obj(json!({"Database": "app"})), obj(json!({"Database": "mysql"}))]), ["app", "mysql"]);
}

#[test]
fn pool_options_like_create_pool() {
    let mut o = PoolOptions::new(DbDriver::Mysql);
    o.password = Some(String::new());
    let (opts, host, port) = build_opts(&o);
    assert_eq!((host.as_str(), port), ("localhost", 3306));
    assert_eq!((opts.user(), opts.pass(), opts.db_name()), (None, None, None));
    assert!(opts.ssl_opts().is_none());
    assert!(opts.client_found_rows());
    o.host = Some("db".into());
    o.port = Some(3307);
    o.database = Some("app".into());
    o.username = Some("u".into());
    o.password = Some("p".into());
    o.ssl = true;
    let (opts, host, port) = build_opts(&o);
    assert_eq!((host.as_str(), port), ("db", 3307));
    assert_eq!((opts.user(), opts.pass(), opts.db_name()), (Some("u"), Some("p"), Some("app")));
    assert!(opts.ssl_opts().is_some());
}

#[tokio::test]
async fn pool_is_lazy_and_reports_connection_errors() {
    // Nothing listens on port 1: creating the pool succeeds, using it fails.
    let mut o = PoolOptions::new(DbDriver::Mysql);
    o.host = Some("127.0.0.1".into());
    o.port = Some(1);
    let pool = DRIVER.connect(&o, &ConnectContext::default()).await.unwrap();
    let err = pool.ping(None).await.unwrap_err();
    assert_eq!(err.code.as_deref(), Some("ECONNREFUSED"), "{err:?}");
    assert_eq!(err.message, "connect ECONNREFUSED 127.0.0.1:1");
    pool.close().await;
    let err = pool.ping(None).await.unwrap_err();
    assert_eq!(err.code.as_deref(), Some("POOL_CLOSED"));
}

// ── Integration tests: run only with DBLUMI_TEST_MYSQL_URL=mysql://user:pass@host:port/db ──

fn test_options() -> Option<PoolOptions> {
    let raw = std::env::var("DBLUMI_TEST_MYSQL_URL").ok().filter(|s| !s.is_empty())?;
    let url = url::Url::parse(&raw).expect("DBLUMI_TEST_MYSQL_URL must be a mysql:// URL");
    let mut opts = PoolOptions::new(DbDriver::Mysql);
    opts.host = url.host_str().map(str::to_string);
    opts.port = url.port().map(i64::from);
    opts.database = Some(url.path().trim_start_matches('/').to_string()).filter(|d| !d.is_empty());
    opts.username = Some(url.username().to_string()).filter(|u| !u.is_empty());
    opts.password = Some(url.password().unwrap_or_default().to_string());
    opts.ssl = url.query_pairs().any(|(k, v)| k == "ssl" && v == "true");
    Some(opts)
}

fn run_opts(limit: u32) -> RunOptions {
    RunOptions { limit, offset: 0, sort: vec![], target: None }
}

async fn run(pool: &MysqlPool, sql: &str) -> DriverResult<ExecutionResult> {
    pool.run_statement(&Statement::Sql(sql.to_string()), &run_opts(1000)).await
}

#[tokio::test]
async fn mysql_values_match_mysql2() {
    let Some(opts) = test_options() else { return };
    let pool = MysqlPool::new(&opts);
    pool.ping(None).await.unwrap();
    let r = run(
        &pool,
        "SELECT CAST(1 AS SIGNED) AS a, 1.50 AS b, CAST(2.5 AS DOUBLE) AS c, 'x' AS d, NULL AS e,
                CAST('{\"k\": [1, 2.0]}' AS JSON) AS f, X'6869' AS g, CAST('12:34:56' AS TIME) AS h,
                CAST('2024-01-02' AS DATE) AS i, b'1' AS j",
    )
    .await
    .unwrap();
    let types: Vec<&str> = r.columns.iter().map(|c| c.data_type.as_str()).collect();
    assert_eq!(types, ["8", "246", "5", "253", "6", "245", "253", "11", "10", "16"]);
    let row = Value::Object(r.rows[0].clone());
    assert_eq!(row["a"], json!(1));
    assert_eq!(row["b"], json!("1.50"));
    assert_eq!(row["c"], json!(2.5));
    assert_eq!(row["d"], json!("x"));
    assert_eq!(row["e"], Value::Null);
    assert_eq!(row["f"], json!({"k": [1, 2]}));
    assert_eq!(row["g"], json!({"type": "Buffer", "data": [104, 105]}));
    assert_eq!(row["h"], json!("12:34:56"));
    assert_eq!(row["j"], json!({"type": "Buffer", "data": [1]}));

    let err = run(&pool, "SELECT * FROM dblumi_missing_table").await.unwrap_err();
    assert_eq!(err.code.as_deref(), Some("ER_NO_SUCH_TABLE"));
    pool.end();
}

#[tokio::test]
async fn mysql_sessions_and_introspection() {
    let Some(opts) = test_options() else { return };
    let pool = MysqlPool::new(&opts);
    let table = format!("dblumi_t_{}", std::process::id());
    let func = format!("dblumi_f_{}", std::process::id());
    run(&pool, &format!("DROP TABLE IF EXISTS {table}")).await.unwrap();
    run(&pool, &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(20) NOT NULL, note TEXT, KEY {table}_name (name))"))
        .await
        .unwrap();
    run(&pool, &format!("DROP FUNCTION IF EXISTS {func}")).await.unwrap();
    run(&pool, &format!("CREATE FUNCTION {func}(a INT) RETURNS INT DETERMINISTIC RETURN a + 1")).await.unwrap();

    let mut session = pool.session().await.unwrap();
    let r = session
        .query(&format!("INSERT INTO {table} (name, note) VALUES (?, ?), (?, NULL)"), &[json!("it's"), json!(5), json!("b")])
        .await
        .unwrap();
    assert_eq!(r.row_count, 2);
    session.close(false).await;

    let r = pool
        .run_statement(&Statement::Sql(format!("SELECT name FROM {table} ORDER BY id")), &RunOptions { limit: 1, offset: 1, sort: vec![], target: None })
        .await
        .unwrap();
    assert_eq!(Value::Array(r.rows.into_iter().map(Value::Object).collect()), json!([{"name": "b"}]));
    assert_eq!(pool.count(&format!("SELECT * FROM {table}"), None).await.unwrap(), Some(2.0));
    assert_eq!(pool.table_count(&table, None).await.unwrap(), 2.0);
    // FOUND_ROWS: an UPDATE reports the matched rows.
    assert_eq!(run(&pool, &format!("UPDATE {table} SET name = name")).await.unwrap().row_count, 2);

    let schema = pool.schema(None).await.unwrap();
    let t = schema.tables.iter().find(|t| t.name == table).expect("table in schema");
    assert!(t.columns[0].primary_key);
    assert_eq!(t.columns[1].data_type, "varchar");
    assert_eq!(t.indexes[0].unique, json!(0));
    assert!(schema.functions.iter().any(|f| f["name"] == json!(func)));

    let f = pool.function_info(&func).await.unwrap().unwrap();
    assert_eq!(f["params"], json!([{"name": "a", "type": "int"}]));
    assert!(pool.function_info("dblumi_nope").await.unwrap().is_none());

    let dump = pool.dump_table(&table, true, None).await.unwrap();
    assert!(dump.starts_with(&format!("-- Table: {table}\nCREATE TABLE `{table}`")), "{dump}");
    assert!(dump.contains(&format!("INSERT INTO `{table}` (`id`, `name`, `note`) VALUES (1, 'it''s', '5');")), "{dump}");

    let stats = pool.stats(None).await.unwrap();
    assert!(stats["version"].is_string());
    assert!(!pool.list_databases(None).await.unwrap().is_empty());

    run(&pool, &format!("DROP FUNCTION {func}")).await.unwrap();
    run(&pool, &format!("DROP TABLE {table}")).await.unwrap();
    pool.end();
}
