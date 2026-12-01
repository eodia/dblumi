//! Integration tests against a real Oracle database. They need the `oracle`
//! feature and `DBLUMI_TEST_ORACLE_URL=oracle://user:password@host:port/service`;
//! without the variable each test returns immediately.

#![cfg(feature = "oracle")]

use std::sync::Arc;

use dblumi_driver::{
    async_trait, BatchHooks, BatchOptions, ConnectContext, DbDriver, Driver, DriverPool, ExecutionResult, PoolOptions,
    RunOptions, Statement,
};
use dblumi_drv_oracle::DRIVER;
use serde_json::{json, Value};

fn options() -> Option<PoolOptions> {
    let url = std::env::var("DBLUMI_TEST_ORACLE_URL").ok()?;
    let rest = url.strip_prefix("oracle://").unwrap_or(&url);
    let (auth, location) = rest.rsplit_once('@')?;
    let (user, password) = auth.split_once(':').unwrap_or((auth, ""));
    let (host_port, service) = location.split_once('/').unwrap_or((location, ""));
    let (host, port) = host_port.split_once(':').unwrap_or((host_port, "1521"));
    let mut opts = PoolOptions::new(DbDriver::Oracle);
    opts.host = Some(host.to_string());
    opts.port = Some(port.parse().ok()?);
    opts.database = Some(service.to_string());
    opts.username = Some(user.to_string());
    opts.password = Some(password.to_string());
    Some(opts)
}

async fn pool() -> Option<Arc<dyn DriverPool>> {
    let opts = options()?;
    Some(DRIVER.connect(&opts, &ConnectContext::default()).await.expect("pool"))
}

fn run_opts(limit: u32) -> RunOptions {
    RunOptions { limit, ..RunOptions::default() }
}

async fn run(pool: &Arc<dyn DriverPool>, sql: &str) -> ExecutionResult {
    pool.run_statement(&Statement::Sql(sql.into()), &run_opts(1000)).await.expect(sql)
}

#[tokio::test]
async fn pings_and_maps_values() {
    let Some(pool) = pool().await else { return };
    pool.ping(None).await.expect("ping");
    let r = run(
        &pool,
        "SELECT 1.5 AS N, 'abc' AS S, CAST(NULL AS VARCHAR2(10)) AS Z, HEXTORAW('6162') AS R, \
         TIMESTAMP '2024-01-01 00:00:00 +01:00' AS TZ, INTERVAL '2-3' YEAR TO MONTH AS YM, \
         TO_CLOB('long text') AS C, 2 AS N FROM dual",
    )
    .await;
    let names: Vec<_> = r.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["N", "S", "Z", "R", "TZ", "YM", "C", "N_1"]);
    assert_eq!(r.columns[0].data_type, "NUMBER");
    assert_eq!(r.columns[1].data_type, "CHAR");
    let row = &r.rows[0];
    assert_eq!(row["N"], json!(1.5));
    assert_eq!(row["S"], json!("abc"));
    assert_eq!(row["Z"], Value::Null);
    assert_eq!(row["R"], json!({"type": "Buffer", "data": [97, 98]}));
    assert_eq!(row["TZ"], json!("2023-12-31T23:00:00.000Z"));
    assert_eq!(row["YM"], json!({"months": 3, "years": 2}));
    assert_eq!(row["C"], json!("long text"));
    assert_eq!(row["N_1"], json!(2));
    assert_eq!(r.row_count, 1);
    pool.close().await;
}

#[tokio::test]
async fn injects_the_page_limit() {
    let Some(pool) = pool().await else { return };
    let r = pool
        .run_statement(&Statement::Sql("SELECT LEVEL AS L FROM dual CONNECT BY LEVEL <= 5".into()), &run_opts(2))
        .await
        .expect("query");
    assert_eq!(r.rows.len(), 2);
    pool.close().await;
}

struct Collect(Vec<usize>);

#[async_trait]
impl BatchHooks for Collect {
    async fn on_start(&mut self, _index: usize) {}
    async fn on_result(&mut self, index: usize, _result: ExecutionResult) {
        self.0.push(index);
    }
}

#[tokio::test]
async fn commits_statements_and_rolls_back_failed_batches() {
    let Some(pool) = pool().await else { return };
    let _ = pool.run_statement(&Statement::Sql("DROP TABLE DBLUMI_T_ORA".into()), &run_opts(10)).await;
    run(&pool, "CREATE TABLE DBLUMI_T_ORA (ID NUMBER PRIMARY KEY, NAME VARCHAR2(20))").await;
    let ins = run(&pool, "INSERT INTO DBLUMI_T_ORA VALUES (1, 'a')").await;
    assert_eq!(ins.row_count, 1);

    let statements = vec![
        Statement::Sql("INSERT INTO DBLUMI_T_ORA VALUES (2, 'b')".into()),
        Statement::Sql("INSERT INTO DBLUMI_T_ORA VALUES (1, 'dup')".into()),
    ];
    let mut hooks = Collect(vec![]);
    let err = pool.run_batch(&statements, &BatchOptions { limit: 100, target: None }, &mut hooks).await.unwrap_err();
    assert!(err.message.contains("ORA-00001"), "{}", err.message);
    assert_eq!(err.code.as_deref(), Some("ORA-00001"));
    assert_eq!(hooks.0, [0]);

    let count = run(&pool, "SELECT COUNT(*) AS C FROM DBLUMI_T_ORA").await;
    assert_eq!(count.rows[0]["C"], json!(1));
    let schema = pool.schema(None).await.expect("schema");
    let table = schema.tables.iter().find(|t| t.name == "DBLUMI_T_ORA").expect("table");
    assert!(table.columns.iter().any(|c| c.name == "ID" && c.primary_key));
    let dump = pool.dump_table("DBLUMI_T_ORA", true, None).await.expect("dump");
    assert!(dump.contains("CREATE TABLE"), "{dump}");
    assert!(dump.contains("INSERT INTO \"DBLUMI_T_ORA\" (\"ID\", \"NAME\") VALUES (1, 'a');"), "{dump}");
    run(&pool, "DROP TABLE DBLUMI_T_ORA").await;
    pool.close().await;
}

#[tokio::test]
async fn sessions_bind_positionally_without_autocommit() {
    let Some(pool) = pool().await else { return };
    let mut s = pool.session().await.expect("session");
    let _ = s.query("DROP TABLE DBLUMI_T_SESS", &[]).await;
    s.query("CREATE TABLE DBLUMI_T_SESS (ID NUMBER, NAME VARCHAR2(20), AMOUNT NUMBER)", &[]).await.expect("create");
    let err = s.query("CREATE TABLE DBLUMI_T_SESS (ID NUMBER)", &[]).await.unwrap_err();
    assert!(err.message.contains("ORA-00955"), "{}", err.message);
    s.query("INSERT INTO DBLUMI_T_SESS VALUES (:1, :2, :3)", &[json!(1), json!("x"), json!(0.25)]).await.expect("insert");
    let r = s
        .query(
            "SELECT COLUMN_NAME, DATA_TYPE FROM USER_TAB_COLUMNS WHERE TABLE_NAME = :t ORDER BY COLUMN_ID",
            &[json!("DBLUMI_T_SESS")],
        )
        .await
        .expect("columns");
    assert_eq!(r.rows[0]["COLUMN_NAME"], json!("ID"));
    assert_eq!(r.rows[1]["DATA_TYPE"], json!("VARCHAR2"));
    let r = s.query("SELECT AMOUNT FROM DBLUMI_T_SESS", &[]).await.expect("select");
    assert_eq!(r.rows[0]["AMOUNT"], json!(0.25));
    s.query("ROLLBACK", &[]).await.expect("rollback");
    let r = s.query("SELECT COUNT(*) AS C FROM DBLUMI_T_SESS", &[]).await.expect("count");
    assert_eq!(r.rows[0]["C"], json!(0));
    s.query("DROP TABLE DBLUMI_T_SESS", &[]).await.expect("drop");
    s.close(false).await;
    pool.close().await;
}
