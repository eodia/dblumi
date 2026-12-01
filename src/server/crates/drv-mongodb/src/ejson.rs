//! `EJSON.deserialize(value, { relaxed: false })` of js-bson for the values the
//! mongosh parser builds: the value goes through `JSON.stringify` and is then
//! revived bottom-up like `JSON.parse` with the EJSON reviver.

use mongodb::bson::oid::ObjectId;

use crate::jsdate;
use crate::shell::{decimal_from_string, timestamp_from};
use crate::val::{
    base64_decode_lenient, long_from_number, long_from_string, parse_int, to_int32, to_uint32, uuid_from_str, Obj,
    Val, UUID_STRING_ERROR,
};

pub fn deserialize(value: Val) -> Result<Val, String> {
    revive(value.to_json_shape())
}

/// `typeof v` of a revived value.
fn type_of(v: &Val) -> &'static str {
    match v {
        Val::Bool(_) => "boolean",
        Val::Num(_) => "number",
        Val::Str(_) => "string",
        _ => "object",
    }
}

fn revive(v: Val) -> Result<Val, String> {
    match v {
        Val::Num(n) => Ok(number(n)),
        Val::Arr(a) => a.into_iter().map(revive).collect::<Result<Vec<_>, _>>().map(Val::Arr),
        Val::Obj(o) => {
            let mut out = Obj::new();
            for (k, v) in o.into_entries() {
                if k.contains('\0') {
                    return Err(format!(
                        "BSON Document field names cannot contain null bytes, found: {}",
                        serde_json::to_string(&k).unwrap_or_default()
                    ));
                }
                out.set(k, revive(v)?);
            }
            object(out)
        }
        other => Ok(other),
    }
}

fn number(n: f64) -> Val {
    if n.fract() == 0.0 && n.is_finite() && !(n == 0.0 && n.is_sign_negative()) {
        if (-2_147_483_648.0..=2_147_483_647.0).contains(&n) {
            return Val::Int32(n as i32);
        }
        if (-9_223_372_036_854_775_808.0..=9_223_372_036_854_775_808.0).contains(&n) {
            return Val::Long(long_from_number(n));
        }
    }
    Val::Double(n)
}

const CODEC_KEYS: [&str; 13] = [
    "$oid",
    "$binary",
    "$uuid",
    "$symbol",
    "$numberInt",
    "$numberDecimal",
    "$numberDouble",
    "$numberLong",
    "$minKey",
    "$maxKey",
    "$regex",
    "$regularExpression",
    "$timestamp",
];

fn object(o: Obj) -> Result<Val, String> {
    if o.get("$undefined").is_some_and(Val::truthy) {
        return Ok(Val::Null);
    }
    let codec = o.iter().find(|(k, v)| k.starts_with('$') && !v.is_null() && CODEC_KEYS.contains(&k.as_str()));
    if let Some((key, _)) = codec {
        return from_codec(key.clone().as_str(), o);
    }
    if let Some(d) = o.present("$date") {
        return match d {
            Val::Str(s) => Ok(Val::Date(jsdate::parse(s))),
            Val::Long(l) => Ok(Val::Date(jsdate::time_clip(*l as f64))),
            other => Err(format!("Unrecognized type for EJSON date: {}", type_of(other))),
        };
    }
    if let Some(code) = o.present("$code") {
        return Ok(Val::Code(code.js_string()));
    }
    if is_dbref_like(&o) {
        let valid = o.keys().filter(|k| k.starts_with('$')).all(|k| matches!(k.as_str(), "$ref" | "$id" | "$db"));
        if valid {
            return Ok(Val::DbRef(dbref_order(o)));
        }
    }
    Ok(Val::Obj(o))
}

fn is_dbref_like(o: &Obj) -> bool {
    o.present("$id").is_some()
        && matches!(o.get("$ref"), Some(Val::Str(_)))
        && o.get("$db").is_none_or(|d| matches!(d, Val::Str(_)))
}

/// `DBRef.toJSON()` order: `$ref`, `$id`, `$db`, then the other fields.
pub(crate) fn dbref_order(mut o: Obj) -> Obj {
    let mut out = Obj::new();
    for k in ["$ref", "$id", "$db"] {
        if let Some(v) = o.remove(k) {
            out.set(k, v);
        }
    }
    for (k, v) in o.into_entries() {
        out.set(k, v);
    }
    out
}

fn regex(pattern: &str, options: &str) -> Result<Val, String> {
    let mut opts: Vec<char> = options.chars().collect();
    opts.sort_unstable();
    let options: String = opts.into_iter().collect();
    if pattern.contains('\0') {
        return Err(format!(
            "BSON Regex patterns cannot contain null bytes, found: {}",
            serde_json::to_string(pattern).unwrap_or_default()
        ));
    }
    if options.contains('\0') {
        return Err(format!(
            "BSON Regex options cannot contain null bytes, found: {}",
            serde_json::to_string(&options).unwrap_or_default()
        ));
    }
    if let Some(c) = options.chars().find(|c| !"imxlsu".contains(*c)) {
        return Err(format!("The regular expression option [{c}] is not supported"));
    }
    Ok(Val::Regex { pattern: pattern.to_string(), options })
}

/// `Timestamp` accepts numbers and Int32 for `t`/`i` (Longs are reduced to their low bits).
fn timestamp_part(v: Option<&Val>, name: &str) -> Result<f64, String> {
    match v {
        Some(Val::Int32(n)) => Ok(f64::from(*n)),
        Some(Val::Long(l)) => Ok(f64::from(*l as i32)),
        _ => Err(format!("Timestamp constructed from {{ t, i }} must provide {name} as a number")),
    }
}

fn from_codec(key: &str, o: Obj) -> Result<Val, String> {
    let v = o.get(key).cloned().unwrap_or(Val::Null);
    match key {
        "$oid" => match &v {
            Val::Str(s) if s.len() == 24 && s.bytes().all(|b| b.is_ascii_hexdigit()) => {
                ObjectId::parse_str(s).map(Val::ObjectId).map_err(|e| e.to_string())
            }
            _ => Err("input must be a 24 character hex string, 12 byte Uint8Array, or an integer".into()),
        },
        "$binary" | "$uuid" => {
            let data = if o.has("$binary") {
                match o.get("$binary") {
                    Some(Val::Obj(b)) => {
                        let sub = b.get("subType").filter(|s| s.truthy());
                        let subtype = sub.map_or(0, |s| (to_uint32(parse_int(&s.js_string(), 16)) & 0xff) as u8);
                        match b.get("base64") {
                            Some(Val::Str(s)) => Some((subtype, base64_decode_lenient(s))),
                            _ => None,
                        }
                    }
                    _ => None,
                }
            } else {
                match uuid_from_str(&v.js_string()) {
                    Some(bytes) => Some((4, bytes.to_vec())),
                    None => return Err(UUID_STRING_ERROR.into()),
                }
            };
            let Some((subtype, bytes)) = data else {
                return Err(format!("Unexpected Binary Extended JSON format {}", Val::Obj(o).json_text()));
            };
            if subtype == 4 {
                let Ok(b) = <[u8; 16]>::try_from(bytes.as_slice()) else {
                    return Err("Argument passed in UUID constructor must be a UUID, a 16 byte Buffer or a 32/36 character hex string (dashes excluded/included, format: xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx).".into());
                };
                return Ok(Val::Uuid(b));
            }
            Ok(Val::Binary { subtype, bytes })
        }
        "$symbol" => Ok(Val::Symbol(v.js_string())),
        "$numberInt" => Ok(Val::Int32(to_int32(v.js_number()))),
        "$numberDecimal" => decimal_from_string(&v.js_string()).map(Val::Decimal),
        "$numberDouble" => Ok(Val::Double(parse_float(&v.js_string()))),
        "$numberLong" => {
            if let Val::Str(s) = &v {
                if s.encode_utf16().count() > 20 {
                    return Err("$numberLong string is too long".into());
                }
            }
            let s = v.js_string();
            if !is_decimal_long(&s) {
                return Err(format!("$numberLong string \"{s}\" is in an invalid format"));
            }
            long_from_string(&s).map(Val::Long)
        }
        "$minKey" => Ok(Val::MinKey),
        "$maxKey" => Ok(Val::MaxKey),
        "$regex" | "$regularExpression" => {
            if o.has("$regex") {
                match o.get("$regex") {
                    Some(Val::Str(p)) => {
                        let opts = o.get("$options").filter(|v| v.truthy()).map(Val::js_string).unwrap_or_default();
                        return regex(p, &opts);
                    }
                    Some(Val::Regex { .. }) => return Ok(Val::Obj(o)),
                    _ => {}
                }
            }
            if let Some(r) = o.get("$regularExpression") {
                let get = |k: &str| r.as_obj().and_then(|r| r.get(k)).cloned();
                let pattern = get("pattern").map(|p| p.js_string()).unwrap_or_else(|| "undefined".into());
                let opts = get("options").filter(Val::truthy).map(|v| v.js_string()).unwrap_or_default();
                return regex(&pattern, &opts);
            }
            Err(format!("Unexpected BSONRegExp EJSON object form: {}", Val::Obj(o).json_text()))
        }
        "$timestamp" => {
            let ts = v.as_obj();
            let t = timestamp_part(ts.and_then(|t| t.get("t")), "t")?;
            let i = timestamp_part(ts.and_then(|t| t.get("i")), "i")?;
            timestamp_from(t, i)
        }
        _ => Ok(Val::Obj(o)),
    }
}

/// `/^(\+?0|(\+|-)?[1-9][0-9]*)$/`
fn is_decimal_long(s: &str) -> bool {
    let body = s.strip_prefix('+').or_else(|| s.strip_prefix('-').filter(|b| *b != "0")).unwrap_or(s);
    if body == "0" {
        return !s.starts_with('-');
    }
    let mut chars = body.chars();
    matches!(chars.next(), Some('1'..='9')) && chars.all(|c| c.is_ascii_digit())
}

/// JavaScript `parseFloat`.
pub fn parse_float(s: &str) -> f64 {
    let t = s.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let (sign, rest) = match t.as_bytes().first() {
        Some(b'-') => (-1.0, &t[1..]),
        Some(b'+') => (1.0, &t[1..]),
        _ => (1.0, t),
    };
    if rest.starts_with("Infinity") {
        return sign * f64::INFINITY;
    }
    let b = rest.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i;
    if i < b.len() && b[i] == b'.' {
        let mut j = i + 1;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if int_digits > 0 || j > i + 1 {
            i = j;
        }
    }
    if i == 0 {
        return f64::NAN;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let start = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > start {
            i = j;
        }
    }
    sign * rest[..i].parse::<f64>().unwrap_or(f64::NAN)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn de(pairs: Vec<(&str, Val)>) -> Result<Val, String> {
        deserialize(Val::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
    }

    fn s(v: &str) -> Val {
        Val::Str(v.into())
    }

    #[test]
    fn scalar_wrappers() {
        assert_eq!(de(vec![("$numberInt", s("42"))]), Ok(Val::Int32(42)));
        assert_eq!(de(vec![("$numberLong", s("-9007199254740993"))]), Ok(Val::Long(-9_007_199_254_740_993)));
        assert_eq!(de(vec![("$numberDouble", s("1.5"))]), Ok(Val::Double(1.5)));
        assert!(matches!(de(vec![("$numberDouble", s("-Infinity"))]), Ok(Val::Double(f)) if f == f64::NEG_INFINITY));
        assert_eq!(de(vec![("$symbol", s("x"))]), Ok(Val::Symbol("x".into())));
        assert_eq!(de(vec![("$minKey", Val::Num(1.0))]), Ok(Val::MinKey));
        assert_eq!(de(vec![("$code", s("return 1"))]), Ok(Val::Code("return 1".into())));
    }

    #[test]
    fn number_long_validation() {
        assert_eq!(de(vec![("$numberLong", s("012"))]), Err("$numberLong string \"012\" is in an invalid format".into()));
        assert_eq!(de(vec![("$numberLong", s("-0"))]), Err("$numberLong string \"-0\" is in an invalid format".into()));
        assert_eq!(de(vec![("$numberLong", s("+0"))]), Ok(Val::Long(0)));
        assert_eq!(de(vec![("$numberLong", s("123456789012345678901"))]), Err("$numberLong string is too long".into()));
    }

    #[test]
    fn dates() {
        assert_eq!(de(vec![("$date", s("1970-01-01T00:00:01Z"))]), Ok(Val::Date(Some(1000))));
        let nested = Val::Obj(Obj::new().with("$numberLong", s("5")));
        assert_eq!(de(vec![("$date", nested)]), Ok(Val::Date(Some(5))));
        assert_eq!(de(vec![("$date", Val::Num(5.0))]), Err("Unrecognized type for EJSON date: object".into()));
        assert_eq!(de(vec![("$date", Val::Bool(true))]), Err("Unrecognized type for EJSON date: boolean".into()));
        assert_eq!(de(vec![("$date", s("nope"))]), Ok(Val::Date(None)));
    }

    #[test]
    fn binary_uuid_oid() {
        let bin = Val::Obj(Obj::new().with("base64", s("YWI=")).with("subType", s("80")));
        assert_eq!(de(vec![("$binary", bin)]), Ok(Val::Binary { subtype: 0x80, bytes: b"ab".to_vec() }));
        assert!(de(vec![("$binary", s("YWI="))]).unwrap_err().starts_with("Unexpected Binary Extended JSON format {"));
        assert_eq!(
            de(vec![("$uuid", s("123e4567-e89b-12d3-a456-426614174000"))]).unwrap().js_string(),
            "123e4567-e89b-12d3-a456-426614174000"
        );
        assert_eq!(
            de(vec![("$oid", s("zz"))]),
            Err("input must be a 24 character hex string, 12 byte Uint8Array, or an integer".into())
        );
    }

    #[test]
    fn regexes_and_timestamps() {
        let re = Val::Obj(Obj::new().with("pattern", s("^a")).with("options", s("mi")));
        assert_eq!(de(vec![("$regularExpression", re)]), Ok(Val::Regex { pattern: "^a".into(), options: "im".into() }));
        let bad = Val::Obj(Obj::new().with("pattern", s("a")).with("options", s("c")));
        assert_eq!(de(vec![("$regularExpression", bad)]), Err("The regular expression option [c] is not supported".into()));
        let ts = Val::Obj(Obj::new().with("t", Val::Num(5.0)).with("i", Val::Num(1.0)));
        assert_eq!(de(vec![("$timestamp", ts)]), Ok(Val::Timestamp { t: 5, i: 1 }));
        let ts = Val::Obj(Obj::new().with("t", Val::Num(-1.0)).with("i", Val::Num(1.0)));
        assert_eq!(de(vec![("$timestamp", ts)]), Err("Timestamp constructed from { t, i } must provide a positive t".into()));
        let ts = Val::Obj(Obj::new().with("t", Val::Num(1.5)).with("i", Val::Num(1.0)));
        assert_eq!(de(vec![("$timestamp", ts)]), Err("Timestamp constructed from { t, i } must provide t as a number".into()));
    }

    #[test]
    fn nested_values_are_revived() {
        let v = de(vec![("$code", Val::Num(1.5))]).unwrap();
        assert_eq!(v, Val::Code("1.5".into()));
        let key = Val::Obj(Obj::new().with("a\0b", Val::Num(1.0)));
        assert!(de(vec![("$date", key)]).unwrap_err().starts_with("BSON Document field names cannot contain null bytes"));
    }

    #[test]
    fn js_parse_float() {
        assert_eq!(parse_float("  12.5e1xyz"), 125.0);
        assert_eq!(parse_float(".5"), 0.5);
        assert_eq!(parse_float("5."), 5.0);
        assert!(parse_float("abc").is_nan());
        assert!(parse_float(".").is_nan());
        assert_eq!(parse_float("1e"), 1.0);
    }
}
