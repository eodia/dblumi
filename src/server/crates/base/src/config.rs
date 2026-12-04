//! The environment, read and validated like `src/api/src/config.ts` (zod).

use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiProviderName {
    Anthropic,
    OpenAi,
    Mistral,
    OpenAiCompatible,
    None,
}

impl AiProviderName {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAi => "openai",
            Self::Mistral => "mistral",
            Self::OpenAiCompatible => "openai-compatible",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub encryption_key: [u8; 32],
    pub database_path: String,
    /// `DATABASE_URL`: a PostgreSQL catalog instead of the SQLite file.
    pub database_url: Option<String>,
    pub sqlite_allowed_dir: Option<String>,
    pub jwt_secret: String,
    pub base_url: String,
    pub port: u16,
    pub log_level: String,
    pub telemetry: bool,
    pub ai_provider: Option<AiProviderName>,
    pub ai_api_key: Option<String>,
    pub ai_model: Option<String>,
    pub ai_base_url: Option<String>,
    pub ai_hourly_quota: Option<u32>,
    pub anthropic_api_key: Option<String>,
    pub openai_api_key: Option<String>,
    pub ai_provider_ssl_verify: bool,
    pub github_client_id: Option<String>,
    pub github_client_secret: Option<String>,
    pub google_client_id: Option<String>,
    pub google_client_secret: Option<String>,
    pub keycloak_issuer: Option<String>,
    pub keycloak_client_id: Option<String>,
    pub keycloak_client_secret: Option<String>,
    /// `OIDC_GROUPS_CLAIM`: claim listing the identity provider's groups, mapped by
    /// name to dblumi groups at each sign-in (off when unset).
    pub oidc_groups_claim: Option<String>,
    pub smtp_host: Option<String>,
    pub smtp_port: u16,
    pub smtp_user: Option<String>,
    pub smtp_pass: Option<String>,
    pub smtp_from: Option<String>,
    /// `QUERY_HISTORY_LIMIT`: statements kept per user in the query history
    /// (5000 by default, 0 turns recording off).
    pub query_history_limit: u32,
    // ── Rust server only ──
    /// `NODE_ENV=production` turns the development CORS off, as in Node.
    pub production: bool,
    /// The built web app (`DBLUMI_PUBLIC_DIR`, `src/web/dist` by default).
    pub public_dir: String,
    /// `BACKUP_DIR`: where scheduled backups are written (`backups` next to
    /// `DATABASE_PATH` by default).
    pub backup_dir: String,
    /// `TASKS_WORKER` (default true): false keeps this process from running
    /// the scheduled tasks (another replica does).
    pub tasks_worker: bool,
    /// The OpenSSH client of the SSH tunnels (`DBLUMI_SSH_BIN`, `ssh` by default).
    pub ssh_bin: String,
}

impl Config {
    pub fn from_env() -> Result<Self, Vec<String>> {
        Self::from_map(&std::env::vars().collect())
    }

    pub fn from_map(env: &HashMap<String, String>) -> Result<Self, Vec<String>> {
        let mut errors = Vec::new();
        let raw = |k: &str| env.get(k).cloned();
        // docker-compose passes `${VAR:-}` as an empty string: read it as unset.
        let opt = |k: &str| env.get(k).filter(|v| !v.trim().is_empty()).cloned();

        let encryption_key = match raw("DBLUMI_ENCRYPTION_KEY") {
            Some(v) if v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()) => {
                let mut key = [0u8; 32];
                hex::decode_to_slice(&v, &mut key).expect("checked hex");
                key
            }
            Some(_) => {
                errors.push("DBLUMI_ENCRYPTION_KEY: DBLUMI_ENCRYPTION_KEY must be 32 bytes (64 hex chars)".into());
                [0; 32]
            }
            None => {
                errors.push("DBLUMI_ENCRYPTION_KEY: Required".into());
                [0; 32]
            }
        };

        let jwt_secret = match raw("JWT_SECRET") {
            Some(v) if v.encode_utf16().count() >= 32 => v,
            Some(_) => {
                errors.push("JWT_SECRET: JWT_SECRET must be at least 32 characters".into());
                String::new()
            }
            None => {
                errors.push("JWT_SECRET: Required".into());
                String::new()
            }
        };

        let base_url = raw("BASE_URL").unwrap_or_else(|| "http://localhost:3000".into());
        if url::Url::parse(&base_url).is_err() {
            errors.push("BASE_URL: Invalid url".into());
        }

        let mut int = |k: &str, default: i64| -> i64 {
            match raw(k) {
                None => default,
                Some(v) => match parse_int(&v) {
                    Some(n) => n,
                    None => {
                        errors.push(format!("{k}: Expected integer"));
                        default
                    }
                },
            }
        };
        let port = int("PORT", 3000);
        let smtp_port = int("SMTP_PORT", 587);
        let query_history_limit = int("QUERY_HISTORY_LIMIT", 5000);

        let log_level = raw("LOG_LEVEL").unwrap_or_else(|| "info".into());
        if !["fatal", "error", "warn", "info", "debug", "trace"].contains(&log_level.as_str()) {
            errors.push("LOG_LEVEL: Invalid enum value".into());
        }

        let ai_provider = match opt("AI_PROVIDER").map(|v| v.trim().to_lowercase()) {
            None => None,
            Some(v) => match v.as_str() {
                "anthropic" => Some(AiProviderName::Anthropic),
                "openai" => Some(AiProviderName::OpenAi),
                "mistral" => Some(AiProviderName::Mistral),
                "openai-compatible" => Some(AiProviderName::OpenAiCompatible),
                "none" => Some(AiProviderName::None),
                _ => {
                    errors.push(
                        "AI_PROVIDER: Invalid enum value. Expected 'anthropic' | 'openai' | 'mistral' | 'openai-compatible' | 'none'".into(),
                    );
                    None
                }
            },
        };

        let ai_base_url = opt("AI_BASE_URL").map(|v| v.trim().to_string());
        if let Some(u) = &ai_base_url {
            if url::Url::parse(u).is_err() {
                errors.push("AI_BASE_URL: Invalid url".into());
            }
        }

        let ai_hourly_quota = match opt("AI_HOURLY_QUOTA") {
            None => None,
            Some(v) => match parse_int(&v) {
                Some(n) if n > 0 && n <= u32::MAX as i64 => Some(n as u32),
                _ => {
                    errors.push("AI_HOURLY_QUOTA: Number must be a positive integer".into());
                    None
                }
            },
        };

        let ai_provider_ssl_verify = raw("AI_PROVIDER_SSL_VERIFY")
            .map(|v| !["false", "0", "no", "off"].contains(&v.trim().to_lowercase().as_str()))
            .unwrap_or(true);

        let database_url = opt("DATABASE_URL").map(|v| v.trim().to_string());
        if let Some(u) = &database_url {
            if !(u.starts_with("postgres://") || u.starts_with("postgresql://")) || url::Url::parse(u).is_err() {
                errors.push("DATABASE_URL: Expected a postgres:// or postgresql:// url".into());
            }
        }

        let keycloak_issuer = opt("KEYCLOAK_ISSUER");
        if let Some(u) = &keycloak_issuer {
            if url::Url::parse(u).is_err() {
                errors.push("KEYCLOAK_ISSUER: Invalid url".into());
            }
        }

        if !errors.is_empty() {
            return Err(errors);
        }
        let port = u16::try_from(port).map_err(|_| vec!["PORT: out of range".to_string()])?;
        let smtp_port = u16::try_from(smtp_port).map_err(|_| vec!["SMTP_PORT: out of range".to_string()])?;
        let query_history_limit = u32::try_from(query_history_limit)
            .map_err(|_| vec!["QUERY_HISTORY_LIMIT: Number must be greater than or equal to 0".to_string()])?;
        let database_path = raw("DATABASE_PATH").unwrap_or_else(|| "./data/dblumi.db".into());
        let backup_dir = opt("BACKUP_DIR").map(|v| v.trim().to_string()).unwrap_or_else(|| default_backup_dir(&database_path));
        let tasks_worker = raw("TASKS_WORKER")
            .map(|v| !["false", "0", "no", "off"].contains(&v.trim().to_lowercase().as_str()))
            .unwrap_or(true);

        Ok(Self {
            encryption_key,
            database_path,
            database_url,
            sqlite_allowed_dir: raw("SQLITE_ALLOWED_DIR"),
            jwt_secret,
            base_url,
            port,
            log_level,
            telemetry: raw("DBLUMI_TELEMETRY").as_deref() == Some("true"),
            ai_provider,
            ai_api_key: opt("AI_API_KEY"),
            ai_model: opt("AI_MODEL"),
            ai_base_url,
            ai_hourly_quota,
            anthropic_api_key: opt("ANTHROPIC_API_KEY"),
            openai_api_key: opt("OPENAI_API_KEY"),
            ai_provider_ssl_verify,
            github_client_id: opt("GITHUB_CLIENT_ID"),
            github_client_secret: opt("GITHUB_CLIENT_SECRET"),
            google_client_id: opt("GOOGLE_CLIENT_ID"),
            google_client_secret: opt("GOOGLE_CLIENT_SECRET"),
            keycloak_issuer,
            keycloak_client_id: opt("KEYCLOAK_CLIENT_ID"),
            keycloak_client_secret: opt("KEYCLOAK_CLIENT_SECRET"),
            oidc_groups_claim: opt("OIDC_GROUPS_CLAIM").map(|v| v.trim().to_string()).filter(|v| !v.is_empty()),
            smtp_host: opt("SMTP_HOST"),
            smtp_port,
            smtp_user: opt("SMTP_USER"),
            smtp_pass: raw("SMTP_PASS"),
            smtp_from: opt("SMTP_FROM"),
            query_history_limit,
            production: raw("NODE_ENV").as_deref() == Some("production"),
            public_dir: opt("DBLUMI_PUBLIC_DIR").unwrap_or_else(|| "src/web/dist".into()),
            ssh_bin: opt("DBLUMI_SSH_BIN").map(|v| v.trim().to_string()).unwrap_or_else(|| "ssh".into()),
            backup_dir,
            tasks_worker,
        })
    }

    pub fn smtp_configured(&self) -> bool {
        self.smtp_host.is_some() && self.smtp_from.is_some()
    }

    /// Minimal valid configuration, for tests.
    pub fn for_tests() -> Self {
        let env: HashMap<String, String> = [
            ("DBLUMI_ENCRYPTION_KEY", "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"),
            ("JWT_SECRET", "0123456789abcdef0123456789abcdef-parity"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        Self::from_map(&env).expect("test config")
    }
}

/// `<directory of DATABASE_PATH>/backups`.
fn default_backup_dir(database_path: &str) -> String {
    let parent = std::path::Path::new(database_path).parent().filter(|p| !p.as_os_str().is_empty());
    parent.unwrap_or_else(|| std::path::Path::new(".")).join("backups").to_string_lossy().into_owned()
}

/// `z.coerce.number().int()`: a number without fractional part.
fn parse_int(v: &str) -> Option<i64> {
    let n: f64 = v.trim().parse().ok()?;
    (n.is_finite() && n.fract() == 0.0).then_some(n as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        let mut m: HashMap<String, String> = [
            ("DBLUMI_ENCRYPTION_KEY", "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"),
            ("JWT_SECRET", "0123456789abcdef0123456789abcdef"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        for (k, v) in pairs {
            m.insert(k.to_string(), v.to_string());
        }
        m
    }

    #[test]
    fn defaults_and_empty_values() {
        let c = Config::from_map(&env(&[("AI_HOURLY_QUOTA", ""), ("AI_PROVIDER", " ")])).unwrap();
        assert_eq!(c.port, 3000);
        assert_eq!(c.database_path, "./data/dblumi.db");
        assert_eq!(c.ai_hourly_quota, None);
        assert_eq!(c.ai_provider, None);
        assert!(c.ai_provider_ssl_verify);
        assert_eq!(std::path::Path::new(&c.backup_dir), std::path::Path::new("./data/backups"));
        assert!(c.tasks_worker);
    }

    #[test]
    fn backup_dir_and_tasks_worker() {
        let c = Config::from_map(&env(&[("DATABASE_PATH", "/srv/db/catalog.db"), ("TASKS_WORKER", "false")])).unwrap();
        assert_eq!(std::path::Path::new(&c.backup_dir), std::path::Path::new("/srv/db/backups"));
        assert!(!c.tasks_worker);
        let c = Config::from_map(&env(&[("BACKUP_DIR", "/backups"), ("DATABASE_PATH", "catalog.db")])).unwrap();
        assert_eq!(c.backup_dir, "/backups");
    }

    #[test]
    fn rejects_what_zod_rejects() {
        let errs = Config::from_map(&env(&[
            ("JWT_SECRET", "short"),
            ("AI_HOURLY_QUOTA", "0"),
            ("AI_PROVIDER", "azure"),
            ("PORT", "abc"),
        ]))
        .unwrap_err();
        assert_eq!(errs.len(), 4, "{errs:?}");
    }

    #[test]
    fn provider_is_case_insensitive_and_ssl_verify_reads_off() {
        let c = Config::from_map(&env(&[("AI_PROVIDER", "OpenAI-Compatible"), ("AI_PROVIDER_SSL_VERIFY", "Off")])).unwrap();
        assert_eq!(c.ai_provider, Some(AiProviderName::OpenAiCompatible));
        assert!(!c.ai_provider_ssl_verify);
    }
}
