//! Values produced by the mongosh parser: the JavaScript values of
//! mongo-shell.ts (plain numbers, strings, objects, arrays) and the js-bson
//! wrapper objects its helpers build (`ObjectId`, `Long`, `Int32`…).

use mongodb::bson::oid::ObjectId;
use mongodb::bson::Decimal128;
use serde_json::Value;

use crate::jsdate;

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Null,
    Bool(bool),
    /// A JavaScript number.
    Num(f64),
    Str(String),
    Arr(Vec<Val>),
    Obj(Obj),
    ObjectId(ObjectId),
    /// A `Date`; `None` is an invalid date.
    Date(Option<i64>),
    Long(i64),
    Int32(i32),
    Double(f64),
    Decimal(Decimal128),
    /// `Binary` (its subtype may be 4 when built with `BinData(4, …)`).
    Binary { subtype: u8, bytes: Vec<u8> },
    /// A js-bson `UUID` instance (Binary subtype 4, 16 bytes).
    Uuid([u8; 16]),
    Timestamp { t: u32, i: u32 },
    /// `BSONRegExp`.
    Regex { pattern: String, options: String },
    MinKey,
    MaxKey,
    Code(String),
    Symbol(String),
    /// A JavaScript `RegExp` (BSON regexes read from the server).
    JsRegex { source: String, flags: String },
    /// A js-bson `DBRef` read from the server (its document form).
    DbRef(Obj),
}

/// A plain object with JavaScript property order: canonical array-index
/// keys first in ascending order, then the other keys in insertion order.
/// Setting an existing key replaces its value in place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Obj(Vec<(String, Val)>);

/// Integer-like keys that JavaScript orders first (`"0"`…`"4294967294"`).
pub fn array_index(k: &str) -> Option<u32> {
    if k.is_empty() || k.len() > 10 || !k.bytes().all(|b| b.is_ascii_digit()) || (k.len() > 1 && k.starts_with('0')) {
        return None;
    }
    let n: u64 = k.parse().ok()?;
    (n <= 4_294_967_294).then_some(n as u32)
}

impl Obj {
    pub fn new() -> Self {
        Self(Vec::new())
    }

    pub fn set(&mut self, key: impl Into<String>, val: Val) {
        let key = key.into();
        if let Some(slot) = self.0.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = val;
            return;
        }
        if let Some(idx) = array_index(&key) {
            let at = self.0.iter().position(|(k, _)| array_index(k).is_none_or(|i| i > idx)).unwrap_or(self.0.len());
            self.0.insert(at, (key, val));
        } else {
            self.0.push((key, val));
        }
    }

    pub fn with(mut self, key: &str, val: Val) -> Self {
        self.set(key, val);
        self
    }

    pub fn get(&self, key: &str) -> Option<&Val> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// `obj[key]` that is neither `undefined` nor `null`.
    pub fn present(&self, key: &str) -> Option<&Val> {
        self.get(key).filter(|v| !matches!(v, Val::Null))
    }

    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub fn remove(&mut self, key: &str) -> Option<Val> {
        let at = self.0.iter().position(|(k, _)| k == key)?;
        Some(self.0.remove(at).1)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Val)> {
        self.0.iter().map(|(k, v)| (k, v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.0.iter().map(|(k, _)| k)
    }

    pub fn into_entries(self) -> Vec<(String, Val)> {
        self.0
    }
}

impl FromIterator<(String, Val)> for Obj {
    fn from_iter<I: IntoIterator<Item = (String, Val)>>(iter: I) -> Self {
        let mut o = Obj::new();
        for (k, v) in iter {
            o.set(k, v);
        }
        o
    }
}

pub fn uuid_hex(bytes: &[u8; 16]) -> String {
    uuid::Uuid::from_bytes(*bytes).hyphenated().to_string()
}

/// `UUID.isValidUUIDString` + `UUID.bytesFromString`.
pub fn uuid_from_str(s: &str) -> Option<[u8; 16]> {
    let ok = s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
        || s.len() == 36
            && s.bytes().enumerate().all(|(i, b)| if [8, 13, 18, 23].contains(&i) { b == b'-' } else { b.is_ascii_hexdigit() });
    if !ok {
        return None;
    }
    let hex: String = s.chars().filter(|c| *c != '-').collect();
    let mut out = [0u8; 16];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

pub const UUID_STRING_ERROR: &str = "UUID string representation must be 32 hex digits or canonical hyphenated representation";

impl Val {
    pub fn as_obj(&self) -> Option<&Obj> {
        match self {
            Val::Obj(o) => Some(o),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Val::Null)
    }

    /// JavaScript truthiness (every wrapper object is truthy).
    pub fn truthy(&self) -> bool {
        match self {
            Val::Null => false,
            Val::Bool(b) => *b,
            Val::Num(n) => *n != 0.0 && !n.is_nan(),
            Val::Str(s) => !s.is_empty(),
            _ => true,
        }
    }

    /// `typeof v === 'object'` for a non-null value.
    pub fn is_object(&self) -> bool {
        !matches!(self, Val::Null | Val::Bool(_) | Val::Num(_) | Val::Str(_))
    }

    /// JavaScript `String(v)`.
    pub fn js_string(&self) -> String {
        match self {
            Val::Null => "null".into(),
            Val::Bool(b) => b.to_string(),
            Val::Num(n) | Val::Double(n) => dblumi_driver::value::js_number_string(*n),
            Val::Int32(n) => n.to_string(),
            Val::Str(s) | Val::Symbol(s) => s.clone(),
            Val::Arr(a) => a
                .iter()
                .map(|v| if v.is_null() { String::new() } else { v.js_string() })
                .collect::<Vec<_>>()
                .join(","),
            Val::ObjectId(o) => o.to_hex(),
            Val::Date(d) => jsdate::to_js_string(*d),
            Val::Long(l) => l.to_string(),
            Val::Decimal(d) => d.to_string(),
            Val::Binary { bytes, .. } => String::from_utf8_lossy(bytes).into_owned(),
            Val::Uuid(b) => uuid_hex(b),
            Val::Timestamp { t, i } => ((u64::from(*t) << 32) | u64::from(*i)).to_string(),
            Val::JsRegex { source, flags } => format!("/{source}/{flags}"),
            Val::Obj(_) | Val::DbRef(_) | Val::Regex { .. } | Val::MinKey | Val::MaxKey | Val::Code(_) => "[object Object]".into(),
        }
    }

    /// JavaScript `Number(v)`.
    pub fn js_number(&self) -> f64 {
        match self {
            Val::Null => 0.0,
            Val::Bool(b) => f64::from(u8::from(*b)),
            Val::Num(n) | Val::Double(n) => *n,
            Val::Int32(n) => f64::from(*n),
            Val::Date(d) => d.map_or(f64::NAN, |d| d as f64),
            Val::Obj(_)
            | Val::DbRef(_)
            | Val::JsRegex { .. }
            | Val::Regex { .. }
            | Val::MinKey
            | Val::MaxKey
            | Val::Code(_) => f64::NAN,
            other => dblumi_driver::value::js_to_number(&Value::String(other.js_string())),
        }
    }

    /// The value `JSON.stringify` writes (toJSON of the js-bson classes).
    pub fn to_json_shape(&self) -> Val {
        match self {
            Val::Num(n) | Val::Double(n) => {
                if n.is_finite() {
                    Val::Num(if *n == 0.0 { 0.0 } else { *n })
                } else {
                    Val::Null
                }
            }
            Val::Int32(n) => Val::Num(f64::from(*n)),
            Val::Arr(a) => Val::Arr(a.iter().map(Val::to_json_shape).collect()),
            Val::Obj(o) => Val::Obj(o.iter().map(|(k, v)| (k.clone(), v.to_json_shape())).collect()),
            Val::ObjectId(o) => Val::Str(o.to_hex()),
            Val::Date(d) => d.and_then(jsdate::to_iso).map_or(Val::Null, Val::Str),
            Val::Long(l) => Val::Obj(
                Obj::new()
                    .with("low", Val::Num(f64::from(*l as i32)))
                    .with("high", Val::Num(f64::from((*l >> 32) as i32)))
                    .with("unsigned", Val::Bool(false)),
            ),
            Val::Decimal(d) => Val::Obj(Obj::new().with("$numberDecimal", Val::Str(d.to_string()))),
            Val::Binary { bytes, .. } => Val::Str(base64_encode(bytes)),
            Val::Uuid(b) => Val::Str(uuid_hex(b)),
            Val::Timestamp { t, i } => Val::Obj(
                Obj::new().with("$timestamp", Val::Str(((u64::from(*t) << 32) | u64::from(*i)).to_string())),
            ),
            Val::Regex { pattern, options } => Val::Obj(
                Obj::new().with("pattern", Val::Str(pattern.clone())).with("options", Val::Str(options.clone())),
            ),
            Val::MinKey | Val::MaxKey => Val::Obj(Obj::new()),
            Val::Code(c) => Val::Obj(Obj::new().with("code", Val::Str(c.clone()))),
            Val::Symbol(s) => Val::Str(s.clone()),
            Val::JsRegex { .. } => Val::Obj(Obj::new()),
            Val::DbRef(o) => Val::Obj(o.clone()).to_json_shape(),
            Val::Null | Val::Bool(_) | Val::Str(_) => self.clone(),
        }
    }

    /// `JSON.stringify(v)`.
    pub fn json_text(&self) -> String {
        serde_json::to_string(&self.to_json_shape().to_json_value()).unwrap_or_default()
    }

    /// `JSON.parse(JSON.stringify(v))` as serde JSON.
    pub fn to_json(&self) -> Value {
        self.to_json_shape().to_json_value()
    }

    /// Converts a JSON-shaped value (see [`Val::to_json_shape`]) to serde JSON.
    fn to_json_value(&self) -> Value {
        match self {
            Val::Null => Value::Null,
            Val::Bool(b) => Value::Bool(*b),
            Val::Num(n) => dblumi_driver::value::js_num(*n),
            Val::Str(s) => Value::String(s.clone()),
            Val::Arr(a) => Value::Array(a.iter().map(Val::to_json_value).collect()),
            Val::Obj(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), v.to_json_value())).collect()),
            other => other.to_json_shape().to_json_value(),
        }
    }
}

pub fn base64_encode(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// `Buffer.from(s, 'base64')`: accepts the base64 and base64url alphabets,
/// skips any other character and stops at the first `=`.
pub fn base64_decode_lenient(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

/// ECMAScript `ToInt32`.
pub fn to_int32(n: f64) -> i32 {
    if !n.is_finite() {
        return 0;
    }
    let m = n.trunc().rem_euclid(4_294_967_296.0);
    (m as u32) as i32
}

/// ECMAScript `ToUint32`.
pub fn to_uint32(n: f64) -> u32 {
    to_int32(n) as u32
}

/// JavaScript `parseInt(s, radix)`.
pub fn parse_int(s: &str, radix: u32) -> f64 {
    let t = s.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let (neg, t) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let t = if radix == 16 { t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t) } else { t };
    let mut n = 0f64;
    let mut any = false;
    for c in t.chars() {
        let Some(d) = c.to_digit(radix) else { break };
        n = n * f64::from(radix) + f64::from(d);
        any = true;
    }
    if !any {
        return f64::NAN;
    }
    if neg {
        -n
    } else {
        n
    }
}

/// js-bson `Long.fromNumber` (signed, saturating).
pub fn long_from_number(n: f64) -> i64 {
    if n.is_nan() {
        0
    } else if n <= -9_223_372_036_854_775_808.0 {
        i64::MIN
    } else if n + 1.0 >= 9_223_372_036_854_775_808.0 {
        i64::MAX
    } else {
        n.trunc() as i64
    }
}

/// js-bson `Long.fromString(str)` (radix 10, signed).
pub fn long_from_string(s: &str) -> Result<i64, String> {
    if s == "NaN" || s == "Infinity" || s == "+Infinity" || s == "-Infinity" {
        return Ok(0);
    }
    fn inner(s: &[u16]) -> Result<i64, String> {
        if s.is_empty() {
            return Err("empty string".into());
        }
        match s.iter().position(|c| *c == u16::from(b'-')) {
            Some(p) if p > 0 => return Err("interior hyphen".into()),
            Some(_) => return Ok(inner(&s[1..])?.wrapping_neg()),
            None => {}
        }
        let mut result: i64 = 0;
        let mut i = 0;
        while i < s.len() {
            let size = (s.len() - i).min(8);
            let chunk = String::from_utf16_lossy(&s[i..i + size]);
            let value = long_from_number(parse_int(&chunk, 10));
            let power = 10i64.pow(size as u32);
            result = result.wrapping_mul(power).wrapping_add(value);
            i += 8;
        }
        Ok(result)
    }
    inner(&s.encode_utf16().collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_key_order() {
        let mut o = Obj::new();
        o.set("b", Val::Num(1.0));
        o.set("2", Val::Num(2.0));
        o.set("a", Val::Num(3.0));
        o.set("1", Val::Num(4.0));
        o.set("b", Val::Num(5.0));
        o.set("01", Val::Num(6.0));
        let keys: Vec<_> = o.keys().cloned().collect();
        assert_eq!(keys, ["1", "2", "b", "a", "01"]);
        assert_eq!(o.get("b"), Some(&Val::Num(5.0)));
    }

    #[test]
    fn long_parsing() {
        assert_eq!(long_from_string("9007199254740993"), Ok(9_007_199_254_740_993));
        assert_eq!(long_from_string("-42"), Ok(-42));
        assert_eq!(long_from_string("NaN"), Ok(0));
        assert_eq!(long_from_string(""), Err("empty string".into()));
        assert_eq!(long_from_string("1-2"), Err("interior hyphen".into()));
        assert_eq!(long_from_string("12abc"), Ok(12));
    }

    #[test]
    fn conversions() {
        assert_eq!(to_int32(4_294_967_297.0), 1);
        assert_eq!(to_int32(-1.5), -1);
        assert_eq!(to_uint32(-1.0), u32::MAX);
        assert_eq!(base64_decode_lenient("YW I=garbage"), b"ab");
        assert_eq!(parse_int("04", 16), 4.0);
        assert!(parse_int("zz", 16).is_nan());
        assert_eq!(Val::Arr(vec![Val::Num(1.0), Val::Null, Val::Str("x".into())]).js_string(), "1,,x");
        assert_eq!(Val::Str(" 12 ".into()).js_number(), 12.0);
    }
}
