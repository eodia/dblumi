use super::*;
use dblumi_driver::BatchHooks;
use serde_json::json;

#[test]
fn renames_placeholders_outside_literals() {
    assert_eq!(
        rename_params("INSERT INTO t VALUES (@p1, @p2), (@p3, @p10) -- @p4\n/* @p5 */"),
        "INSERT INTO t VALUES (@P1, @P2), (@P3, @P10) -- @p4\n/* @p5 */"
    );
    assert_eq!(rename_params("SELECT '@p1', [@p1], @@p1, @p1x, x@p1, @P2"), "SELECT '@p1', [@p1], @@p1, @p1x, x@p1, @P2");
    assert_eq!(rename_params("SELECT N'é', @p1"), "SELECT N'é', @P1");
}

/// `mssql://user:pass@host:port/db?encrypt=true` (or `host\INSTANCE` via
/// `?instance=NAME`) from `DBLUMI_TEST_MSSQL_URL`.
fn test_options() -> Option<PoolOptions> {
    let raw = std::env::var("DBLUMI_TEST_MSSQL_URL").ok().filter(|s| !s.is_empty())?;
    let url = url::Url::parse(&raw).expect("DBLUMI_TEST_MSSQL_URL must be a mssql:// URL");
    let mut opts = PoolOptions::new(DbDriver::Mssql);
    let instance = url.query_pairs().find(|(k, _)| k == "instance").map(|(_, v)| v.to_string());
    opts.host = url.host_str().map(|h| match &instance {
        Some(i) => format!("{h}\\{i}"),
        None => h.to_string(),
    });
    opts.port = url.port().map(i64::from);
    opts.database = Some(url.path().trim_start_matches('/').to_string()).filter(|d| !d.is_empty());
    let decode = |s: &str| url::form_urlencoded::parse(s.as_bytes()).map(|(k, _)| k.into_owned()).next().unwrap_or_default();
    opts.username = Some(decode(url.username())).filter(|u| !u.is_empty());
    opts.password = url.password().map(decode);
    opts.ssl = url.query_pairs().any(|(k, v)| k == "encrypt" && v == "true");
    Some(opts)
}

async fn pool() -> Option<MssqlPool> {
    let opts = test_options()?;
    let pool = MssqlPool::new(MssqlConfig::from_options(&opts));
    pool.open().await.unwrap();
    Some(pool)
}

fn run_opts(limit: u32, offset: u64) -> RunOptions {
    RunOptions { limit, offset, sort: vec![], target: None }
}

async fn run(pool: &MssqlPool, sql: &str) -> DriverResult<ExecutionResult> {
    pool.run_statement(&Statement::Sql(sql.to_string()), &run_opts(1000, 0)).await
}

fn rows(r: &ExecutionResult) -> Value {
    Value::Array(r.rows.iter().cloned().map(Value::Object).collect())
}

#[tokio::test]
async fn mssql_values_match_tedious() {
    let Some(pool) = pool().await else { return };
    pool.ping(None).await.unwrap();
    let r = run(
        &pool,
        "SELECT CAST(1 AS tinyint) AS a, CAST(2 AS smallint) AS b, 3 AS c, CAST(4 AS bigint) AS d,
                CAST(1.50 AS decimal(10,2)) AS e, CAST(2.5 AS float) AS f, CAST(1 AS bit) AS g,
                N'x' AS h, CAST(NULL AS nvarchar(10)) AS i, 0x6869 AS j,
                CAST('2024-01-02T03:04:05.678' AS datetime2(3)) AS k, CAST('2024-01-02' AS date) AS l,
                CAST('a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11' AS uniqueidentifier) AS m,
                CAST(12.3456 AS money) AS n, CAST('2024-01-02T03:04:05.678+02:00' AS datetimeoffset(3)) AS o,
                CAST('10:11:12.5' AS time(3)) AS p, 7 AS c",
    )
    .await
    .unwrap();
    let types: Vec<&str> = r.columns.iter().map(|c| c.data_type.as_str()).collect();
    assert_eq!(
        types,
        [
            "tinyint", "smallint", "int", "bigint", "decimal", "float", "bit", "nvarchar", "nvarchar", "varbinary",
            "datetime2", "date", "uniqueidentifier", "money", "datetimeoffset", "time", "int"
        ]
    );
    assert_eq!(
        rows(&r),
        json!([{
            "a": 1, "b": 2, "c": 3, "d": "4", "e": 1.5, "f": 2.5, "g": true, "h": "x", "i": null, "j": "0x6869",
            "k": "2024-01-02T03:04:05.678Z", "l": "2024-01-02T00:00:00.000Z",
            "m": "A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11", "n": 12.3456, "o": "2024-01-02T01:04:05.678Z",
            "p": "1970-01-01T10:11:12.500Z", "c_1": 7,
        }])
    );
    assert_eq!(r.row_count, 1);

    let err = run(&pool, "SELECT * FROM dblumi_missing_table").await.unwrap_err();
    assert_eq!(err.message, "Invalid object name 'dblumi_missing_table'.");
    assert_eq!(err.code.as_deref(), Some("EREQUEST"));

    // Page window.
    let sql = "SELECT n FROM (VALUES (1), (2), (3), (4)) v(n) ORDER BY n";
    let r = pool.run_statement(&Statement::Sql(sql.into()), &run_opts(2, 1)).await.unwrap();
    assert_eq!(rows(&r), json!([{"n": 2}, {"n": 3}]));
    assert_eq!(pool.count(sql, None).await.unwrap(), None);

    // FOR JSON is one row whatever its length.
    let r = run(&pool, "SELECT TOP 500 o.object_id FROM sys.all_objects o FOR JSON PATH").await.unwrap();
    assert_eq!(r.rows.len(), 1);
    assert!(r.rows[0].values().next().and_then(Value::as_str).is_some_and(|s| s.starts_with("[{")));

    // A #temp table lives for its dedicated connection only.
    run(&pool, "CREATE TABLE #dblumi_tmp (x int)").await.unwrap();
    assert!(run(&pool, "SELECT * FROM #dblumi_tmp").await.is_err());
    pool.close().await;
}

#[derive(Default)]
struct Collect(Vec<ExecutionResult>);

#[async_trait]
impl BatchHooks for Collect {
    async fn on_start(&mut self, _index: usize) {}
    async fn on_result(&mut self, _index: usize, result: ExecutionResult) {
        self.0.push(result);
    }
}

#[tokio::test]
async fn mssql_sessions_and_introspection() {
    let Some(pool) = pool().await else { return };
    let table = format!("dblumi_t_{}", std::process::id());
    let proc = format!("dblumi_p_{}", std::process::id());
    run(&pool, &format!("DROP TABLE IF EXISTS {table}")).await.unwrap();
    run(
        &pool,
        &format!("CREATE TABLE {table} (id int IDENTITY(1,1) PRIMARY KEY, name nvarchar(20) NOT NULL, note nvarchar(max), bin varbinary(4))"),
    )
    .await
    .unwrap();
    run(&pool, &format!("CREATE INDEX ix_{table}_name ON {table} (name)")).await.unwrap();
    run(&pool, &format!("CREATE OR ALTER PROCEDURE {proc} @a int, @b nvarchar(10) OUTPUT AS SELECT @a")).await.unwrap();

    // Batch on one connection: the #temp table survives between statements.
    let mut hooks = Collect::default();
    let batch = [
        Statement::Sql("CREATE TABLE #b (x int)".into()),
        Statement::Sql("INSERT INTO #b VALUES (1), (2)".into()),
        Statement::Sql("SELECT x FROM #b ORDER BY x".into()),
    ];
    pool.run_batch(&batch, &BatchOptions { limit: 1, target: None }, &mut hooks).await.unwrap();
    assert_eq!(hooks.0[1].row_count, 2);
    assert_eq!(rows(&hooks.0[2]), json!([{"x": 1}]));

    let mut session = pool.session().await.unwrap();
    session.query("BEGIN TRANSACTION", &[]).await.unwrap();
    let r = session
        .query(
            &format!("INSERT INTO {table} (name, note, bin) VALUES (@p1, @p2, @p3), (@p4, NULL, NULL)"),
            &[json!("it's"), json!(5), json!({"type": "Buffer", "data": [222, 173]}), json!("b")],
        )
        .await
        .unwrap();
    assert_eq!(r.row_count, 2);
    session.query("COMMIT TRANSACTION", &[]).await.unwrap();
    session.close(false).await;

    let r = pool
        .run_statement(&Statement::Sql(format!("SELECT name FROM {table} ORDER BY id")), &run_opts(1, 1))
        .await
        .unwrap();
    assert_eq!(rows(&r), json!([{"name": "b"}]));
    assert_eq!(pool.count(&format!("SELECT * FROM {table}"), None).await.unwrap(), Some(2.0));
    assert_eq!(pool.table_count(&table, None).await.unwrap(), 2.0);

    let schema = pool.schema(None).await.unwrap();
    let t = schema.tables.iter().find(|t| t.name == table).expect("table in schema");
    assert_eq!(t.columns[0].name, "id");
    assert!(t.columns[0].primary_key);
    assert_eq!(t.columns[1].data_type, "nvarchar(20)");
    assert_eq!(t.columns[2].data_type, "nvarchar(max)");
    assert_eq!(t.indexes[0].unique, json!(false));
    assert!(schema.functions.iter().any(|f| f["name"] == json!(proc) && f["kind"] == json!("procedure")));

    let f = pool.function_info(&proc).await.unwrap().unwrap();
    assert_eq!(f["params"], json!([{"name": "@a", "type": "int"}]));
    assert!(f["source"].as_str().unwrap().contains("PROCEDURE"));
    assert!(pool.function_info("dbo.dblumi_nope").await.unwrap().is_none());

    let dump = pool.dump_table(&table, true, None).await.unwrap();
    assert!(dump.starts_with(&format!("-- Table: [dbo].[{table}]\nCREATE TABLE [dbo].[{table}] (\n  [id] int IDENTITY(1,1) NOT NULL,\n  [name] nvarchar(20) NOT NULL,\n  [note] nvarchar(max),\n  [bin] varbinary(4),\n  PRIMARY KEY ([id])\n);\nSET IDENTITY_INSERT")), "{dump}");
    assert!(dump.contains("VALUES (1, N'it''s', N'5', 0xDEAD);"), "{dump}");
    assert!(pool.dump_table("dblumi_nope", false, None).await.unwrap_err().message.contains("Table introuvable"));

    let stats = pool.stats(None).await.unwrap();
    assert!(stats["version"].as_str().unwrap().starts_with("Microsoft SQL"));
    assert!(stats["sizeBytes"].as_f64().unwrap() > 0.0);
    assert!(pool.list_databases(None).await.unwrap().contains(&"master".to_string()));

    run(&pool, &format!("DROP PROCEDURE {proc}")).await.unwrap();
    run(&pool, &format!("DROP TABLE {table}")).await.unwrap();
    pool.close().await;
}
