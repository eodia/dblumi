//! Server activity ("Supervision"): the sessions of a database server, the
//! lock waits between them, and cancelling a query / ending a session.
//!
//! PostgreSQL, MySQL/MariaDB, SQL Server and Oracle are read with plain SQL
//! on a [`Session`](crate::Session) of the pool; the other drivers report
//! `supported: false`. Session ids are validated strictly before being
//! inlined into the statements (see [`parse_session_id`]).

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

use crate::{DbDriver, DriverError, DriverPool, DriverResult, Row};

/// What a driver can do on the activity of its server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub supported: bool,
    pub can_cancel: bool,
    pub can_kill: bool,
}

pub fn capabilities(kind: DbDriver) -> Capabilities {
    match kind {
        DbDriver::Postgresql | DbDriver::Mysql => Capabilities { supported: true, can_cancel: true, can_kill: true },
        DbDriver::Mssql | DbDriver::Oracle => Capabilities { supported: true, can_cancel: false, can_kill: true },
        _ => Capabilities::default(),
    }
}

/// One server session, normalized across drivers.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivitySession {
    /// `pid` (PostgreSQL), thread id (MySQL), `spid` (SQL Server), `"sid,serial#"` (Oracle).
    pub id: String,
    pub user: Option<String>,
    pub database: Option<String>,
    pub application: Option<String>,
    pub client: Option<String>,
    pub state: Option<String>,
    pub wait: Option<String>,
    pub started_at: Option<String>,
    pub query_started_at: Option<String>,
    /// Running time of the current statement (or open transaction), when active.
    pub duration_ms: Option<u64>,
    pub query: Option<String>,
    pub blocked_by: Vec<String>,
    pub active: bool,
}

/// A session waiting on a lock held by another.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockWait {
    pub blocked_id: String,
    pub blocking_id: String,
    pub lock_type: Option<String>,
    pub mode: Option<String>,
    pub object: Option<String>,
    pub wait_ms: Option<u64>,
}

/// `GET /api/v1/connections/{id}/activity`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub supported: bool,
    pub can_cancel: bool,
    pub can_kill: bool,
    pub sessions: Vec<ActivitySession>,
    pub locks: Vec<LockWait>,
    /// Why the locks could not be read (missing privilege, old server…).
    pub locks_error: Option<String>,
}

impl Activity {
    pub fn unsupported() -> Self {
        Self::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionAction {
    /// Interrupts the running statement, the session stays.
    Cancel,
    /// Ends the session.
    Kill,
}

/// A validated session id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionId {
    Number(u64),
    Oracle { sid: u64, serial: u64 },
}

impl SessionId {
    fn sid(self) -> u64 {
        match self {
            SessionId::Number(n) => n,
            SessionId::Oracle { sid, .. } => sid,
        }
    }
}

static NUMERIC_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{1,10}$").unwrap());
static ORACLE_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{1,10}),(\d{1,10})$").unwrap());

fn invalid_id() -> DriverError {
    DriverError::new("Identifiant de session invalide.").with_code("INVALID_ID")
}

/// Numeric for PostgreSQL, MySQL and SQL Server, `sid,serial#` for Oracle;
/// anything else is refused (the id is inlined into the statement).
pub fn parse_session_id(kind: DbDriver, raw: &str) -> DriverResult<SessionId> {
    let num = |s: &str| s.parse::<u64>().ok().filter(|n| *n > 0).ok_or_else(invalid_id);
    match kind {
        DbDriver::Postgresql | DbDriver::Mysql | DbDriver::Mssql if NUMERIC_ID.is_match(raw) => Ok(SessionId::Number(num(raw)?)),
        DbDriver::Oracle => {
            let c = ORACLE_ID.captures(raw).ok_or_else(invalid_id)?;
            Ok(SessionId::Oracle { sid: num(&c[1])?, serial: num(&c[2])? })
        }
        _ => Err(invalid_id()),
    }
}

/// The statement cancelling / ending a session; `None` when the driver cannot.
pub fn action_sql(kind: DbDriver, action: SessionAction, id: SessionId) -> Option<String> {
    match (kind, action, id) {
        (DbDriver::Postgresql, SessionAction::Cancel, SessionId::Number(n)) => Some(format!("SELECT pg_cancel_backend({n}) AS ok")),
        (DbDriver::Postgresql, SessionAction::Kill, SessionId::Number(n)) => Some(format!("SELECT pg_terminate_backend({n}) AS ok")),
        (DbDriver::Mysql, SessionAction::Cancel, SessionId::Number(n)) => Some(format!("KILL QUERY {n}")),
        (DbDriver::Mysql, SessionAction::Kill, SessionId::Number(n)) => Some(format!("KILL {n}")),
        (DbDriver::Mssql, SessionAction::Kill, SessionId::Number(n)) => Some(format!("KILL {n}")),
        (DbDriver::Oracle, SessionAction::Kill, SessionId::Oracle { sid, serial }) => {
            Some(format!("ALTER SYSTEM KILL SESSION '{sid},{serial}' IMMEDIATE"))
        }
        _ => None,
    }
}

/// The id of the session running the statements (never to be ended).
fn own_id_sql(kind: DbDriver) -> Option<&'static str> {
    match kind {
        DbDriver::Postgresql => Some("SELECT pg_backend_pid() AS id"),
        DbDriver::Mysql => Some("SELECT CONNECTION_ID() AS id"),
        DbDriver::Mssql => Some("SELECT @@SPID AS id"),
        DbDriver::Oracle => Some("SELECT SYS_CONTEXT('USERENV', 'SID') AS \"id\" FROM dual"),
        _ => None,
    }
}

/// Every statement returns the columns read by [`session_from_row`].
pub fn sessions_sql(kind: DbDriver) -> Option<&'static str> {
    match kind {
        DbDriver::Postgresql => Some(PG_SESSIONS),
        DbDriver::Mysql => Some(MYSQL_SESSIONS),
        DbDriver::Mssql => Some(MSSQL_SESSIONS),
        DbDriver::Oracle => Some(ORACLE_SESSIONS),
        _ => None,
    }
}

/// Alternatives tried in order (MySQL 8 `performance_schema`, then the
/// MariaDB / MySQL 5.7 `information_schema` tables).
pub fn locks_sql(kind: DbDriver) -> &'static [&'static str] {
    match kind {
        DbDriver::Postgresql => &[PG_LOCKS],
        DbDriver::Mysql => &[MYSQL8_LOCKS, MYSQL57_LOCKS],
        DbDriver::Mssql => &[MSSQL_LOCKS],
        DbDriver::Oracle => &[ORACLE_LOCKS],
        _ => &[],
    }
}

const PG_SESSIONS: &str = r#"SELECT pid AS id, usename AS user_name, datname AS database_name, application_name AS application,
  COALESCE(host(client_addr), CASE WHEN client_port = -1 THEN 'local' END) AS client,
  state, NULLIF(concat_ws(': ', wait_event_type, wait_event), '') AS wait,
  to_char(backend_start AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS started_at,
  to_char(query_start AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS query_started_at,
  CASE WHEN state IS DISTINCT FROM 'idle' AND query_start IS NOT NULL
    THEN (EXTRACT(EPOCH FROM clock_timestamp() - query_start) * 1000)::float8 END AS duration_ms,
  query, array_to_string(pg_blocking_pids(pid), ',') AS blocked_by,
  COALESCE(state, 'idle') <> 'idle' AS active
FROM pg_stat_activity
WHERE pid <> pg_backend_pid() AND backend_type = 'client backend'
ORDER BY duration_ms DESC NULLS LAST, pid"#;

const PG_LOCKS: &str = r#"SELECT w.pid AS blocked_id, b.pid AS blocking_id, l.locktype AS lock_type, l.mode AS mode,
  CASE WHEN l.relation IS NOT NULL THEN l.relation::regclass::text ELSE l.locktype END AS object,
  (EXTRACT(EPOCH FROM clock_timestamp() - COALESCE(w.state_change, w.query_start)) * 1000)::float8 AS wait_ms
FROM pg_stat_activity w
CROSS JOIN LATERAL unnest(pg_blocking_pids(w.pid)) AS b(pid)
LEFT JOIN LATERAL (SELECT locktype, mode, relation FROM pg_locks WHERE pid = w.pid AND NOT granted LIMIT 1) l ON true
WHERE w.pid <> pg_backend_pid()"#;

const MYSQL_SESSIONS: &str = r#"SELECT ID AS id, USER AS user_name, DB AS database_name, NULL AS application, HOST AS client,
  COMMAND AS state, STATE AS wait, NULL AS started_at, NULL AS query_started_at,
  CASE WHEN COMMAND NOT IN ('Sleep', 'Daemon', 'Binlog Dump') THEN TIME * 1000 END AS duration_ms,
  INFO AS query, NULL AS blocked_by,
  CASE WHEN COMMAND IN ('Sleep', 'Daemon') THEN 0 ELSE 1 END AS active
FROM information_schema.PROCESSLIST
WHERE ID <> CONNECTION_ID()
ORDER BY duration_ms DESC, ID"#;

const MYSQL8_LOCKS: &str = r#"SELECT rt.PROCESSLIST_ID AS blocked_id, bt.PROCESSLIST_ID AS blocking_id, l.LOCK_TYPE AS lock_type,
  l.LOCK_MODE AS mode, CONCAT_WS('.', l.OBJECT_SCHEMA, l.OBJECT_NAME) AS object, NULL AS wait_ms
FROM performance_schema.data_lock_waits w
JOIN performance_schema.threads rt ON rt.THREAD_ID = w.REQUESTING_THREAD_ID
JOIN performance_schema.threads bt ON bt.THREAD_ID = w.BLOCKING_THREAD_ID
LEFT JOIN performance_schema.data_locks l ON l.ENGINE_LOCK_ID = w.REQUESTING_ENGINE_LOCK_ID AND l.ENGINE = w.ENGINE"#;

const MYSQL57_LOCKS: &str = r#"SELECT r.trx_mysql_thread_id AS blocked_id, b.trx_mysql_thread_id AS blocking_id, l.lock_type AS lock_type,
  l.lock_mode AS mode, l.lock_table AS object, TIMESTAMPDIFF(SECOND, r.trx_wait_started, NOW()) * 1000 AS wait_ms
FROM information_schema.INNODB_LOCK_WAITS w
JOIN information_schema.INNODB_TRX r ON r.trx_id = w.requesting_trx_id
JOIN information_schema.INNODB_TRX b ON b.trx_id = w.blocking_trx_id
LEFT JOIN information_schema.INNODB_LOCKS l ON l.lock_id = w.requested_lock_id"#;

const MSSQL_SESSIONS: &str = r#"SELECT s.session_id AS id, s.login_name AS user_name, DB_NAME(COALESCE(r.database_id, s.database_id)) AS database_name,
  s.program_name AS application, COALESCE(c.client_net_address, s.host_name) AS client,
  COALESCE(r.status, s.status) AS state, r.wait_type AS wait,
  CONVERT(varchar(33), DATEADD(minute, DATEDIFF(minute, SYSDATETIME(), SYSUTCDATETIME()), s.login_time), 126) + 'Z' AS started_at,
  CONVERT(varchar(33), DATEADD(minute, DATEDIFF(minute, SYSDATETIME(), SYSUTCDATETIME()), r.start_time), 126) + 'Z' AS query_started_at,
  r.total_elapsed_time AS duration_ms,
  t.text AS query,
  CAST(NULLIF(r.blocking_session_id, 0) AS varchar(12)) AS blocked_by,
  CASE WHEN r.session_id IS NULL THEN 0 ELSE 1 END AS active
FROM sys.dm_exec_sessions s
LEFT JOIN sys.dm_exec_requests r ON r.session_id = s.session_id
OUTER APPLY (SELECT TOP 1 ec.client_net_address FROM sys.dm_exec_connections ec WHERE ec.session_id = s.session_id) c
OUTER APPLY sys.dm_exec_sql_text(r.sql_handle) t
WHERE s.is_user_process = 1 AND s.session_id <> @@SPID
ORDER BY r.total_elapsed_time DESC, s.session_id"#;

const MSSQL_LOCKS: &str = r#"SELECT r.session_id AS blocked_id, r.blocking_session_id AS blocking_id, r.wait_type AS lock_type,
  (SELECT TOP 1 tl.request_mode FROM sys.dm_tran_locks tl WHERE tl.request_session_id = r.session_id AND tl.request_status = 'WAIT') AS mode,
  r.wait_resource AS object, r.wait_time AS wait_ms
FROM sys.dm_exec_requests r
WHERE r.blocking_session_id <> 0 AND r.session_id <> @@SPID"#;

// v$session dates are in the server's OS time zone, shifted to UTC here.
const ORACLE_SESSIONS: &str = r#"SELECT s.sid || ',' || s.serial# AS "id", s.username AS "user_name", s.schemaname AS "database_name",
  s.program AS "application", s.machine AS "client", s.status AS "state",
  CASE WHEN s.wait_class <> 'Idle' THEN s.event END AS "wait",
  TO_CHAR(s.logon_time + (CAST(SYS_EXTRACT_UTC(SYSTIMESTAMP) AS DATE) - SYSDATE), 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "started_at",
  TO_CHAR(s.sql_exec_start + (CAST(SYS_EXTRACT_UTC(SYSTIMESTAMP) AS DATE) - SYSDATE), 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "query_started_at",
  CASE WHEN s.status = 'ACTIVE' THEN s.last_call_et * 1000 END AS "duration_ms",
  q.sql_text AS "query",
  (SELECT b.sid || ',' || b.serial# FROM v$session b WHERE b.sid = s.blocking_session AND ROWNUM = 1) AS "blocked_by",
  CASE WHEN s.status = 'ACTIVE' THEN 1 ELSE 0 END AS "active"
FROM v$session s
LEFT JOIN v$sql q ON q.sql_id = s.sql_id AND q.child_number = s.sql_child_number
WHERE s.type = 'USER' AND s.sid <> TO_NUMBER(SYS_CONTEXT('USERENV', 'SID'))
ORDER BY "duration_ms" DESC NULLS LAST, s.sid"#;

const ORACLE_LOCKS: &str = r#"SELECT s.sid || ',' || s.serial# AS "blocked_id", b.sid || ',' || b.serial# AS "blocking_id",
  s.event AS "lock_type", NULL AS "mode",
  (SELECT o.owner || '.' || o.object_name FROM all_objects o WHERE o.object_id = s.row_wait_obj#) AS "object",
  s.seconds_in_wait * 1000 AS "wait_ms"
FROM v$session s JOIN v$session b ON b.sid = s.blocking_session
WHERE s.blocking_session IS NOT NULL"#;

fn text(row: &Row, key: &str) -> Option<String> {
    match row.get(key)? {
        Value::Null => None,
        Value::String(s) => Some(s.clone()).filter(|s| !s.is_empty()),
        Value::Number(n) => Some(match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
            _ => n.to_string(),
        }),
        Value::Bool(b) => Some(b.to_string()),
        other => Some(other.to_string()),
    }
}

fn millis(row: &Row, key: &str) -> Option<u64> {
    let n = match row.get(key)? {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (n.is_finite()).then(|| n.max(0.0).round() as u64)
}

fn flag(row: &Row, key: &str) -> bool {
    match row.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => matches!(s.as_str(), "1" | "t" | "true" | "TRUE"),
        _ => false,
    }
}

/// Reads one row of a [`sessions_sql`] statement.
pub fn session_from_row(row: &Row) -> Option<ActivitySession> {
    Some(ActivitySession {
        id: text(row, "id")?,
        user: text(row, "user_name"),
        database: text(row, "database_name"),
        application: text(row, "application"),
        client: text(row, "client"),
        state: text(row, "state"),
        wait: text(row, "wait"),
        started_at: text(row, "started_at"),
        query_started_at: text(row, "query_started_at"),
        duration_ms: millis(row, "duration_ms"),
        query: text(row, "query"),
        blocked_by: text(row, "blocked_by")
            .map(|s| s.split(',').map(str::trim).filter(|p| !p.is_empty()).map(str::to_string).collect())
            .unwrap_or_default(),
        active: flag(row, "active"),
    })
}

/// Reads one row of a [`locks_sql`] statement.
pub fn lock_from_row(row: &Row) -> Option<LockWait> {
    Some(LockWait {
        blocked_id: text(row, "blocked_id")?,
        blocking_id: text(row, "blocking_id")?,
        lock_type: text(row, "lock_type"),
        mode: text(row, "mode"),
        object: text(row, "object"),
        wait_ms: millis(row, "wait_ms"),
    })
}

/// Completes `blockedBy` from the lock waits (MySQL only knows them there).
pub fn link_blockers(sessions: &mut [ActivitySession], locks: &[LockWait]) {
    for lock in locks {
        if let Some(s) = sessions.iter_mut().find(|s| s.id == lock.blocked_id) {
            if !s.blocked_by.contains(&lock.blocking_id) {
                s.blocked_by.push(lock.blocking_id.clone());
            }
        }
    }
}

/// Default [`DriverPool::activity`].
pub async fn read<P: DriverPool + ?Sized>(pool: &P) -> DriverResult<Activity> {
    let kind = pool.kind();
    let caps = capabilities(kind);
    let Some(sql) = sessions_sql(kind).filter(|_| caps.supported) else { return Ok(Activity::unsupported()) };
    let mut session = pool.session().await?;
    let sessions = match session.query(sql, &[]).await {
        Ok(out) => out.rows.iter().filter_map(session_from_row).collect::<Vec<_>>(),
        Err(e) => {
            session.close(true).await;
            return Err(e);
        }
    };
    let mut locks = None;
    let mut locks_error = None;
    let mut failed = false;
    for sql in locks_sql(kind) {
        match session.query(sql, &[]).await {
            Ok(out) => {
                locks = Some(out.rows.iter().filter_map(lock_from_row).collect::<Vec<_>>());
                break;
            }
            Err(e) => {
                failed = true;
                locks_error = Some(e.message_or("Locks unavailable"));
            }
        }
    }
    session.close(failed).await;
    if locks.is_some() {
        locks_error = None;
    }
    let locks = locks.unwrap_or_default();
    let mut sessions = sessions;
    link_blockers(&mut sessions, &locks);
    Ok(Activity { supported: true, can_cancel: caps.can_cancel, can_kill: caps.can_kill, sessions, locks, locks_error })
}

/// Default [`DriverPool::end_session`]: refuses the session running the
/// statement itself, then cancels / ends `raw_id`.
pub async fn end<P: DriverPool + ?Sized>(pool: &P, raw_id: &str, action: SessionAction) -> DriverResult<()> {
    let kind = pool.kind();
    let what = match action {
        SessionAction::Cancel => "Annulation de requête",
        SessionAction::Kill => "Arrêt de session",
    };
    let id = parse_session_id(kind, raw_id)?;
    let (Some(sql), Some(own_sql)) = (action_sql(kind, action, id), own_id_sql(kind)) else {
        return Err(DriverError::unsupported(what, kind));
    };
    let mut session = pool.session().await?;
    let result = async {
        let own = session.query(own_sql, &[]).await?;
        let own_id = own.rows.first().and_then(|r| text(r, "id")).and_then(|s| s.parse::<u64>().ok());
        if own_id == Some(id.sid()) {
            return Err(DriverError::new("Impossible d'arrêter la session utilisée par dblumi.").with_code("OWN_SESSION"));
        }
        let out = session.query(&sql, &[]).await?;
        // pg_cancel_backend / pg_terminate_backend answer false for an unknown pid or a missing right.
        if kind == DbDriver::Postgresql && !out.rows.first().is_some_and(|r| flag(r, "ok")) {
            return Err(DriverError::new("Session introuvable ou droits insuffisants pour l'interrompre.").with_code("NOT_FOUND"));
        }
        Ok(())
    }
    .await;
    session.close(result.as_ref().is_err_and(|e| e.code.as_deref() != Some("OWN_SESSION") && e.code.as_deref() != Some("NOT_FOUND"))).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(v: Value) -> Row {
        match v {
            Value::Object(m) => m,
            _ => unreachable!(),
        }
    }

    #[test]
    fn numeric_ids_are_strict() {
        for kind in [DbDriver::Postgresql, DbDriver::Mysql, DbDriver::Mssql] {
            assert_eq!(parse_session_id(kind, "4242").unwrap(), SessionId::Number(4242));
            for bad in ["", "0", "-1", "12 ", "1;DROP TABLE x", "1,2", "1e3", "12345678901", "0x10"] {
                assert!(parse_session_id(kind, bad).is_err(), "{kind:?} accepted {bad:?}");
            }
        }
    }

    #[test]
    fn oracle_ids_are_sid_serial() {
        assert_eq!(parse_session_id(DbDriver::Oracle, "12,3456").unwrap(), SessionId::Oracle { sid: 12, serial: 3456 });
        for bad in ["12", "12,", ",3", "12,3,4", "12, 3", "12,3' IMMEDIATE --", "0,1"] {
            assert!(parse_session_id(DbDriver::Oracle, bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn other_drivers_have_no_ids() {
        for kind in [DbDriver::Sqlite, DbDriver::Mongodb, DbDriver::Redis, DbDriver::Trino, DbDriver::Snowflake] {
            assert!(parse_session_id(kind, "1").is_err());
            assert!(!capabilities(kind).supported);
            assert!(sessions_sql(kind).is_none());
        }
    }

    #[test]
    fn action_statements() {
        let n = SessionId::Number(42);
        assert_eq!(action_sql(DbDriver::Postgresql, SessionAction::Cancel, n).unwrap(), "SELECT pg_cancel_backend(42) AS ok");
        assert_eq!(action_sql(DbDriver::Postgresql, SessionAction::Kill, n).unwrap(), "SELECT pg_terminate_backend(42) AS ok");
        assert_eq!(action_sql(DbDriver::Mysql, SessionAction::Cancel, n).unwrap(), "KILL QUERY 42");
        assert_eq!(action_sql(DbDriver::Mysql, SessionAction::Kill, n).unwrap(), "KILL 42");
        assert_eq!(action_sql(DbDriver::Mssql, SessionAction::Kill, n).unwrap(), "KILL 42");
        assert_eq!(action_sql(DbDriver::Mssql, SessionAction::Cancel, n), None);
        let o = SessionId::Oracle { sid: 12, serial: 345 };
        assert_eq!(action_sql(DbDriver::Oracle, SessionAction::Kill, o).unwrap(), "ALTER SYSTEM KILL SESSION '12,345' IMMEDIATE");
        assert_eq!(action_sql(DbDriver::Oracle, SessionAction::Cancel, o), None);
        assert_eq!(action_sql(DbDriver::Oracle, SessionAction::Kill, n), None);
    }

    #[test]
    fn rows_are_normalized() {
        let s = session_from_row(&row(json!({
            "id": 123, "user_name": "app", "database_name": "shop", "application": "", "client": "10.0.0.1",
            "state": "active", "wait": null, "started_at": "2026-01-01T00:00:00Z", "query_started_at": null,
            "duration_ms": "1500.4", "query": "SELECT 1", "blocked_by": "7, 9", "active": true
        })))
        .unwrap();
        assert_eq!(s.id, "123");
        assert_eq!(s.application, None);
        assert_eq!(s.duration_ms, Some(1500));
        assert_eq!(s.blocked_by, vec!["7", "9"]);
        assert!(s.active);
        let s = session_from_row(&row(json!({ "id": "12,34", "active": 0, "blocked_by": "", "duration_ms": 2.0 }))).unwrap();
        assert_eq!((s.id.as_str(), s.active, s.blocked_by.len(), s.duration_ms), ("12,34", false, 0, Some(2)));
        assert!(session_from_row(&row(json!({ "id": null }))).is_none());
    }

    #[test]
    fn lock_waits_fill_blocked_by() {
        let mut sessions = vec![
            ActivitySession { id: "1".into(), ..Default::default() },
            ActivitySession { id: "2".into(), blocked_by: vec!["1".into()], ..Default::default() },
        ];
        let locks = vec![
            lock_from_row(&row(json!({ "blocked_id": 2, "blocking_id": 1, "lock_type": "RECORD", "wait_ms": 10 }))).unwrap(),
            lock_from_row(&row(json!({ "blocked_id": 1, "blocking_id": 3 }))).unwrap(),
        ];
        link_blockers(&mut sessions, &locks);
        assert_eq!(sessions[0].blocked_by, vec!["3"]);
        assert_eq!(sessions[1].blocked_by, vec!["1"]);
        assert_eq!(locks[0].wait_ms, Some(10));
    }
}
