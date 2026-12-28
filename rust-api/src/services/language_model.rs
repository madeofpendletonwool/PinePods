//! The language model an admin set up, for features that answer in words: which one it is, whether
//! it can be used right now, and one chat with it. Prompts and replies are never logged.

use serde_json::Value;
use tracing::{info, warn};

use crate::database::DatabasePool;
use crate::services::ad_detection_llm::{private_chat, ChatFailure};
use crate::services::ai_client::{self, AiAvailability, LlmSpec, SidecarChat};
use crate::services::ai_settings;

/// Tokens a reply may take.
pub const REPLY_TOKENS: usize = 700;
/// Reasoning models spend part of their limit thinking.
const REMOTE_REPLY_TOKENS: usize = 4096;
/// Prompts for local models stay small: reading them on a CPU is most of the wait.
const LOCAL_PROMPT_TOKENS: usize = 3400;
const REMOTE_PROMPT_TOKENS: usize = 14_000;

/// A language model that can be used now.
#[derive(Debug, Clone)]
pub struct LanguageModel {
    spec: LlmSpec,
    /// Runs on a server the admin named: what it's asked leaves this one.
    pub remote: bool,
    /// Tokens a prompt may take.
    pub prompt_tokens: usize,
}

/// Why a chat gave no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelError {
    /// The model's server is gone.
    Unreachable,
    /// It's there, but took too long.
    Timeout,
    /// The prompt doesn't fit the model.
    TooLong,
    /// The remote server refused (key, model name, balance).
    Refused(u16),
    Failed,
}

/// The local model a chat would use, when the sidecar has it.
fn local_model(chosen: Option<&str>, sidecar: &SidecarChat) -> Option<String> {
    if !sidecar.supported {
        return None;
    }
    let chosen = chosen.map(str::trim).filter(|m| !m.is_empty()).unwrap_or(sidecar.default_model.trim());
    let file = chosen.rsplit('/').next().unwrap_or(chosen);
    (!file.is_empty() && sidecar.models.iter().any(|m| m == file)).then(|| chosen.to_string())
}

/// A remote model from `spec`, when its URL and model name are set.
fn remote_model(spec: LlmSpec) -> Option<LanguageModel> {
    let set = |v: &Option<String>| v.as_deref().is_some_and(|v| !v.trim().is_empty());
    (set(&spec.url) && set(&spec.model)).then_some(LanguageModel { spec, remote: true, prompt_tokens: REMOTE_PROMPT_TOKENS })
}

/// The local model `spec` names (or the sidecar's default), when the sidecar has it.
fn local_model_from(spec: LlmSpec, sidecar: &SidecarChat) -> Option<LanguageModel> {
    let mut spec = spec;
    spec.model = Some(local_model(spec.model.as_deref(), &sidecar)?);
    // Some of the context goes to the reply and the chat's own markup.
    let room = sidecar.context.saturating_sub(REPLY_TOKENS + 200);
    Some(LanguageModel { spec, remote: false, prompt_tokens: LOCAL_PROMPT_TOKENS.min(room * 9 / 10) })
}

/// The one check for everything built on a language model: AI is turned on, a model is chosen, and
/// what runs it answers. None means those features don't exist for anybody.
pub async fn current(availability: &AiAvailability, db: &DatabasePool) -> Option<LanguageModel> {
    if !availability.is_enabled() {
        return None;
    }
    let spec = ai_settings::resolve_llm_spec(db).await.ok()?;
    if ai_settings::is_remote_llm(&spec.backend) {
        let url = spec.url.as_deref()?.trim().to_string();
        let model = remote_model(spec)?;
        return availability.remote_llm_up(&url).await.then_some(model);
    }
    if !availability.is_connected() {
        return None;
    }
    local_model_from(spec, &availability.sidecar_chat())
}

/// Like [`current`], for background jobs (ad detection) that hold only the database: AI must be on
/// in the settings, and for a local model the sidecar is asked what it has.
pub async fn current_unattended(db: &DatabasePool) -> Option<LanguageModel> {
    if !ai_settings::ai_enabled(db).await.unwrap_or(true) {
        return None;
    }
    let spec = ai_settings::resolve_llm_spec(db).await.ok()?;
    if ai_settings::is_remote_llm(&spec.backend) {
        return remote_model(spec);
    }
    local_model_from(spec, &ai_client::check_health().await?)
}

impl LanguageModel {
    /// One chat; the reply should be JSON matching `schema` (local models are held to it, remote
    /// ones are only asked). `on_status` hears `queued`, `reading` or `writing`. `availability`,
    /// when there is one, is told when the model's server turns out to be gone.
    pub async fn chat(
        &self,
        availability: Option<&AiAvailability>,
        system: &str,
        user: &str,
        schema: &Value,
        on_status: impl FnMut(&str),
    ) -> Result<String, ModelError> {
        if self.remote {
            return private_chat(&self.spec, system, user, REMOTE_REPLY_TOKENS).await.map_err(|e| {
                warn!("The language model gave no answer: {:?}", e);
                match e {
                    ChatFailure::Unreachable => {
                        if let (Some(availability), Some(url)) = (availability, self.spec.url.as_deref()) {
                            availability.set_remote_llm_up(url.trim(), false);
                        }
                        ModelError::Unreachable
                    }
                    ChatFailure::Timeout => ModelError::Timeout,
                    ChatFailure::Status(status) => ModelError::Refused(status),
                    ChatFailure::BadReply => ModelError::Failed,
                }
            });
        }
        ai_client::chat(&self.spec, system, user, schema, REPLY_TOKENS, on_status).await.map_err(|e| {
            if e == ai_client::PROMPT_TOO_LONG {
                return ModelError::TooLong;
            }
            if ai_client::is_interrupted(&e) {
                info!("The AI service went away during a chat");
                if let Some(availability) = availability {
                    availability.sidecar_lost();
                }
                return ModelError::Unreachable;
            }
            warn!("The local language model gave no answer: {}", e);
            ModelError::Failed
        })
    }
}

/// About how many tokens `text` takes, on the high side.
pub fn estimate_tokens(text: &str) -> usize {
    let (mut ascii, mut other) = (0usize, 0usize);
    for c in text.chars() {
        if c.is_ascii() {
            ascii += 1;
        } else {
            other += 1;
        }
    }
    ascii * 2 / 7 + other + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_model_must_be_installed_in_a_sidecar_that_can_chat() {
        let sidecar = SidecarChat { supported: true, models: vec!["a.gguf".into()], default_model: String::new(), context: 8192 };
        assert_eq!(local_model(Some("a.gguf"), &sidecar).as_deref(), Some("a.gguf"));
        assert_eq!(local_model(Some("sub/a.gguf"), &sidecar).as_deref(), Some("sub/a.gguf"));
        assert_eq!(local_model(Some("b.gguf"), &sidecar), None);
        assert_eq!(local_model(None, &sidecar), None);
        assert_eq!(local_model(Some(" "), &sidecar), None);
        let with_default = SidecarChat { default_model: "a.gguf".into(), ..sidecar.clone() };
        assert_eq!(local_model(None, &with_default).as_deref(), Some("a.gguf"));
        let old = SidecarChat { supported: false, ..with_default };
        assert_eq!(local_model(Some("a.gguf"), &old), None);
    }

    #[test]
    fn token_estimates_count_other_scripts_higher() {
        assert!((25..=35).contains(&estimate_tokens(&"word ".repeat(20))));
        assert_eq!(estimate_tokens("酸面团"), 4);
    }
}
