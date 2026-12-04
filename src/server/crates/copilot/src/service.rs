//! Port of `services/copilot.service.ts`: the copilot stream and the AI
//! column mapping of the import wizard.

use std::sync::LazyLock;

use dblumi_base::{
    ai::{self, AiSettings},
    config::{AiProviderName, Config},
    crypto, params, ApiError, AppState,
};
use dblumi_engine::catalog::js_trim;
use dblumi_engine::dblumi_driver::{DbDriver, Row, SchemaItem};
use regex::Regex;
use serde_json::{json, Value};

use crate::prompt::{build_system_prompt, TabContext};
use crate::provider::{json_parse, Provider};

/// What the route turns into SSE events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chunk {
    Text(String),
    Done,
    Error(String),
}

/// A failure thrown out of the stream (the route sends it as an `error` event).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamError {
    /// `CopilotError` (`NO_API_KEY`): the copilot is not configured.
    Copilot(String),
    /// Anything else (logged as `Copilot stream error`).
    Internal(String),
}

/// `requireAi`: the resolved AI configuration, or the `CopilotError` message.
pub fn require_ai(config: &Config) -> Result<AiSettings, String> {
    let settings = ai::settings(config);
    match ai::disabled_reason(&settings) {
        Some(reason) => Err(format!("Le copilot IA n'est pas configuré : {reason}.")),
        None => Ok(settings),
    }
}

pub fn api_error_message(e: ApiError) -> String {
    match e {
        ApiError::Problem(_, title) => title,
        ApiError::Internal(msg) => msg,
        ApiError::Invalid(v) => v.to_string(),
    }
}

/// Anthropic key: the user's own (BYOK) first, then the instance's.
async fn resolve_anthropic_key(state: &AppState, user_id: &str, instance_key: &str) -> Result<String, ApiError> {
    let id = user_id.to_string();
    let stored = state
        .db
        .call(move |c| {
            c.query_opt("SELECT anthropic_api_key FROM users WHERE id = ?", params![id], |s| {
                s.read::<dblumi_base::db::Value, _>(0)
            })
        })
        .await?;
    let bytes = match stored {
        Some(dblumi_base::db::Value::Binary(b)) => Some(b),
        Some(dblumi_base::db::Value::String(s)) if !s.is_empty() => Some(s.into_bytes()),
        _ => None,
    };
    if let Some(bytes) = bytes {
        if let Ok(key) = crypto::decrypt(&state.config.encryption_key, &bytes) {
            return Ok(key);
        }
    }
    Ok(instance_key.to_string())
}

/// The provider of the instance, with the key to use for this user.
pub async fn provider_for(state: &AppState, user_id: &str, settings: &AiSettings) -> Result<Provider, ApiError> {
    let instance_key = settings.api_key.clone().unwrap_or_default();
    let key = if settings.provider == AiProviderName::Anthropic {
        resolve_anthropic_key(state, user_id, &instance_key).await?
    } else {
        instance_key
    };
    Ok(Provider::new(settings, key))
}

/// Streams a copilot answer to `emit`, from the provider of the environment.
#[allow(clippy::too_many_arguments)]
pub async fn stream_copilot_response(
    state: &AppState,
    user_id: &str,
    messages: &[Value],
    schema: &[SchemaItem],
    functions: &[Row],
    driver: DbDriver,
    database: &str,
    lang: Option<&str>,
    context: Option<&TabContext>,
    emit: &mut (dyn FnMut(Chunk) + Send),
) -> Result<(), StreamError> {
    let settings = require_ai(&state.config).map_err(StreamError::Copilot)?;
    let system_prompt = build_system_prompt(schema, functions, driver, database, lang, context);
    let provider =
        provider_for(state, user_id, &settings).await.map_err(|e| StreamError::Internal(api_error_message(e)))?;

    let result = {
        let mut on_text = |text: String| emit(Chunk::Text(text));
        provider.stream(&system_prompt, messages, &mut on_text).await
    };
    match result {
        Ok(()) => emit(Chunk::Done),
        Err(err) => {
            let msg = err.0;
            let invalid_key = msg.contains("401")
                || msg.contains("authentication")
                || (!provider.is_anthropic() && msg.contains("invalid_api_key"));
            emit(Chunk::Error(if invalid_key { "Clé API invalide ou expirée.".into() } else { msg }));
        }
    }
    Ok(())
}

// ── Column mapping (non-streaming) ──

const MAPPING_PROMPT: &str = r#"You are a data mapping assistant. Given source columns from an imported file and target columns from a database table, match each source column to the best target column based on name similarity and semantics.

Rules:
- Return ONLY a JSON array, no explanation, no markdown fences.
- Each element: {"sourceColumn": "...", "targetColumn": "..." or null}
- Every source column must appear exactly once.
- targetColumn is null if no reasonable match exists.
- A target column can be matched at most once.
- Be smart about abbreviations, casing, underscores vs camelCase, and translations (e.g. "nom" → "name", "prenom" → "first_name")."#;

static FENCE_START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?mR)^```(?:json)?\s*").unwrap());
static FENCE_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?mR)\s*```$").unwrap());

/// `mapColumnsWithAI`: the model's JSON answer, as parsed (an array of
/// `{ sourceColumn, targetColumn }` when the model complies). `Err` is the
/// thrown error's message.
pub async fn map_columns_with_ai(
    state: &AppState,
    user_id: &str,
    source_columns: &[String],
    target_columns: &[(String, String)],
) -> Result<Value, String> {
    let settings = require_ai(&state.config)?;
    let targets: Vec<Value> = target_columns.iter().map(|(name, data_type)| json!({ "name": name, "type": data_type })).collect();
    let user_message = format!(
        "Source columns: {}\n\nTarget columns: {}",
        Value::from(source_columns.to_vec()),
        Value::Array(targets)
    );
    let provider = provider_for(state, user_id, &settings).await.map_err(api_error_message)?;
    let response_text =
        provider.complete(MAPPING_PROMPT, &[("user".to_string(), user_message)]).await.map_err(|e| e.0)?;
    parse_json_answer(&response_text)
}

/// A model's JSON answer, parsed once stripped of its markdown fences, if any.
pub fn parse_json_answer(response_text: &str) -> Result<Value, String> {
    let cleaned = FENCE_START.replacen(response_text, 1, "");
    let cleaned = FENCE_END.replacen(&cleaned, 1, "");
    json_parse(js_trim(&cleaned)).map_err(|e| e.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fences_are_stripped_like_node() {
        let clean = |s: &str| {
            let c = FENCE_START.replacen(s, 1, "");
            js_trim(&FENCE_END.replacen(&c, 1, "")).to_string()
        };
        assert_eq!(clean("```json\n[1]\n```"), "[1]");
        assert_eq!(clean("```\r\n[2]\r\n```\r\n"), "[2]");
        assert_eq!(clean("[3]"), "[3]");
    }
}
