//! Raw statement execution through the SQLite C API, reproducing what
//! `@libsql/client` (local file mode) returned to the Node API.

use std::ffi::{c_char, c_int, CStr};
use std::ptr;

use dblumi_driver::value::js_num;
use dblumi_driver::{DriverError, DriverResult, QueryColumn};
use serde_json::{Map, Value};
use sqlite::ffi;

/// JS `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// Result of one statement, values already in their Node JSON form.
pub(crate) struct RawResult {
    /// `(name, declared type)`; the declared type is `""` for expressions.
    pub columns: Vec<(String, String)>,
    pub rows: Vec<Vec<Value>>,
    /// `sqlite3_changes` when the statement returns no columns.
    pub changes: u64,
}

impl RawResult {
    /// `executeSQLite` result shape: dataType from the declared type, rows as
    /// objects (a duplicate column name keeps its first position, last value wins).
    pub fn into_execution(self, duration_ms: u64) -> dblumi_driver::ExecutionResult {
        let columns: Vec<QueryColumn> =
            self.columns.iter().map(|(name, decl)| QueryColumn::new(name.clone(), affinity_to_type(decl))).collect();
        let rows: Vec<Map<String, Value>> = self
            .rows
            .into_iter()
            .map(|values| {
                let mut row = Map::new();
                for (col, v) in columns.iter().zip(values) {
                    row.insert(col.name.clone(), v);
                }
                row
            })
            .collect();
        let row_count = if columns.is_empty() { self.changes } else { rows.len() as u64 };
        dblumi_driver::ExecutionResult { columns, rows, row_count, duration_ms, total: None }
    }
}

/// `sqliteAffinityToType` of query-executor.ts (exact names only).
pub(crate) fn affinity_to_type(decl: &str) -> &'static str {
    match decl.to_uppercase().as_str() {
        "INTEGER" | "INT" => "integer",
        "REAL" | "FLOAT" | "DOUBLE" => "real",
        "BLOB" => "blob",
        "NULL" => "null",
        _ => "text",
    }
}

struct Finalize(*mut ffi::sqlite3_stmt);

impl Drop for Finalize {
    fn drop(&mut self) {
        unsafe {
            ffi::sqlite3_finalize(self.0);
        }
    }
}

fn transient() -> Option<unsafe extern "C" fn(*mut std::ffi::c_void)> {
    // SQLITE_TRANSIENT: SQLite copies the bound buffer.
    unsafe {
        std::mem::transmute::<*const std::ffi::c_void, Option<unsafe extern "C" fn(*mut std::ffi::c_void)>>(
            !0 as *const std::ffi::c_void,
        )
    }
}

fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

/// libsql's `LibsqlError`: message `"<CODE>: <sqlite message>"`, code the
/// (extended) result code name.
pub(crate) fn error_from_code(code: c_int, message: &str) -> DriverError {
    let name = code_name(code);
    DriverError::new(format!("{name}: {message}")).with_code(name)
}

fn last_error(db: *mut ffi::sqlite3) -> DriverError {
    unsafe {
        let code = ffi::sqlite3_extended_errcode(db);
        error_from_code(code, &cstr(ffi::sqlite3_errmsg(db)))
    }
}

/// Runs the FIRST statement of `sql` (libsql ignores the rest) with `?` parameters.
pub(crate) fn exec(conn: &sqlite::Connection, sql: &str, params: &[Value]) -> DriverResult<RawResult> {
    let db = conn.as_raw();
    unsafe {
        let mut stmt: *mut ffi::sqlite3_stmt = ptr::null_mut();
        let mut tail: *const c_char = ptr::null();
        let rc = ffi::sqlite3_prepare_v2(db, sql.as_ptr() as *const c_char, sql.len() as c_int, &mut stmt, &mut tail);
        if rc != ffi::SQLITE_OK {
            return Err(last_error(db));
        }
        if stmt.is_null() {
            return Err(error_from_code(ffi::SQLITE_OK, "not an error"));
        }
        let stmt = Finalize(stmt);
        for (i, p) in params.iter().enumerate() {
            let idx = (i + 1) as c_int;
            let rc = match p {
                Value::Null => ffi::sqlite3_bind_null(stmt.0, idx),
                Value::Bool(b) => ffi::sqlite3_bind_int64(stmt.0, idx, *b as i64),
                Value::Number(n) => match n.as_i64() {
                    Some(v) => ffi::sqlite3_bind_int64(stmt.0, idx, v),
                    None => ffi::sqlite3_bind_double(stmt.0, idx, n.as_f64().unwrap_or(0.0)),
                },
                Value::String(s) => ffi::sqlite3_bind_text(
                    stmt.0,
                    idx,
                    s.as_ptr() as *const c_char,
                    s.len() as c_int,
                    transient(),
                ),
                other => {
                    let s = other.to_string();
                    ffi::sqlite3_bind_text(stmt.0, idx, s.as_ptr() as *const c_char, s.len() as c_int, transient())
                }
            };
            if rc != ffi::SQLITE_OK {
                return Err(last_error(db));
            }
        }
        let ncol = ffi::sqlite3_column_count(stmt.0);
        let columns: Vec<(String, String)> = (0..ncol)
            .map(|i| (cstr(ffi::sqlite3_column_name(stmt.0, i)), cstr(ffi::sqlite3_column_decltype(stmt.0, i))))
            .collect();
        let mut rows = Vec::new();
        let mut unsafe_int = false;
        loop {
            match ffi::sqlite3_step(stmt.0) {
                ffi::SQLITE_ROW => {
                    let mut values = Vec::with_capacity(ncol as usize);
                    for i in 0..ncol {
                        values.push(match ffi::sqlite3_column_type(stmt.0, i) {
                            ffi::SQLITE_INTEGER => {
                                let v = ffi::sqlite3_column_int64(stmt.0, i);
                                if !(-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(&v) {
                                    unsafe_int = true;
                                }
                                Value::from(v)
                            }
                            ffi::SQLITE_FLOAT => js_num(ffi::sqlite3_column_double(stmt.0, i)),
                            ffi::SQLITE_TEXT => {
                                let p = ffi::sqlite3_column_text(stmt.0, i);
                                let n = ffi::sqlite3_column_bytes(stmt.0, i) as usize;
                                if p.is_null() {
                                    Value::String(String::new())
                                } else {
                                    let bytes = std::slice::from_raw_parts(p, n);
                                    Value::String(String::from_utf8_lossy(bytes).into_owned())
                                }
                            }
                            // An ArrayBuffer: JSON.stringify gives `{}`.
                            ffi::SQLITE_BLOB => Value::Object(Map::new()),
                            _ => Value::Null,
                        });
                    }
                    rows.push(values);
                }
                ffi::SQLITE_DONE => break,
                _ => return Err(last_error(db)),
            }
        }
        if unsafe_int {
            return Err(DriverError::new(
                "Received integer which cannot be safely represented as a JavaScript number",
            ));
        }
        let changes = if ncol == 0 { ffi::sqlite3_changes(db).max(0) as u64 } else { 0 };
        Ok(RawResult { columns, rows, changes })
    }
}

/// Name of a SQLite (extended) result code, as libsql reports it.
pub(crate) fn code_name(code: c_int) -> String {
    let name = match code {
        0 => "SQLITE_OK",
        1 => "SQLITE_ERROR",
        2 => "SQLITE_INTERNAL",
        3 => "SQLITE_PERM",
        4 => "SQLITE_ABORT",
        5 => "SQLITE_BUSY",
        6 => "SQLITE_LOCKED",
        7 => "SQLITE_NOMEM",
        8 => "SQLITE_READONLY",
        9 => "SQLITE_INTERRUPT",
        10 => "SQLITE_IOERR",
        11 => "SQLITE_CORRUPT",
        12 => "SQLITE_NOTFOUND",
        13 => "SQLITE_FULL",
        14 => "SQLITE_CANTOPEN",
        15 => "SQLITE_PROTOCOL",
        16 => "SQLITE_EMPTY",
        17 => "SQLITE_SCHEMA",
        18 => "SQLITE_TOOBIG",
        19 => "SQLITE_CONSTRAINT",
        20 => "SQLITE_MISMATCH",
        21 => "SQLITE_MISUSE",
        22 => "SQLITE_NOLFS",
        23 => "SQLITE_AUTH",
        24 => "SQLITE_FORMAT",
        25 => "SQLITE_RANGE",
        26 => "SQLITE_NOTADB",
        27 => "SQLITE_NOTICE",
        28 => "SQLITE_WARNING",
        100 => "SQLITE_ROW",
        101 => "SQLITE_DONE",
        257 => "SQLITE_ERROR_MISSING_COLLSEQ",
        261 => "SQLITE_BUSY_RECOVERY",
        262 => "SQLITE_LOCKED_SHAREDCACHE",
        264 => "SQLITE_READONLY_RECOVERY",
        266 => "SQLITE_IOERR_READ",
        267 => "SQLITE_CORRUPT_VTAB",
        270 => "SQLITE_CANTOPEN_NOTEMPDIR",
        275 => "SQLITE_CONSTRAINT_CHECK",
        283 => "SQLITE_NOTICE_RECOVER_WAL",
        284 => "SQLITE_WARNING_AUTOINDEX",
        513 => "SQLITE_ERROR_RETRY",
        516 => "SQLITE_ABORT_ROLLBACK",
        517 => "SQLITE_BUSY_SNAPSHOT",
        518 => "SQLITE_LOCKED_VTAB",
        520 => "SQLITE_READONLY_CANTLOCK",
        522 => "SQLITE_IOERR_SHORT_READ",
        523 => "SQLITE_CORRUPT_SEQUENCE",
        526 => "SQLITE_CANTOPEN_ISDIR",
        531 => "SQLITE_CONSTRAINT_COMMITHOOK",
        539 => "SQLITE_NOTICE_RECOVER_ROLLBACK",
        769 => "SQLITE_ERROR_SNAPSHOT",
        773 => "SQLITE_BUSY_TIMEOUT",
        776 => "SQLITE_READONLY_ROLLBACK",
        778 => "SQLITE_IOERR_WRITE",
        779 => "SQLITE_CORRUPT_INDEX",
        782 => "SQLITE_CANTOPEN_FULLPATH",
        787 => "SQLITE_CONSTRAINT_FOREIGNKEY",
        1032 => "SQLITE_READONLY_DBMOVED",
        1034 => "SQLITE_IOERR_FSYNC",
        1038 => "SQLITE_CANTOPEN_CONVPATH",
        1043 => "SQLITE_CONSTRAINT_FUNCTION",
        1288 => "SQLITE_READONLY_CANTINIT",
        1290 => "SQLITE_IOERR_DIR_FSYNC",
        1294 => "SQLITE_CANTOPEN_DIRTYWAL",
        1299 => "SQLITE_CONSTRAINT_NOTNULL",
        1544 => "SQLITE_READONLY_DIRECTORY",
        1546 => "SQLITE_IOERR_TRUNCATE",
        1550 => "SQLITE_CANTOPEN_SYMLINK",
        1555 => "SQLITE_CONSTRAINT_PRIMARYKEY",
        1802 => "SQLITE_IOERR_FSTAT",
        1811 => "SQLITE_CONSTRAINT_TRIGGER",
        2058 => "SQLITE_IOERR_UNLOCK",
        2067 => "SQLITE_CONSTRAINT_UNIQUE",
        2314 => "SQLITE_IOERR_RDLOCK",
        2323 => "SQLITE_CONSTRAINT_VTAB",
        2570 => "SQLITE_IOERR_DELETE",
        2579 => "SQLITE_CONSTRAINT_ROWID",
        2826 => "SQLITE_IOERR_BLOCKED",
        2835 => "SQLITE_CONSTRAINT_PINNED",
        3082 => "SQLITE_IOERR_NOMEM",
        3091 => "SQLITE_CONSTRAINT_DATATYPE",
        3338 => "SQLITE_IOERR_ACCESS",
        3594 => "SQLITE_IOERR_CHECKRESERVEDLOCK",
        3850 => "SQLITE_IOERR_LOCK",
        4106 => "SQLITE_IOERR_CLOSE",
        4362 => "SQLITE_IOERR_DIR_CLOSE",
        4618 => "SQLITE_IOERR_SHMOPEN",
        4874 => "SQLITE_IOERR_SHMSIZE",
        5130 => "SQLITE_IOERR_SHMLOCK",
        5386 => "SQLITE_IOERR_SHMMAP",
        5642 => "SQLITE_IOERR_SEEK",
        5898 => "SQLITE_IOERR_DELETE_NOENT",
        6154 => "SQLITE_IOERR_MMAP",
        6410 => "SQLITE_IOERR_GETTEMPPATH",
        6666 => "SQLITE_IOERR_CONVPATH",
        _ if code > 0xff => return code_name(code & 0xff),
        _ => return format!("SQLITE_UNKNOWN_{code}"),
    };
    name.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_codes() {
        assert_eq!(code_name(2067), "SQLITE_CONSTRAINT_UNIQUE");
        assert_eq!(code_name(1), "SQLITE_ERROR");
        assert_eq!(code_name(19 | (99 << 8)), "SQLITE_CONSTRAINT");
        assert_eq!(affinity_to_type("int"), "integer");
        assert_eq!(affinity_to_type("VARCHAR(10)"), "text");
        assert_eq!(affinity_to_type(""), "text");
    }
}
