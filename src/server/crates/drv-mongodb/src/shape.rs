//! Result shaping of mongo.ts: BSON types of the grid columns, cell values
//! (`toCellValue`), documents → grid (`documentsToResult`, `toTabular`),
//! schema fields (`inferFields`), page window (`mongoPage`), sort documents
//! (`formatSort` of the Node driver) and mongosh literals (`toShellLiteral`).

use dblumi_driver::value::{js_num, js_number_string};
use dblumi_driver::{QueryColumn, Row, SchemaColumn};
use serde_json::{json, Map, Value};

use crate::jsdate;
use crate::val::{base64_encode, uuid_hex, Obj, Val};

const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

fn uuid_of(v: &Val) -> Option<[u8; 16]> {
    match v {
        Val::Uuid(b) => Some(*b),
        Val::Binary { subtype: 4, bytes } if bytes.len() == 16 => {
            let mut out = [0u8; 16];
            out.copy_from_slice(bytes);
            Some(out)
        }
        _ => None,
    }
}

pub fn bson_type(v: &Val) -> &'static str {
    match v {
        Val::Null => "null",
        Val::Str(_) => "string",
        Val::Bool(_) => "bool",
        Val::Num(n) => {
            if n.is_finite() && n.fract() == 0.0 {
                "int"
            } else {
                "double"
            }
        }
        Val::Date(_) => "date",
        Val::Arr(_) => "array",
        Val::JsRegex { .. } | Val::Regex { .. } => "regex",
        Val::ObjectId(_) => "objectId",
        Val::Long(_) => "long",
        Val::Int32(_) => "int",
        Val::Double(_) => "double",
        Val::Decimal(_) => "decimal",
        Val::Binary { subtype, .. } => {
            if *subtype == 4 {
                "uuid"
            } else {
                "binData"
            }
        }
        Val::Uuid(_) => "uuid",
        Val::Timestamp { .. } => "timestamp",
        Val::MinKey => "minKey",
        Val::MaxKey => "maxKey",
        Val::Code(_) => "javascript",
        Val::Symbol(_) => "symbol",
        Val::DbRef(_) | Val::Obj(_) => "object",
    }
}

fn numeric_rank(t: &str) -> Option<u8> {
    match t {
        "int" => Some(1),
        "long" => Some(2),
        "double" => Some(3),
        "decimal" => Some(4),
        _ => None,
    }
}

/// Column type across documents: numeric types widen, anything else
/// conflicting is "mixed". `types` is in first-seen order without duplicates.
pub fn merge_types(types: &[&'static str]) -> &'static str {
    let types: Vec<&'static str> = types.iter().copied().filter(|t| *t != "null").collect();
    match types.len() {
        0 => "null",
        1 => types[0],
        _ if types.iter().all(|t| numeric_rank(t).is_some()) => types
            .into_iter()
            .reduce(|a, b| if numeric_rank(a) >= numeric_rank(b) { a } else { b })
            .unwrap_or("mixed"),
        _ => "mixed",
    }
}

/// `toCellValue`: readable scalars at the top level, Extended JSON shapes
/// for nested values (parsed back to the same BSON type by the shell parser).
pub fn to_cell_value(v: &Val, nested: bool) -> Value {
    let wrap = |key: &str, inner: Value, flat: Value| if nested { json!({ key: inner }) } else { flat };
    match v {
        Val::Null => Value::Null,
        Val::Num(n) => {
            if n.is_finite() {
                return js_num(*n);
            }
            let s = if n.is_nan() {
                "NaN"
            } else if *n > 0.0 {
                "Infinity"
            } else {
                "-Infinity"
            };
            wrap("$numberDouble", json!(s), json!(s))
        }
        Val::Bool(b) => Value::Bool(*b),
        Val::Str(s) | Val::Symbol(s) => Value::String(s.clone()),
        Val::Date(d) => {
            let iso = d.and_then(jsdate::to_iso).map_or(Value::Null, Value::String);
            wrap("$date", iso.clone(), iso)
        }
        Val::Arr(a) => Value::Array(a.iter().map(|x| to_cell_value(x, true)).collect()),
        Val::JsRegex { source, flags } => {
            wrap("$regularExpression", json!({ "pattern": source, "options": flags }), json!(format!("/{source}/{flags}")))
        }
        Val::ObjectId(o) => wrap("$oid", json!(o.to_hex()), json!(o.to_hex())),
        Val::Long(l) => {
            if (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(l) {
                js_num(*l as f64)
            } else {
                wrap("$numberLong", json!(l.to_string()), json!(l.to_string()))
            }
        }
        Val::Int32(n) => js_num(f64::from(*n)),
        Val::Double(n) => js_num(*n),
        Val::Decimal(d) => wrap("$numberDecimal", json!(d.to_string()), json!(d.to_string())),
        Val::Uuid(_) | Val::Binary { .. } => {
            if let Some(u) = uuid_of(v) {
                let s = uuid_hex(&u);
                return wrap("$uuid", json!(s), json!(s));
            }
            let Val::Binary { subtype, bytes } = v else { return Value::Null };
            let b64 = base64_encode(bytes);
            wrap("$binary", json!({ "base64": b64, "subType": format!("{subtype:02x}") }), json!(b64))
        }
        Val::Timestamp { t, i } => wrap("$timestamp", json!({ "t": t, "i": i }), json!(format!("Timestamp({t}, {i})"))),
        Val::Regex { pattern, options } => wrap(
            "$regularExpression",
            json!({ "pattern": pattern, "options": options }),
            json!(format!("/{pattern}/{options}")),
        ),
        Val::MinKey => wrap("$minKey", json!(1), json!("MinKey")),
        Val::MaxKey => wrap("$maxKey", json!(1), json!("MaxKey")),
        Val::Code(c) => wrap("$code", json!(c), json!(c)),
        Val::DbRef(_) => json!("[object Object]"),
        Val::Obj(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), to_cell_value(x, true))).collect()),
    }
}

/// Documents → grid. Columns are the union of top-level fields, `_id` first.
pub fn documents_to_result(docs: &[Obj]) -> (Vec<QueryColumn>, Vec<Row>) {
    let mut order: Vec<(String, Vec<&'static str>)> = Vec::new();
    for doc in docs {
        for (k, v) in doc.iter() {
            let t = bson_type(v);
            match order.iter_mut().find(|(name, _)| name == k) {
                Some((_, types)) => {
                    if !types.contains(&t) {
                        types.push(t);
                    }
                }
                None => order.push((k.clone(), vec![t])),
            }
        }
    }
    if let Some(idx) = order.iter().position(|(k, _)| k == "_id") {
        let id = order.remove(idx);
        order.insert(0, id);
    }
    let columns = order.iter().map(|(name, types)| QueryColumn::new(name.clone(), merge_types(types))).collect();
    let rows = docs
        .iter()
        .map(|doc| doc.iter().map(|(k, v)| (k.clone(), to_cell_value(v, false))).collect::<Map<_, _>>())
        .collect();
    (columns, rows)
}

/// Any command output (documents, scalars, write results) → grid.
pub fn to_tabular(value: Option<Val>) -> (Vec<QueryColumn>, Vec<Row>) {
    let docs: Vec<Obj> = match value {
        None => return (vec![], vec![]),
        Some(Val::Arr(items)) => {
            if items.iter().all(|v| matches!(v, Val::Obj(_))) {
                items.into_iter().filter_map(|v| if let Val::Obj(o) = v { Some(o) } else { None }).collect()
            } else {
                items.into_iter().map(|v| Obj::new().with("value", v)).collect()
            }
        }
        Some(Val::Obj(o)) => vec![o],
        Some(other) => vec![Obj::new().with("result", other)],
    };
    documents_to_result(&docs)
}

/// Top-level fields of a document sample; a field absent from some
/// documents is nullable.
pub fn infer_fields(docs: &[Obj], with_id: bool) -> Vec<SchemaColumn> {
    let (columns, _) = documents_to_result(docs);
    let mut cols: Vec<SchemaColumn> = columns
        .into_iter()
        .map(|c| SchemaColumn {
            nullable: c.name != "_id" && docs.iter().any(|d| d.get(&c.name).is_none_or(Val::is_null)),
            primary_key: c.name == "_id",
            data_type: if c.data_type == "null" { "mixed".into() } else { c.data_type },
            name: c.name,
        })
        .collect();
    if with_id && !cols.iter().any(|c| c.name == "_id") {
        cols.insert(
            0,
            SchemaColumn { name: "_id".into(), data_type: "objectId".into(), nullable: false, primary_key: true },
        );
    }
    cols
}

/// Page window over a user query: `.limit()` and `.skip()` written by the
/// user are honoured and the grid pages inside them. `None` when the page
/// lies entirely beyond the user's limit. Returns `(skip, limit)`.
pub fn mongo_page(user_limit: Option<f64>, user_skip: Option<f64>, limit: f64, offset: f64) -> Option<(f64, f64)> {
    let skip = user_skip.unwrap_or(0.0).max(0.0) + offset;
    match user_limit {
        Some(l) if l != 0.0 => {
            let remaining = l.abs() - offset;
            if remaining <= 0.0 {
                None
            } else {
                Some((skip, limit.min(remaining)))
            }
        }
        _ => Some((skip, limit)),
    }
}

fn prepare_direction(d: &Val) -> Result<Val, String> {
    if let Val::Obj(o) = d {
        if matches!(o.get("$meta"), Some(Val::Str(_))) {
            return Ok(d.clone());
        }
    }
    match d.js_string().to_lowercase().as_str() {
        "ascending" | "asc" | "1" => Ok(Val::Num(1.0)),
        "descending" | "desc" | "-1" => Ok(Val::Num(-1.0)),
        _ => Err(format!("Invalid sort direction: {}", d.json_text())),
    }
}

/// `formatSort` of the Node driver; `None` when there is nothing to sort on.
pub fn format_sort(sort: &Val) -> Result<Option<Obj>, String> {
    match sort {
        Val::Null => Ok(None),
        Val::Str(s) => Ok(Some(Obj::new().with(s, Val::Num(1.0)))),
        Val::Obj(o) => {
            if o.is_empty() {
                return Ok(None);
            }
            let mut out = Obj::new();
            for (k, v) in o.iter() {
                out.set(k.clone(), prepare_direction(v)?);
            }
            Ok(Some(out))
        }
        Val::Arr(a) => {
            if a.is_empty() {
                return Ok(None);
            }
            let mut out = Obj::new();
            if matches!(a[0], Val::Arr(_)) {
                for pair in a {
                    let (k, v) = match pair {
                        Val::Arr(p) => (p.first().cloned().unwrap_or(Val::Null), p.get(1).cloned().unwrap_or(Val::Num(1.0))),
                        other => (Val::Str(String::new()), other.clone()),
                    };
                    out.set(k.js_string(), prepare_direction(&v)?);
                }
            } else if a.len() == 2 && prepare_direction(&a[1]).is_ok() {
                out.set(a[0].js_string(), prepare_direction(&a[1])?);
            } else {
                for k in a {
                    out.set(k.js_string(), Val::Num(1.0));
                }
            }
            Ok(Some(out))
        }
        other if other.is_object() => Ok(None),
        other => Err(format!("Invalid sort format: {} Sort must be a valid object", other.json_text())),
    }
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// mongosh literal of a BSON value — the inverse of the shell parser.
pub fn to_shell_literal(v: &Val) -> String {
    match v {
        Val::Null => "null".into(),
        Val::Str(s) | Val::Symbol(s) => json_str(s),
        Val::Bool(b) => b.to_string(),
        Val::Num(n) | Val::Double(n) => {
            if n.is_nan() {
                "NaN".into()
            } else if n.is_infinite() {
                if *n > 0.0 { "Infinity" } else { "-Infinity" }.into()
            } else if *n == 0.0 && n.is_sign_negative() {
                "-0".into()
            } else {
                js_number_string(*n)
            }
        }
        Val::Date(d) => d.and_then(jsdate::to_iso).map_or_else(|| "null".into(), |iso| format!("ISODate({})", json_str(&iso))),
        Val::JsRegex { source, flags } => format!("RegExp({}, {})", json_str(source), json_str(flags)),
        Val::Arr(a) => format!("[{}]", a.iter().map(to_shell_literal).collect::<Vec<_>>().join(", ")),
        Val::ObjectId(o) => format!("ObjectId({})", json_str(&o.to_hex())),
        Val::Long(l) => format!("NumberLong({})", json_str(&l.to_string())),
        Val::Int32(n) => format!("NumberInt({n})"),
        Val::Decimal(d) => format!("NumberDecimal({})", json_str(&d.to_string())),
        Val::Uuid(_) | Val::Binary { .. } => {
            if let Some(u) = uuid_of(v) {
                return format!("UUID({})", json_str(&uuid_hex(&u)));
            }
            let Val::Binary { subtype, bytes } = v else { return "null".into() };
            format!("BinData({subtype}, {})", json_str(&base64_encode(bytes)))
        }
        Val::Timestamp { t, i } => format!("Timestamp({{ t: {t}, i: {i} }})"),
        Val::Regex { pattern, options } => format!("RegExp({}, {})", json_str(pattern), json_str(options)),
        Val::MinKey => "MinKey()".into(),
        Val::MaxKey => "MaxKey()".into(),
        Val::Code(c) => format!("Code({})", json_str(c)),
        Val::DbRef(_) => json_str("[object Object]"),
        Val::Obj(o) => {
            if o.is_empty() {
                return "{}".into();
            }
            let entries: Vec<String> = o.iter().map(|(k, x)| format!("{}: {}", json_str(k), to_shell_literal(x))).collect();
            format!("{{ {} }}", entries.join(", "))
        }
    }
}

/// Sorts names by UTF-16 code units (`Array#sort` without comparator).
pub fn sort_utf16(names: &mut [String]) {
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::{parse_mongo_command, MongoCommand};
    use mongodb::bson::oid::ObjectId;
    use mongodb::bson::Decimal128;

    fn oid() -> ObjectId {
        ObjectId::parse_str("65f1c0ffee0000000000abcd").unwrap()
    }

    fn dec(s: &str) -> Decimal128 {
        crate::shell::decimal_from_string(s).unwrap()
    }

    fn uuid() -> Val {
        Val::Uuid(crate::val::uuid_from_str("123e4567-e89b-12d3-a456-426614174000").unwrap())
    }

    fn first_arg(src: &str, idx: usize) -> Val {
        match parse_mongo_command(src).unwrap() {
            MongoCommand::Collection { call, .. } => call.args[idx].clone(),
            _ => panic!(),
        }
    }

    #[test]
    fn renders_top_level_bson_scalars_readably() {
        assert_eq!(to_cell_value(&Val::ObjectId(oid()), false), json!("65f1c0ffee0000000000abcd"));
        let date = Val::Date(jsdate::parse("2024-01-01T00:00:00Z"));
        assert_eq!(to_cell_value(&date, false), json!("2024-01-01T00:00:00.000Z"));
        assert_eq!(to_cell_value(&Val::Decimal(dec("1.10")), false), json!("1.10"));
        assert_eq!(to_cell_value(&Val::Long(42), false), json!(42));
        assert_eq!(to_cell_value(&Val::Long(9_007_199_254_740_993), false), json!("9007199254740993"));
        assert_eq!(to_cell_value(&uuid(), false), json!("123e4567-e89b-12d3-a456-426614174000"));
        assert_eq!(to_cell_value(&Val::Binary { subtype: 0, bytes: b"ab".to_vec() }, false), json!("YWI="));
        assert_eq!(to_cell_value(&Val::Timestamp { t: 5, i: 1 }, false), json!("Timestamp(5, 1)"));
        let re = Val::Regex { pattern: "^a".into(), options: "i".into() };
        assert_eq!(to_cell_value(&re, false), json!("/^a/i"));
        assert_eq!(to_cell_value(&Val::Num(f64::NAN), false), json!("NaN"));
        assert_eq!(to_cell_value(&Val::Num(f64::NEG_INFINITY), true), json!({ "$numberDouble": "-Infinity" }));
        assert_eq!(
            to_cell_value(&Val::Binary { subtype: 0x80, bytes: vec![1] }, true),
            json!({ "$binary": { "base64": "AQ==", "subType": "80" } })
        );
        assert_eq!(to_cell_value(&Val::Date(None), true), json!({ "$date": null }));
    }

    #[test]
    fn keeps_an_extended_json_shape_for_nested_values() {
        let doc = Obj::new()
            .with("ref", Val::ObjectId(oid()))
            .with("at", Val::Date(Some(0)))
            .with("big", Val::Long(9_007_199_254_740_993))
            .with("n", Val::Num(1.0));
        let cell = to_cell_value(&Val::Obj(doc), false);
        assert_eq!(
            cell,
            json!({
                "ref": { "$oid": "65f1c0ffee0000000000abcd" },
                "at": { "$date": "1970-01-01T00:00:00.000Z" },
                "big": { "$numberLong": "9007199254740993" },
                "n": 1,
            })
        );
        let set = first_arg(&format!("db.c.updateOne({{}}, {{ $set: {{ x: {cell} }} }})"), 1);
        let x = set.as_obj().unwrap().get("$set").unwrap().as_obj().unwrap().get("x").unwrap().as_obj().unwrap().clone();
        assert!(matches!(x.get("ref"), Some(Val::ObjectId(_))));
        assert!(matches!(x.get("at"), Some(Val::Date(Some(0)))));
        assert!(matches!(x.get("big"), Some(Val::Long(9_007_199_254_740_993))));
    }

    #[test]
    fn builds_the_union_of_fields_id_first_with_widened_numeric_types() {
        let docs = vec![
            Obj::new().with("name", Val::Str("a".into())).with("score", Val::Num(1.0)).with("_id", Val::ObjectId(ObjectId::new())),
            Obj::new()
                .with("_id", Val::ObjectId(ObjectId::new()))
                .with("score", Val::Num(2.5))
                .with("tags", Val::Arr(vec![Val::Str("x".into())])),
            Obj::new().with("_id", Val::Str("custom".into())).with("name", Val::Null),
        ];
        let (columns, rows) = documents_to_result(&docs);
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["_id", "name", "score", "tags"]);
        let ty = |n: &str| columns.iter().find(|c| c.name == n).unwrap().data_type.clone();
        assert_eq!(ty("_id"), "mixed");
        assert_eq!(ty("name"), "string");
        assert_eq!(ty("score"), "double");
        assert_eq!(ty("tags"), "array");
        assert!(!rows[0].contains_key("tags"));
        assert_eq!(rows[2]["name"], Value::Null);
    }

    #[test]
    fn merges_types() {
        assert_eq!(merge_types(&["null"]), "null");
        assert_eq!(merge_types(&["long", "int"]), "long");
        assert_eq!(merge_types(&["int", "decimal", "double"]), "decimal");
        assert_eq!(merge_types(&["int", "string"]), "mixed");
        assert_eq!(merge_types(&["null", "string"]), "string");
    }

    #[test]
    fn tabulates_any_output() {
        let (cols, rows) = to_tabular(Some(Val::Arr(vec![Val::Num(1.0), Val::Str("a".into())])));
        assert_eq!(cols[0].name, "value");
        assert_eq!(cols[0].data_type, "mixed");
        assert_eq!(rows[1]["value"], json!("a"));
        let (cols, rows) = to_tabular(Some(Val::Bool(true)));
        assert_eq!((cols[0].name.as_str(), rows[0]["result"].clone()), ("result", json!(true)));
        assert_eq!(to_tabular(None).0.len(), 0);
        assert_eq!(to_tabular(Some(Val::Arr(vec![]))).1.len(), 0);
    }

    #[test]
    fn infers_fields() {
        let docs = vec![
            Obj::new().with("_id", Val::Num(1.0)).with("a", Val::Num(1.0)),
            Obj::new().with("_id", Val::Num(2.0)).with("b", Val::Str("x".into())),
        ];
        let f = infer_fields(&docs, true);
        let got: Vec<(String, String, bool, bool)> =
            f.into_iter().map(|c| (c.name, c.data_type, c.nullable, c.primary_key)).collect();
        assert_eq!(
            got,
            [
                ("_id".into(), "int".into(), false, true),
                ("a".into(), "int".into(), true, false),
                ("b".into(), "string".into(), true, false)
            ]
        );
        let empty = infer_fields(&[], true);
        assert_eq!(empty.len(), 1);
        assert_eq!((empty[0].name.as_str(), empty[0].data_type.as_str(), empty[0].nullable), ("_id", "objectId", false));
        let nulls = infer_fields(&[Obj::new().with("x", Val::Null)], false);
        assert_eq!((nulls[0].data_type.as_str(), nulls[0].nullable), ("mixed", true));
    }

    #[test]
    fn pages_inside_the_user_limit_and_skip() {
        assert_eq!(mongo_page(None, None, 100.0, 0.0), Some((0.0, 100.0)));
        assert_eq!(mongo_page(Some(150.0), None, 100.0, 100.0), Some((100.0, 50.0)));
        assert_eq!(mongo_page(None, Some(10.0), 20.0, 40.0), Some((50.0, 20.0)));
        assert_eq!(mongo_page(Some(50.0), None, 100.0, 100.0), None);
        assert_eq!(mongo_page(Some(0.0), None, 100.0, 0.0), Some((0.0, 100.0)));
        assert_eq!(mongo_page(Some(-5.0), Some(-3.0), 100.0, 0.0), Some((0.0, 5.0)));
    }

    #[test]
    fn formats_sorts_like_the_node_driver() {
        let s = |src: &str| format_sort(&first_arg(&format!("db.c.find({src})"), 0));
        let obj = s(r#"{ a: 1, b: "DESC", c: { $meta: "textScore" } }"#).unwrap().unwrap();
        assert_eq!(Val::Obj(obj).json_text(), r#"{"a":1,"b":-1,"c":{"$meta":"textScore"}}"#);
        assert_eq!(s("{}").unwrap(), None);
        assert_eq!(s(r#"{ a: "up" }"#).unwrap_err(), r#"Invalid sort direction: "up""#);
        assert_eq!(Val::Obj(s(r#"[["a", -1], ["b", 1]]"#).unwrap().unwrap()).json_text(), r#"{"a":-1,"b":1}"#);
        assert_eq!(Val::Obj(s(r#"["a", -1]"#).unwrap().unwrap()).json_text(), r#"{"a":-1}"#);
        assert_eq!(Val::Obj(s(r#"["a", "b"]"#).unwrap().unwrap()).json_text(), r#"{"a":1,"b":1}"#);
        assert_eq!(Val::Obj(s(r#""a""#).unwrap().unwrap()).json_text(), r#"{"a":1}"#);
        assert_eq!(s("5").unwrap_err(), "Invalid sort format: 5 Sort must be a valid object");
    }

    #[test]
    fn round_trips_bson_values_through_the_shell_parser() {
        let doc = Obj::new()
            .with("_id", Val::ObjectId(oid()))
            .with("at", Val::Date(jsdate::parse("2024-01-01T00:00:00Z")))
            .with("big", Val::Long(9_007_199_254_740_993))
            .with("dec", Val::Decimal(dec("1.10")))
            .with("u", uuid())
            .with("re", Val::Regex { pattern: "a\"b".into(), options: "i".into() })
            .with(
                "nested",
                Val::Obj(Obj::new().with(
                    "list",
                    Val::Arr(vec![Val::Num(1.0), Val::Str("two".into()), Val::Null, Val::Bool(true)]),
                )),
            )
            .with("odd \"key\"", Val::Str("value\nwith newline".into()));
        let lit = to_shell_literal(&Val::Obj(doc.clone()));
        let Val::Obj(parsed) = first_arg(&format!("db.c.insertOne({lit})"), 0) else { panic!() };
        assert_eq!(parsed.get("_id"), doc.get("_id"));
        assert_eq!(parsed.get("at"), doc.get("at"));
        assert_eq!(parsed.get("big"), Some(&Val::Long(9_007_199_254_740_993)));
        assert_eq!(parsed.get("dec").map(Val::js_string).as_deref(), Some("1.10"));
        assert!(matches!(parsed.get("u"), Some(Val::Uuid(_))));
        assert!(matches!(parsed.get("re"), Some(Val::Regex { pattern, .. }) if pattern == "a\"b"));
        assert_eq!(parsed.get("nested"), doc.get("nested"));
        assert_eq!(parsed.get("odd \"key\""), Some(&Val::Str("value\nwith newline".into())));
    }

    #[test]
    fn writes_shell_literals() {
        assert_eq!(to_shell_literal(&Val::Num(-0.0)), "-0");
        assert_eq!(to_shell_literal(&Val::Num(f64::NAN)), "NaN");
        assert_eq!(to_shell_literal(&Val::Num(1e21)), "1e+21");
        assert_eq!(to_shell_literal(&Val::Int32(3)), "NumberInt(3)");
        assert_eq!(to_shell_literal(&Val::Timestamp { t: 1, i: 2 }), "Timestamp({ t: 1, i: 2 })");
        assert_eq!(to_shell_literal(&Val::Binary { subtype: 0, bytes: vec![1] }), "BinData(0, \"AQ==\")");
        assert_eq!(to_shell_literal(&Val::JsRegex { source: "a\\/b".into(), flags: "gi".into() }), r#"RegExp("a\\/b", "gi")"#);
        assert_eq!(to_shell_literal(&Val::Obj(Obj::new())), "{}");
        assert_eq!(to_shell_literal(&Val::Date(None)), "null");
        assert_eq!(to_shell_literal(&Val::MinKey), "MinKey()");
    }

    #[test]
    fn sorts_by_utf16() {
        let mut v = vec!["b".to_string(), "\u{FF5E}".into(), "\u{1F600}".into(), "B".into()];
        sort_utf16(&mut v);
        assert_eq!(v, ["B", "b", "\u{1F600}", "\u{FF5E}"]);
    }
}
