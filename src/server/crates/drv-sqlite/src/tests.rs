use super::*;
use dblumi_driver::Statement;

fn opts(limit: u32) -> RunOptions {
    RunOptions { limit, ..Default::default() }
}

async fn run(pool: &SqlitePool, sql: &str) -> DriverResult<ExecutionResult> {
    pool.run_statement(&Statement::Sql(sql.into()), &opts(1000)).await
}

#[tokio::test]
async fn executes_like_libsql() {
    let pool = SqlitePool::open(":memory:").await.unwrap();
    let r = run(&pool, "CREATE TABLE t (id INTEGER PRIMARY KEY, name VARCHAR(10), score REAL, data BLOB, n INT)").await.unwrap();
    assert!(r.columns.is_empty());
    let r = run(&pool, "INSERT INTO t (name, score, data, n) VALUES ('a', 1.5, x'00ff', 2), ('b', 2.0, NULL, NULL)").await.unwrap();
    assert_eq!(r.row_count, 2);

    let r = run(&pool, "SELECT id, name, score, data, n, 1 + 1 AS two FROM t ORDER BY id").await.unwrap();
    let types: Vec<_> = r.columns.iter().map(|c| c.data_type.as_str()).collect();
    assert_eq!(types, ["integer", "text", "real", "blob", "integer", "text"]);
    assert_eq!(
        serde_json::to_string(&r.rows).unwrap(),
        r#"[{"id":1,"name":"a","score":1.5,"data":{},"n":2,"two":2},{"id":2,"name":"b","score":2,"data":null,"n":null,"two":2}]"#
    );
    assert_eq!(r.row_count, 2);

    // Duplicate names: first position, last value.
    let r = run(&pool, "SELECT 1 AS a, 2 AS b, 3 AS a").await.unwrap();
    assert_eq!(serde_json::to_string(&r.rows[0]).unwrap(), r#"{"a":3,"b":2}"#);
    assert_eq!(r.columns.len(), 3);

    // Pagination is injected.
    let r = pool
        .run_statement(&Statement::Sql("SELECT id FROM t ORDER BY id".into()), &RunOptions { limit: 1, offset: 1, ..Default::default() })
        .await
        .unwrap();
    assert_eq!(serde_json::to_string(&r.rows).unwrap(), r#"[{"id":2}]"#);

    // Only the first statement runs.
    let r = run(&pool, "SELECT 1 AS x; DROP TABLE t").await.unwrap();
    assert_eq!(r.rows.len(), 1);
    assert!(run(&pool, "SELECT COUNT(*) AS c FROM t").await.is_ok());
}

#[tokio::test]
async fn reports_errors_like_libsql() {
    let pool = SqlitePool::open(":memory:").await.unwrap();
    let e = run(&pool, "SELECT * FROM nope").await.unwrap_err();
    assert_eq!(e.message, "SQLITE_ERROR: no such table: nope");
    run(&pool, "CREATE TABLE u (id INTEGER PRIMARY KEY, v TEXT UNIQUE)").await.unwrap();
    run(&pool, "INSERT INTO u (v) VALUES ('x')").await.unwrap();
    let e = run(&pool, "INSERT INTO u (v) VALUES ('x')").await.unwrap_err();
    assert_eq!(e.message, "SQLITE_CONSTRAINT_UNIQUE: UNIQUE constraint failed: u.v");
    let e = run(&pool, "").await.unwrap_err();
    assert_eq!(e.message, "SQLITE_OK: not an error");
    let e = run(&pool, "SELECT 9007199254740993 AS big").await.unwrap_err();
    assert_eq!(e.message, "Received integer which cannot be safely represented as a JavaScript number");
    pool.close().await;
    assert_eq!(run(&pool, "SELECT 1").await.unwrap_err().message, "The client is closed");
}

#[tokio::test]
async fn introspects_dumps_and_counts() {
    let pool = SqlitePool::open(":memory:").await.unwrap();
    for sql in [
        "CREATE TABLE parent (id INTEGER PRIMARY KEY, code TEXT NOT NULL)",
        "CREATE UNIQUE INDEX parent_code ON parent (code)",
        "CREATE TABLE child (id INTEGER PRIMARY KEY, parent_id INTEGER REFERENCES parent(id) ON DELETE CASCADE, label)",
        "CREATE VIEW v AS SELECT id FROM parent",
        "INSERT INTO parent (code) VALUES ('it''s')",
    ] {
        run(&pool, sql).await.unwrap();
    }
    let schema = serde_json::to_value(pool.schema(None).await.unwrap()).unwrap();
    assert_eq!(
        schema,
        json!({
            "tables": [
                {"name": "child", "type": "table", "comment": "", "columns": [
                    {"name": "id", "dataType": "integer", "nullable": true, "primaryKey": true},
                    {"name": "parent_id", "dataType": "integer", "nullable": true, "primaryKey": false},
                    {"name": "label", "dataType": "text", "nullable": true, "primaryKey": false}
                ], "indexes": [], "foreignKeys": [
                    // Node reads PRAGMA columns 5/6 as on_delete/on_update, but SQLite
                    // returns on_update first: kept swapped for parity.
                    {"name": "fk_child_0", "fields": ["parent_id"], "referencedDatabase": "", "referencedTable": "parent",
                     "referencedFields": ["id"], "onDelete": "NO ACTION", "onUpdate": "CASCADE"}
                ]},
                {"name": "parent", "type": "table", "comment": "", "columns": [
                    {"name": "id", "dataType": "integer", "nullable": true, "primaryKey": true},
                    {"name": "code", "dataType": "text", "nullable": false, "primaryKey": false}
                ], "indexes": [{"name": "parent_code", "columns": ["code"], "unique": true}], "foreignKeys": []},
                {"name": "v", "type": "view", "comment": "", "columns": [
                    {"name": "id", "dataType": "integer", "nullable": true, "primaryKey": false}
                ], "indexes": [], "foreignKeys": []}
            ],
            "functions": []
        })
    );

    let dump = pool.dump_table("parent", true, None).await.unwrap();
    assert_eq!(
        dump,
        "CREATE TABLE parent (id INTEGER PRIMARY KEY, code TEXT NOT NULL);\nINSERT INTO \"parent\" (\"id\", \"code\") VALUES (1, 'it''s');"
    );
    assert_eq!(pool.dump_table("v", false, None).await.unwrap(), "");

    assert_eq!(pool.table_count("parent", None).await.unwrap(), 1.0);
    assert_eq!(pool.count("SELECT * FROM parent", None).await.unwrap(), Some(1.0));
    assert_eq!(pool.count("DELETE FROM parent", None).await.unwrap(), None);
    let stats = pool.stats(None).await.unwrap();
    assert!(stats["version"].as_str().unwrap().starts_with("SQLite 3."));
    assert_eq!(stats["encoding"], "UTF-8");
    pool.ping(None).await.unwrap();
}

#[tokio::test]
async fn sessions_bind_parameters() {
    let pool = SqlitePool::open(":memory:").await.unwrap();
    let mut s = pool.session().await.unwrap();
    s.query("CREATE TABLE p (a, b, c, d)", &[]).await.unwrap();
    let r = s.query("INSERT INTO p VALUES (?, ?, ?, ?)", &[json!(1), json!(2.5), json!("x"), Value::Null]).await.unwrap();
    assert_eq!(r.row_count, 1);
    let r = s.query("SELECT * FROM p WHERE a = ?", &[json!(1)]).await.unwrap();
    assert_eq!(serde_json::to_string(&r.rows).unwrap(), r#"[{"a":1,"b":2.5,"c":"x","d":null}]"#);
    s.close(false).await;
    assert_eq!(run(&pool, "SELECT COUNT(*) AS n FROM p").await.unwrap().rows[0]["n"], json!(1));
}

#[tokio::test]
async fn connect_checks_the_path() {
    let ctx = ConnectContext { database_path: "dblumi-internal.db".into(), sqlite_allowed_dir: None };
    let mut o = PoolOptions::new(DbDriver::Sqlite);
    o.file_path = Some("dblumi-internal.db".into());
    let err = DRIVER.connect(&o, &ctx).await.err().unwrap();
    assert_eq!(err.code.as_deref(), Some(FORBIDDEN_PATH));
    o.file_path = Some(":memory:".into());
    assert!(DRIVER.connect(&o, &ctx).await.is_ok());
}

#[tokio::test]
async fn introspects_the_table_structure() {
    let pool = SqlitePool::open(":memory:").await.unwrap();
    for sql in [
        "CREATE TABLE parent (a INTEGER NOT NULL, b TEXT NOT NULL, PRIMARY KEY (a, b))",
        "CREATE TABLE child (id INTEGER PRIMARY KEY, name VARCHAR(20) NOT NULL DEFAULT 'x', pa INTEGER, pb TEXT, \
         code TEXT UNIQUE, FOREIGN KEY (pa, pb) REFERENCES parent (a, b) ON DELETE CASCADE)",
        "CREATE INDEX child_name ON child (name, pa) WHERE pa > 0",
        "CREATE INDEX child_lower ON child (lower(name))",
        "CREATE TRIGGER child_audit AFTER INSERT ON child BEGIN UPDATE child SET code = 'n' WHERE id = new.id; END",
    ] {
        run(&pool, sql).await.unwrap();
    }

    let s = pool.table_structure(None, "child", None).await.unwrap();
    let names: Vec<_> = s.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "name", "pa", "pb", "code"]);
    assert!(s.columns[0].identity && s.columns[0].primary_key);
    assert_eq!(s.columns[1].data_type, "VARCHAR(20)");
    assert!(!s.columns[1].nullable && s.columns[2].nullable);
    assert_eq!(s.columns[1].default.as_deref(), Some("'x'"));
    assert_eq!(s.primary_key.as_ref().unwrap().columns, ["id"]);

    let idx = |n: &str| s.indexes.iter().find(|i| i.name == n).unwrap();
    assert_eq!(idx("child_name").columns, ["name", "pa"]);
    assert_eq!(idx("child_name").where_clause.as_deref(), Some("pa > 0"));
    assert!(!idx("child_name").unique && !idx("child_name").constraint);
    assert!(idx("child_lower").expression);
    let unique = s.indexes.iter().find(|i| i.columns == ["code"]).unwrap();
    assert!(unique.unique && unique.constraint);

    assert_eq!(s.foreign_keys.len(), 1);
    let fk = &s.foreign_keys[0];
    assert_eq!((fk.columns.clone(), fk.referenced_table.as_str()), (vec!["pa".to_string(), "pb".to_string()], "parent"));
    assert_eq!(fk.referenced_columns, ["a", "b"]);
    assert_eq!(fk.on_delete.as_deref(), Some("CASCADE"));

    assert_eq!(s.triggers.len(), 1);
    let t = &s.triggers[0];
    assert_eq!((t.name.as_str(), t.timing.as_str(), t.events.clone()), ("child_audit", "AFTER", vec!["INSERT".to_string()]));
    assert!(t.enabled && t.definition.as_deref().unwrap().contains("UPDATE child"));

    let p = pool.table_structure(None, "parent", None).await.unwrap();
    assert_eq!(p.primary_key.unwrap().columns, ["a", "b"]);
    assert!(!p.columns[0].identity);

    let e = pool.table_structure(None, "missing", None).await.unwrap_err();
    assert_eq!(e.code.as_deref(), Some("NOT_FOUND"));
}
