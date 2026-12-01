//! Pure SQL helpers of routes/db-users.ts: identifier quoting, literal
//! escaping and the privilege keyword guard.

use std::sync::LazyLock;

use dblumi_driver::value::js_number_string;
use dblumi_driver::DriverError;
use regex::Regex;
use serde_json::{Map, Value};

/// MySQL `mysql.user` column → SQL privilege name, in the Node order.
pub const MYSQL_PRIV_COLS: [(&str, &str); 28] = [
    ("Select_priv", "SELECT"),
    ("Insert_priv", "INSERT"),
    ("Update_priv", "UPDATE"),
    ("Delete_priv", "DELETE"),
    ("Create_priv", "CREATE"),
    ("Drop_priv", "DROP"),
    ("Reload_priv", "RELOAD"),
    ("Shutdown_priv", "SHUTDOWN"),
    ("Process_priv", "PROCESS"),
    ("File_priv", "FILE"),
    ("Grant_priv", "GRANT OPTION"),
    ("References_priv", "REFERENCES"),
    ("Index_priv", "INDEX"),
    ("Alter_priv", "ALTER"),
    ("Show_db_priv", "SHOW DATABASES"),
    ("Super_priv", "SUPER"),
    ("Create_tmp_table_priv", "CREATE TEMPORARY TABLES"),
    ("Lock_tables_priv", "LOCK TABLES"),
    ("Execute_priv", "EXECUTE"),
    ("Repl_slave_priv", "REPLICATION SLAVE"),
    ("Repl_client_priv", "REPLICATION CLIENT"),
    ("Create_view_priv", "CREATE VIEW"),
    ("Show_view_priv", "SHOW VIEW"),
    ("Create_routine_priv", "CREATE ROUTINE"),
    ("Alter_routine_priv", "ALTER ROUTINE"),
    ("Create_user_priv", "CREATE USER"),
    ("Event_priv", "EVENT"),
    ("Trigger_priv", "TRIGGER"),
];

/// Double-quoted identifier (PostgreSQL, Oracle). Schema and table names are read
/// back from the database itself: a table named `x" FROM PUBLIC; ALTER ROLE …`
/// must stay a name, never become SQL.
pub fn qi(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

static PRIVILEGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z _]*$").unwrap());

/// Privilege keywords are interpolated, not bound: letters, spaces and underscores only.
pub fn assert_privileges<S: AsRef<str>>(privileges: &[S]) -> Result<(), DriverError> {
    for p in privileges {
        let p = p.as_ref();
        if !PRIVILEGE.is_match(p) {
            return Err(DriverError::new(format!("Invalid privilege: {p}")));
        }
    }
    Ok(())
}

/// Backquoted MySQL identifier; names containing a backquote are refused.
pub fn escape_mysql_id(name: &str) -> Result<String, DriverError> {
    if name.contains('`') {
        return Err(DriverError::new(format!("Invalid identifier: {name}")));
    }
    Ok(format!("`{name}`"))
}

/// `client.escapeLiteral` of node-postgres (note the leading space of ` E'…'`).
pub fn pg_escape_literal(s: &str) -> String {
    let mut has_backslash = false;
    let mut escaped = String::with_capacity(s.len() + 2);
    escaped.push('\'');
    for c in s.chars() {
        match c {
            '\'' => escaped.push_str("''"),
            '\\' => {
                escaped.push_str("\\\\");
                has_backslash = true;
            }
            c => escaped.push(c),
        }
    }
    escaped.push('\'');
    if has_backslash {
        escaped.insert_str(0, " E");
    }
    escaped
}

/// `privs[name]` of a parsed `z.record(z.string(), z.boolean())`.
pub fn priv_flag(privs: &[(String, bool)], name: &str) -> Option<bool> {
    privs.iter().find(|(k, _)| k == name).map(|(_, v)| *v)
}

/// `pgRoleOpts`: the role attributes of CREATE/ALTER ROLE.
pub fn pg_role_opts(privs: &[(String, bool)], conn_limit: f64) -> String {
    let flag = |name: &str| priv_flag(privs, name).unwrap_or(false);
    let opt = |name: &'static str, no: &'static str| if flag(name) { name } else { no };
    [
        opt("SUPERUSER", "NOSUPERUSER"),
        opt("CREATEDB", "NOCREATEDB"),
        opt("CREATEROLE", "NOCREATEROLE"),
        opt("LOGIN", "NOLOGIN"),
        opt("REPLICATION", "NOREPLICATION"),
        opt("BYPASSRLS", "NOBYPASSRLS"),
    ]
    .join(" ")
        + &format!(" CONNECTION LIMIT {}", js_number_string(conn_limit))
}

/// The entries of a JS object built from `map`, in JS property order:
/// array-index keys first (ascending), then the others in insertion order.
pub fn js_entries(map: &Map<String, Value>) -> Vec<(&String, &Value)> {
    fn index(k: &str) -> Option<u32> {
        let n: u32 = k.parse().ok()?;
        (n != u32::MAX && n.to_string() == k).then_some(n)
    }
    let mut indexed: Vec<_> = map.iter().filter_map(|(k, v)| index(k).map(|n| (n, k, v))).collect();
    indexed.sort_by_key(|(n, _, _)| *n);
    indexed
        .into_iter()
        .map(|(_, k, v)| (k, v))
        .chain(map.iter().filter(|(k, _)| index(k).is_none()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn quotes_identifiers() {
        assert_eq!(qi("users"), "\"users\"");
        assert_eq!(qi("x\" FROM PUBLIC; --"), "\"x\"\" FROM PUBLIC; --\"");
    }

    #[test]
    fn guards_privilege_keywords() {
        assert!(assert_privileges(&["SELECT", "GRANT OPTION", "CREATE_TMP"]).is_ok());
        assert_eq!(assert_privileges(&["SELECT", "ALL; DROP"]).unwrap_err().message, "Invalid privilege: ALL; DROP");
        assert_eq!(assert_privileges(&[""]).unwrap_err().message, "Invalid privilege: ");
        assert_eq!(assert_privileges(&[" SELECT"]).unwrap_err().message, "Invalid privilege:  SELECT");
        assert!(assert_privileges(&["SELECT\n"]).is_err());
    }

    #[test]
    fn escapes_mysql_identifiers() {
        assert_eq!(escape_mysql_id("my db").unwrap(), "`my db`");
        assert_eq!(escape_mysql_id("a`b").unwrap_err().message, "Invalid identifier: a`b");
    }

    #[test]
    fn escapes_pg_literals_like_node_postgres() {
        assert_eq!(pg_escape_literal("s3cret"), "'s3cret'");
        assert_eq!(pg_escape_literal("it's"), "'it''s'");
        assert_eq!(pg_escape_literal("a\\b'c"), " E'a\\\\b''c'");
        assert_eq!(pg_escape_literal(""), "''");
    }

    #[test]
    fn builds_pg_role_options() {
        let privs = vec![("LOGIN".to_string(), true), ("SUPERUSER".to_string(), false), ("CREATEDB".to_string(), true)];
        assert_eq!(
            pg_role_opts(&privs, -1.0),
            "NOSUPERUSER CREATEDB NOCREATEROLE LOGIN NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1"
        );
        assert_eq!(pg_role_opts(&[], 1e21), "NOSUPERUSER NOCREATEDB NOCREATEROLE NOLOGIN NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 1e+21");
    }

    #[test]
    fn orders_entries_like_js_objects() {
        let v = json!({ "b": 1, "10": 2, "a": 3, "2": 4, "01": 5, "4294967295": 6 });
        let keys: Vec<_> = js_entries(v.as_object().unwrap()).into_iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["2", "10", "b", "a", "01", "4294967295"]);
    }
}
