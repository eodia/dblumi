//! Execution of the parsed mongosh commands (`executeMongo`, `countMongo` of
//! mongo.ts) and the introspection helpers of the routes (schema, databases,
//! stats, count, dump, ping).
//!
//! Every operation runs as the raw server command the Node driver 7.x builds
//! for the same helper call (`find`, `aggregate`, `insert`, `update`,
//! `findAndModify`, `createIndexes`…), so options are honoured and validated
//! exactly where Node honoured them.

use std::time::{Duration, Instant};

use dblumi_driver::types::format_bytes;
use dblumi_driver::value::js_num;
use dblumi_driver::{
    DbSchema, DriverError, DriverResult, ExecutionResult, SchemaIndex, SchemaItem, SchemaItemType, SortDirection,
    SortKey,
};
use futures_util::{stream, StreamExt, TryStreamExt};
use mongodb::bson::oid::ObjectId;
use mongodb::{Client, Database};
use serde_json::{json, Value};

use crate::bsonconv::{doc_to_obj, obj_to_doc};
use crate::collate::locale_compare;
use crate::shape::{format_sort, infer_fields, mongo_page, sort_utf16, to_shell_literal, to_tabular};
use crate::shell::{MongoCall, MongoCommand, ShowTarget};
use crate::val::{Obj, Val};

/// Database used when the connection pins none — same default as mongosh.
pub const MONGO_DEFAULT_DATABASE: &str = "test";
pub const MONGO_PING_TIMEOUT_MS: u64 = 10_000;
/// Server-side time budget of every read issued from the editor or the schema browser.
const MONGO_MAX_TIME_MS: f64 = 60_000.0;
/// Documents sampled per collection to infer its fields.
const SCHEMA_SAMPLE_SIZE: f64 = 100.0;
const SCHEMA_MAX_COLLECTIONS: usize = 500;
const DUMP_MAX_DOCS: usize = 100_000;
/// `maxWriteBatchSize` / `maxBsonObjectSize` advertised by every supported server.
const MAX_WRITE_BATCH_SIZE: usize = 100_000;
const MAX_BSON_OBJECT_SIZE: usize = 16 * 1024 * 1024;

pub fn mongo_database_name(database: Option<&str>) -> String {
    match database.map(str::trim) {
        Some(d) if !d.is_empty() => d.to_string(),
        _ => MONGO_DEFAULT_DATABASE.to_string(),
    }
}

// ──────────────────────────────────────────────
// Errors
// ──────────────────────────────────────────────

/// A Node driver error → its `message` (and the server `code`).
pub(crate) fn map_error(e: mongodb::error::Error) -> DriverError {
    use mongodb::error::ErrorKind;
    match e.kind.as_ref() {
        ErrorKind::Command(c) => {
            DriverError::new(if c.message.is_empty() { "n/a".to_string() } else { c.message.clone() })
                .with_code(c.code.to_string())
        }
        ErrorKind::Authentication { message, .. }
        | ErrorKind::ServerSelection { message, .. }
        | ErrorKind::InvalidArgument { message, .. }
        | ErrorKind::DnsResolve { message, .. } => DriverError::new(message.clone()),
        other => DriverError::new(other.to_string()),
    }
}

/// `MongoCommandError` of mongo.ts (and the driver's argument errors).
fn user_error(message: impl Into<String>) -> DriverError {
    DriverError::new(message)
}

/// `new MongoServerError(doc)`: `message || errmsg || $err || 'n/a'`.
fn server_error(o: &Obj) -> DriverError {
    let message = ["message", "errmsg", "$err"]
        .iter()
        .find_map(|k| o.get(k).filter(|v| v.truthy()).map(Val::js_string))
        .unwrap_or_else(|| "n/a".into());
    let e = DriverError::new(message);
    match o.present("code") {
        Some(code) => e.with_code(code.js_string()),
        None => e,
    }
}

/// Write commands answer `ok: 1` with their failures inside the reply.
fn check_write_reply(res: &Obj) -> DriverResult<()> {
    if res.get("code").is_some_and(Val::truthy) {
        return Err(server_error(res));
    }
    if let Some(Val::Arr(errors)) = res.get("writeErrors") {
        let first = errors.first().and_then(Val::as_obj).cloned().unwrap_or_default();
        return Err(server_error(&first));
    }
    if let Some(Val::Obj(wce)) = res.get("writeConcernError") {
        return Err(server_error(wce));
    }
    Ok(())
}

/// `validateDatabaseName` of the Node driver (`client.db(name)`).
fn open_db(client: &Client, name: &str) -> DriverResult<Database> {
    if name.is_empty() {
        return Err(user_error("Database name cannot be the empty string"));
    }
    if name != "$external" {
        for c in [' ', '.', '$', '/', '\\'] {
            if name.contains(c) {
                return Err(user_error(format!("database names cannot contain the character '{c}'")));
            }
        }
    }
    Ok(client.database(name))
}

// ──────────────────────────────────────────────
// Raw commands
// ──────────────────────────────────────────────

async fn command(db: &Database, cmd: Obj) -> DriverResult<Obj> {
    db.run_command(obj_to_doc(&cmd)).await.map(doc_to_obj).map_err(map_error)
}

async fn cursor_docs(db: &Database, cmd: Obj) -> DriverResult<Vec<Obj>> {
    let cursor = db.run_cursor_command(obj_to_doc(&cmd)).await.map_err(map_error)?;
    cursor.map_ok(doc_to_obj).try_collect().await.map_err(map_error)
}

fn num(n: f64) -> Val {
    Val::Num(n)
}

fn s(v: &str) -> Val {
    Val::Str(v.to_string())
}

fn number_opt(o: &Obj, key: &str) -> Option<f64> {
    match o.get(key) {
        Some(Val::Num(n)) => Some(*n),
        _ => None,
    }
}

/// `if (options.x)`: the value when truthy.
fn truthy_opt<'a>(o: &'a Obj, key: &str) -> Option<&'a Val> {
    o.get(key).filter(|v| v.truthy())
}

/// What `CommandOperation.buildCommand` adds to every command: a collation
/// object (unless the operation skips it) and a numeric `maxTimeMS`.
fn apply_common(cmd: &mut Obj, options: &Obj, collation: bool) {
    if collation {
        if let Some(c) = truthy_opt(options, "collation").filter(|c| c.is_object()) {
            cmd.set("collation", c.clone());
        }
    }
    if let Some(ms) = number_opt(options, "maxTimeMS") {
        cmd.set("maxTimeMS", num(ms));
    }
}

fn explain_command(cmd: Obj, verbosity: &str) -> Obj {
    Obj::new().with("explain", Val::Obj(cmd)).with("verbosity", s(verbosity))
}

// ──────────────────────────────────────────────
// Arguments
// ──────────────────────────────────────────────

fn as_document(v: Option<&Val>, what: &str, fallback: Option<Obj>) -> DriverResult<Obj> {
    match v {
        None | Some(Val::Null) => fallback.ok_or_else(|| user_error(format!("{what} attendu."))),
        Some(Val::Obj(o)) => Ok(o.clone()),
        Some(_) => Err(user_error(format!("{what} doit être un objet {{ … }}."))),
    }
}

/// mongosh accepts both aggregate([stages], options) and the legacy aggregate(stage, stage…).
fn as_pipeline(args: &[Val]) -> DriverResult<Vec<Obj>> {
    let stages: &[Val] = match args.first() {
        Some(Val::Arr(a)) => a,
        _ => args,
    };
    stages
        .iter()
        .map(|v| match v {
            Val::Obj(o) => Ok(o.clone()),
            _ => Err(user_error("Le pipeline doit être un tableau d’étapes { $stage: … }.")),
        })
        .collect()
}

fn as_count(v: Option<&Val>, what: &str) -> DriverResult<f64> {
    match v {
        Some(Val::Num(n)) if n.is_finite() && n.fract() == 0.0 => Ok(*n),
        _ => Err(user_error(format!("{what} attend un entier."))),
    }
}

fn sort_spec(sort: &[SortKey]) -> Obj {
    sort.iter()
        .map(|k| (k.column.clone(), num(if k.direction == SortDirection::Desc { -1.0 } else { 1.0 })))
        .collect()
}

fn arr_of_objs(items: Vec<Obj>) -> Val {
    Val::Arr(items.into_iter().map(Val::Obj).collect())
}

// ──────────────────────────────────────────────
// Cursor chains
// ──────────────────────────────────────────────

#[derive(Default)]
struct CursorSpec {
    sort: Option<Obj>,
    limit: Option<f64>,
    skip: Option<f64>,
    projection: Option<Obj>,
    hint: Option<Val>,
    collation: Option<Obj>,
    max_time_ms: Option<f64>,
    comment: Option<String>,
    allow_disk_use: Option<bool>,
    /// Explain verbosity.
    explain: Option<String>,
    count: bool,
}

const FIND_CHAIN: &[&str] = &[
    "sort", "limit", "skip", "projection", "project", "hint", "collation", "maxTimeMS", "comment", "allowDiskUse",
    "batchSize", "toArray", "pretty", "explain", "count", "itcount", "size", "readPref", "noCursorTimeout",
];
const AGGREGATE_CHAIN: &[&str] = &[
    "sort", "limit", "skip", "project", "match", "maxTimeMS", "comment", "allowDiskUse", "batchSize", "toArray",
    "pretty", "explain", "itcount",
];

fn read_chain(chain: &[MongoCall], allowed: &[&str], base: &str) -> DriverResult<CursorSpec> {
    let mut spec = CursorSpec::default();
    for MongoCall { method, args } in chain {
        if !allowed.contains(&method.as_str()) {
            return Err(user_error(format!("Méthode .{method}() non supportée après {base}().")));
        }
        let a0 = args.first();
        match method.as_str() {
            "sort" => spec.sort = Some(as_document(a0, "sort()", None)?),
            "limit" => spec.limit = Some(as_count(a0, "limit()")?),
            "skip" => spec.skip = Some(as_count(a0, "skip()")?),
            "projection" | "project" => spec.projection = Some(as_document(a0, &format!("{method}()"), None)?),
            "hint" => {
                spec.hint = Some(match a0 {
                    Some(Val::Str(h)) => Val::Str(h.clone()),
                    other => Val::Obj(as_document(other, "hint()", None)?),
                })
            }
            "collation" => spec.collation = Some(as_document(a0, "collation()", None)?),
            "maxTimeMS" => spec.max_time_ms = Some(as_count(a0, "maxTimeMS()")?),
            "comment" => spec.comment = Some(a0.map_or_else(String::new, |v| if v.is_null() { String::new() } else { v.js_string() })),
            "allowDiskUse" => spec.allow_disk_use = Some(a0.is_none_or(Val::truthy)),
            "explain" => {
                spec.explain = Some(match a0 {
                    Some(Val::Str(v)) => v.clone(),
                    _ => "queryPlanner".to_string(),
                })
            }
            "count" | "itcount" | "size" => spec.count = true,
            _ => {}
        }
    }
    Ok(spec)
}

/// `.match()/.sort()/.skip()/.limit()/.project()` chained on aggregate() → stages, in call order.
fn chain_stages(chain: &[MongoCall]) -> DriverResult<Vec<Obj>> {
    let mut stages = Vec::new();
    for MongoCall { method, args } in chain {
        let a0 = args.first();
        let stage = match method.as_str() {
            "match" => Obj::new().with("$match", Val::Obj(as_document(a0, "match()", None)?)),
            "sort" => Obj::new().with("$sort", Val::Obj(as_document(a0, "sort()", None)?)),
            "skip" => Obj::new().with("$skip", num(as_count(a0, "skip()")?)),
            "limit" => Obj::new().with("$limit", num(as_count(a0, "limit()")?)),
            "project" => Obj::new().with("$project", Val::Obj(as_document(a0, "project()", None)?)),
            _ => continue,
        };
        stages.push(stage);
    }
    Ok(stages)
}

fn is_write_stage(stage: Option<&Obj>) -> bool {
    stage.is_some_and(|s| s.has("$out") || s.has("$merge"))
}

pub struct Page<'a> {
    pub limit: f64,
    pub offset: f64,
    pub sort: &'a [SortKey],
}

/// Command output before it becomes a grid.
struct Output {
    value: Option<Val>,
    row_count: Option<u64>,
}

impl Output {
    fn value(v: Val) -> Self {
        Self { value: Some(v), row_count: None }
    }

    fn with_count(v: Val, n: u64) -> Self {
        Self { value: Some(v), row_count: Some(n) }
    }
}

// ──────────────────────────────────────────────
// find / aggregate
// ──────────────────────────────────────────────

/// `normalizeHintField`.
fn normalize_hint(hint: &Val) -> Val {
    match hint {
        Val::Arr(fields) => Val::Obj(fields.iter().map(|f| (f.js_string(), num(1.0))).collect()),
        other => other.clone(),
    }
}

/// `makeFindCommand` + `CommandOperation.buildCommand` of the Node driver.
fn make_find_command(coll: &str, filter: Obj, options: &Obj) -> DriverResult<Obj> {
    let mut cmd = Obj::new().with("find", s(coll)).with("filter", Val::Obj(filter));
    if let Some(sort) = truthy_opt(options, "sort") {
        if let Some(sorted) = format_sort(sort).map_err(user_error)? {
            cmd.set("sort", Val::Obj(sorted));
        }
    }
    if let Some(p) = truthy_opt(options, "projection") {
        let projection = match p {
            Val::Arr(fields) if fields.is_empty() => Val::Obj(Obj::new().with("_id", num(1.0))),
            Val::Arr(fields) => Val::Obj(fields.iter().map(|f| (f.js_string(), num(1.0))).collect()),
            other => other.clone(),
        };
        cmd.set("projection", projection);
    }
    if let Some(h) = truthy_opt(options, "hint") {
        cmd.set("hint", normalize_hint(h));
    }
    if let Some(skip) = number_opt(options, "skip") {
        cmd.set("skip", num(skip));
    }
    let limit = number_opt(options, "limit");
    if let Some(l) = limit {
        if l < 0.0 {
            cmd.set("limit", num(-l));
            cmd.set("singleBatch", Val::Bool(true));
        } else {
            cmd.set("limit", num(l));
        }
    }
    if let Some(b) = number_opt(options, "batchSize") {
        if b < 0.0 {
            cmd.set("limit", num(-b));
        } else if Some(b) == limit {
            cmd.set("batchSize", num(b + 1.0));
        } else {
            cmd.set("batchSize", num(b));
        }
    }
    if let Some(Val::Bool(b)) = options.get("singleBatch") {
        cmd.set("singleBatch", Val::Bool(*b));
    }
    if let Some(c) = options.get("comment") {
        cmd.set("comment", c.clone());
    }
    for key in ["max", "min"] {
        if let Some(v) = truthy_opt(options, key) {
            cmd.set(key, v.clone());
        }
    }
    for key in ["returnKey", "showRecordId", "oplogReplay"] {
        if let Some(Val::Bool(b)) = options.get(key) {
            cmd.set(key, Val::Bool(*b));
        }
    }
    if let Some(Val::Bool(t)) = options.get("timeout") {
        cmd.set("noCursorTimeout", Val::Bool(!t));
    } else if let Some(Val::Bool(b)) = options.get("noCursorTimeout") {
        cmd.set("noCursorTimeout", Val::Bool(*b));
    }
    for key in ["allowPartialResults", "allowDiskUse"] {
        if let Some(Val::Bool(b)) = options.get(key) {
            cmd.set(key, Val::Bool(*b));
        }
    }
    if let Some(l) = truthy_opt(options, "let") {
        cmd.set("let", l.clone());
    }
    apply_common(&mut cmd, options, true);
    Ok(cmd)
}

/// `AggregateOperation.buildCommandDocument` + `CommandOperation.buildCommand`.
fn make_aggregate_command(target: Val, pipeline: Vec<Obj>, options: &Obj) -> Obj {
    let has_write_stage = is_write_stage(pipeline.last());
    let mut cmd = Obj::new().with("aggregate", target).with("pipeline", arr_of_objs(pipeline));
    if let Some(Val::Bool(true)) = options.get("bypassDocumentValidation") {
        cmd.set("bypassDocumentValidation", Val::Bool(true));
    }
    if let Some(Val::Bool(b)) = options.get("allowDiskUse") {
        cmd.set("allowDiskUse", Val::Bool(*b));
    }
    for key in ["hint", "let"] {
        if let Some(v) = truthy_opt(options, key) {
            cmd.set(key, v.clone());
        }
    }
    if let Some(c) = options.get("comment") {
        cmd.set("comment", c.clone());
    }
    let mut cursor = match truthy_opt(options, "cursor") {
        Some(Val::Obj(c)) => c.clone(),
        _ => Obj::new(),
    };
    if let Some(b) = truthy_opt(options, "batchSize").filter(|_| !has_write_stage) {
        cursor.set("batchSize", b.clone());
    }
    cmd.set("cursor", Val::Obj(cursor));
    apply_common(&mut cmd, options, true);
    cmd
}

/// `collection.countDocuments(filter, options)`.
async fn count_documents(db: &Database, coll: &str, filter: Obj, options: &Obj) -> DriverResult<Val> {
    let mut pipeline = vec![Obj::new().with("$match", Val::Obj(filter))];
    if let Some(skip) = number_opt(options, "skip") {
        pipeline.push(Obj::new().with("$skip", num(skip)));
    }
    if let Some(limit) = number_opt(options, "limit") {
        pipeline.push(Obj::new().with("$limit", num(limit)));
    }
    pipeline.push(
        Obj::new().with("$group", Val::Obj(Obj::new().with("_id", num(1.0)).with("n", Val::Obj(Obj::new().with("$sum", num(1.0)))))),
    );
    let docs = cursor_docs(db, make_aggregate_command(s(coll), pipeline, options)).await?;
    Ok(docs.first().and_then(|d| d.present("n")).cloned().unwrap_or(num(0.0)))
}

/// `collection.estimatedDocumentCount(options)`: `n || 0`.
async fn estimated_document_count(db: &Database, coll: &str, options: &Obj) -> DriverResult<Val> {
    let mut cmd = Obj::new().with("count", s(coll));
    if let Some(ms) = number_opt(options, "maxTimeMS") {
        cmd.set("maxTimeMS", num(ms));
    }
    if let Some(c) = options.get("comment") {
        cmd.set("comment", c.clone());
    }
    let res = command(db, cmd).await?;
    Ok(res.get("n").filter(|n| n.truthy()).cloned().unwrap_or(num(0.0)))
}

fn count_options(spec: &CursorSpec, max_time_ms: f64) -> Obj {
    let mut o = Obj::new().with("maxTimeMS", num(max_time_ms));
    if let Some(skip) = spec.skip {
        o.set("skip", num(skip));
    }
    if let Some(limit) = spec.limit.filter(|l| *l != 0.0) {
        o.set("limit", num(limit.abs()));
    }
    o
}

async fn run_find(db: &Database, coll: &str, args: &[Val], chain: &[MongoCall], page: &Page<'_>) -> DriverResult<Output> {
    let filter = as_document(args.first(), "Le filtre de find()", Some(Obj::new()))?;
    let projection = match args.get(1) {
        None => None,
        v => Some(as_document(v, "La projection de find()", None)?),
    };
    let options = as_document(args.get(2), "Les options de find()", Some(Obj::new()))?;
    let spec = read_chain(chain, FIND_CHAIN, "find")?;
    let max_time_ms = spec.max_time_ms.unwrap_or(MONGO_MAX_TIME_MS);

    if spec.count {
        let value = count_documents(db, coll, filter, &count_options(&spec, max_time_ms)).await?;
        return Ok(Output::value(Val::Obj(Obj::new().with("count", value))));
    }

    let mut find_options = options;
    find_options.set("maxTimeMS", num(max_time_ms));
    if let Some(p) = spec.projection.or(projection) {
        find_options.set("projection", Val::Obj(p));
    }
    if let Some(h) = spec.hint {
        find_options.set("hint", h);
    }
    // The server validates the collation document (locale is required there).
    if let Some(c) = spec.collation {
        find_options.set("collation", Val::Obj(c));
    }
    if let Some(c) = spec.comment {
        find_options.set("comment", Val::Str(c));
    }
    if let Some(a) = spec.allow_disk_use {
        find_options.set("allowDiskUse", Val::Bool(a));
    }
    // The grid sort replaces the user's .sort(), exactly like the SQL wrapper does.
    if !page.sort.is_empty() {
        find_options.set("sort", Val::Obj(sort_spec(page.sort)));
    } else if let Some(sort) = spec.sort {
        let formatted = format_sort(&Val::Obj(sort)).map_err(user_error)?;
        find_options.set("sort", formatted.map_or(Val::Null, Val::Obj));
    }

    if let Some(verbosity) = spec.explain {
        let cmd = make_find_command(coll, filter, &find_options)?;
        return Ok(Output::value(Val::Obj(command(db, explain_command(cmd, &verbosity)).await?)));
    }

    let Some((skip, limit)) = mongo_page(spec.limit, spec.skip, page.limit, page.offset) else {
        return Ok(Output::value(Val::Arr(vec![])));
    };
    find_options.set("skip", num(skip));
    find_options.set("limit", num(limit));
    let docs = cursor_docs(db, make_find_command(coll, filter, &find_options)?).await?;
    Ok(Output::value(arr_of_objs(docs)))
}

async fn run_aggregate(db: &Database, target: Val, args: &[Val], chain: &[MongoCall], page: &Page<'_>) -> DriverResult<Output> {
    let pipeline = as_pipeline(args)?;
    let options = if matches!(args.first(), Some(Val::Arr(_))) {
        as_document(args.get(1), "Les options de aggregate()", Some(Obj::new()))?
    } else {
        Obj::new()
    };
    let spec = read_chain(chain, AGGREGATE_CHAIN, "aggregate")?;
    let mut stages = pipeline;
    stages.extend(chain_stages(chain)?);
    let mut opts = options.clone();
    let max_time = spec.max_time_ms.map(num).or_else(|| options.present("maxTimeMS").cloned()).unwrap_or(num(MONGO_MAX_TIME_MS));
    opts.set("maxTimeMS", max_time);
    if let Some(a) = spec.allow_disk_use {
        opts.set("allowDiskUse", Val::Bool(a));
    }
    if let Some(c) = spec.comment {
        opts.set("comment", Val::Str(c));
    }

    if let Some(verbosity) = spec.explain {
        let cmd = make_aggregate_command(target, stages, &opts);
        return Ok(Output::value(Val::Obj(command(db, explain_command(cmd, &verbosity)).await?)));
    }
    // $out / $merge must stay the last stage: run the pipeline untouched.
    if is_write_stage(stages.last()) {
        cursor_docs(db, make_aggregate_command(target, stages, &opts)).await?;
        return Ok(Output::with_count(Val::Obj(Obj::new().with("acknowledged", Val::Bool(true))), 0));
    }
    if spec.count {
        stages.push(Obj::new().with("$count", s("count")));
    }
    if !page.sort.is_empty() {
        stages.push(Obj::new().with("$sort", Val::Obj(sort_spec(page.sort))));
    }
    if page.offset > 0.0 {
        stages.push(Obj::new().with("$skip", num(page.offset)));
    }
    stages.push(Obj::new().with("$limit", num(page.limit)));
    let docs = cursor_docs(db, make_aggregate_command(target, stages, &opts)).await?;
    Ok(Output::value(arr_of_objs(docs)))
}

// ──────────────────────────────────────────────
// Writes
// ──────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum WriteKind {
    Insert,
    Update,
    Delete,
}

/// `InsertOperation` / `UpdateOperation` / `DeleteOperation` command documents.
fn write_command(kind: WriteKind, coll: &str, items: Vec<Val>, options: &Obj, ordered: Val) -> Obj {
    let (name, field) = match kind {
        WriteKind::Insert => ("insert", "documents"),
        WriteKind::Update => ("update", "updates"),
        WriteKind::Delete => ("delete", "deletes"),
    };
    let mut cmd = Obj::new().with(name, s(coll)).with(field, Val::Arr(items)).with("ordered", ordered);
    if kind != WriteKind::Delete {
        if let Some(Val::Bool(b)) = options.get("bypassDocumentValidation") {
            cmd.set("bypassDocumentValidation", Val::Bool(*b));
        }
    }
    if kind != WriteKind::Insert {
        if let Some(l) = truthy_opt(options, "let") {
            cmd.set("let", l.clone());
        }
    }
    if let Some(c) = options.get("comment") {
        cmd.set("comment", c.clone());
    }
    apply_common(&mut cmd, options, false);
    cmd
}

fn ordered_opt(options: &Obj) -> Val {
    options.present("ordered").cloned().unwrap_or(Val::Bool(true))
}

/// `hasAtomicOperators`: the first key starts with `$` (any stage of a pipeline).
fn has_atomic_operators(v: &Val) -> bool {
    match v {
        Val::Arr(items) => items.iter().any(has_atomic_operators),
        Val::Obj(o) => o.keys().next().is_some_and(|k| k.starts_with('$')),
        _ => false,
    }
}

/// `makeUpdateStatement`.
fn update_statement(filter: Option<Val>, update: Val, options: &Obj, multi: bool) -> DriverResult<Obj> {
    let mut op = Obj::new();
    if let Some(f) = filter {
        op.set("q", f);
    }
    op.set("u", update);
    if let Some(Val::Bool(b)) = options.get("upsert") {
        op.set("upsert", Val::Bool(*b));
    }
    if multi {
        op.set("multi", Val::Bool(true));
    }
    for key in ["hint", "arrayFilters", "collation"] {
        if let Some(v) = truthy_opt(options, key) {
            op.set(key, v.clone());
        }
    }
    if !multi {
        if let Some(sort) = options.present("sort") {
            if let Some(formatted) = format_sort(sort).map_err(user_error)? {
                op.set("sort", Val::Obj(formatted));
            }
        }
    }
    Ok(op)
}

/// `makeDeleteStatement`.
fn delete_statement(filter: Option<Val>, options: &Obj, limit: f64) -> Obj {
    let mut op = Obj::new();
    if let Some(f) = filter {
        op.set("q", f);
    }
    op.set("limit", num(limit));
    for key in ["collation", "hint"] {
        if let Some(v) = truthy_opt(options, key) {
            op.set(key, v.clone());
        }
    }
    op
}

/// Single-statement write (`insertOne`, `updateOne`…): the reply, errors raised.
async fn single_write(db: &Database, kind: WriteKind, coll: &str, item: Obj, options: &Obj) -> DriverResult<Obj> {
    let res = command(db, write_command(kind, coll, vec![Val::Obj(item)], options, ordered_opt(options))).await?;
    check_write_reply(&res)?;
    Ok(res)
}

/// The `UpdateResult` of updateOne/updateMany/replaceOne.
fn update_result(res: &Obj) -> Obj {
    let upserted = match res.get("upserted") {
        Some(Val::Arr(u)) => u.as_slice(),
        _ => &[],
    };
    let n = res.get("n").cloned().unwrap_or(Val::Null);
    Obj::new()
        .with("acknowledged", Val::Bool(true))
        .with("modifiedCount", res.present("nModified").cloned().unwrap_or_else(|| n.clone()))
        .with(
            "upsertedId",
            upserted.first().and_then(Val::as_obj).and_then(|u| u.get("_id")).cloned().unwrap_or(Val::Null),
        )
        .with("upsertedCount", num(upserted.len() as f64))
        .with("matchedCount", if upserted.is_empty() { n } else { num(0.0) })
}

async fn update_one_or_many(db: &Database, coll: &str, filter: Obj, update: Val, options: &Obj, multi: bool) -> DriverResult<Obj> {
    if !has_atomic_operators(&update) {
        return Err(user_error("Update document requires atomic operators"));
    }
    let statement = update_statement(Some(Val::Obj(filter)), update, options, multi)?;
    let res = single_write(db, WriteKind::Update, coll, statement, options).await?;
    Ok(update_result(&res))
}

async fn replace_one(db: &Database, coll: &str, filter: Obj, replacement: Obj, options: &Obj) -> DriverResult<Obj> {
    let replacement = Val::Obj(replacement);
    if has_atomic_operators(&replacement) {
        return Err(user_error("Replacement document must not contain atomic operators"));
    }
    let statement = update_statement(Some(Val::Obj(filter)), replacement, options, false)?;
    let res = single_write(db, WriteKind::Update, coll, statement, options).await?;
    Ok(update_result(&res))
}

async fn delete(db: &Database, coll: &str, filter: Obj, options: &Obj, limit: f64) -> DriverResult<Obj> {
    let statement = delete_statement(Some(Val::Obj(filter)), options, limit);
    let res = single_write(db, WriteKind::Delete, coll, statement, options).await?;
    Ok(Obj::new().with("acknowledged", Val::Bool(true)).with("deletedCount", res.get("n").cloned().unwrap_or(Val::Null)))
}

/// `document._id == null` → a fresh ObjectId (the driver's pkFactory).
fn with_id(mut doc: Obj) -> Obj {
    if doc.present("_id").is_none() {
        doc.set("_id", Val::ObjectId(ObjectId::new()));
    }
    doc
}

#[derive(Default)]
struct BulkResult {
    inserted: f64,
    matched: f64,
    modified: f64,
    deleted: f64,
    upserted: f64,
    inserted_ids: Vec<Val>,
}

fn bson_size(item: &Val) -> usize {
    match item {
        Val::Obj(o) => mongodb::bson::to_vec(&obj_to_doc(o)).map_or(0, |b| b.len()),
        _ => 0,
    }
}

/// `BulkOperationBase.execute`: ordered bulks run consecutive same-type
/// batches and stop at the first write error; unordered bulks run every
/// insert, then update, then delete batch.
async fn bulk_execute(db: &Database, coll: &str, ops: Vec<(WriteKind, Val)>, options: &Obj) -> DriverResult<BulkResult> {
    if ops.is_empty() {
        return Err(user_error("Invalid BulkOperation, Batch cannot be empty"));
    }
    let ordered = !matches!(options.get("ordered"), Some(Val::Bool(false)));
    let mut result = BulkResult::default();
    for (kind, item) in &ops {
        if *kind == WriteKind::Insert {
            if let Some(id) = item.as_obj().and_then(|d| d.get("_id")) {
                result.inserted_ids.push(id.clone());
            }
        }
    }

    // Batches as (kind, items).
    let mut batches: Vec<(WriteKind, Vec<Val>)> = Vec::new();
    let max_key_size = (MAX_WRITE_BATCH_SIZE - 1).to_string().len() + 2;
    let mut current: [(Vec<Val>, usize); 3] = Default::default();
    let mut current_kind: Option<WriteKind> = None;
    let slot = |k: WriteKind| match k {
        WriteKind::Insert => 0,
        WriteKind::Update => 1,
        WriteKind::Delete => 2,
    };
    let kinds = [WriteKind::Insert, WriteKind::Update, WriteKind::Delete];
    for (kind, item) in ops {
        let size = bson_size(&item);
        if size >= MAX_BSON_OBJECT_SIZE {
            return Err(user_error(format!("Document is larger than the maximum size {MAX_BSON_OBJECT_SIZE}")));
        }
        let i = if ordered { 0 } else { slot(kind) };
        let (items, bytes) = &mut current[i];
        let full = items.len() + 1 >= MAX_WRITE_BATCH_SIZE
            || (!items.is_empty() && *bytes + max_key_size + size >= MAX_BSON_OBJECT_SIZE)
            || (ordered && current_kind.is_some_and(|k| k != kind));
        if full && !items.is_empty() {
            let k = if ordered { current_kind.unwrap_or(kind) } else { kind };
            batches.push((k, std::mem::take(items)));
            *bytes = 0;
        }
        items.push(item);
        *bytes += size + max_key_size;
        current_kind = Some(kind);
    }
    if ordered {
        if let (Some(k), items) = (current_kind, std::mem::take(&mut current[0].0)) {
            if !items.is_empty() {
                batches.push((k, items));
            }
        }
    } else {
        for k in kinds {
            let items = std::mem::take(&mut current[slot(k)].0);
            if !items.is_empty() {
                batches.push((k, items));
            }
        }
    }

    let mut write_errors: Vec<Obj> = Vec::new();
    let mut write_concern_error: Option<Obj> = None;
    for (kind, items) in batches {
        let res = command(db, write_command(kind, coll, items, options, Val::Bool(ordered))).await?;
        if res.get("code").is_some_and(Val::truthy) {
            return Err(server_error(&res));
        }
        let n = res.get("n").map_or(0.0, Val::js_number);
        match kind {
            WriteKind::Insert => result.inserted += n,
            WriteKind::Delete => result.deleted += n,
            WriteKind::Update => {
                let upserted = match res.get("upserted") {
                    Some(Val::Arr(u)) => u.len() as f64,
                    Some(v) if v.truthy() => 1.0,
                    _ => 0.0,
                };
                result.upserted += upserted;
                result.matched += n - upserted;
                result.modified += res.get("nModified").map_or(0.0, Val::js_number);
            }
        }
        if let Some(Val::Arr(errors)) = res.get("writeErrors") {
            write_errors.extend(errors.iter().filter_map(Val::as_obj).cloned());
        }
        if let Some(Val::Obj(wce)) = res.get("writeConcernError") {
            write_concern_error.get_or_insert_with(|| wce.clone());
        }
        if ordered && !write_errors.is_empty() {
            break;
        }
    }
    if let Some(first) = write_errors.first() {
        let message = first.get("errmsg").filter(|m| m.truthy()).map_or_else(|| "write operation failed".to_string(), Val::js_string);
        let e = DriverError::new(message);
        return Err(match first.present("code") {
            Some(code) => e.with_code(code.js_string()),
            None => e,
        });
    }
    if let Some(wce) = write_concern_error {
        return Err(server_error(&wce));
    }
    Ok(result)
}

/// `collection.insertMany(docs, options)`.
async fn insert_many(db: &Database, coll: &str, docs: Vec<Obj>, options: &Obj) -> DriverResult<Obj> {
    let ops = docs.into_iter().map(|d| (WriteKind::Insert, Val::Obj(with_id(d)))).collect();
    let res = bulk_execute(db, coll, ops, options).await?;
    Ok(Obj::new()
        .with("acknowledged", Val::Bool(true))
        .with("insertedCount", num(res.inserted))
        .with("insertedIds", Val::Arr(res.inserted_ids)))
}

/// `BulkOperationBase.raw`: one bulkWrite model → a batch operation.
fn bulk_model(op: &Obj) -> DriverResult<(WriteKind, Val)> {
    fn inner<'a>(op: &'a Obj, key: &str) -> DriverResult<&'a Obj> {
        match op.get(key) {
            Some(Val::Obj(o)) => {
                if o.has("q") {
                    Err(user_error("Raw operations are not allowed"))
                } else {
                    Ok(o)
                }
            }
            Some(other) => Err(user_error(format!("Cannot use 'in' operator to search for 'q' in {}", other.js_string()))),
            None => Err(user_error("Cannot use 'in' operator to search for 'q' in undefined")),
        }
    }
    if op.has("insertOne") {
        let document = match op.get("insertOne") {
            Some(Val::Obj(o)) => match o.get("document") {
                None | Some(Val::Null) => Val::Obj(o.clone()),
                Some(d) => d.clone(),
            },
            None | Some(Val::Null) => return Err(user_error("Cannot read properties of null (reading '_id')")),
            Some(other) => other.clone(),
        };
        return Ok((WriteKind::Insert, match document {
            Val::Obj(d) => Val::Obj(with_id(d)),
            other => other,
        }));
    }
    for (key, multi) in [("replaceOne", false), ("updateOne", false), ("updateMany", true)] {
        if !op.has(key) {
            continue;
        }
        let model = inner(op, key)?;
        let (field, replace) = if key == "replaceOne" { ("replacement", true) } else { ("update", false) };
        let u = model.get(field).cloned().unwrap_or(Val::Null);
        let statement = update_statement(model.get("filter").cloned(), u.clone(), model, multi)?;
        if replace && has_atomic_operators(&u) {
            return Err(user_error("Replacement document must not use atomic operators"));
        }
        if !replace && !has_atomic_operators(&u) {
            return Err(user_error("Update document requires atomic operators"));
        }
        return Ok((WriteKind::Update, Val::Obj(statement)));
    }
    for (key, limit) in [("deleteOne", 1.0), ("deleteMany", 0.0)] {
        if op.has(key) {
            let model = inner(op, key)?;
            return Ok((WriteKind::Delete, Val::Obj(delete_statement(model.get("filter").cloned(), model, limit))));
        }
    }
    Err(user_error("bulkWrite only supports insertOne, updateOne, updateMany, deleteOne, deleteMany"))
}

/// `findOneAndDelete/Replace/Update`: the `findAndModify` command.
async fn find_and_modify(db: &Database, coll: &str, filter: Obj, update: Option<Val>, options: &Obj) -> DriverResult<Option<Val>> {
    let mut cmd = Obj::new()
        .with("findAndModify", s(coll))
        .with("query", Val::Obj(filter))
        .with("remove", Val::Bool(update.is_none()))
        .with("new", Val::Bool(false))
        .with("upsert", Val::Bool(false));
    if let Some(sort) = options.present("sort") {
        if let Some(formatted) = format_sort(sort).map_err(user_error)? {
            cmd.set("sort", Val::Obj(formatted));
        }
    }
    if let Some(p) = truthy_opt(options, "projection") {
        cmd.set("fields", p.clone());
    }
    if let Some(ms) = truthy_opt(options, "maxTimeMS") {
        cmd.set("maxTimeMS", ms.clone());
    }
    if let Some(l) = truthy_opt(options, "let") {
        cmd.set("let", l.clone());
    }
    if let Some(c) = options.get("comment") {
        cmd.set("comment", c.clone());
    }
    if let Some(u) = update {
        let is_update = matches!(u, Val::Arr(_)) || has_atomic_operators(&u);
        cmd.set("update", u);
        cmd.set("new", Val::Bool(options.get("returnDocument").and_then(Val::as_str) == Some("after")));
        cmd.set("upsert", Val::Bool(matches!(options.get("upsert"), Some(Val::Bool(true)))));
        if let Some(Val::Bool(true)) = options.get("bypassDocumentValidation") {
            cmd.set("bypassDocumentValidation", Val::Bool(true));
        }
        if is_update {
            if let Some(af) = truthy_opt(options, "arrayFilters") {
                cmd.set("arrayFilters", af.clone());
            }
        }
    }
    if let Some(h) = truthy_opt(options, "hint") {
        cmd.set("hint", h.clone());
    }
    apply_common(&mut cmd, options, true);
    let res = command(db, cmd).await?;
    check_write_reply(&res)?;
    if options.get("includeResultMetadata").is_some_and(Val::truthy) {
        return Ok(Some(Val::Obj(res)));
    }
    Ok(res.present("value").cloned())
}

/// `writeOutput` of mongo.ts: rows affected by a write.
fn write_output(mut res: Obj) -> Output {
    let n = |k: &str| res.present(k).map(Val::js_number);
    let count = n("insertedCount")
        .or_else(|| (res.has("insertedId") && res.get("acknowledged") != Some(&Val::Bool(false))).then_some(1.0))
        .or_else(|| {
            (n("modifiedCount").is_some() || n("upsertedCount").is_some())
                .then(|| n("modifiedCount").unwrap_or(0.0) + n("upsertedCount").unwrap_or(0.0))
        })
        .or_else(|| n("deletedCount"))
        .unwrap_or(0.0);
    // insertMany() returns insertedIds as {index: id}: an array reads better in a grid.
    if let Some(Val::Obj(ids)) = res.get("insertedIds") {
        let values = ids.iter().map(|(_, v)| v.clone()).collect();
        res.set("insertedIds", Val::Arr(values));
    }
    Output::with_count(Val::Obj(res), to_count(count))
}

fn to_count(n: f64) -> u64 {
    if n.is_finite() && n > 0.0 {
        n as u64
    } else {
        0
    }
}

// ──────────────────────────────────────────────
// Indexes
// ──────────────────────────────────────────────

const VALID_INDEX_OPTIONS: &[&str] = &[
    "background", "unique", "name", "partialFilterExpression", "sparse", "hidden", "expireAfterSeconds",
    "storageEngine", "collation", "version", "weights", "default_language", "language_override",
    "textIndexVersion", "2dsphereIndexVersion", "bits", "min", "max", "bucketSize", "wildcardProjection",
];

/// `{ ...options, key }` resolved like `CreateIndexesOperation`: valid
/// options (`version` → `v`), then the name (`a_1_b_-1` by default) and key.
fn index_description(key: Obj, options: &Obj) -> Obj {
    let mut out = Obj::new();
    for (k, v) in options.iter() {
        if VALID_INDEX_OPTIONS.contains(&k.as_str()) {
            out.set(if k == "version" { "v" } else { k.as_str() }, v.clone());
        }
    }
    let name = options.present("name").cloned().unwrap_or_else(|| {
        let parts: Vec<String> = key
            .iter()
            .flat_map(|(k, v)| [k.clone(), if v.is_null() { String::new() } else { v.js_string() }])
            .collect();
        Val::Str(parts.join("_"))
    });
    out.set("name", name);
    out.set("key", Val::Obj(key));
    out
}

async fn create_indexes(db: &Database, coll: &str, indexes: Vec<Obj>, options: &Obj) -> DriverResult<Vec<Val>> {
    let names = indexes.iter().map(|i| i.get("name").filter(|n| n.truthy()).cloned().unwrap_or(s(""))).collect();
    let mut cmd = Obj::new().with("createIndexes", s(coll)).with("indexes", arr_of_objs(indexes));
    if let Some(q) = options.present("commitQuorum") {
        cmd.set("commitQuorum", q.clone());
    }
    apply_common(&mut cmd, options, false);
    command(db, cmd).await?;
    Ok(names)
}

fn list_indexes_command(coll: &str) -> Obj {
    Obj::new().with("listIndexes", s(coll)).with("cursor", Val::Obj(Obj::new()))
}

/// `db.listCollections(filter, options)`.
fn list_collections_command(filter: Obj, options: &Obj) -> Obj {
    let mut cursor = Obj::new();
    if let Some(b) = truthy_opt(options, "batchSize") {
        cursor.set("batchSize", b.clone());
    }
    let mut cmd = Obj::new()
        .with("listCollections", num(1.0))
        .with("filter", Val::Obj(filter))
        .with("cursor", Val::Obj(cursor))
        .with("nameOnly", Val::Bool(options.get("nameOnly").is_some_and(Val::truthy)))
        .with("authorizedCollections", Val::Bool(options.get("authorizedCollections").is_some_and(Val::truthy)));
    if let Some(c) = options.get("comment") {
        cmd.set("comment", c.clone());
    }
    cmd
}

fn name_only_options() -> Obj {
    Obj::new().with("nameOnly", Val::Bool(true)).with("authorizedCollections", Val::Bool(true))
}

async fn sorted_collection_names(db: &Database) -> DriverResult<Val> {
    let infos = cursor_docs(db, list_collections_command(Obj::new(), &name_only_options())).await?;
    let mut names: Vec<String> = infos.iter().map(|i| i.get("name").map_or_else(String::new, Val::js_string)).collect();
    sort_utf16(&mut names);
    Ok(Val::Arr(names.into_iter().map(|n| Val::Obj(Obj::new().with("name", Val::Str(n)))).collect()))
}

// ──────────────────────────────────────────────
// Collection and db calls
// ──────────────────────────────────────────────

fn only_read_chain(chain: &[MongoCall], message: impl FnOnce() -> String) -> DriverResult<()> {
    if chain.iter().any(|c| c.method != "toArray" && c.method != "pretty") {
        return Err(user_error(message()));
    }
    Ok(())
}

fn update_arg(v: Option<&Val>) -> DriverResult<Val> {
    match v {
        Some(Val::Arr(a)) => Ok(Val::Arr(a.clone())),
        other => Ok(Val::Obj(as_document(other, "La mise à jour", None)?)),
    }
}

fn found(doc: Option<Val>) -> Output {
    match doc {
        Some(d) => Output::with_count(Val::Arr(vec![d]), 1),
        None => Output::with_count(Val::Arr(vec![]), 0),
    }
}

async fn run_collection_call(
    client: &Client,
    db: &Database,
    coll: &str,
    call: &MongoCall,
    chain: &[MongoCall],
    page: &Page<'_>,
) -> DriverResult<Output> {
    let method = call.method.as_str();
    let args = call.args.as_slice();
    match method {
        "find" => return run_find(db, coll, args, chain, page).await,
        "aggregate" => return run_aggregate(db, s(coll), args, chain, page).await,
        _ => only_read_chain(chain, || format!("Aucune méthode ne peut être chaînée après {method}()."))?,
    }
    let opts = |i: usize| as_document(args.get(i), &format!("Les options de {method}()"), Some(Obj::new()));
    let filter_req = || as_document(args.first(), "Le filtre", None);

    match method {
        "findOne" => {
            let projection = match args.get(1) {
                None => None,
                v => Some(as_document(v, "La projection de findOne()", None)?),
            };
            let filter = as_document(args.first(), "Le filtre de findOne()", Some(Obj::new()))?;
            let mut options = opts(2)?;
            options.set("maxTimeMS", num(MONGO_MAX_TIME_MS));
            if let Some(p) = projection {
                options.set("projection", Val::Obj(p));
            }
            options.set("singleBatch", Val::Bool(true));
            options.set("limit", num(1.0));
            let docs = cursor_docs(db, make_find_command(coll, filter, &options)?).await?;
            Ok(Output::value(arr_of_objs(docs.into_iter().take(1).collect())))
        }
        "countDocuments" | "count" => {
            let filter = as_document(args.first(), "Le filtre", Some(Obj::new()))?;
            let mut options = Obj::new().with("maxTimeMS", num(MONGO_MAX_TIME_MS));
            for (k, v) in opts(1)?.into_entries() {
                options.set(k, v);
            }
            let count = count_documents(db, coll, filter, &options).await?;
            Ok(Output::value(Val::Obj(Obj::new().with("count", count))))
        }
        "estimatedDocumentCount" => {
            let count = estimated_document_count(db, coll, &opts(0)?).await?;
            Ok(Output::value(Val::Obj(Obj::new().with("count", count))))
        }
        "distinct" => {
            let Some(Val::Str(key)) = args.first() else {
                return Err(user_error("distinct() attend un nom de champ."));
            };
            let filter = as_document(args.get(1), "Le filtre", Some(Obj::new()))?;
            let mut options = Obj::new().with("maxTimeMS", num(MONGO_MAX_TIME_MS));
            for (k, v) in opts(2)?.into_entries() {
                options.set(k, v);
            }
            let mut cmd = Obj::new().with("distinct", s(coll)).with("key", s(key)).with("query", Val::Obj(filter));
            if let Some(c) = options.get("comment") {
                cmd.set("comment", c.clone());
            }
            if let Some(h) = options.present("hint") {
                cmd.set("hint", h.clone());
            }
            apply_common(&mut cmd, &options, true);
            let res = command(db, cmd).await?;
            let values = match res.get("values") {
                Some(Val::Arr(v)) => v.clone(),
                _ => vec![],
            };
            Ok(Output::value(Val::Arr(values.into_iter().map(|v| Val::Obj(Obj::new().with("value", v))).collect())))
        }
        "getIndexes" | "indexes" | "getIndexSpecs" => {
            Ok(Output::value(arr_of_objs(cursor_docs(db, list_indexes_command(coll)).await?)))
        }
        "stats" => {
            let stage = Obj::new().with(
                "$collStats",
                Val::Obj(Obj::new().with("storageStats", Val::Obj(Obj::new())).with("count", Val::Obj(Obj::new()))),
            );
            let cmd = make_aggregate_command(s(coll), vec![stage], &Obj::new());
            Ok(Output::value(arr_of_objs(cursor_docs(db, cmd).await?)))
        }

        "insertOne" => {
            let doc = with_id(as_document(args.first(), "Le document", None)?);
            let options = opts(1)?;
            let id = doc.get("_id").cloned().unwrap_or(Val::Null);
            single_write(db, WriteKind::Insert, coll, doc, &options).await?;
            Ok(write_output(Obj::new().with("acknowledged", Val::Bool(true)).with("insertedId", id)))
        }
        "insertMany" | "insert" => {
            let docs: Vec<Val> = match (method, args.first()) {
                (_, Some(Val::Arr(a))) => a.clone(),
                ("insert", other) => vec![other.cloned().unwrap_or(Val::Null)],
                _ => return Err(user_error("insertMany() attend un tableau de documents.")),
            };
            let mut objs = Vec::with_capacity(docs.len());
            for d in docs {
                match d {
                    Val::Obj(o) => objs.push(o),
                    _ if method == "insert" => {
                        return Err(user_error("insert() attend un document ou un tableau de documents."))
                    }
                    _ => return Err(user_error("insertMany() attend un tableau de documents.")),
                }
            }
            Ok(write_output(insert_many(db, coll, objs, &opts(1)?).await?))
        }
        "updateOne" | "updateMany" => {
            let filter = filter_req()?;
            let update = update_arg(args.get(1))?;
            let res = update_one_or_many(db, coll, filter, update, &opts(2)?, method == "updateMany").await?;
            Ok(write_output(res))
        }
        "update" => {
            // Legacy mongosh helper: update(filter, update, { multi, upsert }).
            let filter = filter_req()?;
            let update = as_document(args.get(1), "La mise à jour", None)?;
            let mut rest = opts(2)?;
            let multi = rest.remove("multi").is_some_and(|m| m.truthy());
            if !update.keys().any(|k| k.starts_with('$')) {
                return Ok(write_output(replace_one(db, coll, filter, update, &rest).await?));
            }
            Ok(write_output(update_one_or_many(db, coll, filter, Val::Obj(update), &rest, multi).await?))
        }
        "replaceOne" => {
            let filter = filter_req()?;
            let replacement = as_document(args.get(1), "Le document", None)?;
            Ok(write_output(replace_one(db, coll, filter, replacement, &opts(2)?).await?))
        }
        "deleteOne" | "deleteMany" => {
            let filter = filter_req()?;
            let limit = if method == "deleteOne" { 1.0 } else { 0.0 };
            Ok(write_output(delete(db, coll, filter, &opts(1)?, limit).await?))
        }
        "remove" => {
            let filter = filter_req()?;
            let just_one = match args.get(1) {
                Some(Val::Bool(true)) => true,
                Some(Val::Obj(o)) => matches!(o.get("justOne"), Some(Val::Bool(true))),
                _ => false,
            };
            Ok(write_output(delete(db, coll, filter, &Obj::new(), if just_one { 1.0 } else { 0.0 }).await?))
        }
        "findOneAndUpdate" => {
            let update = update_arg(args.get(1))?;
            let filter = filter_req()?;
            let options = opts(2)?;
            if !has_atomic_operators(&update) {
                return Err(user_error("Update document requires atomic operators"));
            }
            Ok(found(find_and_modify(db, coll, filter, Some(update), &options).await?))
        }
        "findOneAndReplace" => {
            let filter = filter_req()?;
            let replacement = Val::Obj(as_document(args.get(1), "Le document", None)?);
            let options = opts(2)?;
            if has_atomic_operators(&replacement) {
                return Err(user_error("Replacement document must not contain atomic operators"));
            }
            Ok(found(find_and_modify(db, coll, filter, Some(replacement), &options).await?))
        }
        "findOneAndDelete" => {
            let filter = filter_req()?;
            Ok(found(find_and_modify(db, coll, filter, None, &opts(1)?).await?))
        }
        "bulkWrite" => {
            let Some(Val::Arr(models)) = args.first() else {
                return Err(user_error("bulkWrite() attend un tableau d’opérations."));
            };
            if !models.iter().all(|m| matches!(m, Val::Obj(_))) {
                return Err(user_error("bulkWrite() attend un tableau d’opérations."));
            }
            let options = opts(1)?;
            let ops = models.iter().filter_map(Val::as_obj).map(bulk_model).collect::<DriverResult<Vec<_>>>()?;
            let r = bulk_execute(db, coll, ops, &options).await?;
            let value = Obj::new()
                .with("insertedCount", num(r.inserted))
                .with("matchedCount", num(r.matched))
                .with("modifiedCount", num(r.modified))
                .with("deletedCount", num(r.deleted))
                .with("upsertedCount", num(r.upserted));
            Ok(Output::with_count(Val::Obj(value), to_count(r.inserted + r.modified + r.deleted + r.upserted)))
        }

        "createIndex" => {
            let key = as_document(args.first(), "La clé d’index", None)?;
            let options = opts(1)?;
            let names = create_indexes(db, coll, vec![index_description(key, &options)], &options).await?;
            let name = names.into_iter().next().unwrap_or(Val::Null);
            Ok(Output::with_count(Val::Obj(Obj::new().with("createdIndex", name)), 0))
        }
        "createIndexes" => {
            // mongosh signature: createIndexes([keys…], options) — options apply to every index.
            let keys = match args.first() {
                Some(Val::Arr(a)) if a.iter().all(|k| matches!(k, Val::Obj(_))) => a.clone(),
                _ => return Err(user_error("createIndexes() attend un tableau de clés.")),
            };
            let common = opts(1)?;
            let specs = keys.into_iter().filter_map(|k| if let Val::Obj(k) = k { Some(index_description(k, &common)) } else { None }).collect();
            let names = create_indexes(db, coll, specs, &Obj::new()).await?;
            Ok(Output::with_count(Val::Obj(Obj::new().with("createdIndexes", Val::Arr(names))), 0))
        }
        "dropIndex" => {
            let index = match args.first() {
                Some(v @ (Val::Str(_) | Val::Obj(_))) => v.clone(),
                _ => return Err(user_error("dropIndex() attend un nom ou une clé d’index.")),
            };
            command(db, Obj::new().with("dropIndexes", s(coll)).with("index", index)).await?;
            Ok(Output::with_count(Val::Obj(Obj::new().with("ok", num(1.0))), 0))
        }
        "dropIndexes" => {
            // The Node driver swallows every error of dropIndexes().
            let _ = command(db, Obj::new().with("dropIndexes", s(coll)).with("index", s("*"))).await;
            Ok(Output::with_count(Val::Obj(Obj::new().with("ok", num(1.0))), 0))
        }
        "drop" => {
            let dropped = match command(db, Obj::new().with("drop", s(coll))).await {
                Ok(_) => true,
                Err(e) if e.code.as_deref() == Some("26") => false,
                Err(e) => return Err(e),
            };
            Ok(Output::with_count(Val::Obj(Obj::new().with("dropped", Val::Bool(dropped))), 0))
        }
        "renameCollection" => {
            let new_name = match args.first() {
                Some(Val::Str(n)) if !n.is_empty() => n.clone(),
                _ => return Err(user_error("renameCollection() attend le nouveau nom.")),
            };
            let db_name = db.name();
            let cmd = Obj::new()
                .with("renameCollection", Val::Str(format!("{db_name}.{coll}")))
                .with("to", Val::Str(format!("{db_name}.{new_name}")))
                .with("dropTarget", Val::Bool(matches!(args.get(1), Some(Val::Bool(true)))));
            command(&client.database("admin"), cmd).await?;
            Ok(Output::with_count(Val::Obj(Obj::new().with("ok", num(1.0))), 0))
        }
        _ => Err(user_error(format!("Méthode de collection non supportée : {method}()."))),
    }
}

/// Commands whose reply carries a cursor: show the documents, not the envelope.
fn unwrap_command_reply(reply: Obj) -> Val {
    if let Some(Val::Obj(cursor)) = reply.get("cursor") {
        if let Some(Val::Arr(batch)) = cursor.get("firstBatch") {
            return Val::Arr(batch.clone());
        }
    }
    Val::Obj(reply)
}

/// `createCollection` options that are never sent to the server.
const ILLEGAL_COMMAND_FIELDS: &[&str] = &[
    "w", "wtimeout", "timeoutMS", "j", "fsync", "autoIndexId", "pkFactory", "raw", "readPreference", "session",
    "readConcern", "writeConcern", "fieldsAsRaw", "useBigInt64", "promoteLongs", "promoteValues", "promoteBuffers",
    "bsonRegExp", "serializeFunctions", "ignoreUndefined", "enableUtf8Validation",
];

async fn create_collection(db: &Database, name: &str, options: &Obj) -> DriverResult<()> {
    let mut cmd = Obj::new().with("create", s(name));
    for (k, v) in options.iter() {
        if !v.is_null() && !ILLEGAL_COMMAND_FIELDS.contains(&k.as_str()) {
            cmd.set(k.clone(), v.clone());
        }
    }
    command(db, cmd).await.map(|_| ())
}

fn list_field(res: Obj, key: &str) -> Val {
    res.present(key).cloned().unwrap_or(Val::Arr(vec![]))
}

async fn run_db_call(client: &Client, db: &Database, call: &MongoCall, chain: &[MongoCall], page: &Page<'_>) -> DriverResult<Output> {
    let method = call.method.as_str();
    let args = call.args.as_slice();
    if method == "aggregate" {
        return run_aggregate(db, num(1.0), args, chain, page).await;
    }
    only_read_chain(chain, || format!("Aucune méthode ne peut être chaînée après db.{method}()."))?;
    let admin = || client.database("admin");
    match method {
        "getCollectionNames" => Ok(Output::value(sorted_collection_names(db).await?)),
        "getCollectionInfos" | "listCollections" => {
            let filter = as_document(args.first(), "Le filtre", Some(Obj::new()))?;
            let options = as_document(args.get(1), "Les options", Some(Obj::new()))?;
            Ok(Output::value(arr_of_objs(cursor_docs(db, list_collections_command(filter, &options)).await?)))
        }
        "createCollection" => {
            let name = match args.first() {
                Some(Val::Str(n)) if !n.is_empty() => n.clone(),
                _ => return Err(user_error("createCollection() attend un nom.")),
            };
            create_collection(db, &name, &as_document(args.get(1), "Les options", Some(Obj::new()))?).await?;
            Ok(Output::with_count(Val::Obj(Obj::new().with("ok", num(1.0))), 0))
        }
        "createView" => {
            let (Some(Val::Str(name)), Some(Val::Str(source))) = (args.first(), args.get(1)) else {
                return Err(user_error("createView() attend (nom, source, pipeline)."));
            };
            let pipeline = as_pipeline(&[args.get(2).cloned().unwrap_or(Val::Arr(vec![]))])?;
            let options = Obj::new().with("viewOn", s(source)).with("pipeline", arr_of_objs(pipeline));
            create_collection(db, name, &options).await?;
            Ok(Output::with_count(Val::Obj(Obj::new().with("ok", num(1.0))), 0))
        }
        "dropDatabase" => {
            command(db, Obj::new().with("dropDatabase", num(1.0))).await?;
            Ok(Output::with_count(Val::Obj(Obj::new().with("dropped", Val::Bool(true))), 0))
        }
        "runCommand" => {
            let cmd = as_document(args.first(), "La commande", None)?;
            Ok(Output::value(unwrap_command_reply(command(db, cmd).await?)))
        }
        "adminCommand" => {
            let cmd = as_document(args.first(), "La commande", None)?;
            Ok(Output::value(unwrap_command_reply(command(&admin(), cmd).await?)))
        }
        "stats" => Ok(Output::value(Val::Obj(command(db, Obj::new().with("dbStats", Val::Bool(true))).await?))),
        "serverStatus" => Ok(Output::value(Val::Obj(command(&admin(), Obj::new().with("serverStatus", num(1.0))).await?))),
        "version" => {
            let info = command(&admin(), Obj::new().with("buildinfo", num(1.0))).await?;
            Ok(Output::value(Val::Obj(Obj::new().with("version", info.get("version").cloned().unwrap_or(Val::Null)))))
        }
        "getName" => Ok(Output::value(Val::Obj(Obj::new().with("name", s(db.name()))))),
        "getUsers" => Ok(Output::value(list_field(command(db, Obj::new().with("usersInfo", num(1.0))).await?, "users"))),
        "getRoles" => Ok(Output::value(list_field(command(db, Obj::new().with("rolesInfo", num(1.0))).await?, "roles"))),
        "currentOp" => {
            let mut cmd = Obj::new().with("currentOp", num(1.0));
            for (k, v) in as_document(args.first(), "Le filtre", Some(Obj::new()))?.into_entries() {
                cmd.set(k, v);
            }
            Ok(Output::value(list_field(command(&admin(), cmd).await?, "inprog")))
        }
        _ => Err(user_error(format!("Méthode non supportée : db.{method}()."))),
    }
}

/// `executeMongo`: runs one parsed command and shapes its output as a grid.
pub async fn execute_mongo(client: &Client, database: &str, cmd: &MongoCommand, page: &Page<'_>) -> DriverResult<ExecutionResult> {
    let start = Instant::now();
    let output = match cmd {
        MongoCommand::Show(ShowTarget::Dbs) => {
            let cmd = Obj::new().with("listDatabases", num(1.0)).with("authorizedDatabases", Val::Bool(true));
            let res = command(&client.database("admin"), cmd).await?;
            let rows = match res.get("databases") {
                Some(Val::Arr(dbs)) => dbs
                    .iter()
                    .filter_map(Val::as_obj)
                    .map(|d| {
                        Val::Obj(
                            Obj::new()
                                .with("name", d.get("name").cloned().unwrap_or(Val::Null))
                                .with("sizeOnDisk", d.present("sizeOnDisk").cloned().unwrap_or(Val::Null))
                                .with("empty", d.present("empty").cloned().unwrap_or(Val::Null)),
                        )
                    })
                    .collect(),
                _ => vec![],
            };
            Output::value(Val::Arr(rows))
        }
        MongoCommand::Show(ShowTarget::Collections) => {
            Output::value(sorted_collection_names(&open_db(client, database)?).await?)
        }
        MongoCommand::Db { database: db_name, call, chain } => {
            let db = open_db(client, db_name.as_deref().unwrap_or(database))?;
            run_db_call(client, &db, call, chain, page).await?
        }
        MongoCommand::Collection { database: db_name, collection, call, chain } => {
            let db = open_db(client, db_name.as_deref().unwrap_or(database))?;
            run_collection_call(client, &db, collection, call, chain, page).await?
        }
    };
    let (columns, rows) = to_tabular(output.value);
    let row_count = output.row_count.unwrap_or(rows.len() as u64);
    Ok(ExecutionResult {
        columns,
        rows,
        row_count,
        duration_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
        total: None,
    })
}

/// `countMongo`: total number of results of a find()/aggregate() command
/// (grid pagination), `None` when the command is not a paginated read.
pub async fn count_mongo(client: &Client, database: &str, cmd: &MongoCommand) -> DriverResult<Option<f64>> {
    let MongoCommand::Collection { database: db_name, collection, call, chain } = cmd else {
        return Ok(None);
    };
    let db = open_db(client, db_name.as_deref().unwrap_or(database))?;
    let args = call.args.as_slice();
    match call.method.as_str() {
        "find" => {
            let filter = as_document(args.first(), "Le filtre", Some(Obj::new()))?;
            let spec = read_chain(chain, FIND_CHAIN, "find")?;
            if spec.count || spec.explain.is_some() {
                return Ok(None);
            }
            let n = if filter.is_empty() && spec.skip.is_none() && spec.limit.is_none_or(|l| l == 0.0) {
                estimated_document_count(&db, collection, &Obj::new().with("maxTimeMS", num(MONGO_MAX_TIME_MS))).await?
            } else {
                count_documents(&db, collection, filter, &count_options(&spec, MONGO_MAX_TIME_MS)).await?
            };
            Ok(Some(n.js_number()))
        }
        "aggregate" => {
            let mut stages = as_pipeline(args)?;
            stages.extend(chain_stages(chain)?);
            if is_write_stage(stages.last()) {
                return Ok(None);
            }
            let spec = read_chain(chain, AGGREGATE_CHAIN, "aggregate")?;
            if spec.explain.is_some() || spec.count {
                return Ok(None);
            }
            stages.push(Obj::new().with("$count", s("n")));
            let options = Obj::new().with("maxTimeMS", num(MONGO_MAX_TIME_MS));
            let docs = cursor_docs(&db, make_aggregate_command(s(collection), stages, &options)).await?;
            Ok(Some(docs.first().and_then(|d| d.present("n")).map_or(0.0, Val::js_number)))
        }
        _ => Ok(None),
    }
}

// ──────────────────────────────────────────────
// Introspection
// ──────────────────────────────────────────────

/// Round-trip + authorization check on the target database.
pub async fn ping_mongo(client: &Client, database: &str) -> DriverResult<()> {
    let db = open_db(client, database)?;
    let ping = command(&db, Obj::new().with("ping", num(1.0)));
    match tokio::time::timeout(Duration::from_millis(MONGO_PING_TIMEOUT_MS), ping).await {
        Ok(res) => {
            res?;
        }
        Err(_) => return Err(user_error(format!("Timed out after {MONGO_PING_TIMEOUT_MS}ms"))),
    }
    // `ping` needs no privilege at all: list one collection name so that a user
    // without any right on this database fails the test instead of the first query.
    let options = name_only_options().with("batchSize", num(1.0));
    let mut cursor = db.run_cursor_command(obj_to_doc(&list_collections_command(Obj::new(), &options))).await.map_err(map_error)?;
    cursor.try_next().await.map_err(map_error)?;
    Ok(())
}

/// Schema browser view of a database: collections are tables whose columns
/// are inferred from a sample of documents (MongoDB has no declared schema).
pub async fn mongo_schema(client: &Client, database: &str) -> DriverResult<DbSchema> {
    let db = open_db(client, database)?;
    let options = Obj::new().with("authorizedCollections", Val::Bool(true));
    let mut infos: Vec<Obj> = cursor_docs(&db, list_collections_command(Obj::new(), &options))
        .await?
        .into_iter()
        .filter(|i| !i.get("name").map_or_else(String::new, Val::js_string).starts_with("system."))
        .collect();
    let name_of = |i: &Obj| i.get("name").map_or_else(String::new, Val::js_string);
    infos.sort_by(|a, b| locale_compare(&name_of(a), &name_of(b)));
    if infos.len() > SCHEMA_MAX_COLLECTIONS {
        log::warn!(
            "MongoDB collection list truncated (database {database}, total {}, kept {SCHEMA_MAX_COLLECTIONS})",
            infos.len()
        );
        infos.truncate(SCHEMA_MAX_COLLECTIONS);
    }

    let db = &db;
    let tables = stream::iter(infos)
        .map(|info| async move {
            let name = name_of(&info);
            let is_view = info.get("type").and_then(Val::as_str) == Some("view");
            let find = Obj::new()
                .with("find", s(&name))
                .with("filter", Val::Obj(Obj::new()))
                .with("limit", num(SCHEMA_SAMPLE_SIZE))
                .with("maxTimeMS", num(5_000.0));
            let (docs, indexes) = futures_util::join!(
                async { cursor_docs(db, find).await.unwrap_or_default() },
                async {
                    if is_view {
                        vec![]
                    } else {
                        cursor_docs(db, list_indexes_command(&name)).await.unwrap_or_default()
                    }
                }
            );
            SchemaItem {
                kind: if is_view { SchemaItemType::View } else { SchemaItemType::Table },
                comment: String::new(),
                columns: infer_fields(&docs, !is_view),
                indexes: indexes
                    .iter()
                    .filter(|ix| ix.get("name").and_then(Val::as_str) != Some("_id_"))
                    .map(|ix| SchemaIndex {
                        name: ix.get("name").map_or_else(|| "undefined".into(), Val::js_string),
                        columns: ix.get("key").and_then(Val::as_obj).map_or_else(Vec::new, |k| k.keys().cloned().collect()),
                        unique: Value::Bool(matches!(ix.get("unique"), Some(Val::Bool(true)))),
                    })
                    .collect(),
                foreign_keys: vec![],
                schema: None,
                name,
            }
        })
        .buffered(8)
        .collect::<Vec<_>>()
        .await;
    Ok(DbSchema { tables, functions: vec![] })
}

pub async fn list_mongo_databases(client: &Client) -> DriverResult<Vec<String>> {
    let cmd = Obj::new()
        .with("listDatabases", num(1.0))
        .with("nameOnly", Val::Bool(true))
        .with("authorizedDatabases", Val::Bool(true));
    let res = command(&client.database("admin"), cmd).await?;
    let mut names: Vec<String> = match res.get("databases") {
        Some(Val::Arr(dbs)) => {
            dbs.iter().filter_map(Val::as_obj).map(|d| d.get("name").map_or_else(String::new, Val::js_string)).collect()
        }
        _ => vec![],
    };
    sort_utf16(&mut names);
    Ok(names)
}

pub async fn mongo_stats(client: &Client, database: &str) -> DriverResult<Value> {
    let db = open_db(client, database)?;
    let admin = client.database("admin");
    let (info, stats) = futures_util::join!(
        command(&admin, Obj::new().with("buildinfo", num(1.0))),
        command(&db, Obj::new().with("dbStats", Val::Bool(true)))
    );
    // totalSize exists since MongoDB 4.4; older servers only report its two halves.
    let size = match stats.ok() {
        Some(st) => match st.present("totalSize") {
            Some(total) => total.js_number(),
            None => {
                st.present("storageSize").map_or(0.0, Val::js_number) + st.present("indexSize").map_or(0.0, Val::js_number)
            }
        },
        None => 0.0,
    };
    let size_bytes = (size > 0.0).then_some(size);
    let version = info.ok().and_then(|i| i.get("version").filter(|v| v.truthy()).map(|v| format!("MongoDB {}", v.js_string())));
    Ok(json!({
        "version": version,
        "encoding": "UTF-8",
        "timezone": "UTC",
        "sizeBytes": size_bytes.map_or(Value::Null, js_num),
        "sizePretty": size_bytes.map(format_bytes),
    }))
}

pub async fn count_mongo_collection(client: &Client, database: &str, collection: &str) -> DriverResult<f64> {
    let db = open_db(client, database)?;
    let n = estimated_document_count(&db, collection, &Obj::new().with("maxTimeMS", num(MONGO_MAX_TIME_MS))).await?;
    Ok(n.js_number())
}

fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// Recreates a collection (options, indexes and optionally its documents) as a mongosh script.
pub async fn dump_mongo_collection(client: &Client, database: &str, name: &str, include_data: bool) -> DriverResult<String> {
    dump_collection(client, database, name, include_data, DUMP_MAX_DOCS).await
}

async fn dump_collection(client: &Client, database: &str, name: &str, include_data: bool, max_docs: usize) -> DriverResult<String> {
    let db = open_db(client, database)?;
    let infos = cursor_docs(&db, list_collections_command(Obj::new().with("name", s(name)), &Obj::new())).await?;
    let Some(info) = infos.into_iter().next() else {
        return Err(user_error(format!("Collection introuvable : {name}")));
    };
    let quoted = json_string(name);
    let reference = format!("db.getCollection({quoted})");
    // The name is JSON-quoted even in the comment: a newline in it must not escape the comment.
    let mut parts = vec![format!("// Collection: {quoted}")];

    let options = match info.get("options") {
        Some(Val::Obj(o)) => o.clone(),
        _ => Obj::new(),
    };
    if info.get("type").and_then(Val::as_str) == Some("view") {
        let view_on = options.present("viewOn").cloned().unwrap_or(s(""));
        let pipeline = options.present("pipeline").cloned().unwrap_or(Val::Arr(vec![]));
        parts.push(format!("db.createView({quoted}, {}, {});", view_on.json_text(), to_shell_literal(&pipeline)));
        return Ok(parts.join("\n"));
    }
    let opts = if options.is_empty() { String::new() } else { format!(", {}", to_shell_literal(&Val::Obj(options))) };
    parts.push(format!("db.createCollection({quoted}{opts});"));

    for ix in cursor_docs(&db, list_indexes_command(name)).await? {
        if ix.get("name").and_then(Val::as_str) == Some("_id_") {
            continue;
        }
        let key = ix.get("key").cloned().unwrap_or(Val::Null);
        let rest: Obj = ix.into_entries().into_iter().filter(|(k, _)| !matches!(k.as_str(), "key" | "v" | "ns")).collect();
        parts.push(format!("{reference}.createIndex({}, {});", to_shell_literal(&key), to_shell_literal(&Val::Obj(rest))));
    }

    if include_data {
        let find = Obj::new()
            .with("find", s(name))
            .with("filter", Val::Obj(Obj::new()))
            .with("limit", num((max_docs + 1) as f64));
        let mut cursor = db.run_cursor_command(obj_to_doc(&find)).await.map_err(map_error)?;
        let mut batch: Vec<String> = Vec::new();
        let mut count = 0usize;
        let mut truncated = false;
        let flush = |batch: &mut Vec<String>, parts: &mut Vec<String>| {
            if !batch.is_empty() {
                parts.push(format!("{reference}.insertMany([\n  {}\n]);", batch.join(",\n  ")));
            }
            batch.clear();
        };
        while let Some(doc) = cursor.try_next().await.map_err(map_error)? {
            if count == max_docs {
                truncated = true;
                break;
            }
            batch.push(to_shell_literal(&Val::Obj(doc_to_obj(doc))));
            count += 1;
            if batch.len() == 1000 {
                flush(&mut batch, &mut parts);
            }
        }
        flush(&mut batch, &mut parts);
        if truncated {
            parts.push(format!("// data truncated at {max_docs} documents"));
        }
    }
    Ok(parts.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(pairs: &[(&str, Val)]) -> Obj {
        pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    #[test]
    fn database_name_defaults_to_test() {
        assert_eq!(mongo_database_name(None), "test");
        assert_eq!(mongo_database_name(Some("  ")), "test");
        assert_eq!(mongo_database_name(Some(" shop ")), "shop");
    }

    #[test]
    fn find_command_follows_the_node_driver() {
        let options = obj(&[
            ("limit", num(-5.0)),
            ("batchSize", num(3.0)),
            ("sort", s("a")),
            ("projection", Val::Arr(vec![s("a"), s("b")])),
            ("hint", Val::Arr(vec![s("a")])),
            ("maxTimeMS", num(100.0)),
            ("collation", Val::Obj(obj(&[("locale", s("fr"))]))),
        ]);
        let cmd = make_find_command("c", Obj::new(), &options).unwrap();
        let keys: Vec<&str> = cmd.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["find", "filter", "sort", "projection", "hint", "limit", "singleBatch", "batchSize", "collation", "maxTimeMS"]
        );
        assert_eq!(cmd.get("limit"), Some(&num(5.0)));
        assert_eq!(cmd.get("sort"), Some(&Val::Obj(obj(&[("a", num(1.0))]))));
        assert_eq!(cmd.get("projection"), Some(&Val::Obj(obj(&[("a", num(1.0)), ("b", num(1.0))]))));

        let same = make_find_command("c", Obj::new(), &obj(&[("limit", num(2.0)), ("batchSize", num(2.0))])).unwrap();
        assert_eq!(same.get("batchSize"), Some(&num(3.0)));
        let neg = make_find_command("c", Obj::new(), &obj(&[("batchSize", num(-4.0))])).unwrap();
        assert_eq!(neg.get("limit"), Some(&num(4.0)));
        assert!(make_find_command("c", Obj::new(), &obj(&[("sort", Val::Obj(obj(&[("a", s("up"))])))])).is_err());
    }

    #[test]
    fn aggregate_command_follows_the_node_driver() {
        let options = obj(&[("batchSize", num(10.0)), ("allowDiskUse", Val::Bool(true)), ("comment", s("x"))]);
        let cmd = make_aggregate_command(s("c"), vec![obj(&[("$match", Val::Obj(Obj::new()))])], &options);
        assert_eq!(cmd.get("cursor"), Some(&Val::Obj(obj(&[("batchSize", num(10.0))]))));
        assert_eq!(cmd.get("allowDiskUse"), Some(&Val::Bool(true)));
        let out = make_aggregate_command(s("c"), vec![obj(&[("$out", s("o"))])], &options);
        assert_eq!(out.get("cursor"), Some(&Val::Obj(Obj::new())));
    }

    #[test]
    fn chains_are_read_and_validated() {
        let call = |m: &str, args: Vec<Val>| MongoCall { method: m.into(), args };
        let spec = read_chain(
            &[call("sort", vec![Val::Obj(obj(&[("a", num(-1.0))]))]), call("limit", vec![num(5.0)]), call("explain", vec![])],
            FIND_CHAIN,
            "find",
        )
        .unwrap();
        assert_eq!(spec.limit, Some(5.0));
        assert_eq!(spec.explain.as_deref(), Some("queryPlanner"));
        assert_eq!(
            read_chain(&[call("match", vec![])], FIND_CHAIN, "find").err().unwrap().message,
            "Méthode .match() non supportée après find()."
        );
        assert_eq!(
            read_chain(&[call("limit", vec![num(1.5)])], FIND_CHAIN, "find").err().unwrap().message,
            "limit() attend un entier."
        );
        assert_eq!(
            read_chain(&[call("sort", vec![])], FIND_CHAIN, "find").err().unwrap().message,
            "sort() attendu."
        );
        assert_eq!(
            read_chain(&[call("sort", vec![num(1.0)])], FIND_CHAIN, "find").err().unwrap().message,
            "sort() doit être un objet { … }."
        );
        let stages = chain_stages(&[call("match", vec![Val::Obj(Obj::new())]), call("toArray", vec![]), call("limit", vec![num(2.0)])]).unwrap();
        assert_eq!(stages.len(), 2);
        assert!(stages[1].has("$limit"));
    }

    #[test]
    fn write_output_counts_affected_rows() {
        let ids = obj(&[("0", num(1.0)), ("1", num(2.0))]);
        let out = write_output(obj(&[("acknowledged", Val::Bool(true)), ("insertedCount", num(2.0)), ("insertedIds", Val::Obj(ids))]));
        assert_eq!(out.row_count, Some(2));
        assert_eq!(out.value.unwrap().as_obj().unwrap().get("insertedIds"), Some(&Val::Arr(vec![num(1.0), num(2.0)])));
        assert_eq!(write_output(obj(&[("acknowledged", Val::Bool(true)), ("insertedId", num(1.0))])).row_count, Some(1));
        assert_eq!(write_output(obj(&[("modifiedCount", num(2.0)), ("upsertedCount", num(1.0))])).row_count, Some(3));
        assert_eq!(write_output(obj(&[("deletedCount", num(4.0))])).row_count, Some(4));
        assert_eq!(write_output(obj(&[("ok", num(1.0))])).row_count, Some(0));
    }

    #[test]
    fn update_results_and_statements() {
        let res = update_result(&obj(&[("n", num(1.0)), ("nModified", num(0.0)), ("upserted", Val::Arr(vec![Val::Obj(obj(&[("index", num(0.0)), ("_id", num(7.0))]))]))]));
        assert_eq!(res.get("upsertedId"), Some(&num(7.0)));
        assert_eq!(res.get("matchedCount"), Some(&num(0.0)));
        assert_eq!(res.get("upsertedCount"), Some(&num(1.0)));
        let st = update_statement(Some(Val::Obj(Obj::new())), Val::Obj(Obj::new()), &obj(&[("upsert", Val::Bool(true)), ("sort", s("a"))]), true).unwrap();
        assert_eq!(st.keys().map(String::as_str).collect::<Vec<_>>(), ["q", "u", "upsert", "multi"]);
        assert!(has_atomic_operators(&Val::Arr(vec![Val::Obj(obj(&[("$set", Val::Obj(Obj::new()))]))])));
        assert!(!has_atomic_operators(&Val::Obj(obj(&[("a", num(1.0)), ("$set", num(1.0))]))));
    }

    #[test]
    fn bulk_models_are_validated_like_the_driver() {
        let model = |k: &str, v: Val| obj(&[(k, v)]);
        let (kind, doc) = bulk_model(&model("insertOne", Val::Obj(obj(&[("document", Val::Obj(obj(&[("a", num(1.0))])))])))).unwrap();
        assert_eq!(kind, WriteKind::Insert);
        assert!(doc.as_obj().unwrap().has("_id"));
        let (_, bare) = bulk_model(&model("insertOne", Val::Obj(obj(&[("a", num(1.0))])))).unwrap();
        assert!(bare.as_obj().unwrap().has("a"));
        let err = |m: Obj| bulk_model(&m).err().unwrap().message;
        assert_eq!(err(model("updateOne", Val::Obj(obj(&[("q", Val::Obj(Obj::new()))])))), "Raw operations are not allowed");
        assert_eq!(
            err(model("updateOne", Val::Obj(obj(&[("filter", Val::Obj(Obj::new())), ("update", Val::Obj(obj(&[("a", num(1.0))])))])))),
            "Update document requires atomic operators"
        );
        assert_eq!(
            err(model("replaceOne", Val::Obj(obj(&[("filter", Val::Obj(Obj::new())), ("replacement", Val::Obj(obj(&[("$set", num(1.0))])))])))),
            "Replacement document must not use atomic operators"
        );
        assert_eq!(err(model("nope", num(1.0))), "bulkWrite only supports insertOne, updateOne, updateMany, deleteOne, deleteMany");
        let (kind, del) = bulk_model(&model("deleteMany", Val::Obj(obj(&[("filter", Val::Obj(Obj::new()))])))).unwrap();
        assert_eq!(kind, WriteKind::Delete);
        assert_eq!(del.as_obj().unwrap().get("limit"), Some(&num(0.0)));
    }

    #[test]
    fn index_descriptions_get_a_default_name() {
        let key = obj(&[("a", num(1.0)), ("b", num(-1.0)), ("t", s("text"))]);
        let d = index_description(key, &obj(&[("unique", Val::Bool(true)), ("version", num(2.0)), ("bogus", num(1.0))]));
        assert_eq!(d.keys().map(String::as_str).collect::<Vec<_>>(), ["unique", "v", "name", "key"]);
        assert_eq!(d.get("name"), Some(&s("a_1_b_-1_t_text")));
        let named = index_description(obj(&[("a", num(1.0))]), &obj(&[("name", s("ix"))]));
        assert_eq!(named.get("name"), Some(&s("ix")));
    }
}
