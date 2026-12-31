//! Account preferences, sync, OPML, listening stats and server administration: the
//! requests behind the settings and stats screens.

use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt as _;

use super::de::{flexible_bool, null_default};
use super::http::{HttpApi, decode};
use super::{ApiError, ApiResult, PinepodsApi};

/// A big database takes a while to dump.
const BACKUP_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Where "Add to queue" puts an episode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QueuePosition {
    /// Right after what's playing.
    Top,
    #[default]
    Bottom,
}

/// One push service's settings (`ntfy`, `gotify` or `http`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationSetting {
    pub platform: String,
    #[serde(deserialize_with = "flexible_bool")]
    pub enabled: bool,
    pub ntfy_topic: Option<String>,
    pub ntfy_server_url: Option<String>,
    pub ntfy_username: Option<String>,
    pub ntfy_password: Option<String>,
    pub ntfy_access_token: Option<String>,
    pub gotify_url: Option<String>,
    pub gotify_token: Option<String>,
    pub http_url: Option<String>,
    pub http_token: Option<String>,
    pub http_method: Option<String>,
}

#[derive(Deserialize)]
struct NotificationSettingsEnvelope {
    #[serde(default)]
    settings: Vec<NotificationSetting>,
}

/// The server's own gpodder-compatible sync endpoint for this account.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SyncServerInfo {
    pub enabled: bool,
    pub username: String,
    pub server_url: String,
    pub server_url_configured: bool,
    pub notice: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AppPassword {
    pub id: i64,
    pub label: String,
    /// Unix seconds.
    pub created_at: Option<i64>,
    pub last_used_at: Option<i64>,
}

/// A new app password; `password` is shown once and never again.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CreatedAppPassword {
    pub id: i64,
    pub label: String,
    pub password: String,
}

/// An outside gpodder or Nextcloud server the account syncs with.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SyncTarget {
    /// `gpodder` or `nextcloud`.
    pub kind: String,
    pub url: String,
    pub username: String,
    pub device_name: Option<String>,
    pub enabled: bool,
    pub needs_full_sync: bool,
    pub last_attempt_at: Option<i64>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub consecutive_failures: i64,
    pub in_backoff: bool,
}

#[derive(Deserialize)]
struct SyncTargetEnvelope {
    target: Option<SyncTarget>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SyncCredentials {
    pub kind: String,
    pub url: String,
    pub username: String,
    pub password: Option<String>,
    pub device_name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SyncTestResult {
    pub success: bool,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SyncRunResult {
    pub success: bool,
    pub message: Option<String>,
}

#[derive(Deserialize)]
struct SaveTargetEnvelope {
    target: SyncTarget,
}

/// How far an OPML import has got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ImportProgress {
    pub current: i64,
    pub total: i64,
}

/// Library counters from `get_stats`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LibraryStats {
    #[serde(rename = "PodcastsAdded")]
    pub podcasts_added: i64,
    #[serde(rename = "EpisodesSaved")]
    pub episodes_saved: i64,
    #[serde(rename = "EpisodesDownloaded")]
    pub episodes_downloaded: i64,
    #[serde(rename = "UserCreated", deserialize_with = "null_default")]
    pub user_created: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ReportPodcast {
    pub podcast_id: Option<i64>,
    pub name: String,
    #[serde(deserialize_with = "null_default")]
    pub artwork: String,
    pub seconds: i64,
    pub episodes: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ReportEpisode {
    pub episode_id: Option<i64>,
    pub is_youtube: bool,
    pub title: String,
    pub podcast: String,
    #[serde(deserialize_with = "null_default")]
    pub artwork: String,
    pub seconds: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ReportPerson {
    pub person_id: i64,
    pub name: String,
    pub image: Option<String>,
    pub seconds: i64,
    pub episodes: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct NamedSeconds {
    pub name: String,
    pub seconds: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct DaySeconds {
    /// `YYYY-MM-DD` in the user's timezone.
    pub date: String,
    pub seconds: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Sessions {
    pub count: i64,
    pub average_seconds: i64,
    pub longest_seconds: i64,
}

/// Seconds saved by speed (negative when slower than 1x) and by skipping.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct TimeSaved {
    pub speed: i64,
    pub silence: i64,
    pub ads: i64,
}

/// A period's listening, or all time's.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ListeningReport {
    pub recorded_since: Option<String>,
    pub seconds: i64,
    pub active_days: i64,
    pub episodes: i64,
    pub podcasts: i64,
    pub finished: i64,
    pub top_podcasts: Vec<ReportPodcast>,
    pub top_episodes: Vec<ReportEpisode>,
    pub top_categories: Vec<NamedSeconds>,
    pub top_people: Vec<ReportPerson>,
    /// 24 entries, midnight first.
    pub by_hour: Vec<i64>,
    /// 7 entries, Sunday first.
    pub by_dow: Vec<i64>,
    pub daily: Vec<DaySeconds>,
    pub biggest_day: Option<DaySeconds>,
    pub longest_streak: i64,
    pub sessions: Sessions,
    pub average_speed: Option<f64>,
    pub time_saved: TimeSaved,
}

/// An account, as the user list shows it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct UserInfo {
    pub userid: i64,
    #[serde(deserialize_with = "null_default")]
    pub fullname: String,
    #[serde(deserialize_with = "null_default")]
    pub username: String,
    #[serde(deserialize_with = "null_default")]
    pub email: String,
    #[serde(deserialize_with = "flexible_bool")]
    pub isadmin: bool,
}

impl UserInfo {
    /// The account the server runs its background jobs as; not a person.
    pub fn is_background(&self) -> bool {
        self.username == "background_tasks"
    }
}

/// The server's outgoing mail settings.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct EmailSettings {
    #[serde(rename = "ServerName", deserialize_with = "null_default")]
    pub server_name: String,
    #[serde(rename = "ServerPort")]
    pub server_port: i64,
    #[serde(rename = "FromEmail", deserialize_with = "null_default")]
    pub from_email: String,
    #[serde(rename = "SendMode", deserialize_with = "null_default")]
    pub send_mode: String,
    /// `none`, `SSL/TLS` or `StartTLS`.
    #[serde(rename = "Encryption", deserialize_with = "null_default")]
    pub encryption: String,
    #[serde(rename = "AuthRequired", deserialize_with = "flexible_bool")]
    pub auth_required: bool,
    #[serde(rename = "Username", deserialize_with = "null_default")]
    pub username: String,
    #[serde(rename = "Password", deserialize_with = "null_default")]
    pub password: String,
}

#[derive(Serialize)]
struct EmailSettingsBody<'a> {
    server_name: &'a str,
    server_port: String,
    from_email: &'a str,
    send_mode: &'a str,
    encryption: &'a str,
    auth_required: bool,
    email_username: &'a str,
    email_password: &'a str,
}

impl<'a> From<&'a EmailSettings> for EmailSettingsBody<'a> {
    fn from(s: &'a EmailSettings) -> Self {
        Self {
            server_name: &s.server_name,
            server_port: s.server_port.to_string(),
            from_email: &s.from_email,
            send_mode: if s.send_mode.is_empty() {
                "SMTP"
            } else {
                &s.send_mode
            },
            encryption: &s.encryption,
            auth_required: s.auth_required,
            email_username: &s.username,
            email_password: &s.password,
        }
    }
}

/// The search service and Podping, which tell the server about new episodes.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct UpdateServices {
    pub search: SearchService,
    pub podping: Podping,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SearchService {
    pub url: String,
    pub reachable: bool,
    pub latency_ms: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Podping {
    pub enabled: bool,
    pub relay_url: String,
    pub relay_error: Option<String>,
    pub client: PodpingClient,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PodpingClient {
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub pings_seen: i64,
    pub feeds_refreshed: i64,
}

/// The server's scheduled database backup.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ScheduledBackup {
    pub enabled: bool,
    /// A cron expression.
    pub schedule: Option<String>,
    pub retention_count: Option<i64>,
}

/// A background job the server ran or is running for this account.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct TaskInfo {
    pub id: String,
    pub task_type: String,
    /// `PENDING`, `DOWNLOADING` (running), `SUCCESS` or `FAILED`.
    pub status: String,
    pub progress: f64,
    pub message: Option<String>,
    pub created_at: String,
    pub completed_at: Option<String>,
    pub episode_title: Option<String>,
    pub podcast_name: Option<String>,
}

#[derive(Deserialize)]
struct AdminCheck {
    is_admin: bool,
}

#[derive(Deserialize)]
struct FinalAdmin {
    final_admin: bool,
}

#[derive(Deserialize)]
struct SelfServiceStatus {
    status: bool,
}

#[derive(Deserialize)]
struct PlaybackSpeed {
    playback_speed: f64,
}

#[derive(Deserialize)]
struct AutoCompleteSeconds {
    auto_complete_seconds: i64,
}

#[derive(Deserialize)]
struct QueuePositionSetting {
    position: QueuePosition,
}

#[derive(Deserialize)]
struct EnabledSetting {
    enabled: bool,
}

#[async_trait]
pub trait SettingsApi: Send + Sync {
    // Playback defaults kept on the account
    /// The account's default speed; podcasts can override it.
    async fn get_default_speed(&self) -> ApiResult<f64>;
    async fn set_default_speed(&self, speed: f64) -> ApiResult<()>;
    /// An episode counts as played this many seconds before its end (0: off).
    async fn get_auto_complete_seconds(&self) -> ApiResult<i64>;
    async fn set_auto_complete_seconds(&self, seconds: i64) -> ApiResult<()>;
    async fn get_queue_position(&self) -> ApiResult<QueuePosition>;
    async fn set_queue_position(&self, position: QueuePosition) -> ApiResult<()>;
    /// Whether a newly followed podcast's latest episode goes in the queue.
    async fn get_auto_queue_new_podcasts(&self) -> ApiResult<bool>;
    async fn set_auto_queue_new_podcasts(&self, on: bool) -> ApiResult<()>;

    // Push notifications for new episodes
    async fn get_notification_settings(&self) -> ApiResult<Vec<NotificationSetting>>;
    async fn save_notification_setting(&self, setting: &NotificationSetting) -> ApiResult<()>;
    async fn test_notification(&self, platform: &str) -> ApiResult<()>;

    // Sync
    async fn get_sync_server(&self) -> ApiResult<SyncServerInfo>;
    async fn set_sync_server(&self, enabled: bool) -> ApiResult<SyncServerInfo>;
    async fn list_app_passwords(&self) -> ApiResult<Vec<AppPassword>>;
    async fn create_app_password(&self, label: &str) -> ApiResult<CreatedAppPassword>;
    async fn revoke_app_password(&self, id: i64) -> ApiResult<()>;
    async fn get_sync_target(&self) -> ApiResult<Option<SyncTarget>>;
    async fn test_sync_target(&self, credentials: &SyncCredentials) -> ApiResult<SyncTestResult>;
    async fn save_sync_target(&self, credentials: &SyncCredentials) -> ApiResult<SyncTarget>;
    async fn delete_sync_target(&self) -> ApiResult<()>;
    async fn run_sync(&self) -> ApiResult<SyncRunResult>;

    // OPML
    /// The subscriptions as an OPML document.
    async fn export_opml(&self) -> ApiResult<String>;
    /// Starts subscribing to these feed URLs in the background; follow it with
    /// [`import_progress`](Self::import_progress).
    async fn import_opml(&self, feeds: &[String]) -> ApiResult<()>;
    async fn import_progress(&self) -> ApiResult<ImportProgress>;

    // Stats
    async fn get_library_stats(&self) -> ApiResult<LibraryStats>;
    /// Local days `start..=end` (`YYYY-MM-DD`), or all time.
    async fn get_listening_report(
        &self,
        range: Option<(String, String)>,
    ) -> ApiResult<ListeningReport>;
    /// Background jobs for this account, newest first.
    async fn get_tasks(&self) -> ApiResult<Vec<TaskInfo>>;

    // Administration (admins only)
    async fn is_admin(&self) -> ApiResult<bool>;
    async fn list_users(&self) -> ApiResult<Vec<UserInfo>>;
    /// `password_hash` is made with [`crate::auth::auth_manager::hash_password`].
    async fn add_user(
        &self,
        fullname: &str,
        username: &str,
        email: &str,
        password_hash: &str,
    ) -> ApiResult<()>;
    async fn set_user_admin(&self, user_id: i64, admin: bool) -> ApiResult<()>;
    async fn delete_user(&self, user_id: i64) -> ApiResult<()>;
    /// True when this is the only admin left, who can't be removed or demoted.
    async fn is_final_admin(&self, user_id: i64) -> ApiResult<bool>;
    /// Whether the server downloads episodes for people.
    async fn server_downloads_enabled(&self) -> ApiResult<bool>;
    async fn toggle_server_downloads(&self) -> ApiResult<()>;
    /// Whether people can make their own accounts from the sign-in screen.
    async fn self_service_enabled(&self) -> ApiResult<bool>;
    async fn toggle_self_service(&self) -> ApiResult<()>;
    async fn get_email_settings(&self) -> ApiResult<EmailSettings>;
    async fn save_email_settings(&self, settings: &EmailSettings) -> ApiResult<()>;
    async fn send_test_email(&self, settings: &EmailSettings, to: &str) -> ApiResult<()>;
    async fn get_update_services(&self) -> ApiResult<UpdateServices>;
    async fn set_podping(&self, enabled: bool) -> ApiResult<UpdateServices>;
    /// Checks every feed for new episodes now.
    async fn refresh_all_podcasts(&self) -> ApiResult<()>;
    async fn get_scheduled_backup(&self) -> ApiResult<ScheduledBackup>;
    /// Saves a database dump (SQL) to `dest`; returns its size in bytes.
    async fn backup_server(&self, database_password: &str, dest: &Path) -> ApiResult<u64>;
}

impl HttpApi {
    fn uid(&self) -> i64 {
        PinepodsApi::user_id(self)
    }

    async fn text(&self, req: crate::net::RequestBuilder, endpoint: &str) -> ApiResult<String> {
        let body = self.send(req, endpoint).await?;
        Ok(String::from_utf8_lossy(&body).into_owned())
    }

    async fn put<T: serde::de::DeserializeOwned, B: Serialize + ?Sized>(
        &self,
        path: &str,
        body: &B,
    ) -> ApiResult<T> {
        let raw = self
            .send(self.request(Method::PUT, path).json(body), path)
            .await?;
        decode(&raw, path)
    }
}

#[async_trait]
impl SettingsApi for HttpApi {
    async fn get_default_speed(&self) -> ApiResult<f64> {
        let body = serde_json::json!({ "user_id": self.uid() });
        let r: PlaybackSpeed = self.post("/api/data/get_playback_speed", &body).await?;
        Ok(r.playback_speed)
    }

    async fn set_default_speed(&self, speed: f64) -> ApiResult<()> {
        let body = serde_json::json!({ "user_id": self.uid(), "playback_speed": speed });
        self.call(
            Method::POST,
            "/api/data/user/set_playback_speed",
            Some(&body),
        )
        .await
    }

    async fn get_auto_complete_seconds(&self) -> ApiResult<i64> {
        let path = format!("/api/data/get_auto_complete_seconds/{}", self.uid());
        let r: AutoCompleteSeconds = self.get(&path, &[]).await?;
        Ok(r.auto_complete_seconds)
    }

    async fn set_auto_complete_seconds(&self, seconds: i64) -> ApiResult<()> {
        let body = serde_json::json!({ "user_id": self.uid(), "seconds": seconds.max(0) });
        self.call(
            Method::PUT,
            "/api/data/update_auto_complete_seconds",
            Some(&body),
        )
        .await
    }

    async fn get_queue_position(&self) -> ApiResult<QueuePosition> {
        let path = format!("/api/data/get_queue_add_position/{}", self.uid());
        let r: QueuePositionSetting = self.get(&path, &[]).await?;
        Ok(r.position)
    }

    async fn set_queue_position(&self, position: QueuePosition) -> ApiResult<()> {
        let body = serde_json::json!({ "user_id": self.uid(), "position": position });
        self.call(
            Method::PUT,
            "/api/data/update_queue_add_position",
            Some(&body),
        )
        .await
    }

    async fn get_auto_queue_new_podcasts(&self) -> ApiResult<bool> {
        let path = format!("/api/data/get_auto_queue_new_podcasts/{}", self.uid());
        let r: EnabledSetting = self.get(&path, &[]).await?;
        Ok(r.enabled)
    }

    async fn set_auto_queue_new_podcasts(&self, on: bool) -> ApiResult<()> {
        let body = serde_json::json!({ "user_id": self.uid(), "enabled": on });
        self.call(
            Method::PUT,
            "/api/data/update_auto_queue_new_podcasts",
            Some(&body),
        )
        .await
    }

    async fn get_notification_settings(&self) -> ApiResult<Vec<NotificationSetting>> {
        let r: NotificationSettingsEnvelope = self
            .get(
                "/api/data/user/notification_settings",
                &[("user_id", self.uid().to_string())],
            )
            .await?;
        Ok(r.settings)
    }

    async fn save_notification_setting(&self, setting: &NotificationSetting) -> ApiResult<()> {
        let mut body = serde_json::to_value(setting).unwrap_or_default();
        body["user_id"] = self.uid().into();
        self.call(
            Method::PUT,
            "/api/data/user/notification_settings",
            Some(&body),
        )
        .await
    }

    async fn test_notification(&self, platform: &str) -> ApiResult<()> {
        let body = serde_json::json!({ "user_id": self.uid(), "platform": platform });
        self.call(
            Method::POST,
            "/api/data/user/test_notification",
            Some(&body),
        )
        .await
    }

    async fn get_sync_server(&self) -> ApiResult<SyncServerInfo> {
        self.get("/api/sync/server", &[]).await
    }

    async fn set_sync_server(&self, enabled: bool) -> ApiResult<SyncServerInfo> {
        let body = serde_json::json!({ "enabled": enabled });
        self.put("/api/sync/server", &body).await
    }

    async fn list_app_passwords(&self) -> ApiResult<Vec<AppPassword>> {
        self.get("/api/sync/server/app-passwords", &[]).await
    }

    async fn create_app_password(&self, label: &str) -> ApiResult<CreatedAppPassword> {
        let body = serde_json::json!({ "label": label });
        self.post("/api/sync/server/app-passwords", &body).await
    }

    async fn revoke_app_password(&self, id: i64) -> ApiResult<()> {
        self.call::<()>(
            Method::DELETE,
            &format!("/api/sync/server/app-passwords/{id}"),
            None,
        )
        .await
    }

    async fn get_sync_target(&self) -> ApiResult<Option<SyncTarget>> {
        let r: SyncTargetEnvelope = self.get("/api/sync/target", &[]).await?;
        Ok(r.target)
    }

    async fn test_sync_target(&self, credentials: &SyncCredentials) -> ApiResult<SyncTestResult> {
        self.post("/api/sync/target/test", credentials).await
    }

    async fn save_sync_target(&self, credentials: &SyncCredentials) -> ApiResult<SyncTarget> {
        let r: SaveTargetEnvelope = self.put("/api/sync/target", credentials).await?;
        Ok(r.target)
    }

    async fn delete_sync_target(&self) -> ApiResult<()> {
        self.call::<()>(Method::DELETE, "/api/sync/target", None)
            .await
    }

    async fn run_sync(&self) -> ApiResult<SyncRunResult> {
        self.post("/api/sync/run", &serde_json::json!({})).await
    }

    async fn export_opml(&self) -> ApiResult<String> {
        let body = serde_json::json!({ "user_id": self.uid() });
        self.text(
            self.request(Method::POST, "/api/data/backup_user")
                .json(&body),
            "/api/data/backup_user",
        )
        .await
    }

    async fn import_opml(&self, feeds: &[String]) -> ApiResult<()> {
        let body = serde_json::json!({ "podcasts": feeds, "user_id": self.uid() });
        self.call(Method::POST, "/api/data/import_opml", Some(&body))
            .await
    }

    async fn import_progress(&self) -> ApiResult<ImportProgress> {
        self.get(&format!("/api/data/import_progress/{}", self.uid()), &[])
            .await
    }

    async fn get_library_stats(&self) -> ApiResult<LibraryStats> {
        self.get(
            "/api/data/get_stats",
            &[("user_id", self.uid().to_string())],
        )
        .await
    }

    async fn get_listening_report(
        &self,
        range: Option<(String, String)>,
    ) -> ApiResult<ListeningReport> {
        let mut query = vec![("user_id", self.uid().to_string())];
        if let Some((start, end)) = range {
            query.push(("start", start));
            query.push(("end", end));
        }
        self.get("/api/data/listening_report", &query).await
    }

    async fn get_tasks(&self) -> ApiResult<Vec<TaskInfo>> {
        let mut tasks: Vec<TaskInfo> = self
            .get(&format!("/api/tasks/user/{}", self.uid()), &[])
            .await?;
        tasks.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(tasks)
    }

    async fn is_admin(&self) -> ApiResult<bool> {
        let r: AdminCheck = self
            .get(&format!("/api/data/user_admin_check/{}", self.uid()), &[])
            .await?;
        Ok(r.is_admin)
    }

    async fn list_users(&self) -> ApiResult<Vec<UserInfo>> {
        self.get("/api/data/get_user_info", &[]).await
    }

    async fn add_user(
        &self,
        fullname: &str,
        username: &str,
        email: &str,
        password_hash: &str,
    ) -> ApiResult<()> {
        let body = serde_json::json!({
            "fullname": fullname,
            "username": username,
            "email": email,
            "hash_pw": password_hash,
        });
        self.call(Method::POST, "/api/data/add_user", Some(&body))
            .await
    }

    async fn set_user_admin(&self, user_id: i64, admin: bool) -> ApiResult<()> {
        let body = serde_json::json!({ "user_id": user_id, "isadmin": admin });
        self.call(Method::PUT, "/api/data/user/set_isadmin", Some(&body))
            .await
    }

    async fn delete_user(&self, user_id: i64) -> ApiResult<()> {
        self.call::<()>(
            Method::DELETE,
            &format!("/api/data/user/delete/{user_id}"),
            None,
        )
        .await
    }

    async fn is_final_admin(&self, user_id: i64) -> ApiResult<bool> {
        let r: FinalAdmin = self
            .get(&format!("/api/data/user/final_admin/{user_id}"), &[])
            .await?;
        Ok(r.final_admin)
    }

    async fn server_downloads_enabled(&self) -> ApiResult<bool> {
        self.get("/api/data/download_status", &[]).await
    }

    async fn toggle_server_downloads(&self) -> ApiResult<()> {
        self.call::<()>(Method::POST, "/api/data/enable_disable_downloads", None)
            .await
    }

    async fn self_service_enabled(&self) -> ApiResult<bool> {
        let r: SelfServiceStatus = self.get("/api/data/self_service_status", &[]).await?;
        Ok(r.status)
    }

    async fn toggle_self_service(&self) -> ApiResult<()> {
        self.call::<()>(Method::POST, "/api/data/enable_disable_self_service", None)
            .await
    }

    async fn get_email_settings(&self) -> ApiResult<EmailSettings> {
        self.get("/api/data/get_email_settings", &[]).await
    }

    async fn save_email_settings(&self, settings: &EmailSettings) -> ApiResult<()> {
        let body = serde_json::json!({ "email_settings": EmailSettingsBody::from(settings) });
        self.call(Method::POST, "/api/data/save_email_settings", Some(&body))
            .await
    }

    async fn send_test_email(&self, settings: &EmailSettings, to: &str) -> ApiResult<()> {
        let mut body = serde_json::to_value(EmailSettingsBody::from(settings)).unwrap_or_default();
        body["to_email"] = to.into();
        body["message"] = "This is a test email from PinePods.".into();
        self.call(Method::POST, "/api/data/send_test_email", Some(&body))
            .await
    }

    async fn get_update_services(&self) -> ApiResult<UpdateServices> {
        self.get("/api/data/update_services", &[]).await
    }

    async fn set_podping(&self, enabled: bool) -> ApiResult<UpdateServices> {
        let body = serde_json::json!({ "enabled": enabled });
        self.put("/api/data/update_services/podping", &body).await
    }

    async fn refresh_all_podcasts(&self) -> ApiResult<()> {
        self.send(
            self.request(Method::GET, "/api/data/refresh_pods"),
            "/api/data/refresh_pods",
        )
        .await
        .map(|_| ())
    }

    async fn get_scheduled_backup(&self) -> ApiResult<ScheduledBackup> {
        let body = serde_json::json!({ "user_id": self.uid() });
        self.post("/api/data/get_scheduled_backup", &body).await
    }

    async fn backup_server(&self, database_password: &str, dest: &Path) -> ApiResult<u64> {
        const PATH: &str = "/api/data/backup_server";
        let body = serde_json::json!({ "database_pass": database_password });
        let mut resp = self
            .request(Method::POST, PATH)
            .json(&body)
            .timeout(BACKUP_TIMEOUT)
            .send()
            .await?;
        let status = resp.status().as_u16();
        if !resp.status().is_success() {
            let message = resp.text().await.unwrap_or_default();
            return Err(if status == 401 || status == 403 {
                ApiError::Unauthorized
            } else {
                ApiError::Status {
                    endpoint: PATH.into(),
                    status,
                    message: message.chars().take(200).collect(),
                }
            });
        }
        let mut file = tokio::fs::File::create(dest).await?;
        let mut written = 0u64;
        while let Some(chunk) = resp.chunk().await? {
            file.write_all(&chunk).await?;
            written += chunk.len() as u64;
        }
        file.flush().await?;
        Ok(written)
    }
}
