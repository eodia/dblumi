//! The MCP tools: each one runs as the token's owner through the same engine
//! functions as the REST routes (permissions, guard, query history).

use std::time::Instant;

use dblumi_base::{auth::AuthUser, AppState, ApiError};
use dblumi_engine::{
    dblumi_driver::{DbDriver, ExecutionResult},
    exec,
    history::{self, HistoryEntry, HistoryStatus},
    CatalogError, ResolvedConnection,
};
use serde_json::{json, Value};

const DEFAULT_LIMIT: u64 = 100;
const MAX_LIMIT: u64 = 1000;
/// Characters kept of one cell in a result table.
const MAX_CELL: usize = 200;

const NAMES: [&str; 7] =
    ["list_connections", "list_databases", "list_tables", "describe_table", "run_query", "list_saved_queries", "run_saved_query"];

pub fn exists(name: &str) -> bool {
    NAMES.contains(&name)
}

fn schema(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false })
}

fn tool(name: &str, title: &str, description: &str, input: Value) -> Value {
    json!({
        "name": name,
        "title": title,
        "description": description,
        "inputSchema": input,
        "annotations": { "readOnlyHint": true, "openWorldHint": false },
    })
}

pub fn definitions() -> Value {
    let connection = json!({ "type": "string", "description": "Connection id (from list_connections)." });
    let database = json!({ "type": "string", "description": "Database of the connection's server; defaults to the connection's own." });
    let limit = json!({ "type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "default": DEFAULT_LIMIT, "description": "Maximum rows returned." });
    json!([
        tool(
            "list_connections",
            "List connections",
            "List the database connections the user may use in dblumi (id, name, driver, database, environment, readOnly).",
            schema(json!({}), &[]),
        ),
        tool(
            "list_databases",
            "List databases",
            "List the databases of a connection's server (empty for SQLite).",
            schema(json!({ "connectionId": connection }), &["connectionId"]),
        ),
        tool(
            "list_tables",
            "List tables",
            "List the tables and views of a connection's database, with their schema and comment.",
            schema(json!({ "connectionId": connection, "database": database }), &["connectionId"]),
        ),
        tool(
            "describe_table",
            "Describe a table",
            "Describe a table or view: columns (type, nullable, primary key), indexes and foreign keys.",
            schema(
                json!({
                    "connectionId": connection,
                    "database": database,
                    "table": { "type": "string", "description": "Table or view name (optionally schema.table)." },
                    "schema": { "type": "string", "description": "Schema of the table, when the database has several." },
                }),
                &["connectionId", "table"],
            ),
        ),
        tool(
            "run_query",
            "Run a read-only query",
            "Run one read-only SQL statement (SELECT, WITH, SHOW, EXPLAIN…) and return the rows as a markdown table. \
             Writes, DDL and unrecognised statements are refused: run them from the dblumi editor.",
            schema(
                json!({
                    "connectionId": connection,
                    "database": database,
                    "sql": { "type": "string", "description": "The statement to run." },
                    "limit": limit,
                }),
                &["connectionId", "sql"],
            ),
        ),
        tool(
            "list_saved_queries",
            "List saved queries",
            "List the user's saved queries (own and shared), optionally only those of one connection.",
            schema(json!({ "connectionId": { "type": "string", "description": "Only the queries of this connection." } }), &[]),
        ),
        tool(
            "run_saved_query",
            "Run a saved query",
            "Run a saved query (read-only statements only) on its connection and return the rows.",
            schema(json!({ "id": { "type": "string", "description": "Saved query id (from list_saved_queries)." }, "limit": limit }), &["id"]),
        ),
    ])
}

fn text(body: String, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": body }], "isError": is_error })
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

pub async fn call(state: &AppState, user: &AuthUser, name: &str, args: &Value) -> Value {
    let outcome = match name {
        "list_connections" => list_connections(state, user).await,
        "list_databases" => list_databases(state, user, args).await,
        "list_tables" => list_tables(state, user, args).await,
        "describe_table" => describe_table(state, user, args).await,
        "run_query" => run_query(state, user, args).await,
        "list_saved_queries" => list_saved_queries(state, user, args).await,
        "run_saved_query" => run_saved_query(state, user, args).await,
        _ => Err(format!("Unknown tool: {name}")),
    };
    match outcome {
        Ok(body) => text(body, false),
        Err(message) => text(message, true),
    }
}

type ToolResult = Result<String, String>;

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn required<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    arg_str(args, key).ok_or_else(|| format!("Missing argument: {key}"))
}

fn limit_of(args: &Value) -> Result<u64, String> {
    match args.get("limit") {
        None | Some(Value::Null) => Ok(DEFAULT_LIMIT),
        Some(v) => match v.as_f64() {
            Some(n) if n.fract() == 0.0 && n >= 1.0 => Ok((n as u64).min(MAX_LIMIT)),
            _ => Err(format!("limit must be an integer between 1 and {MAX_LIMIT}")),
        },
    }
}

fn api_message(e: ApiError) -> String {
    match e {
        ApiError::Problem(_, title) => title,
        ApiError::Invalid(v) => v.to_string(),
        ApiError::Internal(m) => {
            log::error!("MCP tool error: {m}");
            "Internal error".to_string()
        }
    }
}

async fn resolve(state: &AppState, user: &AuthUser, connection_id: &str, database: Option<&str>) -> Result<ResolvedConnection, String> {
    let conn = exec::resolve_in(state, connection_id, &user.id, database.map(str::to_string)).await.map_err(|e| match e {
        CatalogError::Connection(c) if c.code == "NOT_FOUND" => format!("Connection not found or not allowed: {connection_id}"),
        CatalogError::Connection(c) => c.message,
        CatalogError::Api(e) => api_message(e),
    })?;
    if conn.driver() == DbDriver::Http {
        return Err("HTTP connections are API collections, not databases.".into());
    }
    Ok(conn)
}

async fn list_connections(state: &AppState, user: &AuthUser) -> ToolResult {
    let list = dblumi_engine::list_connections(state, &user.id).await.map_err(api_message)?;
    let rows: Vec<Value> = list
        .iter()
        .filter(|c| c.driver != DbDriver::Http)
        .map(|c| {
            json!({
                "id": c.id,
                "name": c.name,
                "driver": c.driver.as_str(),
                "database": c.database.clone().or_else(|| c.file_path.clone()),
                "environment": c.environment,
                "readOnly": c.read_only,
            })
        })
        .collect();
    if rows.is_empty() {
        return Ok("No connection available to this user.".into());
    }
    Ok(pretty(&Value::Array(rows)))
}

async fn list_databases(state: &AppState, user: &AuthUser, args: &Value) -> ToolResult {
    let conn = resolve(state, user, required(args, "connectionId")?, None).await?;
    if conn.driver() == DbDriver::Sqlite {
        return Ok("[]".into());
    }
    let pool = exec::pool_of(state, &conn).await.map_err(|e| exec::error_message(&e, "Connection failed"))?;
    let list = pool.list_databases(conn.target().as_deref()).await.map_err(|e| exec::error_message(&e, "Listing databases failed"))?;
    Ok(pretty(&json!(list)))
}

async fn list_tables(state: &AppState, user: &AuthUser, args: &Value) -> ToolResult {
    let conn = resolve(state, user, required(args, "connectionId")?, arg_str(args, "database")).await?;
    let schema = exec::fetch_schema(state, &conn).await.map_err(|e| exec::error_message(&e, "Reading the schema failed"))?;
    let rows: Vec<Value> = schema
        .tables
        .iter()
        .map(|t| {
            let mut v = json!({ "name": t.name, "type": t.kind });
            if let Some(s) = &t.schema {
                v["schema"] = json!(s);
            }
            if !t.comment.is_empty() {
                v["comment"] = json!(t.comment);
            }
            v
        })
        .collect();
    Ok(pretty(&Value::Array(rows)))
}

async fn describe_table(state: &AppState, user: &AuthUser, args: &Value) -> ToolResult {
    let conn = resolve(state, user, required(args, "connectionId")?, arg_str(args, "database")).await?;
    let table = required(args, "table")?;
    let wanted_schema = arg_str(args, "schema");
    let schema = exec::fetch_schema(state, &conn).await.map_err(|e| exec::error_message(&e, "Reading the schema failed"))?;
    let qualified = wanted_schema.map(|s| format!("{s}.{table}"));
    let matches = |name: &str, item_schema: Option<&str>, exact: bool| -> bool {
        let same = |a: &str, b: &str| if exact { a == b } else { a.eq_ignore_ascii_case(b) };
        if let Some(q) = &qualified {
            return same(name, q) || (item_schema.is_some_and(|s| same(s, wanted_schema.unwrap_or(""))) && same(name, table));
        }
        same(name, table) || name.rsplit_once('.').is_some_and(|(_, n)| same(n, table))
    };
    let item = schema
        .tables
        .iter()
        .find(|t| matches(&t.name, t.schema.as_deref(), true))
        .or_else(|| schema.tables.iter().find(|t| matches(&t.name, t.schema.as_deref(), false)))
        .ok_or_else(|| format!("Table not found: {table}"))?;
    Ok(pretty(&serde_json::to_value(item).unwrap_or_default()))
}

async fn run_query(state: &AppState, user: &AuthUser, args: &Value) -> ToolResult {
    let conn = resolve(state, user, required(args, "connectionId")?, arg_str(args, "database")).await?;
    let sql = required(args, "sql")?.to_string();
    execute(state, user, &conn, sql, limit_of(args)?).await
}

async fn list_saved_queries(state: &AppState, user: &AuthUser, args: &Value) -> ToolResult {
    let user_id = user.id.clone();
    let list = state.db.call(move |c| dblumi_saved::service::list(c, &user_id)).await.map_err(api_message)?;
    let only = arg_str(args, "connectionId");
    let rows: Vec<Value> = list
        .iter()
        .filter(|q| only.is_none_or(|id| q.get("connectionId").and_then(Value::as_str) == Some(id)))
        .map(|q| {
            let mut v = json!({});
            for key in ["id", "name", "description", "connectionId", "database", "folder", "sql"] {
                if let Some(x) = q.get(key).filter(|x| !x.is_null()) {
                    v[key] = x.clone();
                }
            }
            v
        })
        .collect();
    Ok(pretty(&Value::Array(rows)))
}

async fn run_saved_query(state: &AppState, user: &AuthUser, args: &Value) -> ToolResult {
    let id = required(args, "id")?.to_string();
    let limit = limit_of(args)?;
    let user_id = user.id.clone();
    let list = state.db.call(move |c| dblumi_saved::service::list(c, &user_id)).await.map_err(api_message)?;
    let query = list
        .into_iter()
        .find(|q| q.get("id").and_then(Value::as_str) == Some(id.as_str()))
        .ok_or_else(|| format!("Saved query not found: {id}"))?;
    let Some(connection_id) = query.get("connectionId").and_then(Value::as_str) else {
        return Err("This saved query has no connection: use run_query with a connectionId.".into());
    };
    let database = query.get("database").and_then(Value::as_str).filter(|d| !d.is_empty());
    let conn = resolve(state, user, connection_id, database).await?;
    let sql = query.get("sql").and_then(Value::as_str).unwrap_or_default().to_string();
    execute(state, user, &conn, sql, limit).await
}

/// Runs `sql` when the guardrail deems it harmless (level 0) and records it
/// in the user's query history.
async fn execute(state: &AppState, user: &AuthUser, conn: &ResolvedConnection, sql: String, limit: u64) -> ToolResult {
    let (statement, guardrail) = exec::prepare(conn.driver(), &sql).map_err(|e| e.0)?;
    if guardrail.level > 0 {
        return Err(format!(
            "Refused: the MCP server only runs read-only statements, and this one needs a confirmation in dblumi ({}). \
             Run it from the dblumi editor.",
            guardrail.message
        ));
    }
    let started = Instant::now();
    let outcome = async {
        let pool = exec::statement_pool(state, conn, 0).await?;
        exec::run_statement(pool.as_ref(), &statement, limit as u32, 0, &[], conn.target()).await
    }
    .await;
    let mut entry = HistoryEntry {
        user_id: user.id.clone(),
        connection_id: conn.id.clone(),
        database: conn.target(),
        sql,
        status: HistoryStatus::Success,
        error: None,
        duration_ms: 0,
        row_count: None,
        source: "mcp",
    };
    match &outcome {
        Ok(result) => {
            entry.duration_ms = result.duration_ms;
            entry.row_count = Some(result.row_count);
        }
        Err(e) => entry.fail(e, started),
    }
    history::record(state, entry);
    let result = outcome.map_err(|e| exec::error_message(&e, "Query execution failed"))?;
    Ok(markdown(&result, limit))
}

fn cell(v: Option<&Value>) -> String {
    let raw = match v {
        None | Some(Value::Null) => "NULL".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    };
    let mut out: String = raw.chars().take(MAX_CELL).collect();
    if raw.chars().count() > MAX_CELL {
        out.push('…');
    }
    out.replace('|', "\\|").replace(['\r', '\n'], " ")
}

/// The result as a markdown table, with its row count.
pub fn markdown(result: &ExecutionResult, limit: u64) -> String {
    let count = result.rows.len();
    let mut lines = Vec::with_capacity(count + 4);
    if !result.columns.is_empty() {
        let names: Vec<String> = result.columns.iter().map(|c| cell(Some(&Value::String(c.name.clone())))).collect();
        lines.push(format!("| {} |", names.join(" | ")));
        lines.push(format!("|{}|", vec![" --- "; names.len()].join("|")));
        for row in &result.rows {
            let cells: Vec<String> = result.columns.iter().map(|c| cell(row.get(&c.name))).collect();
            lines.push(format!("| {} |", cells.join(" | ")));
        }
        lines.push(String::new());
    }
    let mut summary = if result.columns.is_empty() {
        format!("Statement executed ({} row(s) affected).", result.row_count)
    } else {
        format!("{count} row(s).")
    };
    if !result.columns.is_empty() && count as u64 >= limit {
        summary.push_str(&format!(" Limited to {limit} rows: add a WHERE clause or raise `limit` (max {MAX_LIMIT})."));
    }
    lines.push(summary);
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use dblumi_engine::dblumi_driver::QueryColumn;

    #[test]
    fn markdown_escapes_and_truncates() {
        let mut row = serde_json::Map::new();
        row.insert("a".into(), json!("x|y\nz"));
        row.insert("b".into(), json!("é".repeat(300)));
        let result = ExecutionResult {
            columns: vec![QueryColumn::new("a", "text"), QueryColumn::new("b", "text")],
            rows: vec![row],
            row_count: 1,
            ..Default::default()
        };
        let md = markdown(&result, 1);
        assert!(md.starts_with("| a | b |\n| --- | --- |\n| x\\|y z | "));
        assert!(md.contains(&format!("{}…", "é".repeat(MAX_CELL))));
        assert!(md.ends_with("1 row(s). Limited to 1 rows: add a WHERE clause or raise `limit` (max 1000)."));
    }

    #[test]
    fn limits() {
        assert_eq!(limit_of(&json!({})), Ok(100));
        assert_eq!(limit_of(&json!({ "limit": 5000 })), Ok(1000));
        assert!(limit_of(&json!({ "limit": 0 })).is_err());
        assert!(limit_of(&json!({ "limit": 1.5 })).is_err());
    }
}
