//! MongoDB import (`executeImportMongo` of data-import.service.ts): the table
//! is a collection, created on first insert. The work goes through the engine
//! as mongosh commands (`db.getCollection(…).insertMany(…)`), the cells being
//! converted to the BSON type chosen in the wizard and written as canonical
//! Extended JSON, which the command parser turns back into BSON.

use std::sync::LazyLock;

use chrono::{Local, NaiveDate, TimeZone};
use dblumi_engine::dblumi_driver::executor::ALL_ROWS_SENTINEL;
use dblumi_engine::dblumi_driver::value::{js_num, js_number_string, js_to_number};
use dblumi_engine::dblumi_driver::{async_trait, DbDriver, DriverError, DriverPool, DriverResult, ExecutionResult, RunOptions};
use regex::Regex;
use serde_json::{json, Map, Value};

use crate::import::{progress, IfExists, ImportRequest, OnProgress};

pub const MONGO_BATCH: usize = 1000;

const TRUE_WORDS: [&str; 6] = ["true", "1", "yes", "oui", "y", "t"];

// ── Cell conversion (`toBsonValue`) ──────────

/// JS `Number.isSafeInteger`.
fn is_safe_integer(n: f64) -> bool {
    n.is_finite() && n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0
}

/// `Long.fromString(text)`: decimal digits, wrapping on 64 bits like Long.
fn long_from_string(text: &str, n: f64) -> i64 {
    static DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([+-]?)(\d+)$").unwrap());
    if let Some(c) = DIGITS.captures(text) {
        let mut v: i64 = 0;
        for d in c[2].bytes() {
            v = v.wrapping_mul(10).wrapping_add(i64::from(d - b'0'));
        }
        return if &c[1] == "-" { v.wrapping_neg() } else { v };
    }
    (n as i128) as i64
}

/// Whether `Decimal128.fromString` accepts the text (34 significant digits,
/// exponent range of IEEE 754 decimal128).
pub fn is_decimal128(text: &str) -> bool {
    static SPECIAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^([+-]?(infinity|inf)|nan)$").unwrap());
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[+-]?(\d+|\d*\.\d*)(?:[eE]([+-]?\d+))?$").unwrap());
    if text.is_empty() || text.len() >= 7000 {
        return false;
    }
    if SPECIAL.is_match(text) {
        return true;
    }
    let Some(c) = NUMBER.captures(text) else { return false };
    let mantissa = &c[1];
    if !mantissa.bytes().any(|b| b.is_ascii_digit()) {
        return false;
    }
    let exp: i64 = c.get(2).map(|e| e.as_str().parse::<i64>().unwrap_or(i64::MAX / 2)).unwrap_or(0);
    let fraction = mantissa.split_once('.').map(|(_, f)| f.len() as i64).unwrap_or(0);
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let significant = digits.trim_start_matches('0');
    if significant.is_empty() {
        return true;
    }
    let trimmed = significant.trim_end_matches('0');
    let mut exponent = exp.saturating_sub(fraction);
    // Trailing zeros may be folded into the exponent, never other digits.
    let mut sig = significant.len() as i64;
    let mut droppable = (significant.len() - trimmed.len()) as i64;
    while sig > 34 {
        if droppable == 0 {
            return false;
        }
        sig -= 1;
        droppable -= 1;
        exponent += 1;
    }
    while exponent < -6176 && droppable > 0 {
        sig -= 1;
        droppable -= 1;
        exponent += 1;
    }
    // A large exponent can be lowered by padding zeros up to 34 digits.
    exponent >= -6176 && exponent - (34 - sig) <= 6111
}

/// Days of `y-m-1` plus `d - 1` (JS MakeDay lets the day overflow the month).
fn ymd_epoch_ms(y: i32, m: u32, d: u32, h: u32, mi: u32, s: u32, ms: u32) -> Option<i64> {
    let first = NaiveDate::from_ymd_opt(y, m, 1)?;
    let date = first.checked_add_days(chrono::Days::new(u64::from(d) - 1))?;
    let dt = date.and_hms_milli_opt(0, 0, 0, 0)?;
    let base = dt.and_utc().timestamp_millis();
    Some(base + (i64::from(h) * 3600 + i64::from(mi) * 60 + i64::from(s)) * 1000 + i64::from(ms))
}

fn local_offset_ms(naive_utc_ms: i64) -> i64 {
    // The offset of the local zone at that wall-clock time.
    let naive = chrono::DateTime::from_timestamp_millis(naive_utc_ms).map(|d| d.naive_utc());
    naive
        .and_then(|n| Local.from_local_datetime(&n).earliest())
        .map(|d| i64::from(d.offset().local_minus_utc()) * 1000)
        .unwrap_or(0)
}

fn fraction_ms(f: Option<&str>) -> u32 {
    f.map(|f| {
        let three: String = f.chars().chain("000".chars()).take(3).collect();
        three.parse().unwrap_or(0)
    })
    .unwrap_or(0)
}

/// Zone suffix in ms east of UTC; `None` for local time.
fn zone_ms(z: Option<&str>) -> Option<i64> {
    let z = z?.trim();
    match z {
        "" => None,
        "Z" | "z" | "UTC" | "GMT" => Some(0),
        _ => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let digits: String = z.chars().filter(char::is_ascii_digit).collect();
            let (h, m) = digits.split_at(2.min(digits.len()));
            Some(sign * (h.parse::<i64>().unwrap_or(0) * 60 + m.parse::<i64>().unwrap_or(0)) * 60_000)
        }
    }
}

/// `Date.parse` for what a spreadsheet cell holds: ISO 8601 (date-only forms
/// are UTC, date-times without offset local time), and V8's lenient
/// `YYYY-M-D[ h:mm[:ss]]`, `YYYY/M/D …` and `M/D/YYYY …` forms (local time).
pub fn js_date_parse(s: &str) -> Option<i64> {
    static ISO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([+-]\d{6}|\d{4})(?:-(\d{2})(?:-(\d{2}))?)?(?:T(\d{2}):(\d{2})(?::(\d{2})(?:\.(\d+))?)?(Z|[+-]\d{2}:\d{2})?)?$").unwrap()
    });
    static YMD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(\d{4})[-/](\d{1,2})[-/](\d{1,2})(?:[ T]+(\d{1,2}):(\d{2})(?::(\d{2})(?:\.(\d+))?)?)?\s*(Z|UTC|GMT|[+-]\d{2}:?\d{2})?$").unwrap()
    });
    static MDY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(\d{1,2})/(\d{1,2})/(\d{4})(?:[ T]+(\d{1,2}):(\d{2})(?::(\d{2})(?:\.(\d+))?)?)?\s*(Z|UTC|GMT|[+-]\d{2}:?\d{2})?$").unwrap()
    });
    let s = s.trim();
    let num = |c: &regex::Captures, i: usize, default: u32| -> u32 { c.get(i).and_then(|m| m.as_str().parse().ok()).unwrap_or(default) };
    let (y, m, d, h, mi, sec, ms, zone, date_only) = if let Some(c) = ISO.captures(s) {
        let y: i32 = c[1].parse().ok()?;
        if &c[1] == "-000000" {
            return None;
        }
        let zone = zone_ms(c.get(8).map(|m| m.as_str()));
        let date_only = c.get(4).is_none();
        (y, num(&c, 2, 1), num(&c, 3, 1), num(&c, 4, 0), num(&c, 5, 0), num(&c, 6, 0), fraction_ms(c.get(7).map(|m| m.as_str())), zone, date_only)
    } else if let Some(c) = YMD.captures(s) {
        let zone = zone_ms(c.get(8).map(|m| m.as_str()));
        (c[1].parse().ok()?, num(&c, 2, 1), num(&c, 3, 1), num(&c, 4, 0), num(&c, 5, 0), num(&c, 6, 0), fraction_ms(c.get(7).map(|m| m.as_str())), zone, false)
    } else {
        let c = MDY.captures(s)?;
        let zone = zone_ms(c.get(8).map(|m| m.as_str()));
        (c[3].parse().ok()?, num(&c, 1, 1), num(&c, 2, 1), num(&c, 4, 0), num(&c, 5, 0), num(&c, 6, 0), fraction_ms(c.get(7).map(|m| m.as_str())), zone, false)
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || mi > 59 || sec > 59 || h > 24 || (h == 24 && (mi, sec, ms) != (0, 0, 0)) {
        return None;
    }
    let naive = ymd_epoch_ms(y, m, d, h, mi, sec, ms)?;
    let t = match zone {
        Some(offset) => naive - offset,
        None if date_only => naive,
        None => naive - local_offset_ms(naive),
    };
    (t.unsigned_abs() <= 8_640_000_000_000_000).then_some(t)
}

/// `new Date(n)` for a number: TimeClip.
fn time_clip(n: f64) -> Option<i64> {
    (n.is_finite() && n.abs() <= 8.64e15).then(|| n.trunc() as i64)
}

/// `toBsonValue`: CSV cells are strings, give them the BSON type chosen in
/// the wizard (as Extended JSON). `None` stands for null.
pub fn to_bson_value(v: &Value, ty: &str) -> Option<Value> {
    if v.is_null() || v.as_str() == Some("") {
        return None;
    }
    let text = match v {
        Value::Number(n) => js_number_string(n.as_f64().unwrap_or(f64::NAN)),
        Value::Bool(b) => b.to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let text = text.trim().to_string();
    let as_number = || match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        _ => js_to_number(&Value::String(text.clone())),
    };
    Some(match ty {
        "integer" | "bigint" => {
            let n = as_number();
            if !(n.is_finite() && n.fract() == 0.0) {
                return Some(Value::String(text));
            }
            if is_safe_integer(n) {
                js_num(n)
            } else {
                json!({ "$numberLong": long_from_string(&text, n).to_string() })
            }
        }
        "float" => {
            let n = as_number();
            if n.is_finite() {
                js_num(n)
            } else {
                Value::String(text)
            }
        }
        "decimal" => {
            if is_decimal128(&text) {
                json!({ "$numberDecimal": text })
            } else {
                Value::String(text)
            }
        }
        "boolean" => match v {
            Value::Bool(b) => Value::Bool(*b),
            _ => Value::Bool(TRUE_WORDS.contains(&text.to_lowercase().as_str())),
        },
        "date" | "timestamp" => {
            let ms = match v {
                Value::Number(n) => time_clip(n.as_f64().unwrap_or(f64::NAN)),
                Value::String(s) => js_date_parse(s),
                _ => None,
            };
            match ms {
                Some(ms) => json!({ "$date": { "$numberLong": ms.to_string() } }),
                None => Value::String(text),
            }
        }
        _ => match v {
            Value::String(s) => Value::String(s.clone()),
            _ => Value::String(text),
        },
    })
}

/// One document per row. Empty cells are left out: in a schemaless store a
/// missing field beats an explicit null.
pub fn to_document(row: &[Value], req: &ImportRequest) -> Map<String, Value> {
    let mut doc = Map::new();
    for (idx, col) in req.columns.iter().enumerate() {
        if let Some(value) = to_bson_value(row.get(idx).unwrap_or(&Value::Null), &col.ty) {
            doc.insert(col.name.clone(), value);
        }
    }
    doc
}

// ── Commands ─────────────────────────────────

fn js_string_literal(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

pub fn exists_command(collection: &str) -> String {
    format!("db.getCollectionInfos({{\"name\":{}}}, {{\"nameOnly\":true}})", js_string_literal(collection))
}

pub fn drop_command(collection: &str) -> String {
    format!("db.getCollection({}).drop()", js_string_literal(collection))
}

pub fn insert_command(collection: &str, docs: &[Map<String, Value>]) -> String {
    let docs: Vec<String> = docs.iter().map(|d| Value::Object(d.clone()).to_string()).collect();
    format!("db.getCollection({}).insertMany([{}], {{\"ordered\":true}})", js_string_literal(collection), docs.join(","))
}

// ── Execution ────────────────────────────────

/// Runs one mongosh command on the connection.
#[async_trait]
pub trait MongoRunner: Send + Sync {
    async fn run(&self, command: &str) -> DriverResult<ExecutionResult>;
}

/// Through the engine: the MongoDB driver parses the command, the connection's
/// live database is the target (`mongoDatabaseName(liveDatabaseOf(…))`).
pub struct EngineMongo<'a> {
    pub pool: &'a dyn DriverPool,
    pub target: Option<String>,
}

#[async_trait]
impl MongoRunner for EngineMongo<'_> {
    async fn run(&self, command: &str) -> DriverResult<ExecutionResult> {
        let (statement, _) = dblumi_engine::prepare(DbDriver::Mongodb, command).map_err(|e| DriverError::new(e.0))?;
        let opts = RunOptions { limit: ALL_ROWS_SENTINEL, offset: 0, sort: vec![], target: self.target.clone() };
        self.pool.run_statement(&statement, &opts).await
    }
}

/// `executeImportMongo`: `createTable` + `ifExists` keep their SQL meaning
/// (error / append / replace).
pub async fn execute_import_mongo(runner: &dyn MongoRunner, req: &ImportRequest, on_progress: OnProgress<'_>) -> DriverResult<()> {
    log::info!("Starting data import (table {}, {} rows, driver mongodb)", req.table_name, req.rows.len());
    let total = req.rows.len();
    if req.create_table {
        let exists = !runner.run(&exists_command(&req.table_name)).await?.rows.is_empty();
        if exists && req.if_exists == IfExists::Error {
            return Err(DriverError::new(format!("La collection {} existe déjà.", req.table_name)).with_code("TABLE_EXISTS"));
        }
        if exists && req.if_exists == IfExists::Replace {
            runner.run(&drop_command(&req.table_name)).await?;
        }
        on_progress(progress("create", 0, total));
    }
    for (i, chunk) in req.rows.chunks(MONGO_BATCH).enumerate() {
        let docs: Vec<_> = chunk.iter().map(|row| to_document(row, req)).collect();
        runner.run(&insert_command(&req.table_name, &docs)).await?;
        on_progress(progress("insert", ((i + 1) * MONGO_BATCH).min(total), total));
    }
    on_progress(progress("done", total, total));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::ImportColumn;
    use std::sync::Mutex;

    #[test]
    fn integers() {
        assert_eq!(to_bson_value(&json!(" 42 "), "integer"), Some(json!(42)));
        assert_eq!(to_bson_value(&json!(42), "bigint"), Some(json!(42)));
        assert_eq!(to_bson_value(&json!("4.5"), "integer"), Some(json!("4.5")));
        assert_eq!(to_bson_value(&json!("abc"), "integer"), Some(json!("abc")));
        assert_eq!(to_bson_value(&json!("1e3"), "integer"), Some(json!(1000)));
        assert_eq!(to_bson_value(&json!("9007199254740993"), "bigint"), Some(json!({ "$numberLong": "9007199254740993" })));
        assert_eq!(to_bson_value(&json!("-9223372036854775809"), "bigint"), Some(json!({ "$numberLong": "9223372036854775807" })));
        // Whitespace only: Number('') is 0.
        assert_eq!(to_bson_value(&json!("  "), "integer"), Some(json!(0)));
        assert_eq!(to_bson_value(&json!(""), "integer"), None);
        assert_eq!(to_bson_value(&Value::Null, "text"), None);
    }

    #[test]
    fn floats_decimals_booleans_text() {
        assert_eq!(to_bson_value(&json!("1.5"), "float"), Some(json!(1.5)));
        assert_eq!(to_bson_value(&json!("2"), "float"), Some(json!(2)));
        assert_eq!(to_bson_value(&json!("x"), "float"), Some(json!("x")));
        assert_eq!(to_bson_value(&json!("12.50"), "decimal"), Some(json!({ "$numberDecimal": "12.50" })));
        assert_eq!(to_bson_value(&json!("12,5"), "decimal"), Some(json!("12,5")));
        assert_eq!(to_bson_value(&json!(true), "boolean"), Some(json!(true)));
        assert_eq!(to_bson_value(&json!("Oui"), "boolean"), Some(json!(true)));
        assert_eq!(to_bson_value(&json!("non"), "boolean"), Some(json!(false)));
        assert_eq!(to_bson_value(&json!(" padded "), "text"), Some(json!(" padded ")));
        assert_eq!(to_bson_value(&json!(3), "varchar"), Some(json!("3")));
        assert_eq!(to_bson_value(&json!(false), "text"), Some(json!("false")));
    }

    #[test]
    fn decimal128_grammar() {
        for ok in ["1", "-1.5", ".5", "5.", "1E+10", "1e-3", "Infinity", "-inf", "NaN", "0.000"] {
            assert!(is_decimal128(ok), "{ok}");
        }
        for bad in ["", ".", "1e", "abc", "1.2.3", "12345678901234567890123456789012345", "1e7000"] {
            assert!(!is_decimal128(bad), "{bad}");
        }
        assert!(is_decimal128("12345678901234567890123456789012340"));
    }

    #[test]
    fn dates() {
        assert_eq!(js_date_parse("2024-01-02"), Some(1_704_153_600_000));
        assert_eq!(js_date_parse("2024-01-02T03:04:05Z"), Some(1_704_164_645_000));
        assert_eq!(js_date_parse("2024-01-02T03:04:05.1234+02:00"), Some(1_704_157_445_123));
        assert_eq!(js_date_parse("2024-02-31"), js_date_parse("2024-03-02"));
        assert_eq!(js_date_parse("2024-13-01"), None);
        assert_eq!(js_date_parse("hello"), None);
        // Local-time forms agree with each other.
        assert_eq!(js_date_parse("2024-01-02 03:04"), js_date_parse("2024-01-02T03:04"));
        assert_eq!(js_date_parse("1/2/2024"), js_date_parse("2024/01/02"));
        assert_eq!(js_date_parse("2024-1-2 10:00 Z"), Some(1_704_189_600_000));
        assert_eq!(to_bson_value(&json!("2024-01-02"), "date"), Some(json!({ "$date": { "$numberLong": "1704153600000" } })));
        assert_eq!(to_bson_value(&json!(1.9), "timestamp"), Some(json!({ "$date": { "$numberLong": "1" } })));
        assert_eq!(to_bson_value(&json!(true), "date"), Some(json!("true")));
        assert_eq!(to_bson_value(&json!(" nope "), "date"), Some(json!("nope")));
    }

    #[test]
    fn commands() {
        assert_eq!(exists_command("a\"b"), r#"db.getCollectionInfos({"name":"a\"b"}, {"nameOnly":true})"#);
        assert_eq!(drop_command("people"), r#"db.getCollection("people").drop()"#);
        let mut d = Map::new();
        d.insert("n".into(), json!(1));
        assert_eq!(insert_command("people", &[d.clone(), Map::new()]), r#"db.getCollection("people").insertMany([{"n":1},{}], {"ordered":true})"#);
    }

    struct Fake {
        log: Mutex<Vec<String>>,
        exists: bool,
    }

    #[async_trait]
    impl MongoRunner for Fake {
        async fn run(&self, command: &str) -> DriverResult<ExecutionResult> {
            self.log.lock().unwrap().push(command.to_string());
            let rows = if command.starts_with("db.getCollectionInfos") && self.exists {
                vec![Map::from_iter([("name".to_string(), json!("people"))])]
            } else {
                vec![]
            };
            Ok(ExecutionResult { rows, ..Default::default() })
        }
    }

    fn request(if_exists: IfExists, rows: usize) -> ImportRequest {
        ImportRequest {
            table_name: "people".into(),
            create_table: true,
            if_exists,
            columns: vec![
                ImportColumn { name: "n".into(), ty: "integer".into() },
                ImportColumn { name: "n".into(), ty: "text".into() },
                ImportColumn { name: "x".into(), ty: "text".into() },
            ],
            rows: (0..rows).map(|i| vec![json!(i.to_string()), json!("dup"), json!("")]).collect(),
        }
    }

    #[tokio::test]
    async fn flow() {
        let events = Mutex::new(Vec::new());
        let push = |v: Value| events.lock().unwrap().push(v);

        let fake = Fake { log: Default::default(), exists: true };
        let err = execute_import_mongo(&fake, &request(IfExists::Error, 1), &push).await.unwrap_err();
        assert_eq!(err.message, "La collection people existe déjà.");

        let fake = Fake { log: Default::default(), exists: true };
        execute_import_mongo(&fake, &request(IfExists::Replace, 2500), &push).await.unwrap();
        let log = fake.log.into_inner().unwrap();
        assert_eq!(log.len(), 5);
        assert_eq!(log[1], r#"db.getCollection("people").drop()"#);
        // A duplicate column overwrites the value in place; empty cells are left out.
        assert!(log[2].starts_with(r#"db.getCollection("people").insertMany([{"n":"dup"},{"n":"dup"}"#), "{}", &log[2][..80]);
        let phases: Vec<_> = events.lock().unwrap().iter().map(|e| (e["phase"].as_str().unwrap().to_string(), e["rowsInserted"].as_u64().unwrap())).collect();
        assert_eq!(phases, [("create".into(), 0), ("insert".into(), 1000), ("insert".into(), 2000), ("insert".into(), 2500), ("done".into(), 2500)]);

        let fake = Fake { log: Default::default(), exists: false };
        execute_import_mongo(&fake, &request(IfExists::Error, 0), &push).await.unwrap();
        assert_eq!(fake.log.into_inner().unwrap().len(), 1);
    }
}
