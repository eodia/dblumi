//! The AI configuration of `src/api/src/lib/ai-provider.ts`: the `AI_*`
//! variables resolved, and the hourly copilot quota (unlimited when unset).

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use crate::config::{AiProviderName, Config};

#[derive(Debug, Clone)]
pub struct AiSettings {
    pub provider: AiProviderName,
    pub api_key: Option<String>,
    pub model: String,
    /// `None`: the provider's own address (Anthropic, OpenAI).
    pub base_url: Option<String>,
    pub hourly_quota: Option<u32>,
    pub ssl_verify: bool,
    pub enabled: bool,
}

/// Variables of the former configuration, read no more since the `AI_*` rework.
pub const LEGACY_AI_VARIABLES: &[&str] = &[
    "ANTHROPIC_MODEL",
    "OPENAI_MODEL",
    "MISTRAL_API_KEY",
    "MISTRAL_MODEL",
    "AZURE_OPENAI_API_KEY",
    "AZURE_OPENAI_ENDPOINT",
    "AZURE_OPENAI_DEPLOYMENT",
    "OLLAMA_BASE_URL",
    "OLLAMA_MODEL",
];

fn default_model(provider: AiProviderName) -> &'static str {
    match provider {
        AiProviderName::Anthropic => "claude-sonnet-5-5",
        AiProviderName::Mistral => "mistral-large-latest",
        _ => "gpt-4.1",
    }
}

pub fn settings(c: &Config) -> AiSettings {
    let provider = c.ai_provider.unwrap_or(if c.anthropic_api_key.is_some() {
        AiProviderName::Anthropic
    } else if c.openai_api_key.is_some() {
        AiProviderName::OpenAi
    } else {
        AiProviderName::None
    });
    let api_key = c.ai_api_key.clone().or_else(|| c.anthropic_api_key.clone()).or_else(|| c.openai_api_key.clone());
    let base_url = c
        .ai_base_url
        .clone()
        .or_else(|| (provider == AiProviderName::Mistral).then(|| "https://api.mistral.ai/v1".to_string()));
    let enabled = provider != AiProviderName::None
        && api_key.is_some()
        && (provider != AiProviderName::OpenAiCompatible || base_url.is_some());
    AiSettings {
        provider,
        api_key,
        model: c.ai_model.clone().unwrap_or_else(|| default_model(provider).to_string()),
        base_url,
        hourly_quota: c.ai_hourly_quota,
        ssl_verify: c.ai_provider_ssl_verify,
        enabled,
    }
}

/// Why the copilot is off, for the startup log and the error shown to users.
pub fn disabled_reason(s: &AiSettings) -> Option<&'static str> {
    if s.provider == AiProviderName::None {
        Some("AI_PROVIDER is none (or no ANTHROPIC_API_KEY / OPENAI_API_KEY is set)")
    } else if s.api_key.is_none() {
        Some("AI_API_KEY is missing")
    } else if s.provider == AiProviderName::OpenAiCompatible && s.base_url.is_none() {
        Some("AI_BASE_URL is required for openai-compatible")
    } else {
        None
    }
}

/// Old variables still set — the migration hint of the startup log.
pub fn legacy_variables(env: &HashMap<String, String>) -> Vec<&'static str> {
    LEGACY_AI_VARIABLES
        .iter()
        .copied()
        .filter(|k| env.get(*k).is_some_and(|v| !v.trim().is_empty()))
        .collect()
}

pub struct QuotaDecision {
    pub allowed: bool,
    pub limit: Option<u32>,
    pub retry_after_sec: u64,
}

/// Copilot messages per person in the last hour, in memory: the window
/// restarts with the process.
#[derive(Default)]
pub struct Quota {
    calls: Mutex<HashMap<String, Vec<Instant>>>,
}

const HOUR: Duration = Duration::from_secs(3600);

impl Quota {
    pub fn take(&self, user_id: &str, limit: Option<u32>, now: Instant) -> QuotaDecision {
        let Some(limit) = limit else {
            return QuotaDecision { allowed: true, limit: None, retry_after_sec: 0 };
        };
        let mut calls = self.calls.lock().unwrap_or_else(|p| p.into_inner());
        let recent = calls.entry(user_id.to_string()).or_default();
        recent.retain(|t| now.duration_since(*t) < HOUR);
        if recent.len() >= limit as usize {
            let wait = (recent[0] + HOUR).saturating_duration_since(now);
            return QuotaDecision { allowed: false, limit: Some(limit), retry_after_sec: wait.as_secs_f64().ceil().max(1.0) as u64 };
        }
        recent.push(now);
        QuotaDecision { allowed: true, limit: Some(limit), retry_after_sec: 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(pairs: &[(&str, &str)]) -> Config {
        let mut env: HashMap<String, String> = [
            ("DBLUMI_ENCRYPTION_KEY", "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"),
            ("JWT_SECRET", "0123456789abcdef0123456789abcdef"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        env.extend(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        Config::from_map(&env).unwrap()
    }

    #[test]
    fn resolves_like_node() {
        let s = settings(&config(&[("ANTHROPIC_API_KEY", "k")]));
        assert_eq!((s.provider, s.model.as_str(), s.enabled), (AiProviderName::Anthropic, "claude-sonnet-5-5", true));

        let s = settings(&config(&[("AI_PROVIDER", "mistral"), ("AI_API_KEY", "k")]));
        assert_eq!(s.base_url.as_deref(), Some("https://api.mistral.ai/v1"));

        let s = settings(&config(&[("AI_PROVIDER", "openai-compatible"), ("AI_API_KEY", "k")]));
        assert!(!s.enabled);
        assert_eq!(disabled_reason(&s), Some("AI_BASE_URL is required for openai-compatible"));

        assert_eq!(settings(&config(&[])).provider, AiProviderName::None);
    }

    #[test]
    fn quota_is_unlimited_unless_set() {
        let q = Quota::default();
        let now = Instant::now();
        assert!((0..500).all(|_| q.take("u", None, now).allowed));
        assert!(q.take("v", Some(2), now).allowed);
        assert!(q.take("v", Some(2), now).allowed);
        let refused = q.take("v", Some(2), now);
        assert!(!refused.allowed);
        assert_eq!(refused.retry_after_sec, 3600);
        assert!(q.take("v", Some(2), now + HOUR).allowed);
    }
}
