//! Test data generation for a table (`POST /api/v1/transfer/ai-generate`).
//!
//! The table's schema (types, keys, unique indexes, foreign keys with sample
//! referenced values, a few existing rows) goes to the configured AI, which
//! answers rows as strict JSON, batch by batch. Every value is then coerced
//! to its column type, foreign keys are forced to existing values and unique
//! columns are deduplicated, so the INSERT script is valid as far as the
//! schema tells. Without AI, a random generator (guided by the column names)
//! produces the rows.

use std::collections::{HashMap, HashSet};

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime};
use dblumi_engine::dblumi_driver::{
    async_trait, dump::escape_value, quote_ident, quote_table, DbDriver, Row, SchemaItem,
};
use rand::{rngs::StdRng, Rng, SeedableRng};
use serde_json::{json, Map, Number, Value};

/// Most rows a request may generate.
pub const MAX_ROWS: usize = 1000;
/// Rows asked to the AI per call (small enough for local models).
pub const AI_BATCH: usize = 25;
/// Rows per multi-row INSERT of the script.
const INSERT_CHUNK: usize = 100;
/// Attempts per AI batch before giving up.
const AI_ATTEMPTS: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Integer,
    Decimal,
    Boolean,
    Date,
    DateTime,
    Time,
    Uuid,
    Json,
    Enum(Vec<String>),
    Text(Option<usize>),
}

#[derive(Clone, Debug)]
pub struct ColumnSpec {
    pub name: String,
    pub data_type: String,
    pub kind: Kind,
    pub nullable: bool,
    pub primary_key: bool,
    pub unique: bool,
    /// `(table, column)` referenced by a single-column foreign key.
    pub references: Option<(String, String)>,
    /// Existing values of the referenced column (the only ones accepted).
    pub fk_values: Vec<Value>,
    /// Values already in the table (unique columns).
    pub existing: HashSet<String>,
}

#[derive(Clone, Debug)]
pub struct TableSpec {
    pub table: String,
    pub driver: DbDriver,
    /// The columns to fill (generated or database-assigned ones excluded).
    pub columns: Vec<ColumnSpec>,
    pub sample_rows: Vec<Row>,
}

/// The source of rows: the AI provider, or a fake in tests.
#[async_trait]
pub trait RowModel: Send + Sync {
    async fn complete(&self, system: &str, user: &str) -> Result<String, String>;
}

#[derive(Debug, Default)]
pub struct Generated {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub warnings: Vec<String>,
}

// ── Schema → spec ────────────────────────────

/// The length of `varchar(n)`-like types.
fn type_length(t: &str) -> Option<usize> {
    let open = t.find('(')?;
    let inner = &t[open + 1..t[open..].find(')').map(|i| open + i)?];
    inner.split(',').next()?.trim().parse().ok()
}

/// The values of a MySQL `enum('a','b')`.
fn enum_values(t: &str) -> Option<Vec<String>> {
    let lower = t.trim().to_lowercase();
    if !lower.starts_with("enum(") {
        return None;
    }
    let inner = t.trim()[5..].trim_end_matches(')');
    let values: Vec<String> = inner
        .split(',')
        .map(|v| v.trim().trim_matches('\'').replace("''", "'"))
        .filter(|v| !v.is_empty())
        .collect();
    (!values.is_empty()).then_some(values)
}

pub fn kind_of(data_type: &str) -> Kind {
    if let Some(values) = enum_values(data_type) {
        return Kind::Enum(values);
    }
    let t = data_type.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if has(&["uuid", "uniqueidentifier"]) {
        Kind::Uuid
    } else if has(&["json"]) {
        Kind::Json
    } else if has(&["bool", "bit"]) || t == "tinyint(1)" {
        Kind::Boolean
    } else if has(&["timestamp", "datetime"]) {
        Kind::DateTime
    } else if t.starts_with("date") {
        Kind::Date
    } else if t.starts_with("time") {
        Kind::Time
    } else if has(&["int", "serial"]) {
        Kind::Integer
    } else if has(&["numeric", "decimal", "number", "real", "double", "float", "money"]) {
        // NUMBER(10) on Oracle (no scale) holds integers.
        if t.starts_with("number(") && !t.contains(',') {
            Kind::Integer
        } else {
            Kind::Decimal
        }
    } else if has(&["char", "text", "clob", "string", "varchar"]) {
        Kind::Text(type_length(&t))
    } else {
        Kind::Text(None)
    }
}

/// A column the database fills on its own: serial/identity types, SQLite's
/// `INTEGER PRIMARY KEY` (rowid alias).
pub fn auto_generated(driver: DbDriver, col: &dblumi_engine::dblumi_driver::SchemaColumn, single_pk: bool) -> bool {
    let t = col.data_type.to_lowercase();
    if t.contains("serial") || t.contains("identity") || t.contains("auto_increment") || t.contains("nextval") {
        return true;
    }
    col.primary_key && single_pk && driver == DbDriver::Sqlite && t == "integer"
}

/// The spec of `item`, filling `columns` (default: every column except the
/// database-assigned ones).
pub fn spec_from_schema(driver: DbDriver, item: &SchemaItem, columns: Option<&[String]>) -> TableSpec {
    let pk_count = item.columns.iter().filter(|c| c.primary_key).count();
    let unique_cols: HashSet<&str> = item
        .indexes
        .iter()
        .filter(|i| i.columns.len() == 1 && (i.unique == Value::Bool(true) || i.unique.as_i64() == Some(1)))
        .map(|i| i.columns[0].as_str())
        .collect();
    let specs = item
        .columns
        .iter()
        .filter(|c| match columns {
            Some(list) => list.iter().any(|n| n == &c.name),
            None => !auto_generated(driver, c, pk_count == 1),
        })
        .map(|c| {
            let references = item
                .foreign_keys
                .iter()
                .find(|fk| fk.fields.len() == 1 && fk.fields[0] == c.name && fk.referenced_fields.len() == 1)
                .map(|fk| (fk.referenced_table.clone(), fk.referenced_fields[0].clone()));
            ColumnSpec {
                name: c.name.clone(),
                data_type: c.data_type.clone(),
                kind: kind_of(&c.data_type),
                nullable: c.nullable && !c.primary_key,
                primary_key: c.primary_key,
                unique: (c.primary_key && pk_count == 1) || unique_cols.contains(c.name.as_str()),
                references,
                fk_values: vec![],
                existing: HashSet::new(),
            }
        })
        .collect();
    TableSpec { table: item.name.clone(), driver, columns: specs, sample_rows: vec![] }
}

// ── Prompt ───────────────────────────────────

pub const SYSTEM_PROMPT: &str = r#"You generate realistic test data for a SQL table.

Rules:
- Answer ONLY with a JSON array of objects, no explanation, no markdown fences.
- Each object has exactly the requested columns as keys.
- Respect the column types: numbers as JSON numbers, booleans as true/false, dates as "YYYY-MM-DD", timestamps as "YYYY-MM-DD HH:MM:SS", null only for nullable columns.
- Respect maximum lengths and the allowed values when given.
- Columns marked unique must not repeat a value, nor reuse the values listed as already used.
- Foreign key columns must take one of the listed allowed values.
- Make the data varied and plausible (names, emails, addresses, amounts...), consistent within a row, and follow the user's instructions."#;

fn describe_column(c: &ColumnSpec) -> String {
    let mut parts = vec![format!("- {} ({})", c.name, c.data_type)];
    parts.push(if c.nullable { "nullable".into() } else { "NOT NULL".into() });
    if c.primary_key {
        parts.push("primary key".into());
    }
    if c.unique {
        parts.push("unique".into());
    }
    if let Kind::Text(Some(n)) = c.kind {
        parts.push(format!("max {n} characters"));
    }
    if let Kind::Enum(values) = &c.kind {
        parts.push(format!("one of {}", Value::from(values.clone())));
    }
    if let Some((table, column)) = &c.references {
        let allowed: Vec<Value> = c.fk_values.iter().take(50).cloned().collect();
        parts.push(format!("references {table}.{column}, allowed values: {}", Value::Array(allowed)));
    }
    parts.join(", ")
}

/// The user message asking `count` rows; `used` lists the unique values
/// already generated, per column.
pub fn build_prompt(spec: &TableSpec, count: usize, instructions: &str, used: &HashMap<String, Vec<String>>) -> String {
    let mut out = format!("Table: {}\nColumns:\n", spec.table);
    for c in &spec.columns {
        out.push_str(&describe_column(c));
        out.push('\n');
    }
    if !spec.sample_rows.is_empty() {
        let samples: Vec<Value> = spec.sample_rows.iter().take(3).map(|r| Value::Object(r.clone())).collect();
        out.push_str(&format!("\nExisting rows (examples of the style): {}\n", Value::Array(samples)));
    }
    for c in spec.columns.iter().filter(|c| c.unique) {
        let mut values: Vec<&str> = c.existing.iter().map(String::as_str).take(30).collect();
        if let Some(list) = used.get(&c.name) {
            values.extend(list.iter().rev().take(30).map(String::as_str));
        }
        if !values.is_empty() {
            out.push_str(&format!("\nAlready used values of {}: {}\n", c.name, Value::from(values)));
        }
    }
    let instructions = instructions.trim();
    if !instructions.is_empty() {
        out.push_str(&format!("\nInstructions: {instructions}\n"));
    }
    let keys: Vec<&str> = spec.columns.iter().map(|c| c.name.as_str()).collect();
    out.push_str(&format!("\nGenerate {count} rows as a JSON array of objects with the keys {}.", Value::from(keys)));
    out
}

// ── Parsing and coercion ─────────────────────

/// The JSON array of objects in a model answer (fences and chatter around it
/// tolerated; `{"rows": [...]}` too).
pub fn parse_rows(text: &str) -> Result<Vec<Map<String, Value>>, String> {
    let start = text.find('[');
    let end = text.rfind(']');
    let value: Value = match (start, end) {
        (Some(s), Some(e)) if e > s => serde_json::from_str(&text[s..=e]).map_err(|e| format!("Invalid JSON: {e}"))?,
        _ => {
            let s = text.find('{').ok_or("No JSON array in the answer.")?;
            let e = text.rfind('}').ok_or("No JSON array in the answer.")?;
            serde_json::from_str(&text[s..=e]).map_err(|e| format!("Invalid JSON: {e}"))?
        }
    };
    let array = match value {
        Value::Array(a) => a,
        Value::Object(mut o) => match o.remove("rows").or_else(|| o.remove("data")) {
            Some(Value::Array(a)) => a,
            _ => vec![Value::Object(o)],
        },
        _ => return Err("No JSON array in the answer.".into()),
    };
    Ok(array.into_iter().filter_map(|v| if let Value::Object(o) = v { Some(o) } else { None }).collect())
}

fn as_text(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        other => Some(other.to_string()),
    }
}

fn parse_datetime(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim().trim_end_matches('Z');
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M"] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(dt);
        }
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(dt.naive_utc());
    }
    NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok().map(|d| d.and_hms_opt(0, 0, 0).unwrap())
}

/// `v` as a value of `kind`, `None` when it can't be one.
pub fn coerce(v: &Value, kind: &Kind, driver: DbDriver) -> Option<Value> {
    if v.is_null() {
        return None;
    }
    match kind {
        Kind::Integer => match v {
            Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.round() as i64)).map(Value::from),
            Value::Bool(b) => Some(Value::from(*b as i64)),
            Value::String(s) => {
                let s = s.trim();
                s.parse::<i64>().ok().or_else(|| s.parse::<f64>().ok().map(|f| f.round() as i64)).map(Value::from)
            }
            _ => None,
        },
        Kind::Decimal => match v {
            Value::Number(_) => Some(v.clone()),
            Value::String(s) => s.trim().replace(',', ".").parse::<f64>().ok().and_then(Number::from_f64).map(Value::Number),
            _ => None,
        },
        Kind::Boolean => {
            let b = match v {
                Value::Bool(b) => Some(*b),
                Value::Number(n) => n.as_f64().map(|f| f != 0.0),
                Value::String(s) => match s.trim().to_lowercase().as_str() {
                    "true" | "1" | "yes" | "y" | "t" | "oui" => Some(true),
                    "false" | "0" | "no" | "n" | "f" | "non" => Some(false),
                    _ => None,
                },
                _ => None,
            }?;
            Some(bool_value(b, driver))
        }
        Kind::Date => {
            let dt = parse_datetime(&as_text(v)?)?;
            Some(Value::from(dt.date().format("%Y-%m-%d").to_string()))
        }
        Kind::DateTime => {
            let dt = parse_datetime(&as_text(v)?)?;
            Some(Value::from(dt.format("%Y-%m-%d %H:%M:%S").to_string()))
        }
        Kind::Time => {
            let s = as_text(v)?;
            let t = NaiveTime::parse_from_str(&s, "%H:%M:%S")
                .or_else(|_| NaiveTime::parse_from_str(&s, "%H:%M"))
                .ok()
                .or_else(|| parse_datetime(&s).map(|d| d.time()))?;
            Some(Value::from(t.format("%H:%M:%S").to_string()))
        }
        Kind::Uuid => {
            let s = as_text(v)?;
            uuid::Uuid::parse_str(&s).ok().map(|u| Value::from(u.to_string()))
        }
        Kind::Json => Some(Value::from(match v {
            Value::String(s) if serde_json::from_str::<Value>(s).is_ok() => s.clone(),
            other => other.to_string(),
        })),
        Kind::Enum(values) => {
            let s = as_text(v)?;
            values.iter().find(|e| e.eq_ignore_ascii_case(&s)).map(|e| Value::from(e.clone()))
        }
        Kind::Text(max) => {
            let s = match v {
                Value::String(s) => s.clone(),
                other => as_text(other)?,
            };
            Some(Value::from(match max {
                Some(n) => s.chars().take(*n).collect::<String>(),
                None => s,
            }))
        }
    }
}

/// SQL Server and Oracle have no boolean literal: 1/0.
fn bool_value(b: bool, driver: DbDriver) -> Value {
    if matches!(driver, DbDriver::Mssql | DbDriver::Oracle) {
        Value::from(b as i64)
    } else {
        Value::Bool(b)
    }
}

/// The key of a value in the uniqueness sets.
fn unique_key(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

// ── Random values ────────────────────────────

const FIRST_NAMES: [&str; 20] = [
    "Alice", "Bruno", "Camille", "David", "Emma", "Farid", "Gabriel", "Hugo", "Inès", "Jules", "Karim", "Léa", "Manon",
    "Nathan", "Olivia", "Paul", "Quentin", "Rose", "Sarah", "Thomas",
];
const LAST_NAMES: [&str; 16] = [
    "Martin", "Bernard", "Dubois", "Durand", "Lefebvre", "Moreau", "Laurent", "Simon", "Michel", "Garcia", "Roux",
    "Fournier", "Morel", "Girard", "Smith", "Nguyen",
];
const CITIES: [&str; 12] =
    ["Paris", "Lyon", "Marseille", "Toulouse", "Nantes", "Lille", "Bordeaux", "Rennes", "Nice", "Strasbourg", "London", "Berlin"];
const WORDS: [&str; 16] = [
    "alpha", "bravo", "nova", "orbit", "pixel", "delta", "lumen", "prime", "vertex", "quartz", "echo", "atlas", "fusion",
    "sigma", "zenith", "matrix",
];

fn pick<'a>(rng: &mut StdRng, list: &[&'a str]) -> &'a str {
    list[rng.gen_range(0..list.len())]
}

/// A plausible value for `c`, from its type and name (row `n` of the run).
pub fn random_value(c: &ColumnSpec, rng: &mut StdRng, driver: DbDriver, n: usize) -> Value {
    if !c.fk_values.is_empty() {
        return c.fk_values[rng.gen_range(0..c.fk_values.len())].clone();
    }
    let name = c.name.to_lowercase();
    let base = NaiveDate::from_ymd_opt(chrono::Utc::now().year() - 1, 1, 1).unwrap();
    match &c.kind {
        Kind::Integer => {
            if c.unique {
                Value::from(n as i64 + 1)
            } else if name.contains("age") {
                Value::from(rng.gen_range(18..80))
            } else if name.contains("year") || name.contains("annee") {
                Value::from(rng.gen_range(1990..=base.year() + 1))
            } else {
                Value::from(rng.gen_range(1..1000))
            }
        }
        Kind::Decimal => Number::from_f64((rng.gen_range(100..1_000_000) as f64) / 100.0).map(Value::Number).unwrap_or(Value::Null),
        Kind::Boolean => bool_value(rng.gen_bool(0.5), driver),
        Kind::Date => Value::from((base + Duration::days(rng.gen_range(0..730))).format("%Y-%m-%d").to_string()),
        Kind::DateTime => {
            let dt = base.and_hms_opt(0, 0, 0).unwrap() + Duration::seconds(rng.gen_range(0..730 * 86_400));
            Value::from(dt.format("%Y-%m-%d %H:%M:%S").to_string())
        }
        Kind::Time => Value::from(format!("{:02}:{:02}:00", rng.gen_range(0..24), rng.gen_range(0..60))),
        Kind::Uuid => Value::from(uuid::Uuid::from_u128(rng.gen()).to_string()),
        Kind::Json => Value::from(json!({ "key": pick(rng, &WORDS), "value": rng.gen_range(1..100) }).to_string()),
        Kind::Enum(values) => Value::from(values[rng.gen_range(0..values.len())].clone()),
        Kind::Text(max) => {
            let first = pick(rng, &FIRST_NAMES);
            let last = pick(rng, &LAST_NAMES);
            let text = if name.contains("mail") {
                format!("{}.{}{}@example.com", first.to_lowercase(), last.to_lowercase(), if c.unique { format!(".{n}") } else { String::new() })
            } else if name.contains("first") || name.contains("prenom") || name.contains("prénom") {
                first.to_string()
            } else if name.contains("last") || name.contains("surname") || name == "nom" {
                last.to_string()
            } else if name.contains("name") || name.contains("nom") {
                format!("{first} {last}")
            } else if name.contains("city") || name.contains("ville") {
                pick(rng, &CITIES).to_string()
            } else if name.contains("phone") || name.contains("tel") {
                format!("+33 6 {:02} {:02} {:02} {:02}", rng.gen_range(0..100), rng.gen_range(0..100), rng.gen_range(0..100), rng.gen_range(0..100))
            } else if name.contains("code") || name.contains("ref") || name.contains("sku") {
                format!("{}-{:05}", pick(rng, &WORDS).to_uppercase().chars().take(3).collect::<String>(), rng.gen_range(0..100_000))
            } else {
                format!("{} {}", pick(rng, &WORDS), pick(rng, &WORDS))
            };
            let text = if c.unique && !name.contains("mail") { format!("{text} {n}") } else { text };
            Value::from(match max {
                Some(m) => text.chars().take(*m).collect::<String>(),
                None => text,
            })
        }
    }
}

// ── Generation ───────────────────────────────

/// Fits one generated object to the spec: coerced values, valid foreign
/// keys, no duplicate of a unique column (`None`: the row is dropped).
fn fit_row(
    spec: &TableSpec,
    obj: &Map<String, Value>,
    seen: &mut [HashSet<String>],
    rng: &mut StdRng,
    n: usize,
) -> Option<Vec<Value>> {
    let mut row = Vec::with_capacity(spec.columns.len());
    for c in &spec.columns {
        let raw = obj
            .get(&c.name)
            .or_else(|| obj.iter().find(|(k, _)| k.eq_ignore_ascii_case(&c.name)).map(|(_, v)| v))
            .unwrap_or(&Value::Null);
        let mut value = coerce(raw, &c.kind, spec.driver);
        if let Some(v) = &value {
            if !c.fk_values.is_empty() && !c.fk_values.iter().any(|f| unique_key(f) == unique_key(v)) {
                value = None;
            }
        }
        let value = match value {
            Some(v) => v,
            None if c.nullable && c.fk_values.is_empty() && raw.is_null() => Value::Null,
            None => random_value(c, rng, spec.driver, n),
        };
        row.push(value);
    }
    for (i, c) in spec.columns.iter().enumerate() {
        if c.unique && !row[i].is_null() {
            let key = unique_key(&row[i]);
            if c.existing.contains(&key) || seen[i].contains(&key) {
                return None;
            }
        }
    }
    for (i, c) in spec.columns.iter().enumerate() {
        if c.unique && !row[i].is_null() {
            seen[i].insert(unique_key(&row[i]));
        }
    }
    Some(row)
}

/// `count` rows for `spec`: from `model` by batches of [`AI_BATCH`], else
/// random. `on_progress(generated)` after each batch.
pub async fn generate(
    spec: &TableSpec,
    count: usize,
    instructions: &str,
    model: Option<&dyn RowModel>,
    seed: u64,
    on_progress: &(dyn Fn(usize) + Send + Sync),
) -> Result<Generated, String> {
    let count = count.clamp(1, MAX_ROWS);
    let mut rng = StdRng::seed_from_u64(seed);
    let mut seen: Vec<HashSet<String>> = spec.columns.iter().map(|_| HashSet::new()).collect();
    let mut out = Generated { columns: spec.columns.iter().map(|c| c.name.clone()).collect(), ..Default::default() };
    let mut random_rows = 0usize;

    if let Some(model) = model {
        let mut used: HashMap<String, Vec<String>> = HashMap::new();
        let mut failures = 0usize;
        while out.rows.len() < count && failures < AI_ATTEMPTS {
            let want = AI_BATCH.min(count - out.rows.len());
            let prompt = build_prompt(spec, want, instructions, &used);
            let answer = model.complete(SYSTEM_PROMPT, &prompt).await;
            let objects = match answer.and_then(|text| parse_rows(&text)) {
                Ok(objects) if !objects.is_empty() => objects,
                Ok(_) => {
                    failures += 1;
                    continue;
                }
                Err(err) => {
                    failures += 1;
                    if failures >= AI_ATTEMPTS && out.rows.is_empty() {
                        return Err(err);
                    }
                    log::warn!("AI data generation: {err}");
                    continue;
                }
            };
            let before = out.rows.len();
            for obj in objects.iter().take(want) {
                let n = out.rows.len();
                if let Some(row) = fit_row(spec, obj, &mut seen, &mut rng, n) {
                    for (i, c) in spec.columns.iter().enumerate() {
                        if c.unique && !row[i].is_null() {
                            used.entry(c.name.clone()).or_default().push(unique_key(&row[i]));
                        }
                    }
                    out.rows.push(row);
                }
            }
            if out.rows.len() == before {
                failures += 1;
            } else {
                failures = 0;
            }
            on_progress(out.rows.len());
        }
        if out.rows.len() < count {
            out.warnings.push(format!(
                "The AI answered {} row(s) out of {count}; the rest was generated randomly.",
                out.rows.len()
            ));
        }
    }

    let mut guard = 0usize;
    while out.rows.len() < count && guard < count * 20 {
        guard += 1;
        let n = out.rows.len();
        let obj: Map<String, Value> = spec.columns.iter().map(|c| (c.name.clone(), random_value(c, &mut rng, spec.driver, n + guard))).collect();
        if let Some(row) = fit_row(spec, &obj, &mut seen, &mut rng, n + guard) {
            out.rows.push(row);
            random_rows += 1;
            if random_rows.is_multiple_of(AI_BATCH) {
                on_progress(out.rows.len());
            }
        }
    }
    if out.rows.len() < count {
        out.warnings.push(format!("Only {} unique row(s) could be generated.", out.rows.len()));
    }
    for c in &spec.columns {
        if c.references.is_some() && c.fk_values.is_empty() && !c.nullable {
            out.warnings.push(format!(
                "{} references an empty table: the inserts will fail until it has rows.",
                c.name
            ));
        }
    }
    on_progress(out.rows.len());
    Ok(out)
}

// ── SQL script ───────────────────────────────

/// The SQL literal of a generated value.
fn literal(v: &Value, kind: &Kind, driver: DbDriver) -> String {
    if driver == DbDriver::Oracle {
        if let Value::String(s) = v {
            match kind {
                Kind::Date => return format!("DATE '{s}'"),
                Kind::DateTime => return format!("TIMESTAMP '{s}'"),
                _ => {}
            }
        }
    }
    escape_value(v, driver)
}

/// The INSERT statements of `rows` (multi-row VALUES by chunks; one row per
/// statement on Oracle).
pub fn insert_statements(spec: &TableSpec, rows: &[Vec<Value>]) -> Vec<String> {
    let driver = spec.driver;
    let table = quote_table(driver, &spec.table);
    let cols = spec.columns.iter().map(|c| quote_ident(driver, &c.name)).collect::<Vec<_>>().join(", ");
    let tuple = |row: &Vec<Value>| {
        let values: Vec<String> =
            spec.columns.iter().zip(row).map(|(c, v)| literal(v, &c.kind, driver)).collect();
        format!("({})", values.join(", "))
    };
    if driver == DbDriver::Oracle {
        return rows.iter().map(|r| format!("INSERT INTO {table} ({cols}) VALUES {}", tuple(r))).collect();
    }
    rows.chunks(INSERT_CHUNK)
        .map(|chunk| {
            let values: Vec<String> = chunk.iter().map(|r| format!("  {}", tuple(r))).collect();
            format!("INSERT INTO {table} ({cols}) VALUES\n{}", values.join(",\n"))
        })
        .collect()
}

/// The script shown in the editor.
pub fn insert_script(spec: &TableSpec, rows: &[Vec<Value>]) -> String {
    let mut out = insert_statements(spec, rows).join(";\n\n");
    if !out.is_empty() {
        out.push_str(";\n");
    }
    out
}

/// Re-fits rows sent back by the browser (insert route): coerced to the
/// column types, columns matched by name.
pub fn rows_from_client(spec: &TableSpec, columns: &[String], rows: &[Vec<Value>]) -> Vec<Vec<Value>> {
    let index: Vec<Option<usize>> = spec.columns.iter().map(|c| columns.iter().position(|n| n == &c.name)).collect();
    rows.iter()
        .map(|row| {
            spec.columns
                .iter()
                .zip(&index)
                .map(|(c, i)| {
                    let raw = i.and_then(|i| row.get(i)).cloned().unwrap_or(Value::Null);
                    coerce(&raw, &c.kind, spec.driver).unwrap_or(Value::Null)
                })
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn col(name: &str, data_type: &str) -> ColumnSpec {
        ColumnSpec {
            name: name.into(),
            data_type: data_type.into(),
            kind: kind_of(data_type),
            nullable: false,
            primary_key: false,
            unique: false,
            references: None,
            fk_values: vec![],
            existing: HashSet::new(),
        }
    }

    fn spec(driver: DbDriver) -> TableSpec {
        let mut id = col("id", "integer");
        id.primary_key = true;
        id.unique = true;
        id.existing.insert("1".into());
        let mut email = col("email", "varchar(40)");
        email.unique = true;
        let mut country = col("country_id", "int");
        country.references = Some(("countries".into(), "id".into()));
        country.fk_values = vec![json!(10), json!(20)];
        let mut note = col("note", "text");
        note.nullable = true;
        TableSpec {
            table: "customers".into(),
            driver,
            columns: vec![id, email, country, col("active", "boolean"), col("born", "date"), note],
            sample_rows: vec![],
        }
    }

    struct FakeModel {
        answers: Mutex<Vec<String>>,
        prompts: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl RowModel for FakeModel {
        async fn complete(&self, _system: &str, user: &str) -> Result<String, String> {
            self.prompts.lock().unwrap().push(user.to_string());
            let mut answers = self.answers.lock().unwrap();
            if answers.is_empty() {
                Err("no more answers".into())
            } else {
                Ok(answers.remove(0))
            }
        }
    }

    #[test]
    fn kinds_from_types() {
        assert_eq!(kind_of("INTEGER"), Kind::Integer);
        assert_eq!(kind_of("bigserial"), Kind::Integer);
        assert_eq!(kind_of("NUMBER(10)"), Kind::Integer);
        assert_eq!(kind_of("NUMBER(10,2)"), Kind::Decimal);
        assert_eq!(kind_of("numeric(12,2)"), Kind::Decimal);
        assert_eq!(kind_of("character varying(50)"), Kind::Text(Some(50)));
        assert_eq!(kind_of("timestamp without time zone"), Kind::DateTime);
        assert_eq!(kind_of("date"), Kind::Date);
        assert_eq!(kind_of("tinyint(1)"), Kind::Boolean);
        assert_eq!(kind_of("enum('a','b')"), Kind::Enum(vec!["a".into(), "b".into()]));
        assert_eq!(kind_of("jsonb"), Kind::Json);
        assert_eq!(kind_of("uuid"), Kind::Uuid);
    }

    #[test]
    fn prompt_lists_constraints_and_instructions() {
        let p = build_prompt(&spec(DbDriver::Postgresql), 5, "French customers", &HashMap::new());
        assert!(p.contains("Table: customers"));
        assert!(p.contains("- id (integer), NOT NULL, primary key, unique"));
        assert!(p.contains("- email (varchar(40)), NOT NULL, unique, max 40 characters"));
        assert!(p.contains("references countries.id, allowed values: [10,20]"));
        assert!(p.contains("- note (text), nullable"));
        assert!(p.contains("Already used values of id: [\"1\"]"));
        assert!(p.contains("Instructions: French customers"));
        assert!(p.contains("Generate 5 rows"));
    }

    #[test]
    fn parses_fenced_and_wrapped_answers() {
        let rows = parse_rows("Sure!\n```json\n[{\"a\": 1}, {\"a\": 2}, 3]\n```").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(parse_rows("{\"rows\": [{\"a\": 1}]}").unwrap().len(), 1);
        assert!(parse_rows("no json here").is_err());
        assert!(parse_rows("[{\"a\": }]").is_err());
    }

    #[test]
    fn coerces_values_to_column_types() {
        let pg = DbDriver::Postgresql;
        assert_eq!(coerce(&json!("42"), &Kind::Integer, pg), Some(json!(42)));
        assert_eq!(coerce(&json!(3.7), &Kind::Integer, pg), Some(json!(4)));
        assert_eq!(coerce(&json!("abc"), &Kind::Integer, pg), None);
        assert_eq!(coerce(&json!("12,5"), &Kind::Decimal, pg), Some(json!(12.5)));
        assert_eq!(coerce(&json!("oui"), &Kind::Boolean, pg), Some(json!(true)));
        assert_eq!(coerce(&json!(true), &Kind::Boolean, DbDriver::Mssql), Some(json!(1)));
        assert_eq!(coerce(&json!("2024-03-05T10:00:00Z"), &Kind::Date, pg), Some(json!("2024-03-05")));
        assert_eq!(coerce(&json!("2024-03-05"), &Kind::DateTime, pg), Some(json!("2024-03-05 00:00:00")));
        assert_eq!(coerce(&json!("31/02/2024"), &Kind::Date, pg), None);
        assert_eq!(coerce(&json!("abcdef"), &Kind::Text(Some(3)), pg), Some(json!("abc")));
        assert_eq!(coerce(&json!({"a": 1}), &Kind::Json, pg), Some(json!("{\"a\":1}")));
        assert_eq!(coerce(&json!("B"), &Kind::Enum(vec!["a".into(), "b".into()]), pg), Some(json!("b")));
        assert_eq!(coerce(&json!("x"), &Kind::Uuid, pg), None);
    }

    #[tokio::test]
    async fn batches_the_ai_and_enforces_constraints() {
        let first: Vec<Value> = (0..AI_BATCH)
            .map(|i| {
                json!({
                    // id 1 exists already, id 2 twice: both dropped.
                    "id": if i == 0 { 1 } else if i == 2 { 2 } else { i + 1 },
                    "email": format!("user{i}@x.io"),
                    "country_id": if i % 2 == 0 { 10 } else { 99 },
                    "active": "yes",
                    "born": "1990-01-0".to_string() + &((i % 9) + 1).to_string(),
                    "note": null
                })
            })
            .collect();
        let second: Vec<Value> =
            (0..10).map(|i| json!({ "id": 100 + i, "email": format!("other{i}@x.io"), "country_id": 20, "active": false, "born": "2000-01-01" })).collect();
        let model = FakeModel {
            answers: Mutex::new(vec![
                format!("```json\n{}\n```", Value::Array(first)),
                Value::Array(second).to_string(),
            ]),
            prompts: Mutex::new(vec![]),
        };
        let progress = Mutex::new(vec![]);
        let spec = spec(DbDriver::Postgresql);
        let out = generate(&spec, 30, "", Some(&model), 7, &|n| progress.lock().unwrap().push(n)).await.unwrap();

        assert_eq!(out.rows.len(), 30);
        let prompts = model.prompts.lock().unwrap();
        assert_eq!(prompts.len(), 2);
        assert!(prompts[0].contains(&format!("Generate {AI_BATCH} rows")));
        // 23 rows kept from the first batch, 7 asked next, used ids listed.
        assert!(prompts[1].contains("Generate 7 rows"), "{}", prompts[1]);
        assert!(prompts[1].contains("\"4\""));
        let ids: HashSet<String> = out.rows.iter().map(|r| r[0].to_string()).collect();
        assert_eq!(ids.len(), 30);
        assert!(!ids.contains("1"));
        assert!(out.rows.iter().all(|r| r[2] == json!(10) || r[2] == json!(20)));
        assert!(out.rows.iter().all(|r| r[3].is_boolean()));
        assert_eq!(out.rows[0][4], json!("1990-01-02"));
        assert!(out.rows[0][5].is_null());
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        assert_eq!(progress.lock().unwrap().last(), Some(&30));
    }

    #[tokio::test]
    async fn falls_back_to_random_rows() {
        let model = FakeModel { answers: Mutex::new(vec!["not json".into()]), prompts: Mutex::new(vec![]) };
        let spec = spec(DbDriver::Postgresql);
        let err = generate(&spec, 5, "", Some(&model), 1, &|_| {}).await.unwrap_err();
        assert!(err.contains("No JSON array") || err.contains("no more answers"), "{err}");

        let out = generate(&spec, 50, "", None, 1, &|_| {}).await.unwrap();
        assert_eq!(out.rows.len(), 50);
        let emails: HashSet<String> = out.rows.iter().map(|r| r[1].to_string()).collect();
        assert_eq!(emails.len(), 50);
        assert!(out.rows.iter().all(|r| r[1].as_str().unwrap().len() <= 40));
    }

    #[test]
    fn renders_insert_scripts() {
        let mut spec = spec(DbDriver::Postgresql);
        spec.columns.truncate(2);
        spec.columns.push(col("born", "date"));
        let rows = vec![vec![json!(2), json!("o'neil@x.io"), json!("2024-01-01")]];
        assert_eq!(
            insert_script(&spec, &rows),
            "INSERT INTO \"customers\" (\"id\", \"email\", \"born\") VALUES\n  (2, 'o''neil@x.io', '2024-01-01');\n"
        );
        spec.driver = DbDriver::Oracle;
        assert_eq!(
            insert_statements(&spec, &rows),
            vec!["INSERT INTO \"customers\" (\"id\", \"email\", \"born\") VALUES (2, 'o''neil@x.io', DATE '2024-01-01')"]
        );
        let many: Vec<Vec<Value>> = (0..250).map(|i| vec![json!(i), json!("a"), json!("2024-01-01")]).collect();
        spec.driver = DbDriver::Mysql;
        assert_eq!(insert_statements(&spec, &many).len(), 3);
    }
}
