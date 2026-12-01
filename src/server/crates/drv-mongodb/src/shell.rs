//! Parser for the subset of mongosh syntax dblumi runs against MongoDB
//! (port of `lib/mongo-shell.ts`).
//!
//! Nothing is ever evaluated as JavaScript: the input is scanned into literal
//! values (objects, arrays, strings, numbers, regexes, BSON constructors such as
//! `ObjectId("…")`) and a call chain (`db.<collection>.<method>(…).<modifier>(…)`).
//! Method names are only collected here; the executor decides which ones are
//! allowed. Variables, functions and arbitrary expressions are rejected.

use mongodb::bson::oid::ObjectId;
use mongodb::bson::Decimal128;
use serde_json::Value;

use crate::ejson;
use crate::jsdate;
use crate::val::{long_from_string, to_int32, to_uint32, uuid_from_str, Obj, Val, UUID_STRING_ERROR};

/// `MongoShellSyntaxError`: `message` already ends with `(position N)`.
#[derive(Clone, Debug, PartialEq)]
pub struct ShellSyntaxError {
    pub message: String,
    /// 0-based UTF-16 offset.
    pub position: usize,
}

impl std::fmt::Display for ShellSyntaxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ShellSyntaxError {}

type R<T> = Result<T, ShellSyntaxError>;

#[derive(Clone, Debug, PartialEq)]
pub struct MongoCall {
    pub method: String,
    pub args: Vec<Val>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShowTarget {
    Dbs,
    Collections,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MongoCommand {
    Show(ShowTarget),
    /// `db.<method>(…)`: database-level helpers (getCollectionNames, runCommand…).
    Db { database: Option<String>, call: MongoCall, chain: Vec<MongoCall> },
    /// `db.<collection>.<method>(…).<modifier>(…)…`
    Collection { database: Option<String>, collection: String, call: MongoCall, chain: Vec<MongoCall> },
}

impl MongoCommand {
    pub fn call(&self) -> Option<&MongoCall> {
        match self {
            MongoCommand::Show(_) => None,
            MongoCommand::Db { call, .. } | MongoCommand::Collection { call, .. } => Some(call),
        }
    }

    pub fn chain(&self) -> &[MongoCall] {
        match self {
            MongoCommand::Show(_) => &[],
            MongoCommand::Db { chain, .. } | MongoCommand::Collection { chain, .. } => chain,
        }
    }
}

/// Single-key objects in MongoDB Extended JSON ({"$oid": "…"}, {"$date": "…"}…).
const EJSON_KEYS: [&str; 14] = [
    "$oid",
    "$date",
    "$numberLong",
    "$numberInt",
    "$numberDouble",
    "$numberDecimal",
    "$binary",
    "$uuid",
    "$regularExpression",
    "$timestamp",
    "$minKey",
    "$maxKey",
    "$symbol",
    "$code",
];

fn is_ejson_key(k: &str) -> bool {
    EJSON_KEYS.contains(&k)
}

fn ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == '$'
}

fn ident_part(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

struct Scanner {
    src: Vec<char>,
    pos: usize,
}

impl Scanner {
    fn new(src: &str) -> Self {
        Self { src: src.chars().collect(), pos: 0 }
    }

    fn at(&self, i: usize) -> Option<char> {
        self.src.get(i).copied()
    }

    fn fail_at<T>(&self, message: impl AsRef<str>, at: usize) -> R<T> {
        let utf16: usize = self.src[..at.min(self.src.len())].iter().map(|c| c.len_utf16()).sum();
        Err(ShellSyntaxError { message: format!("{} (position {})", message.as_ref(), utf16 + 1), position: utf16 })
    }

    fn fail<T>(&self, message: impl AsRef<str>) -> R<T> {
        self.fail_at(message, self.pos)
    }

    /// Skips whitespace and `//` / `/* */` comments.
    fn skip_trivia(&mut self) -> R<()> {
        while let Some(c) = self.at(self.pos) {
            if matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{0c}' | '\u{0b}' | '\u{a0}' | '\u{feff}') {
                self.pos += 1;
            } else if c == '/' && self.at(self.pos + 1) == Some('/') {
                while self.at(self.pos).is_some_and(|c| c != '\n') {
                    self.pos += 1;
                }
            } else if c == '/' && self.at(self.pos + 1) == Some('*') {
                let mut i = self.pos + 2;
                loop {
                    if i + 1 >= self.src.len() {
                        return self.fail("Commentaire /* non fermé");
                    }
                    if self.src[i] == '*' && self.src[i + 1] == '/' {
                        break;
                    }
                    i += 1;
                }
                self.pos = i + 2;
            } else {
                return Ok(());
            }
        }
        Ok(())
    }

    fn peek(&mut self) -> R<Option<char>> {
        self.skip_trivia()?;
        Ok(self.at(self.pos))
    }

    fn eof(&mut self) -> R<bool> {
        Ok(self.peek()?.is_none())
    }

    fn try_consume(&mut self, ch: char) -> R<bool> {
        if self.peek()? == Some(ch) {
            self.pos += 1;
            return Ok(true);
        }
        Ok(false)
    }

    fn expect(&mut self, ch: char, what: Option<&str>) -> R<()> {
        if !self.try_consume(ch)? {
            let found = self.peek()?;
            let what = what.map_or_else(|| format!("'{ch}'"), str::to_string);
            let found = found.map_or_else(|| "fin de la commande".to_string(), |f| format!("'{f}'"));
            return self.fail(format!("{what} attendu, trouvé {found}"));
        }
        Ok(())
    }

    fn read_identifier(&mut self) -> R<Option<String>> {
        self.skip_trivia()?;
        if !self.at(self.pos).is_some_and(ident_start) {
            return Ok(None);
        }
        let start = self.pos;
        self.pos += 1;
        while self.at(self.pos).is_some_and(ident_part) {
            self.pos += 1;
        }
        Ok(Some(self.src[start..self.pos].iter().collect()))
    }

    fn read_string(&mut self) -> R<String> {
        self.skip_trivia()?;
        let quote = match self.at(self.pos) {
            Some(q @ ('"' | '\'' | '`')) => q,
            _ => return self.fail("Chaîne de caractères attendue"),
        };
        let start = self.pos;
        self.pos += 1;
        let mut out = String::new();
        while let Some(c) = self.at(self.pos) {
            if c == quote {
                self.pos += 1;
                return Ok(out);
            }
            if quote == '`' && c == '$' && self.at(self.pos + 1) == Some('{') {
                return self.fail("Les expressions ${…} des templates ne sont pas supportées");
            }
            if (c == '\n' || c == '\r') && quote != '`' {
                return self.fail_at("Chaîne non fermée", start);
            }
            if c == '\\' {
                self.read_escape(&mut out)?;
                continue;
            }
            out.push(c);
            self.pos += 1;
        }
        self.fail_at("Chaîne non fermée", start)
    }

    fn hex_run(&self, from: usize, len: usize) -> Option<u32> {
        if from + len > self.src.len() {
            return None;
        }
        let s: String = self.src[from..from + len].iter().collect();
        if !s.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(&s, 16).ok()
    }

    fn read_escape(&mut self, out: &mut String) -> R<()> {
        self.pos += 1; // backslash
        let Some(c) = self.at(self.pos) else { return self.fail("Échappement incomplet") };
        self.pos += 1;
        match c {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            'b' => out.push('\u{08}'),
            'f' => out.push('\u{0c}'),
            'v' => out.push('\u{0b}'),
            '0' => out.push('\0'),
            '\r' => {
                if self.at(self.pos) == Some('\n') {
                    self.pos += 1;
                }
            }
            '\n' => {}
            'x' => {
                let Some(code) = self.hex_run(self.pos, 2) else { return self.fail("Échappement \\x invalide") };
                self.pos += 2;
                out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
            }
            'u' => {
                if self.at(self.pos) == Some('{') {
                    let end = self.src[self.pos..].iter().position(|c| *c == '}').map(|i| self.pos + i);
                    let code = end.and_then(|end| {
                        let len = end - self.pos - 1;
                        if (1..=6).contains(&len) {
                            self.hex_run(self.pos + 1, len)
                        } else {
                            None
                        }
                    });
                    match (code, end) {
                        (Some(code), Some(end)) if code <= 0x10ffff => {
                            self.pos = end + 1;
                            out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                        }
                        _ => return self.fail("Échappement \\u{…} invalide"),
                    }
                    return Ok(());
                }
                let Some(code) = self.hex_run(self.pos, 4) else { return self.fail("Échappement \\u invalide") };
                self.pos += 4;
                if (0xd800..0xdc00).contains(&code)
                    && self.at(self.pos) == Some('\\')
                    && self.at(self.pos + 1) == Some('u')
                {
                    if let Some(low) = self.hex_run(self.pos + 2, 4).filter(|l| (0xdc00..0xe000).contains(l)) {
                        self.pos += 6;
                        let cp = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                        out.push(char::from_u32(cp).unwrap_or('\u{fffd}'));
                        return Ok(());
                    }
                }
                // A lone surrogate cannot live in a Rust string.
                out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
            }
            other => out.push(other),
        }
        Ok(())
    }

    fn read_number(&mut self) -> R<f64> {
        self.skip_trivia()?;
        let start = self.pos;
        let s = &self.src;
        let digits_from = |from: usize, ok: &dyn Fn(char) -> bool| -> usize {
            let mut i = from;
            while i < s.len() && ok(s[i]) {
                i += 1;
            }
            i
        };
        let mut value = None;
        if s.get(start) == Some(&'0') {
            let radix = match s.get(start + 1) {
                Some('x' | 'X') => 16,
                Some('o' | 'O') => 8,
                Some('b' | 'B') => 2,
                _ => 0,
            };
            if radix != 0 {
                let end = digits_from(start + 2, &|c| c.is_digit(radix));
                if end > start + 2 {
                    let mut n = 0f64;
                    for c in &s[start + 2..end] {
                        n = n * f64::from(radix) + f64::from(c.to_digit(radix).unwrap_or(0));
                    }
                    value = Some((n, end));
                }
            }
        }
        if value.is_none() {
            let mut i = digits_from(start, &|c| c.is_ascii_digit());
            let ok = if i > start {
                if s.get(i) == Some(&'.') {
                    i = digits_from(i + 1, &|c| c.is_ascii_digit());
                }
                true
            } else if s.get(i) == Some(&'.') && s.get(i + 1).is_some_and(char::is_ascii_digit) {
                i = digits_from(i + 1, &|c| c.is_ascii_digit());
                true
            } else {
                false
            };
            if ok {
                if matches!(s.get(i), Some('e' | 'E')) {
                    let mut j = i + 1;
                    if matches!(s.get(j), Some('+' | '-')) {
                        j += 1;
                    }
                    let end = digits_from(j, &|c| c.is_ascii_digit());
                    if end > j {
                        i = end;
                    }
                }
                let text: String = s[start..i].iter().collect();
                value = Some((text.parse::<f64>().unwrap_or(f64::NAN), i));
            }
        }
        let Some((n, end)) = value else { return self.fail("Nombre attendu") };
        self.pos = end;
        if self.at(self.pos).is_some_and(ident_part) {
            return self.fail("Nombre invalide");
        }
        Ok(n)
    }

    /// `/pattern/flags`, only called where a value is expected.
    fn read_regex(&mut self) -> R<Val> {
        let start = self.pos;
        self.pos += 1; // opening slash
        let mut pattern = String::new();
        let mut in_class = false;
        while let Some(c) = self.at(self.pos) {
            if c == '\n' || c == '\r' {
                break;
            }
            if c == '\\' {
                pattern.push(c);
                if let Some(n) = self.at(self.pos + 1) {
                    pattern.push(n);
                }
                self.pos += 2;
                continue;
            }
            if c == '[' {
                in_class = true;
            } else if c == ']' {
                in_class = false;
            } else if c == '/' && !in_class {
                self.pos += 1;
                let mut flags = String::new();
                while let Some(f) = self.at(self.pos).filter(char::is_ascii_lowercase) {
                    flags.push(f);
                    self.pos += 1;
                }
                return match make_regex(&pattern, &flags) {
                    Ok(v) => Ok(v),
                    Err(e) => self.fail_at(e, start),
                };
            }
            pattern.push(c);
            self.pos += 1;
        }
        self.fail_at("Expression régulière non fermée", start)
    }
}

/// Flags valid in BSON are i, m, s, u, x (l is legacy); JS-only g/y/d are dropped.
fn make_regex(pattern: &str, flags: &str) -> Result<Val, String> {
    let invalid: String = flags.chars().filter(|c| !"imsuxgyld".contains(*c)).collect();
    if !invalid.is_empty() {
        return Err(format!("Option d'expression régulière invalide : '{invalid}'"));
    }
    if pattern.contains('\0') {
        return Err(format!(
            "BSON Regex patterns cannot contain null bytes, found: {}",
            serde_json::to_string(pattern).unwrap_or_default()
        ));
    }
    let mut chars: Vec<char> = flags.chars().filter(|c| !"gyd".contains(*c)).collect();
    chars.sort_unstable();
    chars.dedup();
    Ok(Val::Regex { pattern: pattern.to_string(), options: chars.into_iter().collect() })
}

struct Parser {
    s: Scanner,
}

impl Parser {
    fn parse_value(&mut self, ejson: bool) -> R<Val> {
        let Some(c) = self.s.peek()? else { return self.s.fail("Valeur attendue, trouvé fin de la commande") };
        match c {
            '{' => return self.parse_object(ejson),
            '[' => return self.parse_array(ejson),
            '"' | '\'' | '`' => return self.s.read_string().map(Val::Str),
            '/' => return self.s.read_regex(),
            '-' | '+' => {
                self.s.pos += 1;
                let n = if self.s.peek()? == Some('I') {
                    let id = self.s.read_identifier()?;
                    if id.as_deref() != Some("Infinity") {
                        return self.s.fail(format!("Nombre attendu après '{c}'"));
                    }
                    f64::INFINITY
                } else {
                    self.s.read_number()?
                };
                return Ok(Val::Num(if c == '-' { -n } else { n }));
            }
            _ if c.is_ascii_digit() || c == '.' => return self.s.read_number().map(Val::Num),
            _ => {}
        }
        let at = self.s.pos;
        let Some(ident) = self.s.read_identifier()? else {
            return self.s.fail(format!("Caractère inattendu '{c}'"));
        };
        match ident.as_str() {
            "true" => Ok(Val::Bool(true)),
            "false" => Ok(Val::Bool(false)),
            "null" | "undefined" => Ok(Val::Null),
            "NaN" => Ok(Val::Num(f64::NAN)),
            "Infinity" => Ok(Val::Num(f64::INFINITY)),
            "new" => {
                let Some(ctor) = self.s.read_identifier()? else {
                    return self.s.fail("Constructeur attendu après new");
                };
                self.parse_constructor(&ctor, at)
            }
            _ => {
                if self.s.peek()? == Some('(') {
                    return self.parse_constructor(&ident, at);
                }
                self.s.fail_at(
                    format!("Identifiant inattendu '{ident}' : les variables et expressions JavaScript ne sont pas supportées"),
                    at,
                )
            }
        }
    }

    fn parse_args(&mut self) -> R<Vec<Val>> {
        self.s.expect('(', None)?;
        let mut args = Vec::new();
        while !self.s.try_consume(')')? {
            args.push(self.parse_value(true)?);
            if !self.s.try_consume(',')? {
                self.s.expect(')', Some("',' ou ')'"))?;
                break;
            }
        }
        Ok(args)
    }

    fn parse_object(&mut self, ejson: bool) -> R<Val> {
        self.s.expect('{', None)?;
        let mut obj = Obj::new();
        let mut key_count = 0usize;
        let mut first_key = String::new();
        while !self.s.try_consume('}')? {
            let c = self.s.peek()?;
            let key = match c {
                Some('"' | '\'' | '`') => self.s.read_string()?,
                Some(d) if d.is_ascii_digit() => dblumi_driver::value::js_number_string(self.s.read_number()?),
                _ => match self.s.read_identifier()? {
                    Some(id) => id,
                    None => {
                        let found = c.map(String::from).unwrap_or_default();
                        return self.s.fail(format!("Nom de champ attendu, trouvé '{found}'"));
                    }
                },
            };
            self.s.expect(':', None)?;
            // Inside an EJSON wrapper the payload is plain JSON ({"$date": {"$numberLong": "…"}}).
            let is_wrapper = ejson && is_ejson_key(&key);
            let value = self.parse_value(!is_wrapper && ejson)?;
            if key_count == 0 {
                first_key.clone_from(&key);
            }
            key_count += 1;
            obj.set(key, value);
            if !self.s.try_consume(',')? {
                self.s.expect('}', Some("',' ou '}'"))?;
                break;
            }
        }
        if ejson && key_count == 1 && is_ejson_key(&first_key) {
            return match ejson::deserialize(Val::Obj(obj)) {
                Ok(v) => Ok(v),
                Err(e) => self.s.fail(format!("Valeur Extended JSON invalide : {e}")),
            };
        }
        Ok(Val::Obj(obj))
    }

    fn parse_array(&mut self, ejson: bool) -> R<Val> {
        self.s.expect('[', None)?;
        let mut arr = Vec::new();
        while !self.s.try_consume(']')? {
            arr.push(self.parse_value(ejson)?);
            if !self.s.try_consume(',')? {
                self.s.expect(']', Some("',' ou ']'"))?;
                break;
            }
        }
        Ok(Val::Arr(arr))
    }

    fn parse_constructor(&mut self, name: &str, at: usize) -> R<Val> {
        let args = if self.s.peek()? == Some('(') { self.parse_args()? } else { Vec::new() };
        let s = &self.s;
        let fail = |msg: String| -> R<Val> { s.fail_at(msg, at) };
        let str_arg = |i: usize, what: &str| -> R<String> {
            match args.get(i) {
                Some(Val::Str(v)) => Ok(v.clone()),
                _ => s.fail_at(format!("{name}() : {what} attendu"), at),
            }
        };
        let num_arg = |i: usize, what: &str| -> R<f64> {
            match args.get(i) {
                Some(Val::Num(n)) => Ok(*n),
                Some(Val::Str(v)) if !v.trim().is_empty() => {
                    let n = dblumi_driver::value::js_to_number(&Value::String(v.clone()));
                    if n.is_nan() {
                        s.fail_at(format!("{name}() : {what} attendu"), at)
                    } else {
                        Ok(n)
                    }
                }
                _ => s.fail_at(format!("{name}() : {what} attendu"), at),
            }
        };
        // Errors of the BSON constructors themselves are reported as "name() : message".
        let wrapped = |msg: String| -> R<Val> { s.fail_at(format!("{name}() : {msg}"), at) };
        match name {
            "ObjectId" | "ObjectID" => {
                if args.is_empty() {
                    return Ok(Val::ObjectId(ObjectId::new()));
                }
                let hex = str_arg(0, "identifiant hexadécimal de 24 caractères")?;
                match ObjectId::parse_str(&hex) {
                    Ok(oid) if hex.len() == 24 => Ok(Val::ObjectId(oid)),
                    _ => fail(format!("ObjectId invalide : '{hex}'")),
                }
            }
            "ISODate" | "Date" => {
                if args.is_empty() {
                    return Ok(Val::Date(Some(chrono::Utc::now().timestamp_millis())));
                }
                let ms = match &args[0] {
                    Val::Str(v) => jsdate::parse(v),
                    Val::Num(n) => jsdate::time_clip(*n),
                    _ => return fail(format!("{name}() : date ISO ou timestamp attendu")),
                };
                match ms {
                    Some(ms) => Ok(Val::Date(Some(ms))),
                    None => fail(format!("Date invalide : '{}'", args[0].js_string())),
                }
            }
            "NumberLong" | "Long" => {
                let text = match args.first() {
                    None | Some(Val::Null) => "0".to_string(),
                    Some(v) => v.js_string(),
                };
                match long_from_string(&text) {
                    Ok(l) => Ok(Val::Long(l)),
                    Err(e) => wrapped(e),
                }
            }
            "NumberInt" | "Int32" => Ok(Val::Int32(to_int32(num_arg(0, "entier")?))),
            "Double" => Ok(Val::Double(num_arg(0, "nombre")?)),
            "Number" => Ok(Val::Num(num_arg(0, "nombre")?)),
            "NumberDecimal" | "Decimal128" => {
                let text = match args.first() {
                    None | Some(Val::Null) => "0".to_string(),
                    Some(v) => v.js_string(),
                };
                match decimal_from_string(&text) {
                    Ok(d) => Ok(Val::Decimal(d)),
                    Err(e) => wrapped(e),
                }
            }
            "UUID" => {
                if args.is_empty() {
                    return Ok(Val::Uuid(*uuid::Uuid::new_v4().as_bytes()));
                }
                let text = str_arg(0, "UUID")?;
                match uuid_from_str(&text) {
                    Some(bytes) => Ok(Val::Uuid(bytes)),
                    None => wrapped(UUID_STRING_ERROR.to_string()),
                }
            }
            "BinData" => {
                let subtype = num_arg(0, "sous-type")?;
                let data = str_arg(1, "contenu base64")?;
                let bytes = crate::val::base64_decode_lenient(&data);
                Ok(Val::Binary { subtype: (to_uint32(subtype) & 0xff) as u8, bytes })
            }
            "Timestamp" => {
                let (t, i) = match args.first() {
                    Some(Val::Obj(o)) => (
                        o.present("t").map_or(0.0, Val::js_number),
                        o.present("i").map_or(0.0, Val::js_number),
                    ),
                    _ => (num_arg(0, "secondes")?, if args.len() > 1 { num_arg(1, "incrément")? } else { 0.0 }),
                };
                match timestamp_from(t, i) {
                    Ok(v) => Ok(v),
                    Err(e) => wrapped(e),
                }
            }
            "RegExp" => {
                let pattern = str_arg(0, "motif")?;
                let flags = if args.len() > 1 { str_arg(1, "options")? } else { String::new() };
                match make_regex(&pattern, &flags) {
                    Ok(v) => Ok(v),
                    Err(e) if e.starts_with("Option") => fail(e),
                    Err(e) => wrapped(e),
                }
            }
            "MinKey" => Ok(Val::MinKey),
            "MaxKey" => Ok(Val::MaxKey),
            "Code" => Ok(Val::Code(str_arg(0, "code")?)),
            _ => fail(format!("Fonction non supportée : {name}()")),
        }
    }
}

/// js-bson `new Timestamp({ t, i })` with numeric `t` and `i`.
pub(crate) fn timestamp_from(t: f64, i: f64) -> Result<Val, String> {
    if t < 0.0 || t.is_nan() {
        return Err("Timestamp constructed from { t, i } must provide a positive t".into());
    }
    if i < 0.0 || i.is_nan() {
        return Err("Timestamp constructed from { t, i } must provide a positive i".into());
    }
    if t > 4_294_967_295.0 {
        return Err("Timestamp constructed from { t, i } must provide t equal or less than uint32 max".into());
    }
    if i > 4_294_967_295.0 {
        return Err("Timestamp constructed from { t, i } must provide i equal or less than uint32 max".into());
    }
    Ok(Val::Timestamp { t: to_uint32(t), i: to_uint32(i) })
}

/// js-bson `Decimal128.fromString`.
pub(crate) fn decimal_from_string(s: &str) -> Result<Decimal128, String> {
    s.parse::<Decimal128>().map_err(|e| format!("\"{s}\" is not a valid Decimal128 string - {e}"))
}

const SHOW_TARGETS: [(&str, ShowTarget); 4] = [
    ("dbs", ShowTarget::Dbs),
    ("databases", ShowTarget::Dbs),
    ("collections", ShowTarget::Collections),
    ("tables", ShowTarget::Collections),
];

/// Parses one mongosh statement. A trailing `;` is accepted; anything after it
/// is not: statements are split client-side, one request per statement.
pub fn parse_mongo_command(input: &str) -> Result<MongoCommand, ShellSyntaxError> {
    let mut p = Parser { s: Scanner::new(input) };

    let first = p.s.read_identifier()?;
    if first.as_deref() == Some("show") {
        let what = p.s.read_identifier()?;
        let target = what.and_then(|w| SHOW_TARGETS.iter().find(|(k, _)| *k == w).map(|(_, t)| *t));
        let Some(target) = target else { return p.s.fail("Utilisez show dbs ou show collections") };
        finish(&mut p.s)?;
        return Ok(MongoCommand::Show(target));
    }
    if first.as_deref() == Some("use") {
        return p.s.fail_at(
            "'use <base>' n'est pas supporté : changez de base avec le sélecteur de la connexion, ou utilisez db.getSiblingDB('<base>')",
            0,
        );
    }
    if first.as_deref() != Some("db") {
        return p.s.fail_at("Une commande MongoDB commence par db. — par exemple db.users.find({})", 0);
    }

    let mut database: Option<String> = None;
    let mut collection: Option<String> = None;
    let mut call: Option<MongoCall> = None;
    let mut chain: Vec<MongoCall> = Vec::new();
    let mut names: Vec<String> = Vec::new();

    loop {
        let c = p.s.peek()?;
        if c == Some('.') {
            p.s.pos += 1;
            let Some(name) = p.s.read_identifier()? else {
                return p.s.fail("Nom de collection ou de méthode attendu après le point");
            };
            names.push(name);
        } else if c == Some('[') && call.is_none() {
            p.s.pos += 1;
            names.push(p.s.read_string()?);
            p.s.expect(']', None)?;
        } else if c == Some('(') {
            let at = p.s.pos;
            let args = p.parse_args()?;
            if names.is_empty() {
                return p.s.fail_at("Appel de méthode inattendu", at);
            }
            let first_arg = match args.first() {
                Some(Val::Str(s)) if !s.is_empty() => Some(s.clone()),
                _ => None,
            };
            if call.is_some() {
                if names.len() != 1 {
                    return p.s.fail_at(format!("Méthode inattendue : {}", names.join(".")), at);
                }
                chain.push(MongoCall { method: names[0].clone(), args });
            } else if collection.is_none() && names.len() == 1 && names[0] == "getSiblingDB" {
                if database.is_some() {
                    return p.s.fail_at("getSiblingDB() ne peut apparaître qu’une fois", at);
                }
                let Some(name) = first_arg else { return p.s.fail_at("getSiblingDB() attend un nom de base", at) };
                database = Some(name);
            } else if collection.is_none() && names.len() == 1 && names[0] == "getCollection" {
                let Some(name) = first_arg else {
                    return p.s.fail_at("getCollection() attend un nom de collection", at);
                };
                collection = Some(name);
            } else if collection.is_none() && names.len() == 1 {
                call = Some(MongoCall { method: names[0].clone(), args });
            } else {
                // db.a.b.find() targets the collection "a.b", exactly like mongosh.
                let method = names.pop().unwrap_or_default();
                let prefix = names.join(".");
                let coll = match collection.take() {
                    None => prefix,
                    Some(c) if !prefix.is_empty() => format!("{c}.{prefix}"),
                    Some(c) => c,
                };
                if coll.is_empty() {
                    return p.s.fail_at("Nom de collection vide", at);
                }
                collection = Some(coll);
                call = Some(MongoCall { method, args });
            }
            names.clear();
        } else {
            break;
        }
    }

    let Some(call) = call.filter(|_| names.is_empty()) else {
        return p.s.fail("Appel de méthode attendu — par exemple db.users.find({})");
    };
    finish(&mut p.s)?;

    Ok(match collection {
        None => MongoCommand::Db { database, call, chain },
        Some(collection) => MongoCommand::Collection { database, collection, call, chain },
    })
}

fn finish(s: &mut Scanner) -> R<()> {
    s.try_consume(';')?;
    if !s.eof()? {
        return s.fail("Une seule commande par exécution : séparez les commandes par un point-virgule");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coll(src: &str) -> (Option<String>, String, MongoCall, Vec<MongoCall>) {
        match parse_mongo_command(src).unwrap() {
            MongoCommand::Collection { database, collection, call, chain } => (database, collection, call, chain),
            other => panic!("expected a collection command, got {other:?}"),
        }
    }

    fn obj(pairs: Vec<(&str, Val)>) -> Val {
        Val::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }

    fn num(n: f64) -> Val {
        Val::Num(n)
    }

    fn arg(literal: &str) -> Val {
        coll(&format!("db.c.find({literal})")).2.args.remove(0)
    }

    fn rejects(src: &str, needle: Option<&str>) {
        let err = parse_mongo_command(src).expect_err(src);
        if let Some(n) = needle {
            assert!(err.message.contains(n), "{src}: {}", err.message);
        }
    }

    #[test]
    fn parses_collection_call() {
        let (db, c, call, chain) = coll("db.users.find({ age: { $gt: 30 } })");
        assert_eq!(c, "users");
        assert_eq!(call.method, "find");
        assert_eq!(call.args, vec![obj(vec![("age", obj(vec![("$gt", num(30.0))]))])]);
        assert!(chain.is_empty());
        assert_eq!(db, None);
    }

    #[test]
    fn collects_cursor_modifiers_in_order() {
        let (_, _, _, chain) = coll("db.users.find({}).sort({ name: 1 }).skip(5).limit(10)");
        assert_eq!(chain.iter().map(|c| c.method.as_str()).collect::<Vec<_>>(), ["sort", "skip", "limit"]);
        assert_eq!(chain[2].args, vec![num(10.0)]);
    }

    #[test]
    fn accepts_modifiers_on_following_lines() {
        let (_, c, _, chain) = coll("db.orders\n  .find({ status: \"paid\" })\n  .sort({ total: -1 })");
        assert_eq!(c, "orders");
        assert_eq!(chain[0].method, "sort");
    }

    #[test]
    fn dotted_names_are_a_collection_name() {
        let (_, c, call, _) = coll("db.system.profile.find()");
        assert_eq!(c, "system.profile");
        assert_eq!(call, MongoCall { method: "find".into(), args: vec![] });
    }

    #[test]
    fn get_collection_and_bracket_access() {
        assert_eq!(coll("db.getCollection('my-coll').countDocuments()").1, "my-coll");
        assert_eq!(coll("db[\"2024 sales\"].find()").1, "2024 sales");
    }

    #[test]
    fn get_sibling_db() {
        let (db, c, _, _) = coll("db.getSiblingDB('analytics').events.find()");
        assert_eq!(db.as_deref(), Some("analytics"));
        assert_eq!(c, "events");
    }

    #[test]
    fn database_level_helpers() {
        assert_eq!(
            parse_mongo_command("db.getCollectionNames()").unwrap(),
            MongoCommand::Db {
                database: None,
                call: MongoCall { method: "getCollectionNames".into(), args: vec![] },
                chain: vec![]
            }
        );
        match parse_mongo_command("db.runCommand({ ping: 1 })").unwrap() {
            MongoCommand::Db { call, .. } => assert_eq!(call.args, vec![obj(vec![("ping", num(1.0))])]),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn show_commands() {
        assert_eq!(parse_mongo_command("show dbs").unwrap(), MongoCommand::Show(ShowTarget::Dbs));
        assert_eq!(parse_mongo_command("show databases;").unwrap(), MongoCommand::Show(ShowTarget::Dbs));
        assert_eq!(parse_mongo_command("show collections").unwrap(), MongoCommand::Show(ShowTarget::Collections));
    }

    #[test]
    fn trailing_semicolon_and_comments() {
        let (_, _, call, _) = coll("// active users\ndb.users.find({ active: true }) /* all */ ;");
        assert_eq!(call.args, vec![obj(vec![("active", Val::Bool(true))])]);
    }

    #[test]
    fn rejected_input() {
        rejects("users.find()", Some("commence par db."));
        rejects("var x = 1", Some("commence par db."));
        rejects("require(\"child_process\")", Some("commence par db."));
        rejects("use admin", Some("getSiblingDB"));
        rejects("db.users.find({ a: x })", Some("variables"));
        rejects("db.users.find({ $where: function () { return true } })", None);
        rejects("db.users.find({ a: 1 + 1 })", None);
        rejects("db.users.find({ a: `${process.env.SECRET}` })", Some("templates"));
        rejects("db.users.find({ a: eval(\"1\") })", Some("non supportée"));
        rejects("db.a.find(); db.b.find()", Some("Une seule commande"));
        rejects("db.users", Some("Appel de méthode attendu"));
    }

    #[test]
    fn syntax_errors_have_a_position() {
        let err = parse_mongo_command("db.users.find({ a: 1").unwrap_err();
        assert_eq!(err.message, "',' ou '}' attendu, trouvé fin de la commande (position 21)");
        assert_eq!(err.position, 20);
        let err = parse_mongo_command("use admin").unwrap_err();
        assert!(err.message.ends_with("(position 1)"));
        // Positions count UTF-16 units, like JavaScript.
        let err = parse_mongo_command("db.c.find({ a: '😀', b: x })").unwrap_err();
        assert!(err.message.ends_with("(position 25)"), "{}", err.message);
    }

    #[test]
    fn proto_stays_a_plain_field() {
        let (_, _, call, _) = coll("db.c.insertOne({ \"__proto__\": { polluted: true } })");
        let doc = call.args[0].as_obj().unwrap();
        assert_eq!(doc.keys().collect::<Vec<_>>(), ["__proto__"]);
    }

    #[test]
    fn json_and_relaxed_object_literals() {
        assert_eq!(
            arg("{ \"a\": 1, 'b': 'x', c: [1, 2, 3,], d: null, e: true, }"),
            obj(vec![
                ("a", num(1.0)),
                ("b", Val::Str("x".into())),
                ("c", Val::Arr(vec![num(1.0), num(2.0), num(3.0)])),
                ("d", Val::Null),
                ("e", Val::Bool(true)),
            ])
        );
    }

    #[test]
    fn numbers_in_every_notation() {
        let Val::Arr(v) = arg("[-1, +2, 3.5, .5, 1e3, 0x1f, 0b11, 0o7, -Infinity, NaN, 1., 2e-1]") else { panic!() };
        let n: Vec<f64> = v.iter().map(|x| if let Val::Num(n) = x { *n } else { panic!() }).collect();
        assert_eq!(&n[..9], &[-1.0, 2.0, 3.5, 0.5, 1000.0, 31.0, 3.0, 7.0, f64::NEG_INFINITY]);
        assert!(n[9].is_nan());
        assert_eq!(&n[10..], &[1.0, 0.2]);
        rejects("db.c.find(12abc)", Some("Nombre invalide"));
        rejects("db.c.find(-x)", Some("Nombre attendu"));
        assert_eq!(arg("{ 1: 'a', 0x10: 'b' }").as_obj().unwrap().keys().collect::<Vec<_>>(), ["1", "16"]);
    }

    #[test]
    fn string_escapes() {
        assert_eq!(arg(r#""a\n\t\"b\" \u00e9 \u{1F600} \x41 \ud83d\ude00""#), Val::Str("a\n\t\"b\" é 😀 A 😀".into()));
        rejects(r#"db.c.find("\x4")"#, Some("Échappement \\x invalide"));
        rejects("db.c.find(\"a\nb\")", Some("Chaîne non fermée"));
        assert_eq!(arg("`multi\nline`"), Val::Str("multi\nline".into()));
    }

    #[test]
    fn bson_helpers() {
        let hex = "65f1c0ffee0000000000abcd";
        let v = arg(&format!(
            r#"{{
              id: ObjectId("{hex}"),
              at: ISODate("2024-01-02T03:04:05Z"),
              d: new Date("2024-01-01"),
              l: NumberLong("9007199254740993"),
              dec: NumberDecimal("1.10"),
              u: UUID("123e4567-e89b-12d3-a456-426614174000"),
              ts: Timestamp(1700000000, 2),
              i: NumberInt("42"),
              dbl: Double(1),
              bin: BinData(0, "YWI="),
              mk: MinKey(),
              re: RegExp("a", "gi"),
            }}"#
        ));
        let o = v.as_obj().unwrap();
        assert_eq!(o.get("id"), Some(&Val::ObjectId(ObjectId::parse_str(hex).unwrap())));
        assert_eq!(o.get("at"), Some(&Val::Date(jsdate::parse("2024-01-02T03:04:05Z"))));
        assert!(matches!(o.get("d"), Some(Val::Date(Some(_)))));
        assert_eq!(o.get("l"), Some(&Val::Long(9_007_199_254_740_993)));
        assert_eq!(o.get("dec").unwrap().js_string(), "1.10");
        assert_eq!(o.get("u").unwrap().js_string(), "123e4567-e89b-12d3-a456-426614174000");
        assert_eq!(o.get("ts"), Some(&Val::Timestamp { t: 1_700_000_000, i: 2 }));
        assert_eq!(o.get("i"), Some(&Val::Int32(42)));
        assert_eq!(o.get("dbl"), Some(&Val::Double(1.0)));
        assert_eq!(o.get("bin"), Some(&Val::Binary { subtype: 0, bytes: b"ab".to_vec() }));
        assert_eq!(o.get("mk"), Some(&Val::MinKey));
        assert_eq!(o.get("re"), Some(&Val::Regex { pattern: "a".into(), options: "i".into() }));
        assert_eq!(arg("BinData(4, 'AAAAAAAAAAAAAAAAAAAAAA==')"), Val::Binary { subtype: 4, bytes: vec![0; 16] });
    }

    #[test]
    fn invalid_object_id_or_date() {
        rejects("db.c.find(ObjectId(\"nope\"))", Some("ObjectId invalide"));
        rejects("db.c.find(ISODate(\"not a date\"))", Some("Date invalide"));
        rejects("db.c.find(NumberInt({}))", Some("NumberInt() : entier attendu"));
        rejects("db.c.find(UUID(\"xyz\"))", Some("UUID() : UUID string representation"));
        rejects("db.c.find(NumberDecimal(\"abc\"))", Some("NumberDecimal() : "));
    }

    #[test]
    fn regex_literals() {
        let v = arg("{ name: /^jo[/]hn/i }");
        assert_eq!(v.as_obj().unwrap().get("name"), Some(&Val::Regex { pattern: "^jo[/]hn".into(), options: "i".into() }));
        assert_eq!(arg("/a\\/b/gmi"), Val::Regex { pattern: "a\\/b".into(), options: "im".into() });
        rejects("db.c.find(/a/q)", Some("Option d'expression régulière invalide : 'q'"));
        rejects("db.c.find(/abc)", Some("Expression régulière non fermée"));
    }

    #[test]
    fn comments_are_not_regexes() {
        assert_eq!(arg("{ a: 1, // first field\n b: /* inline */ 2 }"), obj(vec![("a", num(1.0)), ("b", num(2.0))]));
    }

    #[test]
    fn extended_json_objects() {
        let v = arg(r#"{ _id: { "$oid": "65f1c0ffee0000000000abcd" }, at: { "$date": "2024-01-01T00:00:00Z" }, n: { "$numberLong": "42" }, d: { "$date": { "$numberLong": "0" } } }"#);
        let o = v.as_obj().unwrap();
        assert!(matches!(o.get("_id"), Some(Val::ObjectId(_))));
        assert_eq!(o.get("at"), Some(&Val::Date(jsdate::parse("2024-01-01T00:00:00Z"))));
        assert_eq!(o.get("n"), Some(&Val::Long(42)));
        assert_eq!(o.get("d"), Some(&Val::Date(Some(0))));
        rejects(r#"db.c.find({ "$oid": "nope" })"#, Some("Valeur Extended JSON invalide"));
    }

    #[test]
    fn query_operators_untouched() {
        assert_eq!(
            arg("{ tags: { $in: [\"a\"] }, $or: [{ a: 1 }] }"),
            obj(vec![
                ("tags", obj(vec![("$in", Val::Arr(vec![Val::Str("a".into())]))])),
                ("$or", Val::Arr(vec![obj(vec![("a", num(1.0))])])),
            ])
        );
    }
}
