//! BSON ↔ [`Val`]: what js-bson produces when the Node driver deserializes a
//! server reply (`promoteValues`, `promoteLongs`, BSON regexes as `RegExp`)
//! and what it serializes from the values built by the mongosh parser.

use mongodb::bson::spec::BinarySubtype;
use mongodb::bson::{Binary, Bson, DateTime, Document, Regex, Timestamp};

use crate::ejson::dbref_order;
use crate::jsdate;
use crate::val::{Obj, Val};

const JS_INT_MAX: i64 = 1 << 53;

// ── BSON → Val ───────────────────────────────

pub fn bson_to_val(b: Bson) -> Val {
    match b {
        Bson::Double(n) => Val::Num(n),
        Bson::Int32(n) => Val::Num(f64::from(n)),
        Bson::Int64(n) => {
            if (-JS_INT_MAX..=JS_INT_MAX).contains(&n) {
                Val::Num(n as f64)
            } else {
                Val::Long(n)
            }
        }
        Bson::String(s) | Bson::Symbol(s) => Val::Str(s),
        Bson::Boolean(b) => Val::Bool(b),
        Bson::Null | Bson::Undefined => Val::Null,
        Bson::Array(a) => Val::Arr(a.into_iter().map(bson_to_val).collect()),
        Bson::Document(d) => doc_value(d),
        Bson::ObjectId(o) => Val::ObjectId(o),
        Bson::DateTime(d) => Val::Date(jsdate::time_clip(d.timestamp_millis() as f64)),
        Bson::Decimal128(d) => Val::Decimal(d),
        Bson::Binary(b) => {
            let subtype = u8::from(b.subtype);
            if subtype == 4 && b.bytes.len() == 16 {
                let mut out = [0u8; 16];
                out.copy_from_slice(&b.bytes);
                Val::Uuid(out)
            } else {
                Val::Binary { subtype, bytes: b.bytes }
            }
        }
        Bson::Timestamp(t) => Val::Timestamp { t: t.time, i: t.increment },
        Bson::RegularExpression(r) => js_regex(&r.pattern, &r.options),
        Bson::JavaScriptCode(c) => Val::Code(c),
        Bson::JavaScriptCodeWithScope(c) => Val::Code(c.code),
        Bson::MinKey => Val::MinKey,
        Bson::MaxKey => Val::MaxKey,
        Bson::DbPointer(_) => Val::DbRef(Obj::new()),
    }
}

/// A document read from the server: a plain object, or a `DBRef` when it has
/// the `{$ref: string, $id, $db?: string}` shape.
pub fn doc_value(d: Document) -> Val {
    let obj = doc_to_obj(d);
    if is_dbref_like(&obj) {
        Val::DbRef(obj)
    } else {
        Val::Obj(obj)
    }
}

pub fn doc_to_obj(d: Document) -> Obj {
    d.into_iter().map(|(k, v)| (k, bson_to_val(v))).collect()
}

fn is_dbref_like(o: &Obj) -> bool {
    matches!(o.get("$ref"), Some(Val::Str(_)))
        && o.get("$id").is_some_and(|v| !v.is_null())
        && o.get("$db").is_none_or(|v| matches!(v, Val::Str(_)))
}

/// `new RegExp(pattern, flags)` from a BSON regex: `i`/`m` are kept, `s`
/// becomes `g` (js-bson), other options are dropped.
fn js_regex(pattern: &str, options: &str) -> Val {
    let mut flags = String::new();
    for f in ['d', 'g', 'i', 'm', 's', 'u', 'v', 'y'] {
        let present = match f {
            'g' => options.contains('s'),
            'i' => options.contains('i'),
            'm' => options.contains('m'),
            _ => false,
        };
        if present {
            flags.push(f);
        }
    }
    Val::JsRegex { source: escape_regex_source(pattern), flags }
}

/// `RegExp.prototype.source`: `/` outside classes and line terminators escaped.
pub fn escape_regex_source(pattern: &str) -> String {
    if pattern.is_empty() {
        return "(?:)".into();
    }
    let mut out = String::with_capacity(pattern.len());
    let mut escaped = false;
    let mut in_class = false;
    for c in pattern.chars() {
        let terminator = match c {
            '\n' => Some("n"),
            '\r' => Some("r"),
            '\u{2028}' => Some("u2028"),
            '\u{2029}' => Some("u2029"),
            _ => None,
        };
        if let Some(t) = terminator {
            if !escaped {
                out.push('\\');
            }
            out.push_str(t);
            escaped = false;
            continue;
        }
        if escaped {
            out.push(c);
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '[' => in_class = true,
            ']' => in_class = false,
            '/' if !in_class => out.push('\\'),
            _ => {}
        }
        out.push(c);
    }
    out
}

// ── Val → BSON ───────────────────────────────

/// js-bson `serialize`: integral numbers in the int32 range are int32,
/// other numbers doubles.
pub fn val_to_bson(v: &Val) -> Bson {
    match v {
        Val::Null => Bson::Null,
        Val::Bool(b) => Bson::Boolean(*b),
        Val::Num(n) => number(*n),
        Val::Str(s) => Bson::String(s.clone()),
        Val::Arr(a) => Bson::Array(a.iter().map(val_to_bson).collect()),
        Val::Obj(o) => Bson::Document(obj_to_doc(o)),
        Val::ObjectId(o) => Bson::ObjectId(*o),
        Val::Date(d) => Bson::DateTime(DateTime::from_millis(d.unwrap_or(0))),
        Val::Long(l) => Bson::Int64(*l),
        Val::Int32(n) => Bson::Int32(*n),
        Val::Double(n) => Bson::Double(*n),
        Val::Decimal(d) => Bson::Decimal128(*d),
        Val::Binary { subtype, bytes } => {
            Bson::Binary(Binary { subtype: BinarySubtype::from(*subtype), bytes: bytes.clone() })
        }
        Val::Uuid(b) => Bson::Binary(Binary { subtype: BinarySubtype::Uuid, bytes: b.to_vec() }),
        Val::Timestamp { t, i } => Bson::Timestamp(Timestamp { time: *t, increment: *i }),
        Val::Regex { pattern, options } => {
            Bson::RegularExpression(Regex { pattern: pattern.clone(), options: options.clone() })
        }
        Val::JsRegex { source, flags } => {
            let mut options: Vec<char> = Vec::new();
            if flags.contains('i') {
                options.push('i');
            }
            if flags.contains('g') {
                options.push('s');
            }
            if flags.contains('m') {
                options.push('m');
            }
            options.sort_unstable();
            Bson::RegularExpression(Regex { pattern: source.clone(), options: options.into_iter().collect() })
        }
        Val::MinKey => Bson::MinKey,
        Val::MaxKey => Bson::MaxKey,
        Val::Code(c) => Bson::JavaScriptCode(c.clone()),
        Val::Symbol(s) => Bson::Symbol(s.clone()),
        Val::DbRef(o) => Bson::Document(obj_to_doc(&dbref_order(o.clone()))),
    }
}

fn number(n: f64) -> Bson {
    let int = n.fract() == 0.0 && n >= f64::from(i32::MIN) && n <= f64::from(i32::MAX);
    if int && !(n == 0.0 && n.is_sign_negative()) {
        Bson::Int32(n as i32)
    } else {
        Bson::Double(n)
    }
}

pub fn obj_to_doc(o: &Obj) -> Document {
    let mut d = Document::new();
    for (k, v) in o.iter() {
        d.insert(k.clone(), val_to_bson(v));
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::{doc, oid::ObjectId, JavaScriptCodeWithScope};

    #[test]
    fn promotes_like_js_bson() {
        assert_eq!(bson_to_val(Bson::Int32(3)), Val::Num(3.0));
        assert_eq!(bson_to_val(Bson::Int64(1 << 53)), Val::Num(9_007_199_254_740_992.0));
        assert_eq!(bson_to_val(Bson::Int64((1 << 53) + 1)), Val::Long((1 << 53) + 1));
        assert_eq!(bson_to_val(Bson::Symbol("s".into())), Val::Str("s".into()));
        assert_eq!(bson_to_val(Bson::Undefined), Val::Null);
        assert_eq!(
            bson_to_val(Bson::Binary(Binary { subtype: BinarySubtype::Uuid, bytes: vec![1; 16] })),
            Val::Uuid([1; 16])
        );
        assert_eq!(
            bson_to_val(Bson::Binary(Binary { subtype: BinarySubtype::Uuid, bytes: vec![1; 3] })),
            Val::Binary { subtype: 4, bytes: vec![1; 3] }
        );
        assert_eq!(bson_to_val(Bson::DateTime(DateTime::from_millis(9_000_000_000_000_000))), Val::Date(None));
        let scoped = JavaScriptCodeWithScope { code: "x".into(), scope: Document::new() };
        assert_eq!(bson_to_val(Bson::JavaScriptCodeWithScope(scoped)), Val::Code("x".into()));
    }

    #[test]
    fn regexes_become_js_regexps() {
        let r = |p: &str, o: &str| bson_to_val(Bson::RegularExpression(Regex { pattern: p.into(), options: o.into() }));
        assert_eq!(r("a/b", "imsx"), Val::JsRegex { source: "a\\/b".into(), flags: "gim".into() });
        assert_eq!(r("[/]\\/", ""), Val::JsRegex { source: "[/]\\/".into(), flags: String::new() });
        assert_eq!(r("", ""), Val::JsRegex { source: "(?:)".into(), flags: String::new() });
        assert_eq!(r("a\nb", ""), Val::JsRegex { source: "a\\nb".into(), flags: String::new() });
        let back = val_to_bson(&Val::JsRegex { source: "x".into(), flags: "gmi".into() });
        assert_eq!(back, Bson::RegularExpression(Regex { pattern: "x".into(), options: "ims".into() }));
    }

    #[test]
    fn documents_keep_js_key_order_and_dbrefs() {
        let id = ObjectId::new();
        let v = doc_value(doc! { "b": 1, "2": 2, "a": { "$ref": "c", "$id": id } });
        let Val::Obj(o) = v else { panic!() };
        assert_eq!(o.keys().cloned().collect::<Vec<_>>(), ["2", "b", "a"]);
        assert!(matches!(o.get("a"), Some(Val::DbRef(_))));
        assert!(matches!(doc_value(doc! { "$ref": 1, "$id": 2 }), Val::Obj(_)));
        assert!(matches!(doc_value(doc! { "$ref": "x", "$id": Bson::Null }), Val::Obj(_)));
    }

    #[test]
    fn serializes_numbers_like_js_bson() {
        assert_eq!(val_to_bson(&Val::Num(5.0)), Bson::Int32(5));
        assert_eq!(val_to_bson(&Val::Num(-0.0)), Bson::Double(-0.0));
        assert_eq!(val_to_bson(&Val::Num(2_147_483_648.0)), Bson::Double(2_147_483_648.0));
        assert_eq!(val_to_bson(&Val::Num(1.5)), Bson::Double(1.5));
        assert_eq!(val_to_bson(&Val::Date(None)), Bson::DateTime(DateTime::from_millis(0)));
        assert_eq!(
            val_to_bson(&Val::Uuid([2; 16])),
            Bson::Binary(Binary { subtype: BinarySubtype::Uuid, bytes: vec![2; 16] })
        );
    }
}
