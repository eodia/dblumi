//! The statements each operation sends, checked on a recording session.

use super::*;
use crate::{Advanced, TablePrivilege};
use dblumi_driver::{async_trait, QueryColumn};

/// Records every statement; answers the first reply whose prefix matches.
#[derive(Default)]
struct Fake {
    log: Vec<(String, Vec<Value>)>,
    replies: Vec<(&'static str, DriverResult<ExecutionResult>)>,
}

impl Fake {
    fn reply(mut self, prefix: &'static str, result: DriverResult<ExecutionResult>) -> Self {
        self.replies.push((prefix, result));
        self
    }

    fn sql(&self) -> Vec<&str> {
        self.log.iter().map(|(s, _)| s.as_str()).collect()
    }
}

#[async_trait]
impl Session for Fake {
    async fn query(&mut self, sql: &str, params: &[Value]) -> DriverResult<ExecutionResult> {
        self.log.push((sql.to_string(), params.to_vec()));
        self.replies
            .iter()
            .find(|(p, _)| sql.starts_with(p))
            .map(|(_, r)| r.clone())
            .unwrap_or_else(|| Ok(ExecutionResult::default()))
    }

    async fn close(self: Box<Self>, _discard: bool) {}
}

fn rows(cols: &[&str], values: Vec<Vec<Value>>) -> DriverResult<ExecutionResult> {
    Ok(ExecutionResult {
        columns: cols.iter().map(|c| QueryColumn::new(*c, "")).collect(),
        rows: values
            .into_iter()
            .map(|vals| cols.iter().map(|c| c.to_string()).zip(vals).collect())
            .collect(),
        ..Default::default()
    })
}

fn fail(message: &str) -> DriverResult<ExecutionResult> {
    Err(DriverError::new(message))
}

fn privs(list: &[(&str, bool)]) -> Vec<(String, bool)> {
    list.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}

fn table(database: &str, table: &str, privileges: &[&str]) -> TablePrivilege {
    TablePrivilege {
        database: database.into(),
        table: table.into(),
        privileges: privileges.iter().map(|p| p.to_string()).collect(),
    }
}

// ── MySQL ────────────────────────────────────────

#[tokio::test]
async fn mysql_lists_users() {
    let mut s = Fake::default()
        .reply("SELECT User", rows(&["username", "host", "plugin"], vec![vec![json!("root"), json!("%"), json!("caching_sha2_password")]]))
        .reply("SELECT COUNT", rows(&["count"], vec![vec![json!("1")]]));
    let out = list_users_mysql(&mut s).await.unwrap();
    assert_eq!(out, json!({ "users": [{ "username": "root", "host": "%", "plugin": "caching_sha2_password" }], "count": 1 }));
    assert_eq!(
        serde_json::to_string(&out["users"][0]).unwrap(),
        r#"{"username":"root","host":"%","plugin":"caching_sha2_password"}"#
    );
    assert_eq!(
        s.sql(),
        ["SELECT User AS username, Host AS host, plugin FROM mysql.user ORDER BY User, Host", "SELECT COUNT(*) AS count FROM mysql.user"]
    );
}

#[tokio::test]
async fn mysql_reads_privileges() {
    let mut cols: Vec<&str> = MYSQL_PRIV_COLS.iter().map(|(c, _)| *c).collect();
    cols.extend(["max_questions", "max_updates", "max_connections", "max_user_connections"]);
    let mut values: Vec<Value> = MYSQL_PRIV_COLS.iter().map(|(c, _)| json!(if *c == "Select_priv" || *c == "Grant_priv" { "Y" } else { "N" })).collect();
    values.extend([json!(10), json!(null), json!("3"), json!(0)]);
    let mut s = Fake::default()
        .reply("SELECT Select_priv", rows(&cols, vec![values]))
        .reply(
            "SELECT Db AS",
            rows(&["database", "table", "privileges"], vec![vec![json!("shop"), json!("orders"), json!("Select,insert, Grant")], vec![json!("shop"), json!("t"), json!("")]]),
        );
    let out = get_privileges_mysql(&mut s, "bob", "%").await.unwrap();
    assert_eq!(out["serverPrivileges"]["SELECT"], true);
    assert_eq!(out["serverPrivileges"]["GRANT OPTION"], true);
    assert_eq!(out["serverPrivileges"]["INSERT"], false);
    assert_eq!(out["serverPrivileges"].as_object().unwrap().keys().next().unwrap(), "SELECT");
    assert_eq!(out["serverPrivileges"].as_object().unwrap().len(), 28);
    assert_eq!(
        out["tablePrivileges"],
        json!([
            { "database": "shop", "table": "orders", "privileges": ["SELECT", "INSERT", "GRANT"] },
            { "database": "shop", "table": "t", "privileges": [] },
        ])
    );
    assert_eq!(out["advanced"], json!({ "maxQueriesPerHour": 10, "maxUpdatesPerHour": 0, "maxConnectionsPerHour": 3, "maxUserConnections": 0 }));
    assert!(s.log[0].0.starts_with("SELECT Select_priv, Insert_priv, Update_priv,"));
    assert!(s.log[0].0.ends_with(
        "Trigger_priv, max_questions, max_updates, max_connections, max_user_connections FROM mysql.user WHERE User = ? AND Host = ?"
    ));
    assert_eq!(s.log[0].1, [json!("bob"), json!("%")]);
    assert_eq!(
        s.log[1].0,
        "SELECT Db AS `database`, Table_name AS `table`, Table_priv AS privileges FROM mysql.tables_priv WHERE User = ? AND Host = ?"
    );
}

#[tokio::test]
async fn mysql_unknown_user() {
    let mut s = Fake::default();
    let err = get_privileges_mysql(&mut s, "bob", "localhost").await.unwrap_err();
    assert_eq!(err.message, "User 'bob'@'localhost' not found");
}

#[tokio::test]
async fn mysql_creates_a_user() {
    let input = UserInput {
        host: "10.%".into(),
        password: Some("p'w".into()),
        server_privileges: privs(&[("SELECT", true), ("GRANT OPTION", true), ("INSERT", true), ("DROP", false)]),
        table_privileges: vec![table("shop", "orders", &["UPDATE", "GRANT"]), table("shop", "empty", &[]), table("shop", "g", &["GRANT"])],
        advanced: Advanced { max_queries_per_hour: Some(100.0), max_user_connections: Some(5.0), ..Default::default() },
    };
    let mut s = Fake::default().reply("SELECT Db, Table_name", rows(&["Db", "Table_name"], vec![vec![json!("old db"), json!("t")]]));
    create_user_mysql(&mut s, "bob", &input).await.unwrap();
    let user = vec![json!("bob"), json!("10.%")];
    assert_eq!(
        s.log,
        [
            ("CREATE USER ?@? IDENTIFIED BY ?".to_string(), vec![json!("bob"), json!("10.%"), json!("p'w")]),
            ("REVOKE ALL PRIVILEGES, GRANT OPTION FROM ?@?".into(), user.clone()),
            ("GRANT SELECT, INSERT ON *.* TO ?@? WITH GRANT OPTION".into(), user.clone()),
            ("SELECT Db, Table_name FROM mysql.tables_priv WHERE User = ? AND Host = ?".into(), user.clone()),
            ("REVOKE ALL PRIVILEGES ON `old db`.`t` FROM ?@?".into(), user.clone()),
            ("GRANT UPDATE ON `shop`.`orders` TO ?@? WITH GRANT OPTION".into(), user.clone()),
            (
                "ALTER USER ?@? WITH MAX_QUERIES_PER_HOUR ? MAX_UPDATES_PER_HOUR ? MAX_CONNECTIONS_PER_HOUR ? MAX_USER_CONNECTIONS ?".into(),
                vec![json!("bob"), json!("10.%"), json!(100), json!(0), json!(0), json!(5)]
            ),
            ("FLUSH PRIVILEGES".into(), vec![]),
        ]
    );
}

#[tokio::test]
async fn mysql_updates_a_user() {
    let input = UserInput {
        host: "%".into(),
        password: Some(String::new()),
        server_privileges: privs(&[("GRANT OPTION", true)]),
        ..Default::default()
    };
    let mut s = Fake::default();
    update_user_mysql(&mut s, "bob", &input).await.unwrap();
    assert_eq!(
        s.sql(),
        [
            "REVOKE ALL PRIVILEGES, GRANT OPTION FROM ?@?",
            "GRANT USAGE ON *.* TO ?@? WITH GRANT OPTION",
            "SELECT Db, Table_name FROM mysql.tables_priv WHERE User = ? AND Host = ?",
            "ALTER USER ?@? WITH MAX_QUERIES_PER_HOUR ? MAX_UPDATES_PER_HOUR ? MAX_CONNECTIONS_PER_HOUR ? MAX_USER_CONNECTIONS ?",
            "FLUSH PRIVILEGES",
        ]
    );

    let input = UserInput { host: "%".into(), password: Some("new".into()), ..Default::default() };
    let mut s = Fake::default();
    update_user_mysql(&mut s, "bob", &input).await.unwrap();
    assert_eq!(s.log[0], ("ALTER USER ?@? IDENTIFIED BY ?".to_string(), vec![json!("bob"), json!("%"), json!("new")]));
    assert_eq!(s.log[1].0, "REVOKE ALL PRIVILEGES, GRANT OPTION FROM ?@?");
}

#[tokio::test]
async fn mysql_refuses_injected_keywords_and_identifiers() {
    let input = UserInput { host: "%".into(), server_privileges: privs(&[("ALL; DROP USER root", true)]), ..Default::default() };
    let mut s = Fake::default();
    let err = update_user_mysql(&mut s, "bob", &input).await.unwrap_err();
    assert_eq!(err.message, "Invalid privilege: ALL; DROP USER root");
    // The revoke already ran, as in Node.
    assert_eq!(s.sql(), ["REVOKE ALL PRIVILEGES, GRANT OPTION FROM ?@?"]);

    let input = UserInput { host: "%".into(), table_privileges: vec![table("a`b", "t", &["SELECT"])], ..Default::default() };
    let mut s = Fake::default();
    let err = update_user_mysql(&mut s, "bob", &input).await.unwrap_err();
    assert_eq!(err.message, "Invalid identifier: a`b");
}

#[tokio::test]
async fn mysql_drops_a_user() {
    let mut s = Fake::default();
    drop_user_mysql(&mut s, "bob", "localhost").await.unwrap();
    assert_eq!(
        s.log,
        [("DROP USER ?@?".to_string(), vec![json!("bob"), json!("localhost")]), ("FLUSH PRIVILEGES".into(), vec![])]
    );
}

// ── PostgreSQL ───────────────────────────────────

#[tokio::test]
async fn pg_lists_roles() {
    let mut s = Fake::default()
        .reply("SELECT rolname", rows(&["username", "rolcanlogin"], vec![vec![json!("alice"), json!(true)], vec![json!("pg_monitor"), json!(false)]]))
        .reply("SELECT COUNT", rows(&["count"], vec![vec![json!(2)]]));
    let out = list_users_pg(&mut s).await.unwrap();
    assert_eq!(
        out,
        json!({ "users": [{ "username": "alice", "rolcanlogin": true }, { "username": "pg_monitor", "rolcanlogin": false }], "count": 2 })
    );
    assert_eq!(
        s.sql(),
        ["SELECT rolname AS username, rolcanlogin FROM pg_roles ORDER BY rolname", "SELECT COUNT(*)::int AS count FROM pg_roles"]
    );
}

#[tokio::test]
async fn pg_reads_privileges() {
    let mut s = Fake::default()
        .reply(
            "SELECT rolsuper",
            rows(
                &["rolsuper", "rolcreatedb", "rolcreaterole", "rolcanlogin", "rolreplication", "rolbypassrls", "rolconnlimit"],
                vec![vec![json!(false), json!(true), json!(false), json!(true), json!(false), json!(false), json!(10)]],
            ),
        )
        .reply(
            "SELECT table_schema",
            rows(
                &["schema", "table", "privilege"],
                vec![
                    vec![json!("public"), json!("t"), json!("SELECT")],
                    vec![json!("a"), json!("b.c"), json!("SELECT")],
                    vec![json!("public"), json!("t"), json!("INSERT")],
                    vec![json!("a.b"), json!("c"), json!("UPDATE")],
                ],
            ),
        );
    let out = get_privileges_pg(&mut s, "alice").await.unwrap();
    assert_eq!(
        out,
        json!({
            "serverPrivileges": { "SUPERUSER": false, "CREATEDB": true, "CREATEROLE": false, "LOGIN": true, "REPLICATION": false, "BYPASSRLS": false },
            // Node keys this map by "schema.table": dotted names collide.
            "tablePrivileges": [
                { "database": "public", "table": "t", "privileges": ["SELECT", "INSERT"] },
                { "database": "a", "table": "b.c", "privileges": ["SELECT", "UPDATE"] },
            ],
            "advanced": { "connectionLimit": 10 },
        })
    );
    assert_eq!(s.log[0].1, [json!("alice")]);
    assert_eq!(s.log[1].0, PG_TABLE_GRANTS);

    let mut s = Fake::default();
    assert_eq!(get_privileges_pg(&mut s, "ghost").await.unwrap_err().message, "Role 'ghost' not found");
}

#[tokio::test]
async fn pg_creates_a_role_in_a_transaction() {
    let input = UserInput {
        host: "%".into(),
        password: Some("it's\\x".into()),
        server_privileges: privs(&[("LOGIN", true), ("CREATEDB", true)]),
        table_privileges: vec![table("public", "orders", &["SELECT", "UPDATE"]), table("x\"y", "t", &[])],
        advanced: Advanced { connection_limit: Some(3.0), ..Default::default() },
    };
    let mut s = Fake::default();
    create_user_pg(&mut s, "new\"role", &input).await.unwrap();
    assert_eq!(
        s.sql(),
        [
            "BEGIN",
            "CREATE ROLE \"new\"\"role\" WITH NOSUPERUSER CREATEDB NOCREATEROLE LOGIN NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 3 PASSWORD  E'it''s\\\\x'",
            "GRANT SELECT, UPDATE ON \"public\".\"orders\" TO \"new\"\"role\"",
            "COMMIT",
        ]
    );
    assert!(s.log.iter().all(|(_, p)| p.is_empty()));
}

#[tokio::test]
async fn pg_rolls_back_on_error() {
    let input = UserInput {
        host: "%".into(),
        password: Some("pw".into()),
        table_privileges: vec![table("public", "t", &["SELECT; DROP"])],
        ..Default::default()
    };
    let mut s = Fake::default();
    let err = create_user_pg(&mut s, "bob", &input).await.unwrap_err();
    assert_eq!(err.message, "Invalid privilege: SELECT; DROP");
    assert_eq!(
        s.sql(),
        ["BEGIN", "CREATE ROLE \"bob\" WITH NOSUPERUSER NOCREATEDB NOCREATEROLE NOLOGIN NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1 PASSWORD 'pw'", "ROLLBACK"]
    );

    let mut s = Fake::default().reply("CREATE ROLE", fail("role \"bob\" already exists")).reply("ROLLBACK", fail("connection lost"));
    let err = create_user_pg(&mut s, "bob", &input).await.unwrap_err();
    assert_eq!(err.message, "connection lost");
}

#[tokio::test]
async fn pg_updates_a_role() {
    let input = UserInput {
        host: "%".into(),
        password: Some("new".into()),
        server_privileges: privs(&[("SUPERUSER", true)]),
        table_privileges: vec![table("public", "t", &["SELECT"])],
        ..Default::default()
    };
    let mut s = Fake::default().reply(
        "SELECT table_schema",
        rows(
            &["schema", "table", "privilege"],
            vec![
                vec![json!("a"), json!("b.c"), json!("SELECT")],
                vec![json!("a.b"), json!("c"), json!("UPDATE")],
                vec![json!("a"), json!("b.c"), json!("INSERT")],
            ],
        ),
    );
    update_user_pg(&mut s, "bob", &input).await.unwrap();
    assert_eq!(
        s.sql(),
        [
            "BEGIN",
            "ALTER ROLE \"bob\" WITH SUPERUSER NOCREATEDB NOCREATEROLE NOLOGIN NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1",
            "ALTER ROLE \"bob\" WITH PASSWORD 'new'",
            PG_TABLE_GRANTS,
            "REVOKE SELECT, INSERT ON \"a\".\"b.c\" FROM \"bob\"",
            "REVOKE UPDATE ON \"a.b\".\"c\" FROM \"bob\"",
            "GRANT SELECT ON \"public\".\"t\" TO \"bob\"",
            "COMMIT",
        ]
    );
    assert_eq!(s.log[3].1, [json!("bob")]);

    let input = UserInput { host: "%".into(), password: Some(String::new()), ..Default::default() };
    let mut s = Fake::default();
    update_user_pg(&mut s, "bob", &input).await.unwrap();
    assert!(!s.sql().iter().any(|q| q.contains("PASSWORD")));
}

#[tokio::test]
async fn pg_drops_a_role() {
    let mut s = Fake::default();
    drop_user_pg(&mut s, "a\"b").await.unwrap();
    assert_eq!(s.sql(), ["DROP ROLE \"a\"\"b\""]);
}

// ── Oracle ───────────────────────────────────────

#[tokio::test]
async fn oracle_lists_users_by_position() {
    let mut s = Fake::default()
        .reply("SELECT username", rows(&["USERNAME", "ACCOUNT_STATUS"], vec![vec![json!("HR"), json!("OPEN")]]))
        .reply("SELECT COUNT", rows(&["count"], vec![vec![json!(1)]]));
    let out = list_users_oracle(&mut s).await.unwrap();
    assert_eq!(out, json!({ "users": [{ "username": "HR", "status": "OPEN" }], "count": 1 }));
    assert_eq!(
        s.sql(),
        ["SELECT username, account_status FROM dba_users ORDER BY username", "SELECT COUNT(*) AS \"count\" FROM dba_users"]
    );
}

#[tokio::test]
async fn oracle_reads_privileges() {
    let mut s = Fake::default()
        .reply("SELECT privilege", rows(&["PRIVILEGE"], vec![vec![json!("CREATE SESSION")], vec![json!("CREATE TABLE")]]))
        .reply(
            "SELECT owner",
            rows(
                &["OWNER", "TABLE_NAME", "PRIVILEGE"],
                vec![vec![json!("HR"), json!("EMP"), json!("SELECT")], vec![json!("HR"), json!("EMP"), json!("UPDATE")]],
            ),
        )
        .reply("SELECT profile", rows(&["PROFILE"], vec![vec![json!(null)]]));
    let out = get_privileges_oracle(&mut s, "hr").await.unwrap();
    assert_eq!(
        out,
        json!({
            "serverPrivileges": { "CREATE SESSION": true, "CREATE TABLE": true },
            "tablePrivileges": [{ "database": "HR", "table": "EMP", "privileges": ["SELECT", "UPDATE"] }],
            "advanced": { "profile": "" },
        })
    );
    assert_eq!(
        s.log,
        [
            (ORACLE_SYS_PRIVS.to_string(), vec![json!("HR")]),
            (ORACLE_TAB_PRIVS.into(), vec![json!("HR")]),
            ("SELECT profile FROM dba_users WHERE username = :1".into(), vec![json!("HR")]),
        ]
    );

    let mut s = Fake::default();
    assert_eq!(get_privileges_oracle(&mut s, "ghost").await.unwrap_err().message, "User 'ghost' not found");
}

#[tokio::test]
async fn oracle_creates_a_user() {
    let input = UserInput {
        host: "%".into(),
        password: Some("Secr3t'x".into()),
        server_privileges: privs(&[("CREATE SESSION", true), ("DBA", false), ("CREATE TABLE", true)]),
        table_privileges: vec![table("HR", "EMP", &["SELECT", "UPDATE"])],
        ..Default::default()
    };
    let mut s = Fake::default();
    create_user_oracle(&mut s, "app", &input).await.unwrap();
    assert_eq!(
        s.sql(),
        [
            "CREATE USER \"app\" IDENTIFIED BY \"Secr3t'x\"",
            "GRANT CREATE SESSION TO \"app\"",
            "GRANT CREATE TABLE TO \"app\"",
            "GRANT SELECT ON \"HR\".\"EMP\" TO \"app\"",
            "GRANT UPDATE ON \"HR\".\"EMP\" TO \"app\"",
        ]
    );
    assert_eq!(check_oracle_password(Some("a\"b")).unwrap_err().message, "Password must not contain double-quote characters");
    assert!(check_oracle_password(None).is_ok());
}

#[tokio::test]
async fn oracle_updates_a_user() {
    let input = UserInput {
        host: "%".into(),
        password: Some("pw".into()),
        server_privileges: privs(&[("CREATE SESSION", true)]),
        table_privileges: vec![table("HR", "DEPT", &["SELECT"])],
        ..Default::default()
    };
    let mut s = Fake::default()
        .reply("SELECT privilege", rows(&["PRIVILEGE"], vec![vec![json!("CREATE VIEW")]]))
        .reply("SELECT owner", rows(&["OWNER", "TABLE_NAME", "PRIVILEGE"], vec![vec![json!("HR"), json!("EMP"), json!("SELECT")]]));
    update_user_oracle(&mut s, "app", &input).await.unwrap();
    assert_eq!(
        s.sql(),
        [
            "ALTER USER \"app\" IDENTIFIED BY \"pw\"",
            ORACLE_SYS_PRIVS,
            "REVOKE CREATE VIEW FROM \"app\"",
            "GRANT CREATE SESSION TO \"app\"",
            ORACLE_TAB_PRIVS,
            "REVOKE SELECT ON \"HR\".\"EMP\" FROM \"app\"",
            "GRANT SELECT ON \"HR\".\"DEPT\" TO \"app\"",
        ]
    );
    assert_eq!(s.log[1].1, [json!("APP")]);
}

#[tokio::test]
async fn oracle_drops_a_user() {
    let mut s = Fake::default();
    drop_user_oracle(&mut s, "app").await.unwrap();
    assert_eq!(s.sql(), ["DROP USER \"app\" CASCADE"]);
}
