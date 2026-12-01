//! Replies → grid (`lib/redis.ts`): the JS values @redis/client hands over,
//! and how they become rows and columns.

use std::cmp::Ordering;

use dblumi_driver::value::{js_num, js_number_string, js_string};
use dblumi_driver::{QueryColumn, Row, SortDirection, SortKey};
use serde_json::{Map, Value};

use crate::classify::{redis_command_name, upper};
use crate::collate::locale_compare;

/// A reply as the Node client decoded it (RESP2: strings, numbers, null and
/// arrays; RESP3 shapes are kept should a server or proxy answer in RESP3).
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Null,
    Bool(bool),
    Num(f64),
    /// RESP3 big number (a JS `bigint`).
    Big(String),
    Str(String),
    Arr(Vec<Reply>),
    /// RESP3 map (a JS `Map`).
    Map(Vec<(Reply, Reply)>),
    /// An error nested in an array (EXEC): an `ErrorReply` object, without
    /// enumerable properties.
    Error,
}

impl Reply {
    pub fn from_redis(v: redis::Value) -> Reply {
        use redis::Value as V;
        match v {
            V::Nil => Reply::Null,
            V::Int(i) => Reply::Num(i as f64),
            // Buffer → string: invalid UTF-8 becomes U+FFFD, like Node.
            V::BulkString(b) => Reply::Str(String::from_utf8_lossy(&b).into_owned()),
            V::Array(a) | V::Set(a) => Reply::Arr(a.into_iter().map(Reply::from_redis).collect()),
            V::SimpleString(s) => Reply::Str(s),
            V::Okay => Reply::Str("OK".into()),
            V::Map(m) => Reply::Map(m.into_iter().map(|(k, v)| (Reply::from_redis(k), Reply::from_redis(v))).collect()),
            V::Attribute { data, .. } => Reply::from_redis(*data),
            V::Double(d) => Reply::Num(d),
            V::Boolean(b) => Reply::Bool(b),
            V::VerbatimString { text, .. } => Reply::Str(text),
            V::BigNumber(n) => Reply::Big(n.to_string()),
            V::Push { data, .. } => Reply::Arr(data.into_iter().map(Reply::from_redis).collect()),
            V::ServerError(_) => Reply::Error,
            #[allow(unreachable_patterns)]
            _ => Reply::Null,
        }
    }

    pub fn as_array(&self) -> Option<&[Reply]> {
        match self {
            Reply::Arr(a) => Some(a),
            _ => None,
        }
    }

    /// JS `typeof reply === 'number'`.
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Reply::Num(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Reply::Str(s) => Some(s),
            _ => None,
        }
    }

    /// JS `String(reply)`.
    pub fn js_string(&self) -> String {
        match self {
            Reply::Null => "null".into(),
            Reply::Bool(b) => b.to_string(),
            Reply::Num(n) => js_number_string(*n),
            Reply::Big(s) | Reply::Str(s) => s.clone(),
            Reply::Arr(a) => a
                .iter()
                .map(|x| if matches!(x, Reply::Null) { String::new() } else { x.js_string() })
                .collect::<Vec<_>>()
                .join(","),
            Reply::Map(_) => "[object Map]".into(),
            Reply::Error => "Error".into(),
        }
    }
}

/// JS "array index" property keys, which objects list first, in numeric order.
fn is_array_index(k: &str) -> bool {
    if k == "0" {
        return true;
    }
    !k.is_empty()
        && !k.starts_with('0')
        && k.len() <= 10
        && k.bytes().all(|b| b.is_ascii_digit())
        && k.parse::<u64>().is_ok_and(|n| n < 4_294_967_295)
}

/// Builds a JS object: a key set twice keeps its first position, and integer
/// keys come first in ascending order (`Object.entries` / `JSON.stringify` order).
#[derive(Default)]
pub(crate) struct JsObject(Map<String, Value>);

impl JsObject {
    pub fn set(&mut self, key: impl Into<String>, value: Value) {
        self.0.insert(key.into(), value);
    }

    pub fn finish(self) -> Map<String, Value> {
        if !self.0.keys().any(|k| is_array_index(k)) {
            return self.0;
        }
        let (mut ints, rest): (Vec<_>, Vec<_>) = self.0.into_iter().partition(|(k, _)| is_array_index(k));
        ints.sort_by_key(|(k, _)| k.parse::<u64>().unwrap_or(0));
        ints.into_iter().chain(rest).collect()
    }
}

/// `cell`: a reply value as a grid cell.
pub fn cell(v: &Reply) -> Value {
    match v {
        Reply::Null => Value::Null,
        Reply::Bool(b) => Value::Bool(*b),
        Reply::Num(n) => js_num(*n),
        Reply::Big(s) | Reply::Str(s) => Value::String(s.clone()),
        Reply::Arr(a) => Value::Array(a.iter().map(cell).collect()),
        Reply::Map(m) => {
            let mut o = JsObject::default();
            for (k, x) in m {
                o.set(k.js_string(), cell(x));
            }
            Value::Object(o.finish())
        }
        Reply::Error => Value::Object(Map::new()),
    }
}

/// `flatPairs`: `[k1, v1, k2, v2]` as RESP2 sends it. RESP3 shapes (a map,
/// `[[k1, v1], …]`) are flattened too.
pub fn flat_pairs(reply: &Reply) -> Vec<Reply> {
    match reply {
        Reply::Map(m) => m.iter().flat_map(|(k, v)| [k.clone(), v.clone()]).collect(),
        Reply::Arr(a) => {
            let pairs = !a.is_empty() && a.iter().all(|x| matches!(x, Reply::Arr(p) if p.len() == 2));
            if pairs {
                a.iter().flat_map(|x| x.as_array().unwrap_or_default().to_vec()).collect()
            } else {
                a.clone()
            }
        }
        _ => vec![],
    }
}

fn pairs(reply: &Reply, a: &str, b: &str) -> Vec<Row> {
    let flat = flat_pairs(reply);
    flat.as_chunks::<2>().0.iter()
        .map(|p| {
            let mut row = JsObject::default();
            row.set(a, cell(&p[0]));
            row.set(b, cell(&p[1]));
            row.finish()
        })
        .collect()
}

/// `# Server\r\nredis_version:7.2.4\r\n…` → one row per field.
fn parse_info(text: &str) -> Vec<Row> {
    let mut section = String::new();
    let mut rows = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(rest) = line.strip_prefix('#') {
            section = crate::command::js_trim(rest).to_string();
        } else if let Some((key, value)) = line.split_once(':') {
            let mut row = JsObject::default();
            row.set("section", Value::String(section.clone()));
            row.set("key", Value::String(key.into()));
            row.set("value", Value::String(value.into()));
            rows.push(row.finish());
        }
    }
    rows
}

/// Lines of an INFO text as JS sees them with the `m` flag (`^`/`$` around
/// `\n`, `\r`, U+2028, U+2029).
fn js_lines(text: &str) -> impl Iterator<Item = &str> {
    text.split(['\n', '\r', '\u{2028}', '\u{2029}'])
}

/// `infoField`: `^field:(.*)$`, trimmed.
pub fn info_field(info: &str, field: &str) -> Option<String> {
    js_lines(info)
        .find_map(|l| l.strip_prefix(field).and_then(|r| r.strip_prefix(':')))
        .map(|v| crate::command::js_trim(v).to_string())
}

/// Database indexes of `INFO keyspace` (`/^db(\d+):/gm`).
pub fn keyspace_indexes(info: &str) -> Vec<f64> {
    js_lines(info)
        .filter_map(|l| {
            let digits = l.strip_prefix("db")?;
            let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
            (end > 0 && digits[end..].starts_with(':')).then(|| digits[..end].parse::<f64>().unwrap_or(f64::NAN))
        })
        .collect()
}

fn with_scores(args: &[String]) -> bool {
    args.iter().any(|a| a.to_uppercase() == "WITHSCORES")
}

/// `/^Z(REV)?RANGE(BYSCORE|BYLEX)?$|^ZRANDMEMBER$|^ZINTER$|^ZUNION$|^ZDIFF$/`
fn is_zset_range(name: &str) -> bool {
    if matches!(name, "ZRANDMEMBER" | "ZINTER" | "ZUNION" | "ZDIFF") {
        return true;
    }
    let Some(rest) = name.strip_prefix('Z') else { return false };
    let rest = rest.strip_prefix("REV").unwrap_or(rest);
    matches!(rest, "RANGE" | "RANGEBYSCORE" | "RANGEBYLEX")
}

/// `replyToRows`: shapes a reply by command (hashes as field/value, sorted
/// sets with scores, streams by entry).
pub fn reply_to_rows(args: &[String], reply: &Reply) -> Vec<Row> {
    let name = redis_command_name(args);
    let single = |k: &str, v: Value| {
        let mut row = JsObject::default();
        row.set(k, v);
        row.finish()
    };
    if matches!(reply, Reply::Null) {
        return vec![single("value", Value::Null)];
    }
    if let (true, Reply::Str(text)) = (name == "INFO", reply) {
        return parse_info(text);
    }
    let Reply::Arr(items) = reply else {
        if matches!(reply, Reply::Map(_) | Reply::Error) {
            let Value::Object(o) = cell(reply) else { return vec![] };
            return o
                .into_iter()
                .map(|(field, value)| {
                    let mut row = JsObject::default();
                    row.set("field", Value::String(field));
                    row.set("value", value);
                    row.finish()
                })
                .collect();
        }
        return vec![single("value", cell(reply))];
    };
    if name == "HGETALL"
        || (name == "CONFIG" && upper(args.get(1)) == "GET")
        || (name == "HRANDFIELD" && args.iter().any(|a| a.to_uppercase() == "WITHVALUES"))
    {
        return pairs(reply, "field", "value");
    }
    if is_zset_range(&name) && with_scores(args) {
        return pairs(reply, "member", "score");
    }
    if name == "ZPOPMIN" || name == "ZPOPMAX" {
        return pairs(reply, "member", "score");
    }
    if name == "HSCAN" || name == "SSCAN" || name == "ZSCAN" {
        let scanned = match items.get(1) {
            Some(r @ Reply::Arr(_)) => r.clone(),
            _ => Reply::Arr(vec![]),
        };
        if name == "SSCAN" {
            return scanned.as_array().unwrap_or_default().iter().map(|m| single("member", cell(m))).collect();
        }
        let (a, b) = if name == "HSCAN" { ("field", "value") } else { ("member", "score") };
        return pairs(&scanned, a, b);
    }
    if name == "XRANGE" || name == "XREVRANGE" {
        return items
            .iter()
            .map(|entry| {
                let (id, fields) = match entry {
                    Reply::Arr(e) => (e.first().cloned(), e.get(1)),
                    other => (Some(other.clone()), None),
                };
                let mut row = JsObject::default();
                row.set("id", id.as_ref().map(cell).unwrap_or(Value::Null));
                let list = fields.and_then(Reply::as_array).unwrap_or_default();
                for p in list.as_chunks::<2>().0 {
                    row.set(js_string(&cell(&p[0])), cell(&p[1]));
                }
                row.finish()
            })
            .collect();
    }
    items
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let mut row = JsObject::default();
            row.set("index", Value::from(i));
            row.set("value", cell(v));
            row.finish()
        })
        .collect()
}

/// `columnsOf`: names in order of first appearance, type of the first
/// non-null value. Like Node, a column only ever null in the rows seen so far
/// is listed again when it reappears.
pub fn columns_of(rows: &[Row]) -> Vec<QueryColumn> {
    let mut names: Vec<String> = Vec::new();
    let mut types: Map<String, Value> = Map::new();
    for row in rows {
        for (k, v) in row {
            if !types.contains_key(k) {
                names.push(k.clone());
            }
            let t = match v {
                Value::Null => None,
                Value::Number(_) => Some("int"),
                Value::Array(_) | Value::Object(_) => Some("array"),
                _ => Some("string"),
            };
            if let Some(t) = t {
                if !matches!(types.get(k), Some(Value::String(_))) {
                    types.insert(k.clone(), Value::String(t.into()));
                }
            }
        }
    }
    names
        .into_iter()
        .map(|name| {
            let t = types.get(&name).and_then(Value::as_str).unwrap_or("string").to_string();
            QueryColumn::new(name, t)
        })
        .collect()
}

/// `x === y` for cells (objects and arrays are never equal).
fn strict_eq(x: &Value, y: &Value) -> bool {
    match (x, y) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::String(a), Value::String(b)) => a == b,
        _ => false,
    }
}

fn compare_rows(a: &Row, b: &Row, sort: &[SortKey]) -> Ordering {
    for SortKey { column, direction } in sort {
        // A missing column (`undefined`) sorts like null.
        let x = a.get(column).unwrap_or(&Value::Null);
        let y = b.get(column).unwrap_or(&Value::Null);
        if strict_eq(x, y) {
            continue;
        }
        if x.is_null() {
            return Ordering::Greater;
        }
        if y.is_null() {
            return Ordering::Less;
        }
        let cmp = match (x, y) {
            (Value::Number(m), Value::Number(n)) => {
                m.as_f64().unwrap_or(0.0).partial_cmp(&n.as_f64().unwrap_or(0.0)).unwrap_or(Ordering::Equal)
            }
            _ => locale_compare(&js_string(x), &js_string(y)),
        };
        if cmp != Ordering::Equal {
            return if *direction == SortDirection::Desc { cmp.reverse() } else { cmp };
        }
    }
    Ordering::Equal
}

/// `sortRows`: a stable sort (nulls last in both directions). A merge sort
/// rather than `sort_by`, which may panic on the inconsistent orders mixed
/// numbers and strings can produce.
pub fn sort_rows(rows: Vec<Row>, sort: &[SortKey]) -> Vec<Row> {
    if sort.is_empty() || rows.len() < 2 {
        return rows;
    }
    merge_sort(rows, &|a, b| compare_rows(a, b, sort))
}

fn merge_sort<T>(mut v: Vec<T>, cmp: &dyn Fn(&T, &T) -> Ordering) -> Vec<T> {
    if v.len() < 2 {
        return v;
    }
    let right = v.split_off(v.len() / 2);
    let left = merge_sort(v, cmp);
    let right = merge_sort(right, cmp);
    let mut out = Vec::with_capacity(left.len() + right.len());
    let mut l = left.into_iter().peekable();
    let mut r = right.into_iter().peekable();
    loop {
        let take_right = match (l.peek(), r.peek()) {
            (Some(a), Some(b)) => cmp(a, b) == Ordering::Greater,
            (Some(_), None) => false,
            (None, Some(_)) => true,
            (None, None) => break,
        };
        let next = if take_right { r.next() } else { l.next() };
        out.extend(next);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn s(v: &str) -> Reply {
        Reply::Str(v.into())
    }

    fn arr(v: &[&str]) -> Reply {
        Reply::Arr(v.iter().map(|x| s(x)).collect())
    }

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn rows(v: Value) -> Vec<Row> {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn shapes_hashes_sorted_sets_and_scans_as_pairs() {
        assert_eq!(
            reply_to_rows(&args(&["HGETALL", "h"]), &arr(&["name", "Ada", "age", "36"])),
            rows(json!([{ "field": "name", "value": "Ada" }, { "field": "age", "value": "36" }]))
        );
        assert_eq!(
            reply_to_rows(&args(&["ZRANGE", "z", "0", "-1", "WITHSCORES"]), &arr(&["a", "1", "b", "2"])),
            rows(json!([{ "member": "a", "score": "1" }, { "member": "b", "score": "2" }]))
        );
        assert_eq!(
            reply_to_rows(&args(&["HSCAN", "h", "0"]), &Reply::Arr(vec![s("0"), arr(&["f", "v"])])),
            rows(json!([{ "field": "f", "value": "v" }]))
        );
        assert_eq!(
            reply_to_rows(&args(&["SSCAN", "s", "0"]), &Reply::Arr(vec![s("0"), arr(&["m1", "m2"])])),
            rows(json!([{ "member": "m1" }, { "member": "m2" }]))
        );
        assert_eq!(
            reply_to_rows(&args(&["zpopmin", "z"]), &arr(&["a", "1"])),
            rows(json!([{ "member": "a", "score": "1" }]))
        );
        assert_eq!(
            reply_to_rows(&args(&["CONFIG", "get", "max*"]), &arr(&["maxmemory", "0"])),
            rows(json!([{ "field": "maxmemory", "value": "0" }]))
        );
    }

    #[test]
    fn lists_plain_arrays_with_their_index() {
        assert_eq!(
            reply_to_rows(&args(&["ZRANGE", "z", "0", "-1"]), &arr(&["a", "b"])),
            rows(json!([{ "index": 0, "value": "a" }, { "index": 1, "value": "b" }]))
        );
        assert_eq!(
            reply_to_rows(&args(&["MGET", "a", "b"]), &Reply::Arr(vec![s("x"), Reply::Null])),
            rows(json!([{ "index": 0, "value": "x" }, { "index": 1, "value": null }]))
        );
    }

    #[test]
    fn gives_each_stream_entry_its_id_and_fields() {
        let reply = Reply::Arr(vec![Reply::Arr(vec![s("1-0"), arr(&["temp", "21", "room", "a"])])]);
        assert_eq!(
            reply_to_rows(&args(&["XRANGE", "s", "-", "+"]), &reply),
            rows(json!([{ "id": "1-0", "temp": "21", "room": "a" }]))
        );
        // Integer field names come first, like in a JS object; `id` can be overwritten in place.
        let reply = Reply::Arr(vec![Reply::Arr(vec![s("1-0"), arr(&["b", "1", "10", "x", "2", "y", "id", "z"])])]);
        let out = reply_to_rows(&args(&["XRANGE", "s", "-", "+"]), &reply);
        assert_eq!(serde_json::to_string(&out[0]).unwrap(), r#"{"2":"y","10":"x","id":"z","b":"1"}"#);
    }

    #[test]
    fn parses_info_into_section_key_value_rows() {
        assert_eq!(
            reply_to_rows(&args(&["INFO"]), &s("# Server\r\nredis_version:7.2.4\r\n\r\n# Clients\r\nconnected_clients:3\r\n")),
            rows(json!([
                { "section": "Server", "key": "redis_version", "value": "7.2.4" },
                { "section": "Clients", "key": "connected_clients", "value": "3" },
            ]))
        );
    }

    #[test]
    fn reads_resp3_pair_shapes_like_their_resp2_flat_form() {
        let nested = Reply::Arr(vec![
            Reply::Arr(vec![s("ada"), Reply::Num(10.0)]),
            Reply::Arr(vec![s("linus"), Reply::Num(20.0)]),
        ]);
        assert_eq!(flat_pairs(&nested), vec![s("ada"), Reply::Num(10.0), s("linus"), Reply::Num(20.0)]);
        assert_eq!(flat_pairs(&Reply::Map(vec![(s("f"), s("v"))])), vec![s("f"), s("v")]);
        assert_eq!(flat_pairs(&arr(&["a", "1"])), vec![s("a"), s("1")]);
        assert_eq!(flat_pairs(&s("x")), vec![]);
        assert_eq!(
            reply_to_rows(
                &args(&["ZRANGE", "z", "0", "-1", "WITHSCORES"]),
                &Reply::Arr(vec![Reply::Arr(vec![s("ada"), Reply::Num(10.0)])])
            ),
            rows(json!([{ "member": "ada", "score": 10 }]))
        );
    }

    #[test]
    fn wraps_scalars_nil_and_resp3_maps() {
        assert_eq!(reply_to_rows(&args(&["GET", "a"]), &s("x")), rows(json!([{ "value": "x" }])));
        assert_eq!(reply_to_rows(&args(&["GET", "missing"]), &Reply::Null), rows(json!([{ "value": null }])));
        assert_eq!(reply_to_rows(&args(&["INCR", "n"]), &Reply::Num(3.0)), rows(json!([{ "value": 3 }])));
        assert_eq!(
            reply_to_rows(&args(&["HGETALL", "h"]), &Reply::Map(vec![(s("f"), s("v"))])),
            rows(json!([{ "field": "f", "value": "v" }]))
        );
        assert_eq!(cell(&Reply::Big("123456789012345678901".into())), json!("123456789012345678901"));
        assert_eq!(cell(&Reply::Num(1.5)), json!(1.5));
        assert_eq!(cell(&Reply::Error), json!({}));
    }

    #[test]
    fn converts_redis_values_like_node() {
        use redis::Value as V;
        let v = V::Array(vec![
            V::Int(-3),
            V::BulkString(vec![b'h', 0xff, b'i']),
            V::Nil,
            V::Okay,
            V::SimpleString("QUEUED".into()),
        ]);
        let reply = Reply::from_redis(v);
        assert_eq!(cell(&reply), json!([-3, "h\u{FFFD}i", null, "OK", "QUEUED"]));
    }

    #[test]
    fn infers_column_types_from_the_first_non_null_value() {
        let r = rows(json!([{ "index": 0, "value": null }, { "index": 1, "value": ["a"] }]));
        let cols = columns_of(&r);
        let names: Vec<_> = cols.iter().map(|c| (c.name.as_str(), c.data_type.as_str())).collect();
        // `value` is listed twice: Node only remembers a column once it saw a non-null value.
        assert_eq!(names, [("index", "int"), ("value", "array"), ("value", "array")]);
        let r = rows(json!([{ "value": "x" }, { "value": true }]));
        assert_eq!(columns_of(&r), vec![QueryColumn::new("value", "string")]);
    }

    #[test]
    fn sorts_rows_with_nulls_last() {
        let r = rows(json!([
            { "k": "b", "n": 2 }, { "k": null, "n": 1 }, { "k": "a", "n": 10 }, { "k": "B", "n": 3 }
        ]));
        let by = |column: &str, direction| vec![SortKey { column: column.into(), direction }];
        let keys = |rows: Vec<Row>| rows.iter().map(|r| r["k"].clone()).collect::<Vec<_>>();
        assert_eq!(keys(sort_rows(r.clone(), &by("k", SortDirection::Asc))), [json!("a"), json!("b"), json!("B"), Value::Null]);
        assert_eq!(keys(sort_rows(r.clone(), &by("k", SortDirection::Desc))), [json!("B"), json!("b"), json!("a"), Value::Null]);
        let n = sort_rows(r, &by("n", SortDirection::Desc));
        assert_eq!(n.iter().map(|r| r["n"].clone()).collect::<Vec<_>>(), [json!(10), json!(3), json!(2), json!(1)]);
    }

    #[test]
    fn reads_info_fields_and_keyspace() {
        let info = "# Server\r\nredis_version:7.2.4 \r\nvalkey_version:8\r\n";
        assert_eq!(info_field(info, "redis_version").as_deref(), Some("7.2.4"));
        assert_eq!(info_field(info, "used_memory"), None);
        assert_eq!(keyspace_indexes("# Keyspace\r\ndb0:keys=1\r\ndb12:keys=3\r\ndbx:1\r\n"), [0.0, 12.0]);
    }
}
