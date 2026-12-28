//! Global AI configuration (the `AISettings` singleton row) and helpers that resolve it into
//! the per-request specs sent to the stateless `pinepods-ai` sidecar (#790).
//!
//! Admins pick where transcription runs — the sidecar's whisper model, or any OpenAI-compatible
//! `/audio/transcriptions` endpoint (no sidecar needed) — and the LLM backend used for ad
//! detection — either the sidecar's bundled local GGUF or a remote OpenAI-compatible / Anthropic
//! endpoint that the API calls itself (`ad_detection_llm`) — from the AI Settings page. API keys
//! are stored encrypted (Fernet, same as other secrets) and never returned to clients.

use crate::database::DatabasePool;
use crate::services::ai_client::LlmSpec;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use crate::database::dialect::dialect_match;

/// `TranscriptionBackend` values: the sidecar's whisper (default) or an OpenAI-compatible server.
pub const ASR_SIDECAR: &str = "sidecar";
pub const ASR_OPENAI: &str = "openai";
/// Audio sent per `/audio/transcriptions` request. 780 s of 16 kHz mono WAV stays under OpenAI's
/// 25 MiB upload limit.
pub const DEFAULT_CHUNK_SECONDS: i32 = 600;
const CHUNK_SECONDS: std::ops::RangeInclusive<i32> = 10..=780;
/// Sent as `model` when the admin left the remote model blank (the API requires one).
const DEFAULT_REMOTE_MODEL: &str = "whisper-1";

fn default_asr_backend() -> String {
    ASR_SIDECAR.to_string()
}

fn default_chunk_seconds() -> i32 {
    DEFAULT_CHUNK_SECONDS
}

/// Bulk transcriptions a remote server is sent at the same time.
const AT_ONCE: std::ops::RangeInclusive<i32> = 1..=8;

fn default_at_once() -> i32 {
    *AT_ONCE.start()
}

fn clamp_at_once(n: i32) -> i32 {
    n.clamp(*AT_ONCE.start(), *AT_ONCE.end())
}

fn clamp_chunk_seconds(seconds: i32) -> i32 {
    seconds.clamp(*CHUNK_SECONDS.start(), *CHUNK_SECONDS.end())
}

/// A stored text, trimmed; empty counts as unset.
fn non_empty(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// AI config as shown to (and updated from) the AI Settings page. Never carries the API keys —
/// only whether one is set.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AiSettings {
    pub transcription_model: String,
    pub llm_backend: String, // "local" | "remote"
    pub llm_model: Option<String>,
    pub llm_url: Option<String>,
    pub has_api_key: bool,
    pub whisper_device: String,
    pub whisper_compute_type: String,
    #[serde(default = "default_asr_backend")]
    pub transcription_backend: String, // "sidecar" | "openai"
    #[serde(default)]
    pub transcription_url: Option<String>,
    #[serde(default)]
    pub has_transcription_api_key: bool,
    #[serde(default)]
    pub transcription_remote_model: Option<String>,
    #[serde(default)]
    pub transcription_language: Option<String>,
    #[serde(default = "default_chunk_seconds")]
    pub transcription_chunk_seconds: i32,
    #[serde(default = "default_at_once")]
    pub transcription_at_once: i32,
    /// Admin overrides of the ad detection prompt; empty means the built-in default.
    #[serde(default)]
    pub ad_system_prompt: Option<String>,
    #[serde(default)]
    pub ad_instruction: Option<String>,
    /// The built-in prompts, for showing them as placeholders.
    #[serde(default)]
    pub ad_system_prompt_default: String,
    #[serde(default)]
    pub ad_instruction_default: String,
}

/// Update payload from the settings page. An API key is only written when `Some(non-empty)`,
/// so leaving the field blank preserves the stored key; `clear_api_key` /
/// `clear_transcription_api_key` remove it. The `transcription_*` fields keep their stored value
/// when absent, so older clients don't reset them; `Some("")` clears one.
#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
pub struct AiSettingsUpdate {
    pub transcription_model: String,
    pub llm_backend: String,
    pub llm_model: Option<String>,
    pub llm_url: Option<String>,
    pub llm_api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
    pub whisper_device: Option<String>,
    pub whisper_compute_type: Option<String>,
    #[serde(default)]
    pub transcription_backend: Option<String>,
    #[serde(default)]
    pub transcription_url: Option<String>,
    #[serde(default)]
    pub transcription_api_key: Option<String>,
    #[serde(default)]
    pub clear_transcription_api_key: bool,
    #[serde(default)]
    pub transcription_remote_model: Option<String>,
    #[serde(default)]
    pub transcription_language: Option<String>,
    #[serde(default)]
    pub transcription_chunk_seconds: Option<i32>,
    #[serde(default)]
    pub transcription_at_once: Option<i32>,
    /// Absent keeps the stored prompt; an empty string clears it.
    #[serde(default)]
    pub ad_system_prompt: Option<String>,
    #[serde(default)]
    pub ad_instruction: Option<String>,
}

/// Raw row incl. the still-encrypted API keys (internal only).
#[derive(Default)]
struct RawAiSettings {
    transcription_model: String,
    llm_backend: String,
    llm_model: Option<String>,
    llm_url: Option<String>,
    llm_api_key: Option<String>,
    whisper_device: String,
    whisper_compute_type: String,
    transcription_backend: Option<String>,
    transcription_url: Option<String>,
    transcription_api_key: Option<String>,
    transcription_remote_model: Option<String>,
    transcription_language: Option<String>,
    transcription_chunk_seconds: Option<i32>,
    transcription_at_once: Option<i32>,
    ad_system_prompt: Option<String>,
    ad_instruction: Option<String>,
}

impl RawAiSettings {
    fn defaults() -> Self {
        Self {
            transcription_model: "base".to_string(),
            llm_backend: "local".to_string(),
            whisper_device: "cpu".to_string(),
            whisper_compute_type: "int8".to_string(),
            ..Default::default()
        }
    }

    fn uses_remote_asr(&self) -> bool {
        self.transcription_backend.as_deref() == Some(ASR_OPENAI)
    }

    fn chunk_seconds(&self) -> i32 {
        clamp_chunk_seconds(self.transcription_chunk_seconds.unwrap_or(DEFAULT_CHUNK_SECONDS))
    }

    fn at_once(&self) -> i32 {
        clamp_at_once(self.transcription_at_once.unwrap_or_else(default_at_once))
    }
}

/// Map a selected row; written once for the Postgres/SQLite and MySQL row types.
macro_rules! raw_from_row {
    ($r:expr) => {{
        let r = $r;
        RawAiSettings {
            transcription_model: r.try_get("transcription_model").unwrap_or_else(|_| "base".into()),
            llm_backend: r.try_get("llm_backend").unwrap_or_else(|_| "local".into()),
            llm_model: r.try_get("llm_model").ok().flatten(),
            llm_url: r.try_get("llm_url").ok().flatten(),
            llm_api_key: r.try_get("llm_api_key").ok().flatten(),
            whisper_device: r.try_get("whisper_device").unwrap_or_else(|_| "cpu".into()),
            whisper_compute_type: r.try_get("whisper_compute_type").unwrap_or_else(|_| "int8".into()),
            transcription_backend: r.try_get("transcription_backend").ok().flatten(),
            transcription_url: r.try_get("transcription_url").ok().flatten(),
            transcription_api_key: r.try_get("transcription_api_key").ok().flatten(),
            transcription_remote_model: r.try_get("transcription_remote_model").ok().flatten(),
            transcription_language: r.try_get("transcription_language").ok().flatten(),
            transcription_chunk_seconds: r.try_get("transcription_chunk_seconds").ok().flatten(),
            transcription_at_once: r.try_get("transcription_at_once").ok().flatten(),
            ad_system_prompt: r.try_get("ad_system_prompt").ok().flatten(),
            ad_instruction: r.try_get("ad_instruction").ok().flatten(),
        }
    }};
}

macro_rules! select_columns {
    () => {
        "TranscriptionModel AS transcription_model, LlmBackend AS llm_backend,
        LlmModel AS llm_model, LlmUrl AS llm_url, LlmApiKey AS llm_api_key,
        WhisperDevice AS whisper_device, WhisperComputeType AS whisper_compute_type,
        TranscriptionBackend AS transcription_backend, TranscriptionUrl AS transcription_url,
        TranscriptionApiKey AS transcription_api_key, TranscriptionRemoteModel AS transcription_remote_model,
        TranscriptionLanguage AS transcription_language, TranscriptionChunkSeconds AS transcription_chunk_seconds,
        TranscriptionAtOnce AS transcription_at_once, AdSystemPrompt AS ad_system_prompt,
        AdInstruction AS ad_instruction"
    };
}

async fn read_row(db_pool: &DatabasePool) -> Result<RawAiSettings, String> {
    // The two SELECTs differ only by table-name quoting; mapping happens per-arm because the
    // Postgres and MySQL row types are distinct.
    dialect_match!(db_pool, {
        pg(pool) => {
            let row = q::query(concat!("SELECT ", select_columns!(), r#" FROM "AISettings" WHERE AISettingsID = 1"#))
                .fetch_optional(pool)
                .await
                .map_err(|e| e.to_string())?;
            Ok(row.map_or_else(RawAiSettings::defaults, |r| raw_from_row!(r)))
        },
        mysql(pool) => {
            let row = sqlx::query(concat!("SELECT ", select_columns!(), " FROM AISettings WHERE AISettingsID = 1"))
                .fetch_optional(pool)
                .await
                .map_err(|e| e.to_string())?;
            Ok(row.map_or_else(RawAiSettings::defaults, |r| raw_from_row!(r)))
        },
    })
}

/// How many bulk transcriptions may run now. The sidecar shares one machine, so it gets one.
pub async fn bulk_transcriptions_at_once(db_pool: &DatabasePool) -> usize {
    match read_row(db_pool).await {
        Ok(raw) if raw.uses_remote_asr() => raw.at_once() as usize,
        _ => 1,
    }
}

/// AI config for the settings page (API keys redacted).
pub async fn get_ai_settings(db_pool: &DatabasePool) -> Result<AiSettings, String> {
    let raw = read_row(db_pool).await?;
    let is_set = |k: &Option<String>| k.as_deref().is_some_and(|k| !k.is_empty());
    Ok(AiSettings {
        has_api_key: is_set(&raw.llm_api_key),
        has_transcription_api_key: is_set(&raw.transcription_api_key),
        transcription_backend: if raw.uses_remote_asr() { ASR_OPENAI } else { ASR_SIDECAR }.to_string(),
        transcription_chunk_seconds: raw.chunk_seconds(),
        transcription_at_once: raw.at_once(),
        transcription_model: raw.transcription_model,
        llm_backend: raw.llm_backend,
        llm_model: raw.llm_model,
        llm_url: raw.llm_url,
        whisper_device: raw.whisper_device,
        whisper_compute_type: raw.whisper_compute_type,
        transcription_url: raw.transcription_url,
        transcription_remote_model: raw.transcription_remote_model,
        transcription_language: raw.transcription_language,
        ad_system_prompt: non_empty(raw.ad_system_prompt),
        ad_instruction: non_empty(raw.ad_instruction),
        ad_system_prompt_default: crate::services::ad_detection_llm::AD_SYSTEM_PROMPT.to_string(),
        ad_instruction_default: crate::services::ad_detection_llm::AD_INSTRUCTION.to_string(),
    })
}

/// The admin's ad detection prompt overrides; empty counts as unset (use the defaults).
pub async fn ad_prompt_overrides(db_pool: &DatabasePool) -> (Option<String>, Option<String>) {
    match read_row(db_pool).await {
        Ok(raw) => (non_empty(raw.ad_system_prompt), non_empty(raw.ad_instruction)),
        Err(_) => (None, None),
    }
}

/// Where an AI capability runs: transcription per `AISettings.TranscriptionBackend`, ad detection
/// per `AISettings.LlmBackend`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiRoute {
    /// The `pinepods-ai` sidecar (its whisper, or its bundled GGUF LLM).
    Sidecar,
    /// A remote server with a URL set, called by the API itself.
    Remote,
    /// A remote backend is chosen but has no URL yet.
    Unconfigured,
}

fn remote_route(url: Option<&str>) -> AiRoute {
    if url.is_some_and(|u| !u.trim().is_empty()) {
        AiRoute::Remote
    } else {
        AiRoute::Unconfigured
    }
}

/// The configured transcription route; a settings read error counts as the sidecar (the default).
pub async fn asr_route(db_pool: &DatabasePool) -> AiRoute {
    match read_row(db_pool).await {
        Ok(raw) if raw.uses_remote_asr() => remote_route(raw.transcription_url.as_deref()),
        _ => AiRoute::Sidecar,
    }
}

/// Where ad detection runs: `remote`/`anthropic` LLM backends are called directly, `local` needs
/// the sidecar. A settings read error counts as the sidecar (the default).
pub async fn ad_route(db_pool: &DatabasePool) -> AiRoute {
    match read_row(db_pool).await {
        Ok(raw) if is_remote_llm(&raw.llm_backend) => remote_route(raw.llm_url.as_deref()),
        _ => AiRoute::Sidecar,
    }
}

/// LLM backends the API calls itself (OpenAI-compatible or Anthropic Messages); `local` runs in
/// the sidecar.
pub fn is_remote_llm(backend: &str) -> bool {
    matches!(backend, "remote" | "anthropic")
}

/// An OpenAI-compatible transcription endpoint, resolved with its decrypted key.
#[derive(Debug, Clone)]
pub struct RemoteAsr {
    /// Base URL incl. the API version, e.g. `http://host:8000/v1`; no trailing slash.
    pub url: String,
    pub api_key: Option<String>,
    pub model: String,
    /// Sent as `language` when set; otherwise the server detects it.
    pub language: Option<String>,
    pub chunk_seconds: u32,
}

/// Resolve the OpenAI-compatible transcription settings, decrypting the API key.
pub async fn remote_asr(db_pool: &DatabasePool) -> Result<RemoteAsr, String> {
    let raw = read_row(db_pool).await?;
    let non_empty = |v: Option<String>| v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let url = non_empty(raw.transcription_url.clone())
        .ok_or_else(|| "No transcription URL is configured".to_string())?;
    let api_key = match non_empty(raw.transcription_api_key.clone()) {
        Some(enc) => Some(
            db_pool
                .decrypt_password(&enc)
                .await
                .map_err(|e| format!("Could not decrypt the transcription API key: {}", e))?,
        ),
        None => None,
    };
    Ok(RemoteAsr {
        url: url.trim_end_matches('/').to_string(),
        api_key,
        model: non_empty(raw.transcription_remote_model.clone())
            .unwrap_or_else(|| DEFAULT_REMOTE_MODEL.to_string()),
        language: non_empty(raw.transcription_language.clone()),
        chunk_seconds: raw.chunk_seconds() as u32,
    })
}

/// The whisper model to transcribe with (admin-configured, default `base`).
pub async fn transcription_model(db_pool: &DatabasePool) -> String {
    read_row(db_pool).await.map(|r| r.transcription_model).unwrap_or_else(|_| "base".to_string())
}

/// Resolve the configured LLM backend into a per-request `LlmSpec`, decrypting the API key.
pub async fn resolve_llm_spec(db_pool: &DatabasePool) -> Result<LlmSpec, String> {
    let raw = read_row(db_pool).await?;
    let api_key = match raw.llm_api_key {
        Some(enc) if !enc.is_empty() => db_pool.decrypt_password(&enc).await.ok(),
        _ => None,
    };
    Ok(LlmSpec {
        backend: raw.llm_backend,
        model: raw.llm_model,
        url: raw.llm_url,
        api_key,
    })
}

/// The API key to store: `stored` unless the update clears it or supplies a new (encrypted) one.
async fn next_key(
    db_pool: &DatabasePool,
    stored: Option<String>,
    new: Option<&str>,
    clear: bool,
) -> Result<Option<String>, String> {
    if clear {
        return Ok(None);
    }
    match new.filter(|k| !k.is_empty()) {
        Some(k) => Ok(Some(db_pool.encrypt_password(k).await.map_err(|e| e.to_string())?)),
        None => Ok(stored),
    }
}

/// Persist AI settings from the settings page. Encrypts an API key when a new one is supplied.
pub async fn set_ai_settings(db_pool: &DatabasePool, update: AiSettingsUpdate) -> Result<(), String> {
    let stored = read_row(db_pool).await?;
    let llm_key = next_key(db_pool, stored.llm_api_key, update.llm_api_key.as_deref(), update.clear_api_key).await?;
    let asr_key = next_key(
        db_pool,
        stored.transcription_api_key,
        update.transcription_api_key.as_deref(),
        update.clear_transcription_api_key,
    )
    .await?;
    // Absent keeps the stored value; an empty string clears it.
    let keep = |new: Option<String>, old: Option<String>| match new {
        Some(v) => Some(v.trim().to_string()).filter(|v| !v.is_empty()),
        None => old,
    };
    let asr_backend = match update.transcription_backend.as_deref() {
        Some(ASR_OPENAI) => Some(ASR_OPENAI.to_string()),
        Some(_) => Some(ASR_SIDECAR.to_string()),
        None => stored.transcription_backend,
    };
    let asr_url = keep(update.transcription_url, stored.transcription_url);
    let asr_model = keep(update.transcription_remote_model, stored.transcription_remote_model);
    let asr_language = keep(update.transcription_language, stored.transcription_language);
    let chunk_seconds =
        update.transcription_chunk_seconds.map(clamp_chunk_seconds).or(stored.transcription_chunk_seconds);
    let at_once = update.transcription_at_once.map(clamp_at_once).or(stored.transcription_at_once);
    let ad_system_prompt = keep(update.ad_system_prompt, stored.ad_system_prompt);
    let ad_instruction = keep(update.ad_instruction, stored.ad_instruction);

    let device = update.whisper_device.unwrap_or_else(|| "cpu".to_string());
    let compute = update.whisper_compute_type.unwrap_or_else(|| "int8".to_string());

    dialect_match!(db_pool, {
        pg(pool) => {
            q::query(r#"
                UPDATE "AISettings" SET TranscriptionModel=$1, LlmBackend=$2, LlmModel=$3,
                    LlmUrl=$4, LlmApiKey=$5, WhisperDevice=$6, WhisperComputeType=$7,
                    TranscriptionBackend=$8, TranscriptionUrl=$9, TranscriptionApiKey=$10,
                    TranscriptionRemoteModel=$11, TranscriptionLanguage=$12, TranscriptionChunkSeconds=$13,
                    TranscriptionAtOnce=$14, AdSystemPrompt=$15, AdInstruction=$16,
                    UpdatedAt=CURRENT_TIMESTAMP WHERE AISettingsID = 1
            "#)
            .bind(&update.transcription_model).bind(&update.llm_backend).bind(&update.llm_model)
            .bind(&update.llm_url).bind(&llm_key).bind(&device).bind(&compute)
            .bind(&asr_backend).bind(&asr_url).bind(&asr_key)
            .bind(&asr_model).bind(&asr_language).bind(chunk_seconds)
            .bind(at_once).bind(&ad_system_prompt).bind(&ad_instruction)
            .execute(pool).await.map_err(|e| e.to_string())?;
        },
        mysql(pool) => {
            sqlx::query(r#"
                UPDATE AISettings SET TranscriptionModel=?, LlmBackend=?, LlmModel=?,
                    LlmUrl=?, LlmApiKey=?, WhisperDevice=?, WhisperComputeType=?,
                    TranscriptionBackend=?, TranscriptionUrl=?, TranscriptionApiKey=?,
                    TranscriptionRemoteModel=?, TranscriptionLanguage=?, TranscriptionChunkSeconds=?,
                    TranscriptionAtOnce=?, AdSystemPrompt=?, AdInstruction=?,
                    UpdatedAt=CURRENT_TIMESTAMP WHERE AISettingsID = 1
            "#)
            .bind(&update.transcription_model).bind(&update.llm_backend).bind(&update.llm_model)
            .bind(&update.llm_url).bind(&llm_key).bind(&device).bind(&compute)
            .bind(&asr_backend).bind(&asr_url).bind(&asr_key)
            .bind(&asr_model).bind(&asr_language).bind(chunk_seconds)
            .bind(at_once).bind(&ad_system_prompt).bind(&ad_instruction)
            .execute(pool).await.map_err(|e| e.to_string())?;
        },
    });
    Ok(())
}

/// Whether an admin has AI features turned on (`AISettings.Enabled`, default on).
pub async fn ai_enabled(db_pool: &DatabasePool) -> Result<bool, String> {
    let v = dialect_match!(db_pool, {
        pg(pool) => {
            q::query_scalar::<bool>(r#"SELECT enabled FROM "AISettings" WHERE aisettingsid = 1"#)
                .fetch_optional(pool)
                .await
                .map_err(|e| e.to_string())?
                .unwrap_or(true)
        },
        mysql(pool) => {
            sqlx::query_scalar::<_, i8>("SELECT Enabled FROM AISettings WHERE AISettingsID = 1")
                .fetch_optional(pool)
                .await
                .map_err(|e| e.to_string())?
                .is_none_or(|v| v != 0)
        },
    });
    Ok(v)
}

/// Turn AI features on or off for the whole server.
pub async fn set_ai_enabled(db_pool: &DatabasePool, enabled: bool) -> Result<(), String> {
    dialect_match!(db_pool, {
        pg(pool) => {
            q::query(r#"UPDATE "AISettings" SET enabled = $1, updatedat = CURRENT_TIMESTAMP WHERE aisettingsid = 1"#)
                .bind(enabled).execute(pool).await.map_err(|e| e.to_string())?;
        },
        mysql(pool) => {
            sqlx::query("UPDATE AISettings SET Enabled = ?, UpdatedAt = CURRENT_TIMESTAMP WHERE AISettingsID = 1")
                .bind(enabled).execute(pool).await.map_err(|e| e.to_string())?;
        },
    });
    Ok(())
}

/// Server-wide switches, OR'd with each podcast's own opt-ins (`Podcasts.AutoTranscribe` /
/// `AutoAdDetect`). Ad detection still runs only once a transcript exists.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AutoDefaults {
    pub auto_transcribe_all: bool,
    pub auto_detect_ads_all: bool,
    /// Both only for episodes in a user's queue, rather than every new episode.
    pub auto_queued_only: bool,
    /// Make chapters for transcribed episodes that have none.
    pub auto_chapters: bool,
}

/// The server-wide auto switches; a read error counts as all off.
pub async fn auto_defaults(db_pool: &DatabasePool) -> AutoDefaults {
    let row: Option<(bool, bool, bool, bool)> = dialect_match!(db_pool, {
        pg(pool) => q::query(
            r#"SELECT autotranscribeall AS t, autoaddetectall AS a, autoqueuedonly AS q, autochapters AS c FROM "AISettings" WHERE aisettingsid = 1"#,
        )
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .map(|r| {
            let flag = |c: &str| r.try_get::<bool, _>(c).unwrap_or(false);
            (flag("t"), flag("a"), flag("q"), flag("c"))
        }),
        mysql(pool) => sqlx::query(
            "SELECT AutoTranscribeAll AS t, AutoAdDetectAll AS a, AutoQueuedOnly AS q, AutoChapters AS c FROM AISettings WHERE AISettingsID = 1",
        )
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .map(|r| {
            let flag = |c: &str| r.try_get::<i8, _>(c).is_ok_and(|v| v != 0);
            (flag("t"), flag("a"), flag("q"), flag("c"))
        }),
    });
    let (auto_transcribe_all, auto_detect_ads_all, auto_queued_only, auto_chapters) = row.unwrap_or_default();
    AutoDefaults { auto_transcribe_all, auto_detect_ads_all, auto_queued_only, auto_chapters }
}

/// Set the server-wide auto switches; `None` keeps one.
pub async fn set_auto_defaults(
    db_pool: &DatabasePool,
    transcribe: Option<bool>,
    detect_ads: Option<bool>,
    queued_only: Option<bool>,
    chapters: Option<bool>,
) -> Result<AutoDefaults, String> {
    dialect_match!(db_pool, {
        pg(pool) => {
            q::query(r#"
                UPDATE "AISettings" SET autotranscribeall = COALESCE($1, autotranscribeall),
                    autoaddetectall = COALESCE($2, autoaddetectall),
                    autoqueuedonly = COALESCE($3, autoqueuedonly),
                    autochapters = COALESCE($4, autochapters), updatedat = CURRENT_TIMESTAMP
                WHERE aisettingsid = 1
            "#)
            .bind(transcribe).bind(detect_ads).bind(queued_only).bind(chapters).execute(pool).await.map_err(|e| e.to_string())?;
        },
        mysql(pool) => {
            sqlx::query("
                UPDATE AISettings SET AutoTranscribeAll = COALESCE(?, AutoTranscribeAll),
                    AutoAdDetectAll = COALESCE(?, AutoAdDetectAll),
                    AutoQueuedOnly = COALESCE(?, AutoQueuedOnly),
                    AutoChapters = COALESCE(?, AutoChapters), UpdatedAt = CURRENT_TIMESTAMP
                WHERE AISettingsID = 1
            ")
            .bind(transcribe).bind(detect_ads).bind(queued_only).bind(chapters).execute(pool).await.map_err(|e| e.to_string())?;
        },
    });
    Ok(auto_defaults(db_pool).await)
}
