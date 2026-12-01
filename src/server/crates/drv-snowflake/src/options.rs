//! Connection settings and identifier helpers of `lib/snowflake.ts`
//! (`snowflakeAccount`, `parseSnowflakeTarget`, `snowflakeOptions`, `sfIdent`,
//! `sfExact`, `snowflakeLiteral`, `snowflakeTypeFromJson`), plus the parts of
//! snowflake-sdk's `ConnectionConfig` that validate them and derive the host.

use std::sync::LazyLock;

use dblumi_driver::value::{js_number_string, js_string};
use dblumi_driver::{DriverError, DriverResult, PoolOptions};
use regex::Regex;
use serde_json::Value;

use crate::convert::SfValue;

fn re(p: &str) -> Regex {
    Regex::new(p).expect("static regex")
}

static SCHEME: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^https?://"));
static PATH: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)/.*$"));
static DOMAIN: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\.snowflakecomputing\.com$"));
static PEM_ANY: LazyLock<Regex> = LazyLock::new(|| re(r"-----BEGIN [A-Z ]*PRIVATE KEY-----"));
static PEM_BLOCK: LazyLock<Regex> =
    LazyLock::new(|| re(r"-----BEGIN ([A-Z ]*PRIVATE KEY)-----([\s\S]*?)-----END ([A-Z ]*PRIVATE KEY)-----"));
static BARE_IDENT: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Za-z_][A-Za-z0-9_$]*$"));
static UPPER_IDENT: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Z_][A-Z0-9_$]*$"));
/// `Util.isCorrectSubdomain` of snowflake-sdk.
static SUBDOMAIN: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^\w+([.-]\w+)*$"));

/// Account identifier from what users paste: `xy12345.eu-west-1`, `org-account`, or the full URL.
pub fn snowflake_account(host: &str) -> String {
    let s = SCHEME.replace(host.trim(), "");
    let s = PATH.replace(&s, "");
    DOMAIN.replace(&s, "").into_owned()
}

/// "DB" or "DB/SCHEMA" (also "DB.SCHEMA"), case kept: Snowflake folds unquoted names itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub database: Option<String>,
    pub schema: Option<String>,
}

pub fn parse_target(target: Option<&str>) -> Target {
    let mut parts = target
        .unwrap_or("")
        .split(['/', '.'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Target { database: parts.next(), schema: parts.next() }
}

pub fn is_private_key(secret: &str) -> bool {
    PEM_ANY.is_match(secret)
}

/// PEM with its line breaks restored. A key pasted in a password field loses
/// them (`<input>` strips newlines), and OpenSSL rejects a one-line PEM.
pub fn normalize_private_key(secret: &str) -> String {
    // The JS regex uses a back-reference (`-----END \1-----`): the first block
    // whose END label matches its BEGIN label.
    let mut from = 0;
    while let Some(m) = PEM_BLOCK.captures_at(secret, from) {
        let (Some(whole), Some(label), Some(body), Some(end)) = (m.get(0), m.get(1), m.get(2), m.get(3)) else {
            break;
        };
        if label.as_str() == end.as_str() {
            let body: String = body.as_str().chars().filter(|c| !c.is_whitespace()).collect();
            let mut out = format!("-----BEGIN {}-----\n", label.as_str());
            let chars: Vec<char> = body.chars().collect();
            for line in chars.chunks(64) {
                out.extend(line);
                out.push('\n');
            }
            out.push_str(&format!("-----END {}-----\n", label.as_str()));
            return out;
        }
        from = whole.start() + 1;
    }
    secret.trim().to_string()
}

/// The secret of the password field.
#[derive(Clone)]
pub enum Auth {
    Password(String),
    /// `authenticator: 'SNOWFLAKE_JWT'` with the normalised PEM.
    KeyPair(String),
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Auth::Password(_) => "Password(..)",
            Auth::KeyPair(_) => "KeyPair(..)",
        })
    }
}

/// `snowflakeOptions(opts, target)`: what `createConnection` receives.
#[derive(Clone, Debug)]
pub struct SfOptions {
    pub account: String,
    pub username: Option<String>,
    pub auth: Auth,
    pub warehouse: Option<String>,
    pub role: Option<String>,
    pub database: Option<String>,
    pub schema: Option<String>,
    pub application: &'static str,
    /// Base URL override (tests); `None` derives `https://<host>` from the account.
    pub endpoint: Option<String>,
}

pub fn snowflake_options(opts: &PoolOptions, target: Option<&str>) -> SfOptions {
    let Target { database, schema } = parse_target(target.or(opts.database.as_deref()));
    let secret = opts.password.clone().unwrap_or_default();
    let non_empty = |v: Option<&str>| v.filter(|s| !s.is_empty()).map(str::to_string);
    SfOptions {
        account: snowflake_account(opts.host.as_deref().unwrap_or("")),
        username: non_empty(opts.username.as_deref()),
        auth: if is_private_key(&secret) {
            Auth::KeyPair(normalize_private_key(&secret))
        } else {
            Auth::Password(secret)
        },
        warehouse: non_empty(opts.option("warehouse")),
        role: non_empty(opts.option("role")),
        database,
        schema,
        application: "dblumi",
        endpoint: None,
    }
}

/// `Util.isPrivateKey` of snowflake-sdk (headers it accepts).
fn sdk_is_private_key(value: &str) -> bool {
    let v = value.trim();
    ["-----BEGIN PRIVATE KEY-----", "-----BEGIN ENCRYPTED PRIVATE KEY-----", "-----BEGIN RSA PRIVATE KEY-----"]
        .iter()
        .any(|h| v.starts_with(h) && v.ends_with(&format!("\n{}", h.replace("BEGIN", "END"))))
}

fn config_error(code: u32, message: &str) -> DriverError {
    DriverError::new(message).with_code(code.to_string())
}

/// Validated settings of one session (snowflake-sdk `ConnectionConfig`).
#[derive(Clone, Debug)]
pub struct SessionConfig {
    pub base_url: String,
    /// `ACCOUNT_NAME`: the account without its region.
    pub account: String,
    pub username: String,
    pub auth: Auth,
    pub warehouse: Option<String>,
    pub role: Option<String>,
    pub database: Option<String>,
    pub schema: Option<String>,
    pub application: &'static str,
}

impl SfOptions {
    /// The checks `new ConnectionConfig(options)` runs when the pool creates
    /// a connection, with the same messages and codes.
    pub fn validate(&self) -> DriverResult<SessionConfig> {
        let Some(username) = self.username.clone() else {
            return Err(config_error(404003, "A user name must be specified."));
        };
        if let Auth::KeyPair(pem) = &self.auth {
            if !sdk_is_private_key(pem) {
                return Err(config_error(
                    404026,
                    "Invalid private key. The specified value must be a PEM-formatted private key.",
                ));
            }
        }
        if !SUBDOMAIN.is_match(&self.account) {
            return Err(config_error(404045, "Invalid account. The specified value must be a valid subdomain string."));
        }
        let (mut account, region) = match self.account.split_once('.') {
            Some((a, r)) if !a.is_empty() => (a.to_string(), Some(r.to_string())),
            _ => (self.account.clone(), None),
        };
        let host = construct_hostname(region.as_deref(), &account);
        if host.contains(".global.snowflakecomputing.") {
            if let Some(dash) = account.find('-').filter(|&d| d > 0) {
                account.truncate(dash);
            }
        }
        Ok(SessionConfig {
            base_url: self.endpoint.clone().unwrap_or_else(|| format!("https://{host}")),
            account,
            username,
            auth: self.auth.clone(),
            warehouse: self.warehouse.clone(),
            role: self.role.clone(),
            database: self.database.clone(),
            schema: self.schema.clone(),
            application: self.application,
        })
    }
}

/// `Util.constructHostname(region, account)`.
pub fn construct_hostname(region: Option<&str>, account: &str) -> String {
    match region {
        Some("us-west-2") => format!("{account}.snowflakecomputing.com"),
        Some(region) => {
            let account = account.split('.').next().unwrap_or(account);
            if region.starts_with("cn-") || region.starts_with("CN-") {
                format!("{account}.{region}.snowflakecomputing.cn")
            } else {
                format!("{account}.{region}.snowflakecomputing.com")
            }
        }
        None => format!("{account}.snowflakecomputing.com"),
    }
}

/// Identifier TYPED by the user (the connection's database/schema): bare when
/// simple, so that Snowflake folds it to upper case as it would in a query.
pub fn sf_ident(name: &str) -> String {
    if BARE_IDENT.is_match(name) {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

/// Identifier REPORTED by Snowflake (SHOW output, schema browser), in its exact
/// case: a lower-case name was created quoted and must stay quoted.
pub fn sf_exact(name: &str) -> String {
    if UPPER_IDENT.is_match(name) {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

fn quote_literal(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''"))
}

/// `snowflakeLiteral` for a JSON value: backslash is an escape character in '…'.
pub fn literal(v: &Value) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Number(_) => js_string(v),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Value::String(s) => quote_literal(s),
        Value::Array(_) | Value::Object(_) => quote_literal(&v.to_string()),
    }
}

/// `snowflakeLiteral` for a value read from Snowflake: dates and timestamps are JS
/// `Date`s (`toISOString()`).
pub fn value_literal(v: &SfValue) -> String {
    match v {
        SfValue::Undefined => "NULL".into(),
        SfValue::Json(v) => literal(v),
        SfValue::Date { epoch_ms, .. } => format!("'{}'", crate::datetime::iso_string(*epoch_ms)),
    }
}

/// `String(n)` for numbers.
pub fn number_string(n: f64) -> String {
    js_number_string(n)
}

/// SHOW COLUMNS reports types as JSON ({"type":"FIXED","precision":38,"scale":0}).
pub fn type_from_json(json: &Value) -> String {
    let text = js_string(json);
    let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
        // `String(json ?? 'UNKNOWN')`
        return if json.is_null() { "UNKNOWN".into() } else { text };
    };
    let field = |k: &str| parsed.get(k).filter(|v| !v.is_null());
    let ty = match field("type") {
        Some(t) => js_string(t).to_uppercase(),
        None => "UNKNOWN".into(),
    };
    let num = |k: &str, default: &str| field(k).map(js_string).unwrap_or_else(|| default.to_string());
    match ty.as_str() {
        "FIXED" => format!("NUMBER({},{})", num("precision", "38"), num("scale", "0")),
        "REAL" => "FLOAT".into(),
        "TEXT" => match field("length").filter(|l| dblumi_driver::value::js_truthy(l)) {
            Some(l) => format!("VARCHAR({})", js_string(l)),
            None => "VARCHAR".into(),
        },
        _ => ty,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn extracts_the_account_identifier_from_what_users_paste() {
        assert_eq!(snowflake_account("myorg-myaccount"), "myorg-myaccount");
        assert_eq!(snowflake_account(" https://xy12345.eu-west-1.snowflakecomputing.com/console "), "xy12345.eu-west-1");
        assert_eq!(snowflake_account("MYORG-ACC.snowflakecomputing.com"), "MYORG-ACC");
    }

    #[test]
    fn reads_db_db_schema_and_db_dot_schema() {
        let t = |d: Option<&str>, s: Option<&str>| Target { database: d.map(Into::into), schema: s.map(Into::into) };
        assert_eq!(parse_target(Some("ANALYTICS")), t(Some("ANALYTICS"), None));
        assert_eq!(parse_target(Some("analytics/public")), t(Some("analytics"), Some("public")));
        assert_eq!(parse_target(Some("SALES.RAW")), t(Some("SALES"), Some("RAW")));
        assert_eq!(parse_target(Some("")), t(None, None));
        assert_eq!(parse_target(None), t(None, None));
    }

    fn pool(password: &str) -> PoolOptions {
        let mut o = PoolOptions::new(dblumi_driver::DbDriver::Snowflake);
        o.host = Some("org-acc".into());
        o.username = Some("SVC".into());
        o.password = Some(password.into());
        o.ssl = true;
        o
    }

    #[test]
    fn uses_key_pair_authentication_when_the_secret_is_a_pem_key() {
        let pem = "-----BEGIN PRIVATE KEY-----\nMIIE...\n-----END PRIVATE KEY-----\n";
        assert!(is_private_key(pem));
        assert!(!is_private_key("hunter2"));
        let o = snowflake_options(&pool(pem), None);
        assert_eq!(o.account, "org-acc");
        assert_eq!(o.username.as_deref(), Some("SVC"));
        assert!(matches!(&o.auth, Auth::KeyPair(k) if k == pem));
    }

    #[test]
    fn restores_the_line_breaks_of_a_key_pasted_in_a_password_field() {
        let body = "A".repeat(100);
        let one_line = format!("-----BEGIN ENCRYPTED PRIVATE KEY-----{body}-----END ENCRYPTED PRIVATE KEY-----");
        assert_eq!(
            normalize_private_key(&one_line),
            format!(
                "-----BEGIN ENCRYPTED PRIVATE KEY-----\n{}\n{}\n-----END ENCRYPTED PRIVATE KEY-----\n",
                "A".repeat(64),
                "A".repeat(36)
            )
        );
        assert_eq!(normalize_private_key("  plain  "), "plain");
    }

    #[test]
    fn passes_warehouse_role_and_target() {
        let mut p = pool("p");
        p.username = Some("u".into());
        p.database = Some("SALES/RAW".into());
        p.options = Some(BTreeMap::from([("warehouse".into(), "WH_XS".into()), ("role".into(), "ANALYST".into())]));
        let o = snowflake_options(&p, None);
        assert!(matches!(&o.auth, Auth::Password(s) if s == "p"));
        assert_eq!(o.warehouse.as_deref(), Some("WH_XS"));
        assert_eq!(o.role.as_deref(), Some("ANALYST"));
        assert_eq!(o.database.as_deref(), Some("SALES"));
        assert_eq!(o.schema.as_deref(), Some("RAW"));
    }

    #[test]
    fn validates_like_the_sdk_and_derives_the_host() {
        let mut o = snowflake_options(&pool("p"), None);
        o.account = "xy12345.eu-west-1".into();
        let c = o.validate().unwrap();
        assert_eq!(c.base_url, "https://xy12345.eu-west-1.snowflakecomputing.com");
        assert_eq!(c.account, "xy12345");
        o.account = "org-acc".into();
        assert_eq!(o.validate().unwrap().base_url, "https://org-acc.snowflakecomputing.com");
        o.account = "acc.us-west-2".into();
        assert_eq!(o.validate().unwrap().base_url, "https://acc.snowflakecomputing.com");
        o.account = "".into();
        assert_eq!(o.validate().unwrap_err().code.as_deref(), Some("404045"));
        o.username = None;
        assert_eq!(o.validate().unwrap_err().message, "A user name must be specified.");
    }

    #[test]
    fn lets_snowflake_fold_typed_names_and_keeps_reported_names_exact() {
        assert_eq!(sf_ident("analytics"), "analytics");
        assert_eq!(sf_ident("my db"), "\"my db\"");
        assert_eq!(sf_exact("ORDERS"), "ORDERS");
        assert_eq!(sf_exact("orders"), "\"orders\"");
        assert_eq!(sf_exact("Odd\"Name"), "\"Odd\"\"Name\"");
    }

    #[test]
    fn escapes_backslashes_and_quotes_in_string_literals() {
        assert_eq!(literal(&json!("it's C:\\temp")), "'it''s C:\\\\temp'");
        assert_eq!(literal(&Value::Null), "NULL");
        assert_eq!(literal(&json!(true)), "TRUE");
        assert_eq!(literal(&json!({"a": 1})), "'{\"a\":1}'");
        assert_eq!(literal(&json!(1.5)), "1.5");
        assert_eq!(value_literal(&SfValue::Undefined), "NULL");
        assert_eq!(
            value_literal(&SfValue::Date { text: "x".into(), epoch_ms: 1_700_000_000_123 }),
            "'2023-11-14T22:13:20.123Z'"
        );
    }

    #[test]
    fn turns_show_columns_json_types_into_sql_types() {
        assert_eq!(type_from_json(&json!(r#"{"type":"FIXED","precision":38,"scale":2}"#)), "NUMBER(38,2)");
        assert_eq!(type_from_json(&json!(r#"{"type":"TEXT","length":16777216}"#)), "VARCHAR(16777216)");
        assert_eq!(type_from_json(&json!(r#"{"type":"REAL"}"#)), "FLOAT");
        assert_eq!(type_from_json(&json!(r#"{"type":"TIMESTAMP_NTZ"}"#)), "TIMESTAMP_NTZ");
        assert_eq!(type_from_json(&json!("not json")), "not json");
    }
}
