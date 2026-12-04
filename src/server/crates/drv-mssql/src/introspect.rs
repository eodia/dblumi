//! Introspection and dump of lib/mssql.ts: getMssqlSchema, listMssqlDatabases,
//! getMssqlStats, getMssqlRoutine, quoteMssql, mssqlTableRef, mssqlLiteral and
//! dumpMssqlTable.

use std::sync::LazyLock;

use dblumi_driver::value::{buffer_bytes, js_number_string, js_string, js_to_number, js_truthy};
use dblumi_driver::{
    format_bytes, DbSchema, DriverError, DriverResult, Row, SchemaColumn, SchemaForeignKey, SchemaIndex, SchemaItem,
    SchemaItemType,
};
use regex::Regex;
use serde_json::{json, Map, Value};
use tiberius::Query;

use crate::pool::Pool;
use crate::stream::{stream_mssql, Page, Request};
use crate::value::Cell;

pub const DUMP_MAX_ROWS: usize = 100_000;

/// A bound parameter of an introspection query (`request.input(name, type, value)`).
#[derive(Clone, Debug)]
pub enum Param {
    NVarChar(String),
    Int(i32),
}

/// Runs `sql` on a pooled connection and returns the whole first result set.
/// Parameters are named `@P1`, `@P2`… by tiberius.
pub(crate) async fn run_page(pool: &Pool, request: PageRequest<'_>, limit: Option<u32>) -> DriverResult<Page> {
    let mut conn = pool.acquire().await?;
    let req = match request {
        PageRequest::Batch(sql) => Request::Batch(sql),
        PageRequest::Query(sql, params) => {
            let mut q = Query::new(sql);
            for p in params {
                match p {
                    Param::NVarChar(s) => q.bind(s.clone()),
                    Param::Int(n) => q.bind(*n),
                }
            }
            Request::Rpc(q)
        }
    };
    let result = stream_mssql(conn.conn(), req, limit, 0).await;
    let discard = !matches!(&result, Ok(p) if p.complete);
    conn.release(discard);
    result
}

pub(crate) enum PageRequest<'a> {
    Batch(&'a str),
    Query(&'a str, &'a [Param]),
}

/// `pool.request().query(sql)`: the recordset as objects.
pub(crate) async fn all(pool: &Pool, sql: &str, params: &[Param]) -> DriverResult<Vec<Row>> {
    Ok(run_page(pool, PageRequest::Query(sql, params), None).await?.json_rows())
}

fn get<'a>(row: &'a Row, key: &str) -> &'a Value {
    row.get(key).unwrap_or(&Value::Null)
}

fn text(row: &Row, key: &str) -> String {
    match get(row, key) {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => js_string(other),
    }
}

/// `dbo` is the default schema: its tables keep a bare name, the others are `schema.table`.
pub fn display_name(schema: &str, table: &str) -> String {
    if schema.to_lowercase() == "dbo" {
        table.to_string()
    } else {
        format!("{schema}.{table}")
    }
}

const SCHEMA_COLUMNS_SQL: &str = r#"
      SELECT s.name AS schema_name, o.name AS table_name, o.type AS table_type, c.name AS column_name,
             TYPE_NAME(c.user_type_id) +
               CASE
                 WHEN TYPE_NAME(c.user_type_id) IN ('varchar', 'char', 'varbinary', 'binary') THEN '(' + IIF(c.max_length = -1, 'max', CAST(c.max_length AS varchar(10))) + ')'
                 WHEN TYPE_NAME(c.user_type_id) IN ('nvarchar', 'nchar') THEN '(' + IIF(c.max_length = -1, 'max', CAST(c.max_length / 2 AS varchar(10))) + ')'
                 WHEN TYPE_NAME(c.user_type_id) IN ('decimal', 'numeric') THEN '(' + CAST(c.precision AS varchar(3)) + ',' + CAST(c.scale AS varchar(3)) + ')'
                 ELSE ''
               END AS data_type,
             c.is_nullable,
             CAST(IIF(pk.column_id IS NULL, 0, 1) AS bit) AS is_pk,
             CAST(ep.value AS nvarchar(4000)) AS comment
      FROM sys.objects o
      JOIN sys.schemas s ON s.schema_id = o.schema_id
      JOIN sys.columns c ON c.object_id = o.object_id
      LEFT JOIN (
        SELECT ic.object_id, ic.column_id
        FROM sys.indexes i
        JOIN sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id
        WHERE i.is_primary_key = 1
      ) pk ON pk.object_id = o.object_id AND pk.column_id = c.column_id
      LEFT JOIN sys.extended_properties ep
        ON ep.major_id = o.object_id AND ep.minor_id = 0 AND ep.class = 1 AND ep.name = 'MS_Description'
      WHERE o.type IN ('U', 'V') AND o.is_ms_shipped = 0
      ORDER BY s.name, o.name, c.column_id"#;

const SCHEMA_INDEXES_SQL: &str = r#"
      SELECT s.name AS schema_name, t.name AS table_name, i.name AS index_name, i.is_unique, c.name AS column_name
      FROM sys.indexes i
      JOIN sys.tables t ON t.object_id = i.object_id
      JOIN sys.schemas s ON s.schema_id = t.schema_id
      JOIN sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id AND ic.is_included_column = 0
      JOIN sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id
      WHERE i.is_primary_key = 0 AND i.type > 0 AND t.is_ms_shipped = 0
      ORDER BY s.name, t.name, i.name, ic.key_ordinal"#;

const SCHEMA_FKS_SQL: &str = r#"
      SELECT s.name AS schema_name, t.name AS table_name, fk.name AS fk_name, pc.name AS column_name,
             rs.name AS ref_schema, rt.name AS ref_table, rc.name AS ref_column,
             REPLACE(fk.delete_referential_action_desc, '_', ' ') AS on_delete,
             REPLACE(fk.update_referential_action_desc, '_', ' ') AS on_update
      FROM sys.foreign_keys fk
      JOIN sys.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id
      JOIN sys.tables t ON t.object_id = fk.parent_object_id
      JOIN sys.schemas s ON s.schema_id = t.schema_id
      JOIN sys.columns pc ON pc.object_id = fkc.parent_object_id AND pc.column_id = fkc.parent_column_id
      JOIN sys.tables rt ON rt.object_id = fk.referenced_object_id
      JOIN sys.schemas rs ON rs.schema_id = rt.schema_id
      JOIN sys.columns rc ON rc.object_id = fkc.referenced_object_id AND rc.column_id = fkc.referenced_column_id
      ORDER BY s.name, t.name, fk.name, fkc.constraint_column_id"#;

const SCHEMA_ROUTINES_SQL: &str = r#"
      SELECT s.name AS schema_name, o.name, o.type,
             (SELECT TYPE_NAME(p.user_type_id) FROM sys.parameters p WHERE p.object_id = o.object_id AND p.parameter_id = 0) AS return_type,
             STUFF((SELECT ', ' + p.name + ' ' + TYPE_NAME(p.user_type_id) + IIF(p.is_output = 1, ' OUTPUT', '')
                    FROM sys.parameters p WHERE p.object_id = o.object_id AND p.parameter_id > 0
                    ORDER BY p.parameter_id FOR XML PATH('')), 1, 2, '') AS arguments
      FROM sys.objects o
      JOIN sys.schemas s ON s.schema_id = o.schema_id
      WHERE o.type IN ('FN', 'IF', 'TF', 'P') AND o.is_ms_shipped = 0
      ORDER BY o.type, s.name, o.name"#;

/// `getMssqlSchema`: the four catalog queries run in parallel.
pub(crate) async fn schema(pool: &Pool) -> DriverResult<DbSchema> {
    let (cols, indexes, fks, routines) = tokio::join!(
        all(pool, SCHEMA_COLUMNS_SQL, &[]),
        all(pool, SCHEMA_INDEXES_SQL, &[]),
        all(pool, SCHEMA_FKS_SQL, &[]),
        all(pool, SCHEMA_ROUTINES_SQL, &[]),
    );
    Ok(build_schema(cols?, indexes?, fks?, routines?))
}

pub fn build_schema(cols: Vec<Row>, indexes: Vec<Row>, fks: Vec<Row>, routines: Vec<Row>) -> DbSchema {
    let mut tables: Vec<SchemaItem> = Vec::new();
    let find = |tables: &mut Vec<SchemaItem>, key: &str| tables.iter().position(|t| t.name == key);
    for c in &cols {
        let key = display_name(&text(c, "schema_name"), &text(c, "table_name"));
        let i = match find(&mut tables, &key) {
            Some(i) => i,
            None => {
                let kind = if text(c, "table_type").trim() == "V" { SchemaItemType::View } else { SchemaItemType::Table };
                tables.push(SchemaItem {
                    name: key.clone(),
                    kind,
                    comment: text(c, "comment"),
                    columns: Vec::new(),
                    indexes: Vec::new(),
                    foreign_keys: Vec::new(),
                    schema: Some(text(c, "schema_name")),
                });
                tables.len() - 1
            }
        };
        tables[i].columns.push(SchemaColumn {
            name: text(c, "column_name"),
            data_type: text(c, "data_type"),
            nullable: js_truthy(get(c, "is_nullable")),
            primary_key: js_truthy(get(c, "is_pk")),
        });
    }
    for ix in &indexes {
        let Some(t) = find(&mut tables, &display_name(&text(ix, "schema_name"), &text(ix, "table_name"))) else { continue };
        let name = text(ix, "index_name");
        let table = &mut tables[t];
        let pos = match table.indexes.iter().position(|i| i.name == name) {
            Some(p) => p,
            None => {
                table.indexes.push(SchemaIndex {
                    name: name.clone(),
                    columns: Vec::new(),
                    unique: Value::Bool(js_truthy(get(ix, "is_unique"))),
                });
                table.indexes.len() - 1
            }
        };
        table.indexes[pos].columns.push(text(ix, "column_name"));
    }
    for fk in &fks {
        let Some(t) = find(&mut tables, &display_name(&text(fk, "schema_name"), &text(fk, "table_name"))) else { continue };
        let name = text(fk, "fk_name");
        let table = &mut tables[t];
        let pos = match table.foreign_keys.iter().position(|f| f.name == name) {
            Some(p) => p,
            None => {
                table.foreign_keys.push(SchemaForeignKey {
                    name: name.clone(),
                    fields: Vec::new(),
                    referenced_database: get(fk, "ref_schema").clone(),
                    referenced_table: display_name(&text(fk, "ref_schema"), &text(fk, "ref_table")),
                    referenced_fields: Vec::new(),
                    on_delete: get(fk, "on_delete").clone(),
                    on_update: get(fk, "on_update").clone(),
                });
                table.foreign_keys.len() - 1
            }
        };
        table.foreign_keys[pos].fields.push(text(fk, "column_name"));
        table.foreign_keys[pos].referenced_fields.push(text(fk, "ref_column"));
    }
    let functions = routines
        .iter()
        .map(|r| {
            let ty = text(r, "type");
            let ty = ty.trim();
            let return_type = if ty == "IF" || ty == "TF" {
                Value::String("TABLE".into())
            } else {
                null_to_empty(get(r, "return_type"))
            };
            let mut f = Map::new();
            f.insert("name".into(), Value::String(display_name(&text(r, "schema_name"), &text(r, "name"))));
            f.insert("kind".into(), Value::String(if ty == "P" { "procedure" } else { "function" }.into()));
            f.insert("return_type".into(), return_type);
            f.insert("arguments".into(), null_to_empty(get(r, "arguments")));
            f.insert("language".into(), Value::String("tsql".into()));
            f.insert("schema".into(), Value::String(text(r, "schema_name")));
            f
        })
        .collect();
    DbSchema { tables, functions }
}

/// `value ?? ''`.
fn null_to_empty(v: &Value) -> Value {
    if v.is_null() {
        Value::String(String::new())
    } else {
        v.clone()
    }
}

/// `listMssqlDatabases`.
pub(crate) async fn list_databases(pool: &Pool) -> DriverResult<Vec<String>> {
    let rows = all(pool, "SELECT name FROM sys.databases WHERE HAS_DBACCESS(name) = 1 ORDER BY name", &[]).await?;
    Ok(rows.iter().map(|r| text(r, "name")).collect())
}

const STATS_SQL: &str = r#"
    SELECT @@VERSION AS version,
           CAST(DATABASEPROPERTYEX(DB_NAME(), 'Collation') AS nvarchar(128)) AS collation,
           (SELECT SUM(CAST(size AS bigint)) * 8192 FROM sys.database_files) AS size_bytes"#;

/// `getMssqlStats`.
pub(crate) async fn stats(pool: &Pool) -> DriverResult<Value> {
    let rows = all(pool, STATS_SQL, &[]).await?;
    // CURRENT_TIMEZONE() exists since SQL Server 2019 / Azure SQL.
    let timezone = match all(pool, "SELECT CURRENT_TIMEZONE() AS tz", &[]).await {
        Ok(tz) => tz.first().map(|r| get(r, "tz").clone()).unwrap_or(Value::Null),
        Err(_) => Value::Null,
    };
    Ok(build_stats(rows.first(), timezone))
}

pub fn build_stats(row: Option<&Row>, timezone: Value) -> Value {
    let field = |k: &str| row.map(|r| get(r, k).clone()).unwrap_or(Value::Null);
    let version = match field("version") {
        Value::String(v) => Value::String(v.split('\n').next().unwrap_or("").trim().to_string()),
        _ => Value::Null,
    };
    let size = js_to_number(&field("size_bytes"));
    let size_bytes = (size != 0.0 && !size.is_nan()).then_some(size);
    let mut m = Map::new();
    m.insert("version".into(), version);
    m.insert("encoding".into(), field("collation"));
    m.insert("timezone".into(), timezone);
    m.insert("sizeBytes".into(), size_bytes.map(dblumi_driver::value::js_num).unwrap_or(Value::Null));
    m.insert("sizePretty".into(), size_bytes.map(|b| Value::String(format_bytes(b))).unwrap_or(Value::Null));
    Value::Object(m)
}

/// `name.split('.', 2)`: the first two dot-separated parts (`a.b.c` → `a`, `b`).
fn split_qualified(name: &str) -> (String, String) {
    if name.contains('.') {
        let mut parts = name.split('.');
        let a = parts.next().unwrap_or("").to_string();
        let b = parts.next().unwrap_or("").to_string();
        (a, b)
    } else {
        ("dbo".to_string(), name.to_string())
    }
}

const ROUTINE_SQL: &str = r#"
      SELECT o.object_id, o.name, o.type, OBJECT_DEFINITION(o.object_id) AS source,
             (SELECT TYPE_NAME(p.user_type_id) FROM sys.parameters p WHERE p.object_id = o.object_id AND p.parameter_id = 0) AS return_type
      FROM sys.objects o JOIN sys.schemas s ON s.schema_id = o.schema_id
      WHERE s.name = @P1 AND o.name = @P2 AND o.type IN ('FN', 'IF', 'TF', 'P')"#;

const ROUTINE_PARAMS_SQL: &str = r#"SELECT p.name, TYPE_NAME(p.user_type_id) AS type FROM sys.parameters p
            WHERE p.object_id = @P1 AND p.parameter_id > 0 AND p.is_output = 0 ORDER BY p.parameter_id"#;

/// `getMssqlRoutine`: source and parameters of a function or procedure.
pub(crate) async fn routine(pool: &Pool, name: &str) -> DriverResult<Option<Value>> {
    let (schema, routine) = split_qualified(name);
    let objects = all(pool, ROUTINE_SQL, &[Param::NVarChar(schema), Param::NVarChar(routine)]).await?;
    let Some(obj) = objects.first() else { return Ok(None) };
    let id = match get(obj, "object_id") {
        Value::Number(n) => n.as_i64().and_then(|n| i32::try_from(n).ok()).unwrap_or(0),
        other => js_to_number(other) as i32,
    };
    let params = all(pool, ROUTINE_PARAMS_SQL, &[Param::Int(id)]).await?;
    let kind = if text(obj, "type").trim() == "P" { "procedure" } else { "function" };
    Ok(Some(json!({
        "name": name,
        "kind": kind,
        "return_type": null_to_empty(get(obj, "return_type")),
        "source": null_to_empty(get(obj, "source")),
        "language": "tsql",
        "arguments": "",
        // Parameter names keep their '@': the editor builds `EXEC name @p = …` from them.
        "params": params.iter().map(|p| json!({"name": get(p, "name"), "type": get(p, "type")})).collect::<Vec<_>>(),
    })))
}

/// `quoteMssql`: `[name]` with `]` doubled.
pub fn quote_mssql(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

/// `mssqlTableRef`: `schema.table` (or a bare `dbo` table) → `[schema].[table]`.
pub fn table_ref(table: &str) -> (String, String, String) {
    let (schema, name) = split_qualified(table);
    let r = format!("{}.{}", quote_mssql(&schema), quote_mssql(&name));
    (schema, name, r)
}

static BINARY_TYPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)binary|image").unwrap());
static HEX_LITERAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^0x[0-9a-fA-F]*$").unwrap());
static NEWLINES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\r\n]+").unwrap());

/// `mssqlLiteral`: N'…' strings, 0x… binaries, 1/0 for bits.
pub fn literal(v: &Cell, data_type: &str) -> String {
    let v = match v {
        Cell::Date(iso) => return format!("'{iso}'"),
        Cell::Json(v) => v,
    };
    match v {
        Value::Null => "NULL".into(),
        Value::Number(n) => match n.as_i64() {
            Some(i) => i.to_string(),
            None => js_number_string(n.as_f64().unwrap_or(f64::NAN)),
        },
        Value::Bool(b) => if *b { "1" } else { "0" }.into(),
        // Binaries come back from streamMssql as 0x… text: only a binary column gets them raw.
        Value::String(s) if BINARY_TYPE.is_match(data_type) && HEX_LITERAL.is_match(s) => s.clone(),
        Value::String(s) => format!("N'{}'", s.replace('\'', "''")),
        other => {
            if let Some(bytes) = buffer_bytes(other) {
                return format!("0x{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>());
            }
            let s = serde_json::to_string(other).unwrap_or_default();
            format!("N'{}'", s.replace('\'', "''"))
        }
    }
}

const DUMP_COLUMNS_SQL: &str = r#"
      SELECT c.COLUMN_NAME AS name, c.DATA_TYPE AS type, c.CHARACTER_MAXIMUM_LENGTH AS len,
             c.NUMERIC_PRECISION AS prec, c.NUMERIC_SCALE AS scale, c.IS_NULLABLE AS nullable, c.COLUMN_DEFAULT AS dflt,
             COLUMNPROPERTY(OBJECT_ID(QUOTENAME(c.TABLE_SCHEMA) + '.' + QUOTENAME(c.TABLE_NAME)), c.COLUMN_NAME, 'IsIdentity') AS is_identity
      FROM INFORMATION_SCHEMA.COLUMNS c
      WHERE c.TABLE_SCHEMA = @P1 AND c.TABLE_NAME = @P2
      ORDER BY c.ORDINAL_POSITION"#;

const DUMP_PK_SQL: &str = r#"
      SELECT k.COLUMN_NAME AS name
      FROM INFORMATION_SCHEMA.TABLE_CONSTRAINTS t
      JOIN INFORMATION_SCHEMA.KEY_COLUMN_USAGE k ON k.CONSTRAINT_NAME = t.CONSTRAINT_NAME AND k.TABLE_SCHEMA = t.TABLE_SCHEMA
      WHERE t.TABLE_SCHEMA = @P1 AND t.TABLE_NAME = @P2 AND t.CONSTRAINT_TYPE = 'PRIMARY KEY'
      ORDER BY k.ORDINAL_POSITION"#;

/// `dumpMssqlTable`.
pub(crate) async fn dump_table(pool: &Pool, table: &str, include_data: bool) -> DriverResult<String> {
    let (schema, name, r) = table_ref(table);
    let params = [Param::NVarChar(schema.clone()), Param::NVarChar(name.clone())];
    let columns = all(pool, DUMP_COLUMNS_SQL, &params).await?;
    let pk = all(pool, DUMP_PK_SQL, &params).await?;
    if columns.is_empty() {
        return Err(DriverError::new(format!("Table introuvable : {table}")));
    }
    let mut parts = ddl_parts(&schema, &name, &r, &columns, &pk);
    if include_data {
        let data = run_page(pool, PageRequest::Batch(&format!("SELECT * FROM {r}")), Some(DUMP_MAX_ROWS as u32 + 1)).await?;
        let identity = columns.iter().any(is_identity);
        parts.extend(data_parts(&r, &data, identity));
    }
    Ok(parts.join("\n"))
}

fn is_identity(c: &Row) -> bool {
    matches!(get(c, "is_identity"), Value::Number(n) if n.as_f64() == Some(1.0))
}

/// The `-- Table:` header and the CREATE TABLE statement.
pub fn ddl_parts(schema: &str, name: &str, r: &str, columns: &[Row], pk: &[Row]) -> Vec<String> {
    let mut defs: Vec<String> = columns
        .iter()
        .map(|c| {
            let ty = text(c, "type");
            let mut full = ty.clone();
            if ["varchar", "nvarchar", "char", "nchar", "varbinary", "binary"].contains(&ty.as_str()) {
                let len = get(c, "len");
                let len = if js_to_number(len) == -1.0 && !len.is_null() { "max".to_string() } else { js_string(len) };
                full.push_str(&format!("({len})"));
            } else if ["decimal", "numeric"].contains(&ty.as_str()) {
                full.push_str(&format!("({},{})", js_string(get(c, "prec")), js_string(get(c, "scale"))));
            }
            let mut def = format!("  {} {full}", quote_mssql(&text(c, "name")));
            if is_identity(c) {
                def.push_str(" IDENTITY(1,1)");
            }
            if js_truthy(get(c, "dflt")) {
                def.push_str(&format!(" DEFAULT {}", js_string(get(c, "dflt"))));
            }
            if text(c, "nullable") == "NO" {
                def.push_str(" NOT NULL");
            }
            def
        })
        .collect();
    let pk_cols: Vec<String> = pk.iter().map(|p| quote_mssql(&text(p, "name"))).collect();
    if !pk_cols.is_empty() {
        defs.push(format!("  PRIMARY KEY ({})", pk_cols.join(", ")));
    }
    // The table name is bracket-quoted in the comment too: a newline in it must not end the comment.
    vec![
        format!("-- Table: {}.{}", quote_mssql(schema), NEWLINES.replace_all(&quote_mssql(name), " ")),
        format!("CREATE TABLE {r} (\n{}\n);", defs.join(",\n")),
    ]
}

/// INSERT statements of the dumped rows (at most [`DUMP_MAX_ROWS`]).
pub fn data_parts(r: &str, data: &Page, identity: bool) -> Vec<String> {
    let mut parts = Vec::new();
    let col_list = data.columns.iter().map(|c| quote_mssql(&c.name)).collect::<Vec<_>>().join(", ");
    // `row[c.name]`: with colliding names, the last column of that name wins.
    let index_of = |name: &str| data.columns.iter().rposition(|c| c.name == name);
    if identity && !data.rows.is_empty() {
        parts.push(format!("SET IDENTITY_INSERT {r} ON;"));
    }
    for row in data.rows.iter().take(DUMP_MAX_ROWS) {
        let values: Vec<String> = data
            .columns
            .iter()
            .map(|c| {
                let v = index_of(&c.name).and_then(|i| row.get(i)).cloned().unwrap_or(Cell::Json(Value::Null));
                literal(&v, &c.data_type)
            })
            .collect();
        parts.push(format!("INSERT INTO {r} ({col_list}) VALUES ({});", values.join(", ")));
    }
    if identity && !data.rows.is_empty() {
        parts.push(format!("SET IDENTITY_INSERT {r} OFF;"));
    }
    if data.rows.len() > DUMP_MAX_ROWS {
        parts.push(format!("-- data truncated at {DUMP_MAX_ROWS} rows"));
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use dblumi_driver::{row, QueryColumn};

    fn j(v: Value) -> Cell {
        Cell::Json(v)
    }

    #[test]
    fn quoting_and_table_refs() {
        assert_eq!(quote_mssql("odd]name"), "[odd]]name]");
        assert_eq!(table_ref("users"), ("dbo".into(), "users".into(), "[dbo].[users]".into()));
        assert_eq!(table_ref("sales.orders"), ("sales".into(), "orders".into(), "[sales].[orders]".into()));
        assert_eq!(table_ref("a.b.c").2, "[a].[b]");
    }

    #[test]
    fn literals() {
        assert_eq!(literal(&j(json!("l'été")), ""), "N'l''été'");
        assert_eq!(literal(&j(json!(true)), ""), "1");
        assert_eq!(literal(&j(json!(false)), ""), "0");
        assert_eq!(literal(&j(Value::Null), ""), "NULL");
        assert_eq!(literal(&j(json!(1.5)), ""), "1.5");
        assert_eq!(literal(&j(json!(42)), ""), "42");
        assert_eq!(literal(&j(json!("0xDEAD")), "varbinary"), "0xDEAD");
        assert_eq!(literal(&j(json!("0xDEAD")), "nvarchar"), "N'0xDEAD'");
        assert_eq!(literal(&j(json!("0xZZ")), "binary"), "N'0xZZ'");
        assert_eq!(literal(&Cell::Date("2024-01-02T03:04:05.678Z".into()), "datetime2"), "'2024-01-02T03:04:05.678Z'");
        assert_eq!(literal(&j(json!({"a": "it's"})), ""), "N'{\"a\":\"it''s\"}'");
        assert_eq!(literal(&j(json!({"type": "Buffer", "data": [222, 173]})), ""), "0xdead");
    }

    #[test]
    fn create_table_and_inserts() {
        let cols = vec![
            row([
                ("name", json!("id")),
                ("type", json!("int")),
                ("len", Value::Null),
                ("prec", json!(10)),
                ("scale", json!(0)),
                ("nullable", json!("NO")),
                ("dflt", Value::Null),
                ("is_identity", json!(1)),
            ]),
            row([
                ("name", json!("label")),
                ("type", json!("nvarchar")),
                ("len", json!(-1)),
                ("prec", Value::Null),
                ("scale", Value::Null),
                ("nullable", json!("YES")),
                ("dflt", json!("(N'x')")),
                ("is_identity", json!(0)),
            ]),
            row([
                ("name", json!("amount")),
                ("type", json!("decimal")),
                ("len", Value::Null),
                ("prec", json!(10)),
                ("scale", json!(2)),
                ("nullable", json!("YES")),
                ("dflt", Value::Null),
                ("is_identity", Value::Null),
            ]),
        ];
        let pk = vec![row([("name", json!("id"))])];
        let (schema, name, r) = table_ref("sales.or\nders");
        let parts = ddl_parts(&schema, &name, &r, &cols, &pk);
        assert_eq!(parts[0], "-- Table: [sales].[or ders]");
        assert_eq!(
            parts[1],
            "CREATE TABLE [sales].[or\nders] (\n  [id] int IDENTITY(1,1) NOT NULL,\n  [label] nvarchar(max) DEFAULT (N'x'),\n  [amount] decimal(10,2),\n  PRIMARY KEY ([id])\n);"
        );

        let data = Page {
            names: Some(vec!["id".into(), "label".into()]),
            columns: vec![QueryColumn::new("id", "int"), QueryColumn::new("label", "nvarchar")],
            rows: vec![vec![j(json!(1)), j(json!("a'b"))], vec![j(json!(2)), j(Value::Null)]],
            ..Page::default()
        };
        assert_eq!(
            data_parts("[dbo].[t]", &data, true),
            [
                "SET IDENTITY_INSERT [dbo].[t] ON;",
                "INSERT INTO [dbo].[t] ([id], [label]) VALUES (1, N'a''b');",
                "INSERT INTO [dbo].[t] ([id], [label]) VALUES (2, NULL);",
                "SET IDENTITY_INSERT [dbo].[t] OFF;",
            ]
        );
        let empty = Page { columns: data.columns.clone(), ..Page::default() };
        assert!(data_parts("[dbo].[t]", &empty, true).is_empty());
    }

    #[test]
    fn schema_assembly() {
        let cols = vec![
            row([
                ("schema_name", json!("dbo")),
                ("table_name", json!("users")),
                ("table_type", json!("U ")),
                ("column_name", json!("id")),
                ("data_type", json!("int")),
                ("is_nullable", json!(false)),
                ("is_pk", json!(true)),
                ("comment", Value::Null),
            ]),
            row([
                ("schema_name", json!("sales")),
                ("table_name", json!("v_orders")),
                ("table_type", json!("V ")),
                ("column_name", json!("user_id")),
                ("data_type", json!("int")),
                ("is_nullable", json!(true)),
                ("is_pk", json!(false)),
                ("comment", json!("Orders")),
            ]),
        ];
        let idx = vec![
            row([
                ("schema_name", json!("DBO")),
                ("table_name", json!("users")),
                ("index_name", json!("ix_a")),
                ("is_unique", json!(true)),
                ("column_name", json!("id")),
            ]),
            row([
                ("schema_name", json!("x")),
                ("table_name", json!("missing")),
                ("index_name", json!("ix_b")),
                ("is_unique", json!(false)),
                ("column_name", json!("id")),
            ]),
        ];
        let fks = vec![row([
            ("schema_name", json!("sales")),
            ("table_name", json!("v_orders")),
            ("fk_name", json!("fk_u")),
            ("column_name", json!("user_id")),
            ("ref_schema", json!("dbo")),
            ("ref_table", json!("users")),
            ("ref_column", json!("id")),
            ("on_delete", json!("NO ACTION")),
            ("on_update", json!("CASCADE")),
        ])];
        let routines = vec![
            row([
                ("schema_name", json!("dbo")),
                ("name", json!("p")),
                ("type", json!("P ")),
                ("return_type", Value::Null),
                ("arguments", json!("@a int")),
            ]),
            row([
                ("schema_name", json!("rpt")),
                ("name", json!("f")),
                ("type", json!("IF")),
                ("return_type", Value::Null),
                ("arguments", Value::Null),
            ]),
        ];
        let s = build_schema(cols, idx, fks, routines);
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(
            v,
            json!({
                "tables": [
                    {"name": "users", "type": "table", "comment": "",
                     "columns": [{"name": "id", "dataType": "int", "nullable": false, "primaryKey": true}],
                     "indexes": [{"name": "ix_a", "columns": ["id"], "unique": true}], "foreignKeys": [], "schema": "dbo"},
                    {"name": "sales.v_orders", "type": "view", "comment": "Orders",
                     "columns": [{"name": "user_id", "dataType": "int", "nullable": true, "primaryKey": false}],
                     "indexes": [],
                     "foreignKeys": [{"name": "fk_u", "fields": ["user_id"], "referencedDatabase": "dbo",
                                      "referencedTable": "users", "referencedFields": ["id"],
                                      "onDelete": "NO ACTION", "onUpdate": "CASCADE"}], "schema": "sales"},
                ],
                "functions": [
                    {"name": "p", "kind": "procedure", "return_type": "", "arguments": "@a int", "language": "tsql", "schema": "dbo"},
                    {"name": "rpt.f", "kind": "function", "return_type": "TABLE", "arguments": "", "language": "tsql", "schema": "rpt"},
                ],
            })
        );
    }

    #[test]
    fn stats_shape() {
        let r = row([
            ("version", json!("Microsoft SQL Server 2022 (RTM) - 16.0\n\tCopyright")),
            ("collation", json!("SQL_Latin1_General_CP1_CI_AS")),
            ("size_bytes", json!("16777216")),
        ]);
        let v = build_stats(Some(&r), json!("UTC"));
        assert_eq!(
            serde_json::to_string(&v).unwrap(),
            serde_json::to_string(&json!({
                "version": "Microsoft SQL Server 2022 (RTM) - 16.0",
                "encoding": "SQL_Latin1_General_CP1_CI_AS",
                "timezone": "UTC",
                "sizeBytes": 16777216,
                "sizePretty": format_bytes(16_777_216.0),
            }))
            .unwrap()
        );
        let empty = build_stats(None, Value::Null);
        assert_eq!(empty, json!({"version": null, "encoding": null, "timezone": null, "sizeBytes": null, "sizePretty": null}));
    }
}
