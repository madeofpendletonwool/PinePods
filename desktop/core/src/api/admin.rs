//! What admins set up: AI, sign-in providers, folders of audio on the server. And what
//! anyone can do with it.

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::de::null_default;
use super::{ApiResult, HttpApi, PinepodsApi as _};

/// What the server's AI features can do right now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct AiFeatures {
    /// The admin's switch; nothing about AI shows while it's off.
    pub enabled: bool,
    /// The AI container answers.
    pub connected: bool,
    pub transcription_ready: bool,
    pub ad_detection_available: bool,
    pub ad_removal_ready: bool,
    pub auto_transcribe_all: bool,
    pub auto_detect_ads_all: bool,
    pub auto_queued_only: bool,
}

/// Where transcription and ad detection run.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AiSetup {
    pub transcription_model: String,
    /// `local`, `remote` or `anthropic`.
    pub llm_backend: String,
    #[serde(deserialize_with = "null_default")]
    pub llm_model: String,
    #[serde(deserialize_with = "null_default")]
    pub llm_url: String,
    pub has_api_key: bool,
    /// `sidecar` or `openai`.
    pub transcription_backend: String,
    #[serde(deserialize_with = "null_default")]
    pub transcription_url: String,
    pub has_transcription_api_key: bool,
    #[serde(deserialize_with = "null_default")]
    pub transcription_remote_model: String,
    #[serde(deserialize_with = "null_default")]
    pub transcription_language: String,
    pub transcription_chunk_seconds: i64,
}

/// Keys to store with an [`AiSetup`]; `None` keeps the one the server has.
#[derive(Debug, Clone, Default)]
pub struct AiKeys {
    pub llm: Option<String>,
    pub transcription: Option<String>,
}

/// The models the AI container has.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AiModels {
    pub whisper: Vec<String>,
    pub llm_local: Vec<String>,
}

/// A model for the AI container to fetch.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ModelPull {
    /// `whisper` or `gguf`.
    pub kind: String,
    pub model: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub repo: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub filename: String,
}

/// One of the switches a podcast has for AI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiSwitch {
    Transcribe,
    FindAds,
    /// Skip found ads without asking first.
    SkipAds,
}

impl AiSwitch {
    fn paths(self) -> (&'static str, &'static str) {
        match self {
            Self::Transcribe => (
                "/api/data/get_auto_transcribe",
                "/api/data/adjust_auto_transcribe",
            ),
            Self::FindAds => (
                "/api/data/get_auto_ad_detect",
                "/api/data/adjust_auto_ad_detect",
            ),
            Self::SkipAds => (
                "/api/data/get_ad_skip_auto_activate",
                "/api/data/adjust_ad_skip_auto_activate",
            ),
        }
    }
}

/// A single sign-on provider. `client_secret` is only ever sent, never read back.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OidcSetup {
    #[serde(skip_serializing)]
    pub provider_id: i64,
    pub provider_name: String,
    pub client_id: String,
    pub client_secret: String,
    pub authorization_url: String,
    pub token_url: String,
    pub user_info_url: String,
    pub button_text: String,
    pub scope: String,
    pub button_color: String,
    pub button_text_color: String,
    #[serde(deserialize_with = "null_default")]
    pub icon_svg: String,
    #[serde(deserialize_with = "null_default")]
    pub name_claim: String,
    #[serde(deserialize_with = "null_default")]
    pub email_claim: String,
    #[serde(deserialize_with = "null_default")]
    pub username_claim: String,
    #[serde(deserialize_with = "null_default")]
    pub roles_claim: String,
    #[serde(deserialize_with = "null_default")]
    pub user_role: String,
    #[serde(deserialize_with = "null_default")]
    pub admin_role: String,
    /// Set through the server's environment, so it can't be changed here.
    #[serde(skip_serializing)]
    pub initialized_from_env: bool,
}

/// The addresses a provider publishes about itself.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct OidcAddresses {
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub userinfo_endpoint: String,
}

/// A folder in the server's local media.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct MediaFolder {
    pub name: String,
    pub path: String,
    pub audio_count: i64,
}

/// An episode's own details, and which of them were edited by hand.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct EpisodeDetails {
    pub title: String,
    pub description: String,
    pub pub_date: String,
    pub artwork_url: String,
    pub edited: Vec<String>,
}

/// Edits to an episode; `None` leaves one alone.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct EpisodeEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pub_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artwork_url: Option<String>,
}

/// Which of a channel's new videos are added.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct VideoFilter {
    pub min_minutes: Option<i64>,
    pub max_minutes: Option<i64>,
    #[serde(deserialize_with = "null_default")]
    pub title_contains: String,
    pub exclude_shorts: bool,
}

impl HttpApi {
    // AI

    pub async fn ai_features(&self) -> ApiResult<AiFeatures> {
        self.get("/api/data/ai_status", &[]).await
    }

    pub async fn set_ai_enabled(&self, enabled: bool) -> ApiResult<()> {
        let body = json!({ "enabled": enabled });
        self.call(Method::POST, "/api/data/ai_enabled", Some(&body))
            .await
    }

    /// What happens to every podcast's new episodes.
    pub async fn set_ai_defaults(&self, features: &AiFeatures) -> ApiResult<()> {
        let body = json!({
            "auto_transcribe_all": features.auto_transcribe_all,
            "auto_detect_ads_all": features.auto_detect_ads_all,
            "auto_queued_only": features.auto_queued_only,
        });
        self.call(Method::POST, "/api/data/ai_auto_defaults", Some(&body))
            .await
    }

    pub async fn ai_setup(&self) -> ApiResult<AiSetup> {
        #[derive(Deserialize)]
        struct R {
            settings: AiSetup,
        }
        let r: R = self.get("/api/data/ai_settings", &[]).await?;
        Ok(r.settings)
    }

    pub async fn set_ai_setup(&self, setup: &AiSetup, keys: &AiKeys) -> ApiResult<()> {
        let body = json!({
            "transcription_model": setup.transcription_model,
            "llm_backend": setup.llm_backend,
            "llm_model": setup.llm_model,
            "llm_url": setup.llm_url,
            "llm_api_key": keys.llm,
            "transcription_backend": setup.transcription_backend,
            "transcription_url": setup.transcription_url,
            "transcription_api_key": keys.transcription,
            "transcription_remote_model": setup.transcription_remote_model,
            "transcription_language": setup.transcription_language,
            "transcription_chunk_seconds": setup.transcription_chunk_seconds,
        });
        self.call(Method::POST, "/api/data/ai_settings", Some(&body))
            .await
    }

    pub async fn ai_models(&self) -> ApiResult<AiModels> {
        #[derive(Deserialize)]
        struct R {
            models: AiModels,
        }
        let r: R = self.get("/api/data/ai_models", &[]).await?;
        Ok(r.models)
    }

    pub async fn pull_model(&self, pull: &ModelPull) -> ApiResult<()> {
        self.call(Method::POST, "/api/data/ai_pull_model", Some(pull))
            .await
    }

    /// Looks for ads in an episode, in the background. With `download_first` the server
    /// gets its own copy to look at, so the times fit what's played.
    pub async fn find_ads(&self, episode_id: i64, download_first: bool) -> ApiResult<()> {
        let body = json!({
            "episode_id": episode_id,
            "user_id": self.user_id(),
            "force": true,
            "download_first": download_first,
        });
        self.call(Method::POST, "/api/data/detect_ads", Some(&body))
            .await
    }

    pub async fn ai_switch(&self, podcast_id: i64, which: AiSwitch) -> ApiResult<bool> {
        #[derive(Deserialize)]
        struct R {
            enabled: bool,
        }
        let query = [
            ("podcast_id", podcast_id.to_string()),
            ("user_id", self.user_id().to_string()),
        ];
        let r: R = self.get(which.paths().0, &query).await?;
        Ok(r.enabled)
    }

    pub async fn set_ai_switch(
        &self,
        podcast_id: i64,
        which: AiSwitch,
        enabled: bool,
    ) -> ApiResult<()> {
        let body = json!({
            "podcast_id": podcast_id,
            "user_id": self.user_id(),
            "enabled": enabled,
        });
        self.call(Method::POST, which.paths().1, Some(&body)).await
    }

    // Sign-in providers

    pub async fn oidc_setups(&self) -> ApiResult<Vec<OidcSetup>> {
        #[derive(Deserialize)]
        struct R {
            providers: Vec<OidcSetup>,
        }
        let r: R = self.get("/api/data/list_oidc_providers", &[]).await?;
        Ok(r.providers)
    }

    /// Adds a provider, or changes the one with its id. An empty secret keeps the old one.
    pub async fn save_oidc(&self, setup: &OidcSetup) -> ApiResult<()> {
        if setup.provider_id == 0 {
            return self
                .call(Method::POST, "/api/data/add_oidc_provider", Some(setup))
                .await;
        }
        let path = format!("/api/data/update_oidc_provider/{}", setup.provider_id);
        self.call(Method::PUT, &path, Some(setup)).await
    }

    pub async fn remove_oidc(&self, provider_id: i64) -> ApiResult<()> {
        self.call(
            Method::POST,
            "/api/data/remove_oidc_provider",
            Some(&provider_id),
        )
        .await
    }

    /// Asks the server to read a provider's own description of itself.
    pub async fn discover_oidc(&self, url: &str) -> ApiResult<OidcAddresses> {
        self.post("/api/data/oidc_discovery", &json!({ "url": url }))
            .await
    }

    // Folders on the server

    pub async fn media_folders(&self, path: &str) -> ApiResult<Vec<MediaFolder>> {
        #[derive(Deserialize)]
        struct R {
            directories: Vec<MediaFolder>,
        }
        let query = [("path", path.to_string())];
        let r: R = self.get("/api/data/list_local_directories", &query).await?;
        Ok(r.directories)
    }

    /// Makes a podcast from a folder of audio, reading new files as they appear.
    pub async fn add_local_podcast(
        &self,
        path: &str,
        name: &str,
        author: &str,
        description: &str,
    ) -> ApiResult<()> {
        let body = json!({
            "user_id": self.user_id(),
            "directory_path": path,
            "podcast_name": name,
            "author": author,
            "description": description,
            "auto_refresh": true,
        });
        self.call(Method::POST, "/api/data/add_local_podcast", Some(&body))
            .await
    }

    // An episode's own details

    pub async fn episode_details(&self, episode_id: i64) -> ApiResult<EpisodeDetails> {
        let path = format!("/api/data/episode/{episode_id}/details");
        self.get(&path, &[]).await
    }

    pub async fn edit_episode(&self, episode_id: i64, edit: &EpisodeEdit) -> ApiResult<()> {
        let path = format!("/api/data/episode/{episode_id}/details");
        self.call(Method::PUT, &path, Some(edit)).await
    }

    /// Puts back what the feed says.
    pub async fn reset_episode(&self, episode_id: i64) -> ApiResult<()> {
        let path = format!("/api/data/episode/{episode_id}/details/reset");
        self.call(Method::POST, &path, None::<&Value>).await
    }

    // Channels

    pub async fn video_filter(&self, podcast_id: i64) -> ApiResult<VideoFilter> {
        let query = [
            ("podcast_id", podcast_id.to_string()),
            ("user_id", self.user_id().to_string()),
        ];
        self.get("/api/data/youtube_video_filter", &query).await
    }

    pub async fn set_video_filter(&self, podcast_id: i64, filter: &VideoFilter) -> ApiResult<()> {
        let body = json!({
            "podcast_id": podcast_id,
            "user_id": self.user_id(),
            "min_minutes": filter.min_minutes,
            "max_minutes": filter.max_minutes,
            "title_contains": filter.title_contains,
            "exclude_shorts": filter.exclude_shorts,
        });
        self.call(
            Method::POST,
            "/api/data/update_youtube_video_filter",
            Some(&body),
        )
        .await
    }
}
