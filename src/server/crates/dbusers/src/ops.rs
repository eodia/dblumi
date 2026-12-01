//! The per-driver operations of routes/db-users.ts, run on one driver
//! [`Session`] (`$1` placeholders for PostgreSQL, `?` for MySQL, `:1` for
//! Oracle). Statements and their order are those of the Node code.

use dblumi_driver::value::{js_num, js_string, js_to_number, js_truthy};
use dblumi_driver::{DriverError, DriverResult, ExecutionResult, Row, Session};
use serde_json::{json, Map, Value};

use crate::sql::{assert_privileges, escape_mysql_id, pg_escape_literal, pg_role_opts, priv_flag, qi, MYSQL_PRIV_COLS};
use crate::UserInput;

fn get<'a>(row: &'a Row, key: &str) -> &'a Value {
    row.get(key).unwrap_or(&Value::Null)
}

/// `row[i]` of an array-shaped (oracledb) row.
fn cell<'a>(res: &ExecutionResult, row: &'a Row, i: usize) -> &'a Value {
    res.columns.get(i).and_then(|c| row.get(&c.name)).unwrap_or(&Value::Null)
}

fn not_null(v: &Value) -> Option<&Value> {
    (!v.is_null()).then_some(v)
}

async fn exec(s: &mut dyn Session, sql: &str, params: &[Value]) -> DriverResult<ExecutionResult> {
    s.query(sql, params).await
}

/// `{ database, table, privileges }` grouped by a string key, first-seen order.
#[derive(Default)]
struct Grouped(Vec<(String, Value, Value, Vec<Value>)>);

impl Grouped {
    fn push(&mut self, key: String, database: &Value, table: &Value, privilege: &Value) {
        match self.0.iter_mut().find(|(k, ..)| *k == key) {
            Some(entry) => entry.3.push(privilege.clone()),
            None => self.0.push((key, database.clone(), table.clone(), vec![privilege.clone()])),
        }
    }

    fn into_json(self) -> Value {
        Value::Array(
            self.0
                .into_iter()
                .map(|(_, database, table, privileges)| json!({ "database": database, "table": table, "privileges": privileges }))
                .collect(),
        )
    }
}

fn privileges_json(server: Map<String, Value>, tables: Value, advanced: Value) -> Value {
    json!({ "serverPrivileges": server, "tablePrivileges": tables, "advanced": advanced })
}

fn js_strings(values: &[Value]) -> Vec<String> {
    values.iter().map(js_string).collect()
}

// â”€â”€ MySQL â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

pub async fn list_users_mysql(s: &mut dyn Session) -> DriverResult<Value> {
    let users = exec(s, "SELECT User AS username, Host AS host, plugin FROM mysql.user ORDER BY User, Host", &[]).await?;
    let count = exec(s, "SELECT COUNT(*) AS count FROM mysql.user", &[]).await?;
    let count = count.rows.first().and_then(|r| r.get("count")).map(js_to_number).unwrap_or(f64::NAN);
    Ok(json!({ "users": users.rows, "count": js_num(count) }))
}

pub async fn get_privileges_mysql(s: &mut dyn Session, username: &str, host: &str) -> DriverResult<Value> {
    let cols = MYSQL_PRIV_COLS.iter().map(|(c, _)| *c).collect::<Vec<_>>().join(", ");
    let sql = format!(
        "SELECT {cols}, max_questions, max_updates, max_connections, max_user_connections FROM mysql.user WHERE User = ? AND Host = ?"
    );
    let params = [json!(username), json!(host)];
    let res = exec(s, &sql, &params).await?;
    let Some(row) = res.rows.first() else {
        return Err(DriverError::new(format!("User '{username}'@'{host}' not found")));
    };
    let mut server = Map::new();
    for (col, privilege) in MYSQL_PRIV_COLS {
        server.insert(privilege.to_string(), Value::Bool(row.get(col).and_then(Value::as_str) == Some("Y")));
    }
    let tables = exec(
        s,
        "SELECT Db AS `database`, Table_name AS `table`, Table_priv AS privileges FROM mysql.tables_priv WHERE User = ? AND Host = ?",
        &params,
    )
    .await?;
    let tables: Vec<Value> = tables
        .rows
        .iter()
        .map(|r| {
            let privileges: Vec<String> = if js_truthy(get(r, "privileges")) {
                js_string(get(r, "privileges"))
                    .split(',')
                    .map(|p| p.trim().to_uppercase())
                    .filter(|p| !p.is_empty())
                    .collect()
            } else {
                vec![]
            };
            json!({ "database": get(r, "database"), "table": get(r, "table"), "privileges": privileges })
        })
        .collect();
    let num = |key: &str| js_num(not_null(get(row, key)).map(js_to_number).unwrap_or(0.0));
    Ok(privileges_json(
        server,
        Value::Array(tables),
        json!({
            "maxQueriesPerHour": num("max_questions"),
            "maxUpdatesPerHour": num("max_updates"),
            "maxConnectionsPerHour": num("max_connections"),
            "maxUserConnections": num("max_user_connections"),
        }),
    ))
}

async fn apply_mysql_server_privs(
    s: &mut dyn Session,
    username: &str,
    host: &str,
    privs: &[(String, bool)],
) -> DriverResult<()> {
    let user = [json!(username), json!(host)];
    exec(s, "REVOKE ALL PRIVILEGES, GRANT OPTION FROM ?@?", &user).await?;
    let granted: Vec<&str> =
        privs.iter().filter(|(_, v)| *v).map(|(p, _)| p.as_str()).filter(|p| *p != "GRANT OPTION").collect();
    assert_privileges(&granted)?;
    let with_grant = priv_flag(privs, "GRANT OPTION").unwrap_or(false);
    if !granted.is_empty() {
        let suffix = if with_grant { " WITH GRANT OPTION" } else { "" };
        exec(s, &format!("GRANT {} ON *.* TO ?@?{suffix}", granted.join(", ")), &user).await?;
    } else if with_grant {
        exec(s, "GRANT USAGE ON *.* TO ?@? WITH GRANT OPTION", &user).await?;
    }
    Ok(())
}

async fn apply_mysql_table_privs(s: &mut dyn Session, username: &str, host: &str, input: &UserInput) -> DriverResult<()> {
    let user = [json!(username), json!(host)];
    let existing = exec(s, "SELECT Db, Table_name FROM mysql.tables_priv WHERE User = ? AND Host = ?", &user).await?;
    for r in &existing.rows {
        let sql = format!(
            "REVOKE ALL PRIVILEGES ON {}.{} FROM ?@?",
            escape_mysql_id(&js_string(get(r, "Db")))?,
            escape_mysql_id(&js_string(get(r, "Table_name")))?
        );
        exec(s, &sql, &user).await?;
    }
    for tp in &input.table_privileges {
        if tp.privileges.is_empty() {
            continue;
        }
        let names: Vec<&str> = tp.privileges.iter().map(String::as_str).filter(|p| *p != "GRANT").collect();
        assert_privileges(&names)?;
        let with_grant = tp.privileges.iter().any(|p| p == "GRANT");
        if !names.is_empty() {
            let sql = format!(
                "GRANT {} ON {}.{} TO ?@?{}",
                names.join(", "),
                escape_mysql_id(&tp.database)?,
                escape_mysql_id(&tp.table)?,
                if with_grant { " WITH GRANT OPTION" } else { "" }
            );
            exec(s, &sql, &user).await?;
        }
    }
    Ok(())
}

async fn mysql_limits_and_flush(s: &mut dyn Session, username: &str, input: &UserInput) -> DriverResult<()> {
    let a = &input.advanced;
    let n = |v: Option<f64>| js_num(v.unwrap_or(0.0));
    exec(
        s,
        "ALTER USER ?@? WITH MAX_QUERIES_PER_HOUR ? MAX_UPDATES_PER_HOUR ? MAX_CONNECTIONS_PER_HOUR ? MAX_USER_CONNECTIONS ?",
        &[
            json!(username),
            json!(input.host),
            n(a.max_queries_per_hour),
            n(a.max_updates_per_hour),
            n(a.max_connections_per_hour),
            n(a.max_user_connections),
        ],
    )
    .await?;
    exec(s, "FLUSH PRIVILEGES", &[]).await?;
    Ok(())
}

pub async fn create_user_mysql(s: &mut dyn Session, username: &str, input: &UserInput) -> DriverResult<()> {
    let password = input.password.as_deref().unwrap_or_default();
    exec(s, "CREATE USER ?@? IDENTIFIED BY ?", &[json!(username), json!(input.host), json!(password)]).await?;
    apply_mysql_server_privs(s, username, &input.host, &input.server_privileges).await?;
    apply_mysql_table_privs(s, username, &input.host, input).await?;
    mysql_limits_and_flush(s, username, input).await
}

pub async fn update_user_mysql(s: &mut dyn Session, username: &str, input: &UserInput) -> DriverResult<()> {
    if let Some(password) = input.password.as_deref().filter(|p| !p.is_empty()) {
        exec(s, "ALTER USER ?@? IDENTIFIED BY ?", &[json!(username), json!(input.host), json!(password)]).await?;
    }
    apply_mysql_server_privs(s, username, &input.host, &input.server_privileges).await?;
    apply_mysql_table_privs(s, username, &input.host, input).await?;
    mysql_limits_and_flush(s, username, input).await
}

pub async fn drop_user_mysql(s: &mut dyn Session, username: &str, host: &str) -> DriverResult<()> {
    exec(s, "DROP USER ?@?", &[json!(username), json!(host)]).await?;
    exec(s, "FLUSH PRIVILEGES", &[]).await?;
    Ok(())
}

// â”€â”€ PostgreSQL â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

const PG_TABLE_GRANTS: &str = "SELECT table_schema AS \"schema\", table_name AS \"table\", privilege_type AS privilege FROM information_schema.role_table_grants WHERE grantee = $1";

pub async fn list_users_pg(s: &mut dyn Session) -> DriverResult<Value> {
    let users = exec(s, "SELECT rolname AS username, rolcanlogin FROM pg_roles ORDER BY rolname", &[]).await?;
    let count = exec(s, "SELECT COUNT(*)::int AS count FROM pg_roles", &[]).await?;
    let count = count.rows.first().map(|r| get(r, "count").clone()).unwrap_or(Value::Null);
    Ok(json!({ "users": users.rows, "count": count }))
}

pub async fn get_privileges_pg(s: &mut dyn Session, username: &str) -> DriverResult<Value> {
    let res = exec(
        s,
        "SELECT rolsuper, rolcreatedb, rolcreaterole, rolcanlogin, rolreplication, rolbypassrls, rolconnlimit FROM pg_roles WHERE rolname = $1",
        &[json!(username)],
    )
    .await?;
    let Some(role) = res.rows.first() else {
        return Err(DriverError::new(format!("Role '{username}' not found")));
    };
    let flag = |col: &str| Value::Bool(js_truthy(get(role, col)));
    let server = json!({
        "SUPERUSER": flag("rolsuper"),
        "CREATEDB": flag("rolcreatedb"),
        "CREATEROLE": flag("rolcreaterole"),
        "LOGIN": flag("rolcanlogin"),
        "REPLICATION": flag("rolreplication"),
        "BYPASSRLS": flag("rolbypassrls"),
    });
    let tables = exec(s, PG_TABLE_GRANTS, &[json!(username)]).await?;
    let mut grouped = Grouped::default();
    for r in &tables.rows {
        let (schema, table) = (get(r, "schema"), get(r, "table"));
        grouped.push(format!("{}.{}", js_string(schema), js_string(table)), schema, table, get(r, "privilege"));
    }
    let conn_limit = not_null(get(role, "rolconnlimit")).map(js_to_number).unwrap_or(-1.0);
    let Value::Object(server) = server else { unreachable!() };
    Ok(privileges_json(server, grouped.into_json(), json!({ "connectionLimit": js_num(conn_limit) })))
}

/// Gives the transaction's outcome back after a ROLLBACK on error (whose own
/// failure replaces the original error, as in Node).
async fn rollback_on_error(s: &mut dyn Session, result: DriverResult<()>) -> DriverResult<()> {
    if let Err(e) = result {
        exec(s, "ROLLBACK", &[]).await?;
        return Err(e);
    }
    Ok(())
}

async fn pg_grant_tables(s: &mut dyn Session, username: &str, input: &UserInput) -> DriverResult<()> {
    for tp in &input.table_privileges {
        if tp.privileges.is_empty() {
            continue;
        }
        assert_privileges(&tp.privileges)?;
        let sql = format!("GRANT {} ON {}.{} TO {}", tp.privileges.join(", "), qi(&tp.database), qi(&tp.table), qi(username));
        exec(s, &sql, &[]).await?;
    }
    Ok(())
}

fn pg_opts(input: &UserInput) -> String {
    pg_role_opts(&input.server_privileges, input.advanced.connection_limit.unwrap_or(-1.0))
}

async fn create_pg_tx(s: &mut dyn Session, username: &str, input: &UserInput) -> DriverResult<()> {
    exec(s, "BEGIN", &[]).await?;
    let password = pg_escape_literal(input.password.as_deref().unwrap_or_default());
    exec(s, &format!("CREATE ROLE {} WITH {} PASSWORD {password}", qi(username), pg_opts(input)), &[]).await?;
    pg_grant_tables(s, username, input).await?;
    exec(s, "COMMIT", &[]).await?;
    Ok(())
}

pub async fn create_user_pg(s: &mut dyn Session, username: &str, input: &UserInput) -> DriverResult<()> {
    let result = create_pg_tx(s, username, input).await;
    rollback_on_error(s, result).await
}

async fn update_pg_tx(s: &mut dyn Session, username: &str, input: &UserInput) -> DriverResult<()> {
    let role = qi(username);
    exec(s, "BEGIN", &[]).await?;
    exec(s, &format!("ALTER ROLE {role} WITH {}", pg_opts(input)), &[]).await?;
    if let Some(password) = input.password.as_deref().filter(|p| !p.is_empty()) {
        exec(s, &format!("ALTER ROLE {role} WITH PASSWORD {}", pg_escape_literal(password)), &[]).await?;
    }
    let existing = exec(s, PG_TABLE_GRANTS, &[json!(username)]).await?;
    // Keyed by a JSON tuple: splitting "schema.table" on '.' broke dotted names.
    let mut grouped = Grouped::default();
    for r in &existing.rows {
        let (schema, table) = (get(r, "schema"), get(r, "table"));
        let key = Value::Array(vec![schema.clone(), table.clone()]).to_string();
        grouped.push(key, schema, table, get(r, "privilege"));
    }
    for (_, schema, table, privileges) in grouped.0 {
        let privileges = js_strings(&privileges);
        assert_privileges(&privileges)?;
        let sql = format!(
            "REVOKE {} ON {}.{} FROM {role}",
            privileges.join(", "),
            qi(&js_string(&schema)),
            qi(&js_string(&table))
        );
        exec(s, &sql, &[]).await?;
    }
    pg_grant_tables(s, username, input).await?;
    exec(s, "COMMIT", &[]).await?;
    Ok(())
}

pub async fn update_user_pg(s: &mut dyn Session, username: &str, input: &UserInput) -> DriverResult<()> {
    let result = update_pg_tx(s, username, input).await;
    rollback_on_error(s, result).await
}

pub async fn drop_user_pg(s: &mut dyn Session, username: &str) -> DriverResult<()> {
    exec(s, &format!("DROP ROLE {}", qi(username)), &[]).await.map(|_| ())
}

// â”€â”€ Oracle â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

const ORACLE_SYS_PRIVS: &str = "SELECT privilege FROM dba_sys_privs WHERE grantee = :1";
const ORACLE_TAB_PRIVS: &str = "SELECT owner, table_name, privilege FROM dba_tab_privs WHERE grantee = :1";

pub async fn list_users_oracle(s: &mut dyn Session) -> DriverResult<Value> {
    let res = exec(s, "SELECT username, account_status FROM dba_users ORDER BY username", &[]).await?;
    let count = exec(s, "SELECT COUNT(*) AS \"count\" FROM dba_users", &[]).await?;
    let users: Vec<Value> =
        res.rows.iter().map(|r| json!({ "username": cell(&res, r, 0), "status": cell(&res, r, 1) })).collect();
    let count = count.rows.first().map(|r| cell(&count, r, 0).clone()).unwrap_or(Value::Null);
    let count = not_null(&count).map(js_to_number).unwrap_or(0.0);
    Ok(json!({ "users": users, "count": js_num(count) }))
}

/// `Password must not contain double-quote characters`, checked before any
/// connection is taken (the password is interpolated in a quoted identifier).
pub fn check_oracle_password(password: Option<&str>) -> DriverResult<()> {
    if password.is_some_and(|p| p.contains('"')) {
        return Err(DriverError::new("Password must not contain double-quote characters"));
    }
    Ok(())
}

pub async fn get_privileges_oracle(s: &mut dyn Session, username: &str) -> DriverResult<Value> {
    let u = [json!(username.to_uppercase())];
    let sys = exec(s, ORACLE_SYS_PRIVS, &u).await?;
    let tab = exec(s, ORACLE_TAB_PRIVS, &u).await?;
    let prof = exec(s, "SELECT profile FROM dba_users WHERE username = :1", &u).await?;
    let Some(prof_row) = prof.rows.first() else {
        return Err(DriverError::new(format!("User '{username}' not found")));
    };
    let mut server = Map::new();
    for r in &sys.rows {
        server.insert(js_string(cell(&sys, r, 0)), Value::Bool(true));
    }
    let mut grouped = Grouped::default();
    for r in &tab.rows {
        let (owner, table) = (cell(&tab, r, 0), cell(&tab, r, 1));
        grouped.push(format!("{}.{}", js_string(owner), js_string(table)), owner, table, cell(&tab, r, 2));
    }
    let profile = not_null(cell(&prof, prof_row, 0)).cloned().unwrap_or_else(|| json!(""));
    Ok(privileges_json(server, grouped.into_json(), json!({ "profile": profile })))
}

async fn oracle_grants(s: &mut dyn Session, username: &str, input: &UserInput, server: bool) -> DriverResult<()> {
    let user = qi(username);
    if server {
        for (privilege, granted) in &input.server_privileges {
            if *granted {
                assert_privileges(&[privilege])?;
                exec(s, &format!("GRANT {privilege} TO {user}"), &[]).await?;
            }
        }
    } else {
        for tp in &input.table_privileges {
            for privilege in &tp.privileges {
                assert_privileges(&[privilege])?;
                let sql = format!("GRANT {privilege} ON {}.{} TO {user}", qi(&tp.database), qi(&tp.table));
                exec(s, &sql, &[]).await?;
            }
        }
    }
    Ok(())
}

pub async fn create_user_oracle(s: &mut dyn Session, username: &str, input: &UserInput) -> DriverResult<()> {
    let password = input.password.as_deref().unwrap_or_default();
    exec(s, &format!("CREATE USER {} IDENTIFIED BY \"{password}\"", qi(username)), &[]).await?;
    oracle_grants(s, username, input, true).await?;
    oracle_grants(s, username, input, false).await
}

pub async fn update_user_oracle(s: &mut dyn Session, username: &str, input: &UserInput) -> DriverResult<()> {
    let user = qi(username);
    if let Some(password) = input.password.as_deref().filter(|p| !p.is_empty()) {
        exec(s, &format!("ALTER USER {user} IDENTIFIED BY \"{password}\""), &[]).await?;
    }
    let u = [json!(username.to_uppercase())];
    let sys = exec(s, ORACLE_SYS_PRIVS, &u).await?;
    for r in &sys.rows {
        let privilege = js_string(cell(&sys, r, 0));
        assert_privileges(&[&privilege])?;
        exec(s, &format!("REVOKE {privilege} FROM {user}"), &[]).await?;
    }
    oracle_grants(s, username, input, true).await?;
    let tab = exec(s, ORACLE_TAB_PRIVS, &u).await?;
    for r in &tab.rows {
        let privilege = js_string(cell(&tab, r, 2));
        assert_privileges(&[&privilege])?;
        let sql = format!(
            "REVOKE {privilege} ON {}.{} FROM {user}",
            qi(&js_string(cell(&tab, r, 0))),
            qi(&js_string(cell(&tab, r, 1)))
        );
        exec(s, &sql, &[]).await?;
    }
    oracle_grants(s, username, input, false).await
}

pub async fn drop_user_oracle(s: &mut dyn Session, username: &str) -> DriverResult<()> {
    exec(s, &format!("DROP USER {} CASCADE", qi(username)), &[]).await.map(|_| ())
}

#[cfg(test)]
mod tests;
