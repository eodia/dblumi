//! One-shot copilot actions of the SQL editor: `POST /api/v1/copilot/fix` (a
//! failed statement, corrected) and `POST /api/v1/copilot/explain` (a
//! statement explained, streamed). Only the SQL, the error text and the schema
//! metadata of the tables the statement references reach the model, never rows.

use std::sync::LazyLock;

use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use dblumi_base::{auth::AuthUser, db::Value as SqlValue, error::problem, params, validate::JsonBody, ApiError, AppState};
use dblumi_engine::{
    catalog::js_trim,
    dblumi_driver::{value::js_truthy, DbDriver, SchemaItem},
    fetch_schema, resolve_in, sse_response, type_error, SseSender,
};
use regex::Regex;
use serde_json::{json, Value};

use crate::prompt::{dialect_label, resolve_locale, Locale};
use crate::service::{api_error_message, parse_json_answer, provider_for, require_ai};

/// The longest statement sent to the model.
pub const MAX_SQL_CHARS: usize = 20_000;
/// Longer error texts are cut.
pub const MAX_ERROR_CHARS: usize = 4_000;
/// Upper bound of the detailed schema (the referenced tables).
pub const MAX_SCHEMA_CHARS: usize = 12_000;
/// At most this many referenced tables are described.
pub const MAX_TABLES: usize = 20;
/// Upper bound of the list of the other table names (to fix a misspelt one).
pub const MAX_NAMES_CHARS: usize = 3_000;

const MONGO_DEFAULT_DATABASE: &str = "test";

static IDENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#""((?:[^"]|"")+)"|`([^`]+)`|\[([^\]]+)\]|([A-Za-z_\p{L}][A-Za-z0-9_$\p{L}]*)"#).unwrap()
});

/// The identifiers of a statement, lowercased (quoted ones unquoted).
fn identifiers(sql: &str) -> std::collections::HashSet<String> {
    IDENT
        .captures_iter(sql)
        .filter_map(|c| c.get(1).or_else(|| c.get(2)).or_else(|| c.get(3)).or_else(|| c.get(4)))
        .map(|m| m.as_str().replace("\"\"", "\"").to_lowercase())
        .collect()
}

/// The tables and views `sql` names (by their own name, schema-qualified or
/// not), in schema order, at most [`MAX_TABLES`].
pub fn referenced_tables<'a>(sql: &str, schema: &'a [SchemaItem]) -> Vec<&'a SchemaItem> {
    let words = identifiers(sql);
    let lower = sql.to_lowercase();
    schema
        .iter()
        .filter(|t| {
            let name = t.name.to_lowercase();
            let last = name.rsplit('.').next().unwrap_or(&name);
            words.contains(&name) || words.contains(last) || (name.contains(['.', ':', ' ']) && lower.contains(&name))
        })
        .take(MAX_TABLES)
        .collect()
}

fn describe(t: &SchemaItem, driver: DbDriver) -> String {
    if driver == DbDriver::Redis {
        return format!("KEYS {}", t.name);
    }
    let kind = match driver {
        DbDriver::Mongodb => "COLLECTION",
        _ => match t.kind {
            dblumi_engine::dblumi_driver::SchemaItemType::Table => "TABLE",
            _ => "VIEW",
        },
    };
    let cols = t
        .columns
        .iter()
        .map(|c| {
            let mut s = format!("  {} {}", c.name, c.data_type);
            if c.primary_key {
                s.push_str(" PRIMARY KEY");
            }
            if !c.nullable {
                s.push_str(" NOT NULL");
            }
            s
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = format!("{kind} {} (\n{cols}\n)", t.name);
    for i in &t.indexes {
        let unique = if js_truthy(&i.unique) { "UNIQUE " } else { "" };
        out.push_str(&format!("\n{unique}INDEX {} ({})", i.name, i.columns.join(", ")));
    }
    for fk in &t.foreign_keys {
        out.push_str(&format!(
            "\nFOREIGN KEY ({}) REFERENCES {} ({})",
            fk.fields.join(", "),
            fk.referenced_table,
            fk.referenced_fields.join(", ")
        ));
    }
    out
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

fn cut(s: &str, max: usize) -> String {
    if chars(s) <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

/// The schema section of the prompts: the referenced tables in detail, then
/// the names of the others; both bounded.
pub fn schema_context(sql: &str, schema: &[SchemaItem], driver: DbDriver) -> String {
    let used = referenced_tables(sql, schema);
    let mut out = String::new();
    let mut omitted = 0;
    for t in &used {
        let d = describe(t, driver);
        if chars(&out) + chars(&d) > MAX_SCHEMA_CHARS {
            omitted += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&d);
    }
    if omitted > 0 {
        out.push_str(&format!("\n-- … {omitted} more not described (schema too large)"));
    }
    let mut names = String::new();
    let mut more = 0;
    for t in schema.iter().filter(|t| !used.iter().any(|u| u.name == t.name)) {
        if chars(&names) + chars(&t.name) + 2 > MAX_NAMES_CHARS {
            more += 1;
            continue;
        }
        if !names.is_empty() {
            names.push_str(", ");
        }
        names.push_str(&t.name);
    }
    if more > 0 {
        names.push_str(&format!(", … ({more} more)"));
    }
    if out.is_empty() {
        out.push_str("(no table of the schema is referenced by the statement)");
    }
    if !names.is_empty() {
        out.push_str(&format!("\n\nOther tables: {names}"));
    }
    out
}

fn language(locale: Locale) -> &'static str {
    match locale {
        Locale::Fr => "French",
        Locale::En => "English",
    }
}

fn fence(driver: DbDriver) -> &'static str {
    match driver {
        DbDriver::Mongodb => "javascript",
        DbDriver::Redis => "redis",
        _ => "sql",
    }
}

fn context_lines(driver: DbDriver, database: &str) -> String {
    let db = if database.is_empty() { "(default)" } else { database };
    format!("Dialect: {}\nDatabase: {db}", dialect_label(driver))
}

/// The system prompt and the user message of `/copilot/fix`.
pub fn fix_prompt(driver: DbDriver, database: &str, schema: &[SchemaItem], sql: &str, error: &str, locale: Locale) -> (String, String) {
    let system = format!(
        "You fix failing database statements in dblumi, a database client.\n{}\n\n\
Given a statement and the error the database returned, answer with ONLY a JSON object, no markdown fences, no other text:\n\
{{\"sql\": \"<the corrected statement>\", \"explanation\": \"<one sentence>\"}}\n\
Rules:\n\
- Write valid syntax for the dialect above.\n\
- Fix only what causes the error; keep the rest as written (formatting, aliases, comments, letter case).\n\
- Use only the tables and columns of the schema given; fix misspelt names with the closest existing one.\n\
- Never add a destructive statement (DROP, TRUNCATE, DELETE or UPDATE without WHERE) that was not there.\n\
- The explanation is one short sentence in {}, saying what was wrong and what changed.",
        context_lines(driver, database),
        language(locale),
    );
    let f = fence(driver);
    let user = format!(
        "## Schema\n{}\n\n## Statement\n```{f}\n{}\n```\n\n## Error\n{}",
        schema_context(sql, schema, driver),
        cut(sql, MAX_SQL_CHARS),
        cut(js_trim(error), MAX_ERROR_CHARS),
    );
    (system, user)
}

/// The system prompt and the user message of `/copilot/explain`.
pub fn explain_prompt(driver: DbDriver, database: &str, schema: &[SchemaItem], sql: &str, locale: Locale) -> (String, String) {
    let (summary, steps, issues) = match locale {
        Locale::Fr => ("En bref", "Étape par étape", "Points d’attention"),
        Locale::En => ("In short", "Step by step", "Things to watch"),
    };
    let system = format!(
        "You explain database statements to the users of dblumi, a database client.\n{}\n\n\
Answer in {}, in Markdown, with these three sections (### headings):\n\
### {summary}\nWhat the statement does, in plain language, in one or two sentences.\n\
### {steps}\nA numbered list following the order the database evaluates it (sources and joins, filters, grouping, projection, sorting, limits; or each write).\n\
### {issues}\nA short bulleted list of the potential issues: performance (full scans, missing indexes given the indexes listed in the schema, functions on indexed columns, SELECT *), NULL handling (comparisons with NULL, NOT IN with NULLs, outer joins), correctness (implicit conversions, ambiguous columns, missing WHERE on a write). Write « None » when there is nothing worth noting.\n\
Rules: be concise; use the exact names of the schema; quote identifiers and short snippets with backticks; only show a rewritten statement (in a fenced block) when it fixes an issue you list.",
        context_lines(driver, database),
        language(locale),
    );
    let f = fence(driver);
    let user = format!("## Schema\n{}\n\n## Statement\n```{f}\n{}\n```", schema_context(sql, schema, driver), cut(sql, MAX_SQL_CHARS));
    (system, user)
}

/// A corrected statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fix {
    pub sql: String,
    pub explanation: String,
}

static FENCED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)```[A-Za-z]*[ \t]*\r?\n?(.*?)```").unwrap());

/// A statement as the model may wrap it: fences removed, trimmed.
fn unfence(sql: &str) -> String {
    let t = js_trim(sql);
    match FENCED.captures(t) {
        Some(c) if t.starts_with("```") => js_trim(c.get(1).map_or("", |m| m.as_str())).to_string(),
        _ => t.to_string(),
    }
}

fn from_json(v: &Value) -> Option<Fix> {
    let sql = unfence(v.get("sql").or_else(|| v.get("query")).and_then(Value::as_str)?);
    if sql.is_empty() {
        return None;
    }
    let explanation = v.get("explanation").and_then(Value::as_str).map(|e| js_trim(e).to_string()).unwrap_or_default();
    Some(Fix { sql, explanation })
}

/// The model's answer to `/copilot/fix`: the JSON object asked for (fenced or
/// not, possibly surrounded by text), else the first fenced block and the text
/// around it. `None` when no statement can be found.
pub fn parse_fix(answer: &str) -> Option<Fix> {
    if let Some(fix) = parse_json_answer(answer).ok().as_ref().and_then(from_json) {
        return Some(fix);
    }
    if let (Some(start), Some(end)) = (answer.find('{'), answer.rfind('}')) {
        if start < end {
            if let Some(fix) = serde_json::from_str::<Value>(&answer[start..=end]).ok().as_ref().and_then(from_json) {
                return Some(fix);
            }
        }
    }
    let caps = FENCED.captures(answer)?;
    let whole = caps.get(0)?;
    let sql = js_trim(caps.get(1).map_or("", |m| m.as_str())).to_string();
    if sql.is_empty() {
        return None;
    }
    let rest = format!("{} {}", &answer[..whole.start()], &answer[whole.end()..]);
    let explanation = rest.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(Fix { sql, explanation: cut(&explanation, 500) })
}

// ── Routes ──

static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$").unwrap()
});

struct Input {
    connection_id: String,
    database: Option<String>,
    sql: String,
    error: String,
    locale: Option<String>,
}

fn parse_input(body: &Value, with_error: bool) -> Result<Input, ApiError> {
    let str_of = |k: &str| body.get(k).and_then(Value::as_str);
    let connection_id = str_of("connectionId").filter(|id| UUID.is_match(id)).ok_or_else(|| ApiError::new(400, "connectionId invalide."))?;
    let sql = str_of("sql").map(js_trim).unwrap_or("");
    if sql.is_empty() {
        return Err(ApiError::new(400, "La requête est vide."));
    }
    if chars(sql) > MAX_SQL_CHARS {
        return Err(ApiError::new(400, format!("Requête trop longue (plus de {MAX_SQL_CHARS} caractères).")));
    }
    let error = str_of("error").map(js_trim).unwrap_or("");
    if with_error && error.is_empty() {
        return Err(ApiError::new(400, "L’erreur à corriger est requise."));
    }
    Ok(Input {
        connection_id: connection_id.to_string(),
        database: str_of("database").filter(|d| !d.is_empty()).map(str::to_string),
        sql: sql.to_string(),
        error: error.to_string(),
        locale: str_of("locale").map(str::to_string),
    })
}

/// What a prompt needs from the connection: its driver, database and schema.
struct Target {
    driver: DbDriver,
    database: String,
    schema: Vec<SchemaItem>,
    locale: Locale,
}

/// AI configured, connection accessible (404 otherwise), quota taken, schema
/// read (through the user's permissions). `Err`: the response to send back.
async fn prepare(state: &AppState, user: &AuthUser, input: &Input) -> Result<Result<(Target, crate::provider::Provider), Response>, ApiError> {
    let settings = match require_ai(&state.config) {
        Ok(s) => s,
        Err(m) => return Ok(Err(problem(StatusCode::BAD_REQUEST, &m))),
    };
    let Ok(conn) = resolve_in(state, &input.connection_id, &user.id, input.database.clone()).await else {
        return Ok(Err(type_error(404, "Connexion introuvable.")));
    };
    if let Some(res) = crate::take_quota(state, &user.id) {
        return Ok(Err(res));
    }
    let lang = match &input.locale {
        Some(l) => l.clone(),
        None => {
            let id = user.id.clone();
            let stored = state
                .db
                .call(move |c| c.query_opt("SELECT language FROM users WHERE id = ?", params![id], |s| s.read::<SqlValue, _>(0)))
                .await?;
            match stored {
                Some(SqlValue::String(s)) => s,
                _ => "en".to_string(),
            }
        }
    };
    let driver = conn.driver();
    let database = match (driver, conn.target()) {
        (DbDriver::Mongodb, None) => MONGO_DEFAULT_DATABASE.to_string(),
        (_, db) => db.unwrap_or_default(),
    };
    let schema = if driver == DbDriver::Http {
        Vec::new()
    } else {
        match fetch_schema(state, &conn).await {
            Ok(s) => s.tables,
            Err(err) => {
                log::warn!("Failed to fetch schema for copilot assist: {}", err.message_or("unknown error"));
                Vec::new()
            }
        }
    };
    let provider = provider_for(state, &user.id, &settings).await.map_err(|e| ApiError::new(400, api_error_message(e)))?;
    Ok(Ok((Target { driver, database, schema, locale: resolve_locale(Some(&lang)) }, provider)))
}

/// `POST /api/v1/copilot/fix` `{ connectionId, database?, sql, error, locale? }` →
/// `{ sql, explanation }`.
pub async fn fix(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let input = parse_input(&body, true)?;
    let (target, provider) = match prepare(&state, &user, &input).await? {
        Ok(t) => t,
        Err(res) => return Ok(res),
    };
    let (system, message) = fix_prompt(target.driver, &target.database, &target.schema, &input.sql, &input.error, target.locale);
    let answer = match provider.complete(&system, &[("user".to_string(), message)]).await {
        Ok(a) => a,
        Err(e) => return Ok(problem(StatusCode::BAD_GATEWAY, &format!("Erreur du fournisseur IA : {}", e.0))),
    };
    match parse_fix(&answer) {
        Some(fix) => Ok(Json(json!({ "sql": fix.sql, "explanation": fix.explanation })).into_response()),
        None => Ok(problem(StatusCode::BAD_GATEWAY, "La réponse de l’IA ne contient pas de requête corrigée.")),
    }
}

/// `POST /api/v1/copilot/explain` `{ connectionId, database?, sql, locale? }`: an
/// SSE stream of `text { text }` then `done`, or `error { message }`.
pub async fn explain(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let input = parse_input(&body, false)?;
    let (target, provider) = match prepare(&state, &user, &input).await? {
        Ok(t) => t,
        Err(res) => return Ok(res),
    };
    let (system, message) = explain_prompt(target.driver, &target.database, &target.schema, &input.sql, target.locale);
    Ok(sse_response(move |tx: SseSender| async move {
        let messages = [json!({ "role": "user", "content": message })];
        let result = {
            let mut on_text = |text: String| tx.send("text", json!({ "text": text }));
            let work = provider.stream(&system, &messages, &mut on_text);
            tokio::select! {
                r = work => Some(r),
                () = tx.closed() => None,
            }
        };
        match result {
            Some(Ok(())) => tx.send("done", json!({})),
            Some(Err(e)) => {
                let invalid_key = e.0.contains("401")
                    || e.0.contains("authentication")
                    || (!provider.is_anthropic() && e.0.contains("invalid_api_key"));
                let message = if invalid_key { "Clé API invalide ou expirée.".to_string() } else { e.0 };
                tx.send("error", json!({ "message": message }));
            }
            None => {}
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dblumi_engine::dblumi_driver::{SchemaColumn, SchemaIndex, SchemaItemType};

    fn table(name: &str, cols: &[&str]) -> SchemaItem {
        SchemaItem {
            name: name.into(),
            kind: SchemaItemType::Table,
            comment: String::new(),
            columns: cols
                .iter()
                .enumerate()
                .map(|(i, c)| SchemaColumn { name: (*c).into(), data_type: "integer".into(), nullable: i != 0, primary_key: i == 0 })
                .collect(),
            indexes: vec![SchemaIndex { name: format!("{name}_pkey"), columns: vec![cols[0].into()], unique: json!(true) }],
            foreign_keys: vec![],
            schema: None,
        }
    }

    fn shop() -> Vec<SchemaItem> {
        vec![table("customers", &["id", "email"]), table("orders", &["id", "customer_id"]), table("sales.invoices", &["id"]), table("audit", &["id"])]
    }

    #[test]
    fn only_the_referenced_tables_are_described() {
        let schema = shop();
        let names: Vec<&str> = referenced_tables("select * from \"Orders\" o join sales.invoices i on 1=1", &schema).iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["orders", "sales.invoices"]);
        let names: Vec<&str> = referenced_tables("SELECT * FROM [invoices]", &schema).iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["sales.invoices"]);

        let ctx = schema_context("SELECT email FROM customers", &schema, DbDriver::Postgresql);
        assert!(ctx.contains("TABLE customers (\n  id integer PRIMARY KEY NOT NULL\n  email integer\n)"), "{ctx}");
        assert!(ctx.contains("UNIQUE INDEX customers_pkey (id)"), "{ctx}");
        assert!(!ctx.contains("TABLE orders"), "{ctx}");
        assert!(ctx.ends_with("Other tables: orders, sales.invoices, audit"), "{ctx}");
    }

    #[test]
    fn the_schema_context_is_bounded() {
        let wide: Vec<&str> = (0..200).map(|_| "a_rather_long_column_name").collect();
        let schema: Vec<SchemaItem> = (0..500).map(|i| table(&format!("table_number_{i}"), &wide)).collect();
        let sql = (0..500).map(|i| format!("table_number_{i}")).collect::<Vec<_>>().join(", ");
        let ctx = schema_context(&format!("SELECT * FROM {sql}"), &schema, DbDriver::Mysql);
        assert!(chars(&ctx) <= MAX_SCHEMA_CHARS + MAX_NAMES_CHARS + 200, "{}", chars(&ctx));
        assert!(ctx.contains("more not described"));
        assert!(ctx.contains("more)"));
    }

    #[test]
    fn prompts_name_the_dialect_the_schema_and_the_language() {
        let (system, user) = fix_prompt(DbDriver::Mssql, "shop", &shop(), "SELECT emial FROM customers", "Invalid column name 'emial'.", Locale::Fr);
        assert!(system.contains("Dialect: SQL Server (T-SQL)\nDatabase: shop"));
        assert!(system.contains("in French"));
        assert!(system.contains("{\"sql\""));
        assert!(user.contains("TABLE customers"));
        assert!(user.contains("```sql\nSELECT emial FROM customers\n```"));
        assert!(user.ends_with("## Error\nInvalid column name 'emial'."));

        let (system, user) = explain_prompt(DbDriver::Mongodb, "", &shop(), "db.orders.find()", Locale::En);
        assert!(system.contains("Dialect: MongoDB (mongosh)\nDatabase: (default)"));
        assert!(system.contains("Answer in English"));
        assert!(system.contains("### Things to watch"));
        assert!(user.contains("COLLECTION orders"));
        assert!(user.contains("```javascript\ndb.orders.find()\n```"));

        let long_error = "x".repeat(MAX_ERROR_CHARS * 2);
        let (_, user) = fix_prompt(DbDriver::Sqlite, "", &[], "SELECT 1", &long_error, Locale::En);
        assert!(chars(&user) < MAX_ERROR_CHARS + 300);
    }

    #[test]
    fn fixes_are_parsed_from_json_fences_or_text() {
        let want = Fix { sql: "SELECT email FROM customers".into(), explanation: "Typo.".into() };
        assert_eq!(parse_fix(r#"{"sql": "SELECT email FROM customers", "explanation": "Typo."}"#), Some(want.clone()));
        assert_eq!(parse_fix("```json\n{\"sql\": \"SELECT email FROM customers\", \"explanation\": \"Typo.\"}\n```"), Some(want.clone()));
        assert_eq!(parse_fix("Here you go:\n{\"sql\": \"```sql\\nSELECT email FROM customers\\n```\", \"explanation\": \" Typo. \"}\nBye"), Some(want.clone()));
        assert_eq!(parse_fix("Typo.\n```sql\nSELECT email FROM customers\n```"), Some(want));
        assert_eq!(parse_fix("I cannot help with that."), None);
        assert_eq!(parse_fix("{\"sql\": \"\"}"), None);
        assert_eq!(parse_fix("```sql\n```"), None);
    }
}
