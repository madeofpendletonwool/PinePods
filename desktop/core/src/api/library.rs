//! Endpoints for organizing a library: hiding and completing episodes, the inbox,
//! labels, notes, smart playlists, podcast options, activity and server upkeep.
//!
//! These are methods of [`HttpApi`]; pages reach them through
//! [`PinepodsApi::http`](super::PinepodsApi::http).

use std::path::Path;
use std::time::Duration;

use reqwest::Method;
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::de::{flexible_bool, null_default};
use super::models::{
    CreditedPerson, Episode, EpisodeKey, EpisodesEnvelope, QueueEnvelope, QueueItem, ShareLink,
    StoredTranscript,
};
use super::settings::{ListeningReport, ReportEpisode, ReportPodcast};
use super::{ApiError, ApiResult, HttpApi, PinepodsApi, TaskInfo, http::decode};

/// Cutting a clip or taking in a large upload can take a while.
const SLOW: Duration = Duration::from_secs(10 * 60);

/// The account's theme, and the pair used when it follows the system.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ThemeSettings {
    pub theme: String,
    /// `None` from servers without the setting.
    pub match_system: Option<bool>,
    pub light_theme: Option<String>,
    pub dark_theme: Option<String>,
}

/// What the server has for an episode, besides what its feed links to.
#[derive(Debug, Clone, Default)]
pub struct Transcripts {
    pub made: Option<StoredTranscript>,
    pub uploaded: Option<StoredTranscript>,
    /// False on servers from before uploads.
    pub can_upload: bool,
}

/// SponsorBlock, for skipping parts of YouTube videos.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SponsorBlock {
    /// The admin hasn't turned it off for the server.
    pub available: bool,
    pub enabled: bool,
    pub categories: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteItem {
    #[default]
    Episode,
    Video,
    Podcast,
}

/// A mark (`start` only), a highlight (`start` and `end`) or a note on a whole episode
/// or podcast (neither).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Note {
    pub note_id: i64,
    pub item: NoteItem,
    pub episode_id: Option<i64>,
    pub podcast_id: Option<i64>,
    pub start: Option<f64>,
    pub end: Option<f64>,
    #[serde(deserialize_with = "null_default")]
    pub text: String,
    pub episode_title: Option<String>,
    #[serde(deserialize_with = "null_default")]
    pub podcast_name: String,
    pub artwork: Option<String>,
    /// Unix seconds.
    pub created_at: i64,
    /// False when the episode has since left the library.
    pub available: bool,
    /// What was said in a highlight, when there's a transcript.
    pub transcript: Option<String>,
}

impl Note {
    pub fn episode(&self) -> Option<EpisodeKey> {
        Some(EpisodeKey {
            episode_id: self.episode_id?,
            is_youtube: self.item == NoteItem::Video,
        })
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Notes {
    pub notes: Vec<Note>,
    pub total: i64,
}

/// Which notes to list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NotesQuery {
    pub episode: Option<EpisodeKey>,
    pub podcast_id: Option<i64>,
    pub search: Option<String>,
    pub offset: usize,
    pub limit: usize,
}

/// How to reorder the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueOrder {
    Current,
    Shuffle,
    SmartShuffle,
    DateDesc,
    DateAsc,
    DurationAsc,
    DurationDesc,
    Priority,
}

/// What a link to an episode led to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    Episode,
    Podcast,
    #[default]
    Nothing,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LinkResult {
    pub kind: LinkKind,
    pub episodes: Vec<LinkedEpisode>,
    /// `invalid`, `blocked` or `unreachable`.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkedEpisode {
    pub title: String,
    pub podcast_title: Option<String>,
    pub description: Option<String>,
    pub artwork_url: Option<String>,
    pub audio_url: String,
    pub duration: Option<i64>,
    pub pub_date: Option<String>,
    pub is_video: bool,
    /// Set when it came from a podcast's feed.
    #[serde(skip_serializing)]
    pub feed_url: Option<String>,
    pub page_url: Option<String>,
}

/// What newly followed podcasts start with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct NewPodcastDefaults {
    pub auto_download: bool,
    pub auto_queue: bool,
    pub notifications: bool,
    pub auto_play_next: bool,
    pub trim_silence: bool,
}

/// A setting a podcast has of its own or takes from the account.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct KeepLatest {
    /// 0 keeps them all.
    #[serde(deserialize_with = "null_default")]
    pub count: i64,
    #[serde(deserialize_with = "null_default")]
    pub customized: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AutoDelete {
    #[serde(deserialize_with = "flexible_bool")]
    pub enabled: bool,
    #[serde(deserialize_with = "null_default")]
    pub customized: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AutoQueue {
    #[serde(deserialize_with = "flexible_bool")]
    pub auto_queue: bool,
    /// 2 (highest) to -2; `None` from servers without priorities.
    pub priority: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Label {
    pub label_id: i64,
    pub name: String,
    pub color: String,
    pub episode_count: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct LabelAssignment {
    pub label_id: i64,
    pub episode_id: i64,
    #[serde(default)]
    pub is_youtube: bool,
}

/// A smart playlist's rules, as the editor changes them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlaylistRules {
    pub name: String,
    pub description: Option<String>,
    pub podcast_ids: Option<Vec<i64>>,
    pub label_ids: Option<Vec<i64>>,
    pub include_unplayed: bool,
    pub include_partially_played: bool,
    pub include_played: bool,
    pub play_progress_min: Option<f64>,
    pub play_progress_max: Option<f64>,
    pub time_filter_hours: Option<i64>,
    /// Minutes.
    pub min_duration: Option<i64>,
    pub max_duration: Option<i64>,
    pub sort_order: String,
    pub group_by_podcast: bool,
    pub max_episodes: Option<i64>,
    pub icon_name: String,
    /// `alternate` or `priority`.
    pub podcast_order: Option<String>,
}

/// The rules as they come with a playlist's episodes: lengths in minutes there, too.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct PlaylistRulesInfo {
    #[serde(deserialize_with = "null_default")]
    name: String,
    description: Option<String>,
    podcast_ids: Option<Vec<i64>>,
    label_ids: Option<Vec<i64>>,
    include_unplayed: bool,
    include_partially_played: bool,
    include_played: bool,
    play_progress_min: Option<f64>,
    play_progress_max: Option<f64>,
    time_filter_hours: Option<i64>,
    min_duration: Option<i64>,
    max_duration: Option<i64>,
    #[serde(deserialize_with = "null_default")]
    sort_order: String,
    group_by_podcast: bool,
    max_episodes: Option<i64>,
    #[serde(deserialize_with = "null_default")]
    icon_name: String,
    podcast_order: Option<String>,
}

impl From<PlaylistRulesInfo> for PlaylistRules {
    fn from(i: PlaylistRulesInfo) -> Self {
        Self {
            name: i.name,
            description: i.description.filter(|d| !d.is_empty()),
            podcast_ids: i.podcast_ids.filter(|ids| !ids.is_empty()),
            label_ids: i.label_ids.filter(|ids| !ids.is_empty()),
            include_unplayed: i.include_unplayed,
            include_partially_played: i.include_partially_played,
            include_played: i.include_played,
            play_progress_min: i.play_progress_min,
            play_progress_max: i.play_progress_max,
            time_filter_hours: i.time_filter_hours,
            min_duration: i.min_duration,
            max_duration: i.max_duration,
            sort_order: if i.sort_order.is_empty() {
                "date_desc".into()
            } else {
                i.sort_order
            },
            group_by_podcast: i.group_by_podcast,
            max_episodes: i.max_episodes,
            icon_name: i.icon_name,
            podcast_order: i.podcast_order,
        }
    }
}

impl Default for PlaylistRules {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: None,
            podcast_ids: None,
            label_ids: None,
            include_unplayed: true,
            include_partially_played: true,
            include_played: false,
            play_progress_min: None,
            play_progress_max: None,
            time_filter_hours: None,
            min_duration: None,
            max_duration: None,
            sort_order: "date_desc".into(),
            group_by_podcast: false,
            max_episodes: None,
            icon_name: "ph-playlist".into(),
            podcast_order: None,
        }
    }
}

/// A message in the activity panel.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Activity {
    pub id: String,
    pub category: String,
    /// `info`, `success`, `warning` or `error`.
    pub severity: String,
    pub title: String,
    pub body: Option<String>,
    pub episode_id: Option<i64>,
    pub podcast_id: Option<i64>,
    pub created_at: String,
    pub read: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct FailingFeed {
    pub podcast_id: i64,
    pub name: String,
    pub feed_url: String,
    pub kind: String,
    pub error: Option<String>,
    pub failures: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct FailedImport {
    pub id: i64,
    pub feed_url: String,
    pub source: String,
    pub kind: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct FeedProblems {
    pub feeds: Vec<FailingFeed>,
    pub imports: Vec<FailedImport>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SharedLink {
    pub share_code: String,
    #[serde(deserialize_with = "null_default")]
    pub episode_title: String,
    #[serde(deserialize_with = "null_default")]
    pub podcast_name: String,
    #[serde(deserialize_with = "null_default")]
    pub expiration_date: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct BackupFile {
    pub filename: String,
    pub size: u64,
    /// Unix seconds.
    pub modified: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct BackupFiles {
    pub backup_files: Vec<BackupFile>,
    /// `sqlite` needs no database password.
    pub database_type: String,
}

/// A month's or year's listening, for Rewind.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Rewind {
    pub period: String,
    pub report: ListeningReport,
    /// The period before's listening, to compare with.
    pub previous_seconds: i64,
    pub first_play: Option<ReportEpisode>,
    pub new_podcasts: Vec<ReportPodcast>,
    pub new_podcast_count: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct TranscriptHit {
    pub episode: Episode,
    pub mentions: i64,
    pub moments: Vec<Moment>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Moment {
    pub start: Option<f64>,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PersonHit {
    pub person_id: Option<i64>,
    pub podpeople_id: Option<i64>,
    pub name: String,
    pub img: Option<String>,
    pub known_for: Option<String>,
    pub followed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct TimeSettings {
    #[serde(deserialize_with = "null_default")]
    pub timezone: String,
    #[serde(deserialize_with = "null_default")]
    pub hour_pref: i64,
    #[serde(deserialize_with = "null_default")]
    pub date_format: String,
}

/// How many episodes a request changed.
#[derive(Debug, Deserialize)]
struct Changed {
    #[serde(default)]
    changed: i64,
}

#[derive(Deserialize)]
struct Inbox {
    inbox: bool,
}

#[derive(Deserialize)]
struct Feed {
    feed: bool,
}

#[derive(Deserialize)]
struct AudioOnly {
    audio_only: bool,
}

#[derive(Deserialize)]
struct Enabled {
    #[serde(deserialize_with = "flexible_bool")]
    enabled: bool,
}

impl HttpApi {
    fn me(&self) -> i64 {
        PinepodsApi::user_id(self)
    }

    async fn change(&self, method: Method, path: &str, body: Value) -> ApiResult<()> {
        self.call(method, path, Some(&body)).await
    }

    async fn change_many(&self, path: &str, body: Value) -> ApiResult<i64> {
        let r: Changed = self.post(path, &body).await?;
        Ok(r.changed)
    }

    // Hiding and completing

    /// Takes episodes the user won't listen to out of the way, or brings them back.
    pub async fn set_hidden(&self, episodes: &[EpisodeKey], hidden: bool) -> ApiResult<i64> {
        let path = if hidden {
            "/api/data/episodes/hide"
        } else {
            "/api/data/episodes/unhide"
        };
        self.change_many(path, json!({ "episodes": episodes }))
            .await
    }

    pub async fn hidden_episodes(&self, podcast_id: i64) -> ApiResult<Vec<Episode>> {
        let query = [
            ("user_id", self.me().to_string()),
            ("podcast_id", podcast_id.to_string()),
            ("filter", "hidden".to_string()),
        ];
        let r: EpisodesEnvelope = self.get("/api/data/podcast_episodes", &query).await?;
        Ok(r.episodes)
    }

    /// Whether a podcast's episodes show in the main feed.
    pub async fn shown_in_feed(&self, podcast_id: i64) -> ApiResult<bool> {
        let r: Feed = self
            .get(&format!("/api/data/podcast/{podcast_id}/feed"), &[])
            .await?;
        Ok(r.feed)
    }

    pub async fn show_in_feed(&self, podcast_id: i64, show: bool) -> ApiResult<()> {
        let path = format!("/api/data/podcast/{podcast_id}/feed");
        self.change(Method::PUT, &path, json!({ "feed": show }))
            .await
    }

    pub async fn shown_in_inbox(&self, podcast_id: i64) -> ApiResult<bool> {
        let r: Inbox = self
            .get(&format!("/api/data/podcast/{podcast_id}/inbox"), &[])
            .await?;
        Ok(r.inbox)
    }

    pub async fn show_in_inbox(&self, podcast_id: i64, show: bool) -> ApiResult<()> {
        let path = format!("/api/data/podcast/{podcast_id}/inbox");
        self.change(Method::PUT, &path, json!({ "inbox": show }))
            .await
    }

    /// Whether a podcast's videos play without their picture.
    pub async fn plays_audio_only(&self, podcast_id: i64) -> ApiResult<bool> {
        let r: AudioOnly = self
            .get(&format!("/api/data/podcast/{podcast_id}/audio_only"), &[])
            .await?;
        Ok(r.audio_only)
    }

    pub async fn play_audio_only(&self, podcast_id: i64, on: bool) -> ApiResult<()> {
        let path = format!("/api/data/podcast/{podcast_id}/audio_only");
        self.change(Method::PUT, &path, json!({ "audio_only": on }))
            .await
    }

    /// Marks a podcast's episodes completed: all, or those published before a day
    /// (`YYYY-MM-DD`). With `preview` only counts them.
    pub async fn complete_podcast(
        &self,
        podcast_id: i64,
        before: Option<&str>,
        preview: bool,
    ) -> ApiResult<i64> {
        self.change_many(
            &format!("/api/data/podcast/{podcast_id}/complete"),
            json!({ "before": before, "preview": preview }),
        )
        .await
    }

    // Many episodes at once; all podcast episodes or all videos

    async fn bulk(&self, path: &str, episode_ids: &[i64], is_youtube: bool) -> ApiResult<()> {
        let body = json!({
            "episode_ids": episode_ids,
            "user_id": self.me(),
            "is_youtube": is_youtube,
        });
        self.change(Method::POST, path, body).await
    }

    pub async fn bulk_uncomplete(&self, ids: &[i64], is_youtube: bool) -> ApiResult<()> {
        self.bulk("/api/data/bulk_mark_episodes_uncompleted", ids, is_youtube)
            .await
    }

    pub async fn bulk_save(&self, ids: &[i64], is_youtube: bool) -> ApiResult<()> {
        self.bulk("/api/data/bulk_save_episodes", ids, is_youtube)
            .await
    }

    pub async fn bulk_queue(&self, ids: &[i64], is_youtube: bool) -> ApiResult<()> {
        self.bulk("/api/data/bulk_queue_episodes", ids, is_youtube)
            .await
    }

    pub async fn bulk_download(&self, ids: &[i64], is_youtube: bool) -> ApiResult<()> {
        self.bulk("/api/data/bulk_download_episodes", ids, is_youtube)
            .await
    }

    pub async fn bulk_delete_downloads(&self, ids: &[i64], is_youtube: bool) -> ApiResult<()> {
        self.bulk("/api/data/bulk_delete_downloaded_episodes", ids, is_youtube)
            .await
    }

    // Queue

    /// Reorders the queue on the server, or only says how it would look.
    pub async fn sort_queue(
        &self,
        order: QueueOrder,
        group_by_podcast: bool,
        preview: bool,
        playing: Option<EpisodeKey>,
    ) -> ApiResult<Vec<QueueItem>> {
        let mut body = json!({
            "user_id": self.me(),
            "order": order,
            "group_by_podcast": group_by_podcast,
            "preview": preview,
        });
        if let Some(playing) = playing {
            body["playing_episode_id"] = playing.episode_id.into();
            body["playing_is_youtube"] = playing.is_youtube.into();
        }
        let r: QueueEnvelope = self.post("/api/data/sort_queue", &body).await?;
        Ok(r.data)
    }

    /// Whether the queue carries on by itself when an episode ends.
    pub async fn get_auto_play_queue(&self) -> ApiResult<bool> {
        let r: Enabled = self
            .get(&format!("/api/data/get_auto_play_queue/{}", self.me()), &[])
            .await?;
        Ok(r.enabled)
    }

    pub async fn set_auto_play_queue(&self, on: bool) -> ApiResult<()> {
        let body = json!({ "user_id": self.me(), "enabled": on });
        self.change(Method::PUT, "/api/data/update_auto_play_queue", body)
            .await
    }

    // Podcast options

    pub async fn auto_queue(&self, podcast_id: i64) -> ApiResult<AutoQueue> {
        self.post("/api/data/get_auto_queue_status", &self.podcast(podcast_id))
            .await
    }

    pub async fn set_auto_queue(&self, podcast_id: i64, on: bool) -> ApiResult<()> {
        let mut body = self.podcast(podcast_id);
        body["auto_queue"] = on.into();
        self.change(Method::POST, "/api/data/enable_auto_queue", body)
            .await
    }

    pub async fn set_priority(&self, podcast_id: i64, priority: i64) -> ApiResult<()> {
        let mut body = self.podcast(podcast_id);
        body["priority"] = priority.into();
        self.change(Method::POST, "/api/data/set_podcast_priority", body)
            .await
    }

    /// Whether the next newer episode of the same podcast plays after one ends.
    pub async fn auto_play_next(&self, podcast_id: i64) -> ApiResult<bool> {
        #[derive(Deserialize)]
        struct R {
            #[serde(deserialize_with = "flexible_bool")]
            auto_play_next: bool,
        }
        let r: R = self
            .post(
                "/api/data/get_auto_play_next_status",
                &self.podcast(podcast_id),
            )
            .await?;
        Ok(r.auto_play_next)
    }

    pub async fn set_auto_play_next(&self, podcast_id: i64, on: bool) -> ApiResult<()> {
        let mut body = self.podcast(podcast_id);
        body["auto_play_next"] = on.into();
        self.change(Method::POST, "/api/data/enable_auto_play_next", body)
            .await
    }

    /// How many automatic downloads the server keeps, for a podcast or the account.
    pub async fn keep_latest(&self, podcast_id: Option<i64>) -> ApiResult<KeepLatest> {
        let body = json!({ "user_id": self.me(), "podcast_id": podcast_id });
        self.post("/api/data/get_keep_latest_downloads", &body)
            .await
    }

    /// `None` gives a podcast the account's number again.
    pub async fn set_podcast_keep_latest(
        &self,
        podcast_id: i64,
        count: Option<i64>,
    ) -> ApiResult<()> {
        let mut body = self.podcast(podcast_id);
        body["count"] = count.into();
        self.change(
            Method::POST,
            "/api/data/podcast/set_keep_latest_downloads",
            body,
        )
        .await
    }

    pub async fn set_keep_latest(&self, count: i64) -> ApiResult<()> {
        let body = json!({ "user_id": self.me(), "count": count });
        self.change(
            Method::POST,
            "/api/data/user/set_keep_latest_downloads",
            body,
        )
        .await
    }

    /// Whether the server deletes its copy of an episode once it's finished.
    pub async fn auto_delete(&self, podcast_id: Option<i64>) -> ApiResult<AutoDelete> {
        let body = json!({ "user_id": self.me(), "podcast_id": podcast_id });
        self.post("/api/data/get_auto_delete_on_complete", &body)
            .await
    }

    pub async fn set_podcast_auto_delete(
        &self,
        podcast_id: i64,
        on: Option<bool>,
    ) -> ApiResult<()> {
        let mut body = self.podcast(podcast_id);
        body["enabled"] = on.into();
        self.change(
            Method::POST,
            "/api/data/podcast/set_auto_delete_on_complete",
            body,
        )
        .await
    }

    pub async fn set_auto_delete(&self, on: bool) -> ApiResult<()> {
        let body = json!({ "user_id": self.me(), "enabled": on });
        self.change(
            Method::POST,
            "/api/data/user/set_auto_delete_on_complete",
            body,
        )
        .await
    }

    pub async fn set_favorite(&self, podcast_id: i64, favorite: bool) -> ApiResult<()> {
        let mut body = self.podcast(podcast_id);
        body["is_favorite"] = favorite.into();
        self.change(Method::PUT, "/api/data/podcast/toggle_favorite", body)
            .await
    }

    /// Reads a podcast's feed again now; new episodes come with it.
    pub async fn refresh_podcast(&self, podcast_id: i64) -> ApiResult<()> {
        self.change(
            Method::POST,
            "/api/data/refresh_podcast_details",
            json!({ "podcast_id": podcast_id }),
        )
        .await
    }

    pub async fn new_podcast_defaults(&self) -> ApiResult<NewPodcastDefaults> {
        self.get(
            &format!("/api/data/new_podcast_defaults/{}", self.me()),
            &[],
        )
        .await
    }

    /// `option` is a field name of [`NewPodcastDefaults`].
    pub async fn set_new_podcast_default(
        &self,
        option: &str,
        on: bool,
    ) -> ApiResult<NewPodcastDefaults> {
        let path = "/api/data/new_podcast_defaults";
        let body = json!({ "user_id": self.me(), "option": option, "enabled": on });
        let raw = self
            .send(self.request(Method::PUT, path).json(&body), path)
            .await?;
        decode(&raw, path)
    }

    fn podcast(&self, podcast_id: i64) -> Value {
        json!({ "user_id": self.me(), "podcast_id": podcast_id })
    }

    // Account settings

    pub async fn theme_settings(&self) -> ApiResult<ThemeSettings> {
        self.get(&format!("/api/data/get_theme/{}", self.me()), &[])
            .await
    }

    pub async fn set_theme_settings(
        &self,
        match_system: Option<bool>,
        light: Option<&str>,
        dark: Option<&str>,
    ) -> ApiResult<()> {
        let mut body = json!({ "user_id": self.me() });
        if let Some(on) = match_system {
            body["match_system"] = on.into();
        }
        if let Some(light) = light {
            body["light_theme"] = light.into();
        }
        if let Some(dark) = dark {
            body["dark_theme"] = dark.into();
        }
        self.change(Method::PUT, "/api/data/user/theme_settings", body)
            .await
    }

    pub async fn sponsorblock(&self) -> ApiResult<SponsorBlock> {
        self.get(
            "/api/data/sponsorblock_settings",
            &[("user_id", self.me().to_string())],
        )
        .await
    }

    pub async fn set_sponsorblock(&self, wanted: &SponsorBlock) -> ApiResult<SponsorBlock> {
        let body = json!({
            "user_id": self.me(),
            "enabled": wanted.enabled,
            "categories": wanted.categories,
        });
        self.post("/api/data/update_sponsorblock_settings", &body)
            .await
    }

    pub async fn time_settings(&self) -> ApiResult<TimeSettings> {
        self.get(
            "/api/data/get_time_info",
            &[("user_id", self.me().to_string())],
        )
        .await
    }

    // Listening notes

    pub async fn notes(&self, query: &NotesQuery) -> ApiResult<Notes> {
        let mut q = vec![
            ("limit", query.limit.to_string()),
            ("offset", query.offset.to_string()),
            ("transcript", "true".to_string()),
        ];
        if let Some(e) = query.episode {
            q.push(("episode_id", e.episode_id.to_string()));
            q.push(("is_youtube", e.is_youtube.to_string()));
        }
        if let Some(id) = query.podcast_id {
            q.push(("podcast_id", id.to_string()));
        }
        if let Some(search) = query.search.as_ref().filter(|s| !s.trim().is_empty()) {
            q.push(("search", search.trim().to_string()));
        }
        self.get("/api/data/notes", &q).await
    }

    /// Adds a note; without an episode it's about the podcast.
    pub async fn add_note(
        &self,
        episode: Option<EpisodeKey>,
        podcast_id: Option<i64>,
        start: Option<f64>,
        end: Option<f64>,
        text: &str,
    ) -> ApiResult<Note> {
        let mut body = json!({ "start": start, "end": end, "text": text });
        match episode {
            Some(e) => {
                body["episode_id"] = e.episode_id.into();
                body["is_youtube"] = e.is_youtube.into();
            }
            None => body["podcast_id"] = podcast_id.into(),
        }
        self.post("/api/data/notes", &body).await
    }

    pub async fn update_note(
        &self,
        note_id: i64,
        start: Option<f64>,
        end: Option<f64>,
        text: &str,
    ) -> ApiResult<()> {
        let body = json!({ "start": start, "end": end, "text": text });
        self.change(Method::PUT, &format!("/api/data/notes/{note_id}"), body)
            .await
    }

    pub async fn delete_note(&self, note_id: i64) -> ApiResult<()> {
        self.call::<()>(Method::DELETE, &format!("/api/data/notes/{note_id}"), None)
            .await
    }

    /// All notes as `md` or `json`.
    pub async fn export_notes(&self, format: &str) -> ApiResult<Vec<u8>> {
        let path = "/api/data/notes/export";
        self.send(
            self.request(Method::GET, path).query(&[("format", format)]),
            path,
        )
        .await
    }

    /// A highlight as an MP3, cut by the server.
    pub async fn note_audio(&self, note_id: i64) -> ApiResult<Vec<u8>> {
        let path = format!("/api/data/notes/audio/{note_id}");
        self.send(self.request(Method::GET, &path).timeout(SLOW), &path)
            .await
    }

    // Transcripts

    /// Uploads a `txt`, `vtt` or `srt` transcript only this account sees.
    pub async fn upload_transcript(
        &self,
        episode_id: i64,
        file_name: &str,
        contents: Vec<u8>,
    ) -> ApiResult<StoredTranscript> {
        let path = "/api/data/uploaded_transcript";
        let form = Form::new()
            .text("episode_id", episode_id.to_string())
            .text("user_id", self.me().to_string())
            .part(
                "file",
                Part::bytes(contents).file_name(file_name.to_string()),
            );
        let raw = self
            .send(self.request(Method::POST, path).multipart(form), path)
            .await?;
        decode(&raw, path)
    }

    /// The transcript the server made and the one the user uploaded.
    pub async fn episode_transcripts(&self, episode_id: i64) -> ApiResult<Transcripts> {
        let raw: serde_json::Value = self
            .get(
                "/api/data/episode_transcript",
                &[
                    ("episode_id", episode_id.to_string()),
                    ("user_id", self.me().to_string()),
                ],
            )
            .await?;
        let read = |name: &str| {
            raw.get(name)
                .filter(|v| !v.is_null())
                .and_then(|v| serde_json::from_value(v.clone()).ok())
        };
        Ok(Transcripts {
            made: read("transcript"),
            uploaded: read("uploaded"),
            can_upload: raw.get("uploaded").is_some(),
        })
    }

    pub async fn remove_uploaded_transcript(&self, episode_id: i64) -> ApiResult<()> {
        let path = "/api/data/uploaded_transcript";
        let req = self
            .request(Method::DELETE, path)
            .query(&[("episode_id", episode_id), ("user_id", self.me())]);
        self.send(req, path).await.map(drop)
    }

    pub async fn search_transcripts(&self, words: &str) -> ApiResult<Vec<TranscriptHit>> {
        #[derive(Deserialize)]
        struct R {
            results: Vec<TranscriptHit>,
        }
        let r: R = self
            .get(
                "/api/data/transcripts/search",
                &[("q", words.to_string()), ("limit", "50".to_string())],
            )
            .await?;
        Ok(r.results)
    }

    // Links

    /// Has the server look at an address for one episode. Nothing is stored.
    pub async fn find_linked_episode(&self, url: &str) -> ApiResult<LinkResult> {
        let body = json!({ "user_id": self.me(), "url": url });
        let path = "/api/data/find_linked_episode";
        let raw = self
            .send(
                self.request(Method::POST, path)
                    .json(&body)
                    .timeout(Duration::from_secs(60)),
                path,
            )
            .await?;
        decode(&raw, path)
    }

    /// Keeps an episode found by link and returns it.
    pub async fn keep_linked_episode(&self, found: &LinkedEpisode) -> ApiResult<EpisodeKey> {
        #[derive(Deserialize)]
        struct R {
            #[serde(alias = "episodeid")]
            episode_id: i64,
        }
        let r: R = if let Some(feed) = &found.feed_url {
            let body = json!({
                "user_id": self.me(),
                "feed_url": feed,
                "episode_url": found.audio_url,
                "episode_title": found.title,
            });
            self.post("/api/data/resolve_feed_episode", &body).await?
        } else {
            let mut body = serde_json::to_value(found).unwrap_or_default();
            body["user_id"] = self.me().into();
            self.post("/api/data/add_single_episode", &body).await?
        };
        Ok(EpisodeKey {
            episode_id: r.episode_id,
            is_youtube: false,
        })
    }

    /// Follows a feed by its address, with a sign-in for private ones.
    pub async fn add_feed(&self, feed_url: &str, sign_in: Option<(&str, &str)>) -> ApiResult<()> {
        let path = "/api/data/add_custom_podcast";
        let mut body = json!({ "feed_url": feed_url, "user_id": self.me() });
        if let Some((username, password)) = sign_in {
            body["username"] = username.into();
            body["password"] = password.into();
        }
        self.send(
            self.request(Method::POST, path)
                .json(&body)
                .timeout(Duration::from_secs(120)),
            path,
        )
        .await
        .map(drop)
    }

    pub async fn shared_links(&self) -> ApiResult<Vec<SharedLink>> {
        #[derive(Deserialize)]
        struct R {
            shared_links: Vec<SharedLink>,
        }
        let r: R = self
            .get(
                &format!("/api/data/get_user_shared_links/{}", self.me()),
                &[],
            )
            .await?;
        Ok(r.shared_links)
    }

    pub async fn delete_shared_link(&self, code: &str) -> ApiResult<()> {
        self.change(
            Method::DELETE,
            "/api/data/delete_shared_link",
            json!({ "share_code": code }),
        )
        .await
    }

    pub async fn extend_shared_link(&self, code: &str, days: i64) -> ApiResult<()> {
        self.change(
            Method::PUT,
            "/api/data/extend_shared_link",
            json!({ "share_code": code, "days": days }),
        )
        .await
    }

    /// What a share link shows; `None` when the server doesn't know it.
    pub(crate) async fn shared_episode(&self, code: &str) -> ApiResult<Option<Value>> {
        let path = format!("/api/data/episode_by_url/{}", urlencoding::encode(code));
        match self.get::<Value>(&path, &[]).await {
            Ok(mut v) => Ok(v.get_mut("episode").map(Value::take)),
            Err(ApiError::Status { status: 404, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub(crate) async fn new_share_link(&self, episode_id: i64) -> ApiResult<String> {
        let path = format!("/api/data/share_episode/{episode_id}");
        let body = self.send(self.request(Method::POST, &path), &path).await?;
        let r: ShareLink = decode(&body, &path)?;
        Ok(r.url_key)
    }

    // Inbox and labels

    pub async fn inbox(&self, label_id: Option<i64>) -> ApiResult<Vec<Episode>> {
        let mut query = vec![("limit", "200".to_string())];
        if let Some(id) = label_id {
            query.push(("label_id", id.to_string()));
        }
        let r: EpisodesEnvelope = self.get("/api/data/inbox", &query).await?;
        Ok(r.episodes)
    }

    pub async fn inbox_count(&self) -> ApiResult<i64> {
        #[derive(Deserialize)]
        struct R {
            count: i64,
        }
        let r: R = self.get("/api/data/inbox/count", &[]).await?;
        Ok(r.count)
    }

    /// Takes episodes out of the inbox, or puts them back.
    pub async fn set_in_inbox(&self, episodes: &[EpisodeKey], keep: bool) -> ApiResult<i64> {
        let path = if keep {
            "/api/data/inbox/restore"
        } else {
            "/api/data/inbox/dismiss"
        };
        self.change_many(path, json!({ "episodes": episodes }))
            .await
    }

    pub async fn clear_inbox(&self) -> ApiResult<i64> {
        self.change_many("/api/data/inbox/clear", json!({})).await
    }

    pub async fn labels(&self) -> ApiResult<Vec<Label>> {
        self.get("/api/data/labels", &[]).await
    }

    pub async fn label_assignments(&self) -> ApiResult<Vec<LabelAssignment>> {
        self.get("/api/data/labels/assignments", &[]).await
    }

    pub async fn create_label(&self, name: &str, color: Option<&str>) -> ApiResult<Label> {
        self.post("/api/data/labels", &json!({ "name": name, "color": color }))
            .await
    }

    pub async fn update_label(&self, id: i64, name: &str, color: &str) -> ApiResult<()> {
        self.change(
            Method::PUT,
            &format!("/api/data/labels/{id}"),
            json!({ "name": name, "color": color }),
        )
        .await
    }

    pub async fn delete_label(&self, id: i64) -> ApiResult<()> {
        self.call::<()>(Method::DELETE, &format!("/api/data/labels/{id}"), None)
            .await
    }

    pub async fn assign_label(
        &self,
        id: i64,
        episodes: &[EpisodeKey],
        assigned: bool,
    ) -> ApiResult<i64> {
        self.change_many(
            &format!("/api/data/labels/{id}/episodes"),
            json!({ "episodes": episodes, "assigned": assigned }),
        )
        .await
    }

    // Smart playlists

    /// A playlist with all its rules; the list of playlists leaves some out.
    pub async fn playlist_rules(&self, playlist_id: i64) -> ApiResult<PlaylistRules> {
        #[derive(Deserialize)]
        struct R {
            playlist_info: PlaylistRulesInfo,
        }
        let query = [
            ("user_id", self.me().to_string()),
            ("playlist_id", playlist_id.to_string()),
            ("limit", "1".to_string()),
        ];
        let r: R = self.get("/api/data/get_playlist_episodes", &query).await?;
        Ok(r.playlist_info.into())
    }

    pub async fn create_playlist(&self, rules: &PlaylistRules) -> ApiResult<i64> {
        #[derive(Deserialize)]
        struct R {
            playlist_id: i64,
        }
        let mut body = serde_json::to_value(rules).unwrap_or_default();
        body["user_id"] = self.me().into();
        let r: R = self.post("/api/data/create_playlist", &body).await?;
        Ok(r.playlist_id)
    }

    pub async fn update_playlist(&self, id: i64, rules: &PlaylistRules) -> ApiResult<()> {
        let mut body = serde_json::to_value(rules).unwrap_or_default();
        body["user_id"] = self.me().into();
        body["playlist_id"] = id.into();
        self.change(Method::PATCH, "/api/data/update_playlist", body)
            .await
    }

    pub async fn delete_playlist(&self, id: i64) -> ApiResult<()> {
        self.change(
            Method::DELETE,
            "/api/data/delete_playlist",
            json!({ "user_id": self.me(), "playlist_id": id }),
        )
        .await
    }

    // Activity

    pub async fn activity(&self) -> ApiResult<Vec<Activity>> {
        self.get("/api/data/notifications", &self.user_query())
            .await
    }

    pub async fn dismiss_activity(&self, id: &str) -> ApiResult<()> {
        self.activity_action(&format!("/api/data/notifications/{id}/dismiss"))
            .await
    }

    pub async fn read_activity(&self, id: &str) -> ApiResult<()> {
        self.activity_action(&format!("/api/data/notifications/{id}/read"))
            .await
    }

    pub async fn clear_activity(&self) -> ApiResult<()> {
        self.activity_action("/api/data/notifications/clear").await
    }

    fn user_query(&self) -> [(&'static str, String); 1] {
        [("user_id", self.me().to_string())]
    }

    async fn activity_action(&self, path: &str) -> ApiResult<()> {
        let req = self.request(Method::POST, path).query(&self.user_query());
        self.send(req, path).await.map(drop)
    }

    pub async fn cancel_task(&self, id: &str) -> ApiResult<()> {
        self.call::<()>(Method::POST, &format!("/api/tasks/{id}/cancel"), None)
            .await
    }

    pub async fn dismiss_task(&self, id: &str) -> ApiResult<()> {
        self.call::<()>(Method::POST, &format!("/api/tasks/{id}/dismiss"), None)
            .await
    }

    pub async fn clear_finished_tasks(&self) -> ApiResult<()> {
        self.call::<()>(Method::POST, "/api/tasks/clear_finished", None)
            .await
    }

    pub async fn active_tasks(&self) -> ApiResult<Vec<TaskInfo>> {
        self.get("/api/tasks/active", &self.user_query()).await
    }

    pub async fn feed_problems(&self) -> ApiResult<FeedProblems> {
        self.get("/api/data/feed_problems", &[]).await
    }

    pub async fn retry_feed(&self, podcast_id: i64) -> ApiResult<FeedProblems> {
        self.post(
            &format!("/api/data/feed_problems/{podcast_id}/refresh"),
            &json!({}),
        )
        .await
    }

    pub async fn retry_import(&self, id: i64) -> ApiResult<()> {
        self.call::<()>(
            Method::POST,
            &format!("/api/data/feed_problems/imports/{id}/retry"),
            None,
        )
        .await
    }

    pub async fn dismiss_import(&self, id: i64) -> ApiResult<()> {
        self.call::<()>(
            Method::DELETE,
            &format!("/api/data/feed_problems/imports/{id}"),
            None,
        )
        .await
    }

    // People

    pub async fn followed_people(&self) -> ApiResult<Vec<PersonHit>> {
        #[derive(Deserialize)]
        struct R {
            id: i64,
            #[serde(default, deserialize_with = "null_default")]
            name: String,
            #[serde(default)]
            img: Option<String>,
        }
        let people: Vec<R> = self.get("/api/data/people/followed", &[]).await?;
        Ok(people
            .into_iter()
            .map(|p| PersonHit {
                person_id: Some(p.id),
                name: p.name,
                img: p.img,
                followed: true,
                ..PersonHit::default()
            })
            .collect())
    }

    pub async fn search_people(&self, name: &str) -> ApiResult<Vec<PersonHit>> {
        self.get("/api/data/people/search", &[("q", name.to_string())])
            .await
    }

    /// The id of a person only the people directory knows so far.
    pub async fn look_up_person(&self, podpeople_id: i64) -> ApiResult<i64> {
        #[derive(Deserialize)]
        struct R {
            person_id: i64,
        }
        let r: R = self
            .get(
                "/api/data/people/lookup",
                &[("podpeople_id", podpeople_id.to_string())],
            )
            .await?;
        Ok(r.person_id)
    }

    pub async fn follow_person(&self, person_id: i64, follow: bool) -> ApiResult<()> {
        let method = if follow { Method::POST } else { Method::DELETE };
        self.call::<()>(
            method,
            &format!("/api/data/people/{person_id}/follow"),
            None,
        )
        .await
    }

    /// Everyone credited on an episode, including the show's regulars.
    pub async fn episode_credits(&self, episode_id: i64) -> ApiResult<Vec<CreditedPerson>> {
        self.get(&format!("/api/data/people/episode/{episode_id}"), &[])
            .await
    }

    // Rewind

    /// `2026-11` or `2026`.
    pub async fn rewind(&self, period: &str) -> ApiResult<Rewind> {
        self.get(
            "/api/data/rewind",
            &[
                ("user_id", self.me().to_string()),
                ("period", period.to_string()),
            ],
        )
        .await
    }

    // Backups (admins only)

    pub async fn backup_files(&self) -> ApiResult<BackupFiles> {
        self.post(
            "/api/data/list_backup_files",
            &json!({ "user_id": self.me() }),
        )
        .await
    }

    pub async fn delete_backup_file(&self, name: &str) -> ApiResult<()> {
        self.change(
            Method::POST,
            "/api/data/delete_backup_file",
            json!({ "backup_filename": name }),
        )
        .await
    }

    /// Makes a backup in the server's own backup folder.
    pub async fn backup_on_server(&self) -> ApiResult<()> {
        self.change(
            Method::POST,
            "/api/data/manual_backup_to_directory",
            json!({ "user_id": self.me() }),
        )
        .await
    }

    pub async fn schedule_backup(
        &self,
        enabled: bool,
        cron: &str,
        keep: Option<i64>,
    ) -> ApiResult<()> {
        self.change(
            Method::POST,
            "/api/data/schedule_backup",
            json!({
                "user_id": self.me(),
                "cron_schedule": cron,
                "enabled": enabled,
                "retention_count": keep,
            }),
        )
        .await
    }

    /// Replaces everything on the server with a backup it already has. Returns once
    /// the restore has started; follow it with [`restoring`](Self::restoring).
    pub async fn restore_from_server(&self, name: &str) -> ApiResult<()> {
        self.change(
            Method::POST,
            "/api/data/restore_backup_file",
            json!({ "backup_filename": name }),
        )
        .await
    }

    /// Uploads a backup and replaces everything on the server with it.
    pub async fn restore_from_file(&self, file: &Path, database_password: &str) -> ApiResult<()> {
        let path = "/api/data/restore_server";
        let opened = tokio::fs::File::open(file).await?;
        let len = opened.metadata().await?.len();
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "backup.sql".into());
        let form = Form::new()
            .text("database_pass", database_password.to_string())
            .part(
                "backup_file",
                Part::stream_with_length(opened, len).file_name(name),
            );
        // No limit worth the name: a large backup over a slow line takes hours.
        let req = self
            .request(Method::POST, path)
            .multipart(form)
            .timeout(Duration::from_secs(24 * 60 * 60));
        self.send(req, path).await.map(drop)
    }

    pub async fn restoring(&self) -> ApiResult<bool> {
        #[derive(Deserialize)]
        struct R {
            restore_in_progress: bool,
        }
        let r: R = self.get("/api/data/restore_status", &[]).await?;
        Ok(r.restore_in_progress)
    }
}
