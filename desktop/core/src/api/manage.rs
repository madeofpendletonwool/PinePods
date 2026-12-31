//! Endpoints for looking after podcasts and the server: a podcast's own details, how it
//! refreshes, feeds to subscribe to elsewhere, and what admins set up.

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::de::null_default;
use super::{ApiResult, HttpApi, PinepodsApi};

/// Edits to a podcast's details; `None` leaves one alone.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PodcastEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub podcast_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artwork_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub website_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feed_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
}

/// What looking for new episodes found.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Refreshed {
    pub status: String,
    pub detail: Option<String>,
    pub new_episodes: Vec<Value>,
}

/// An option that can be given to every podcast at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PodcastOption {
    AutoDownload,
    AutoQueue,
    Notifications,
    AutoPlayNext,
    TrimSilence,
}

impl PodcastOption {
    pub fn name(self) -> &'static str {
        match self {
            Self::AutoDownload => "auto_download",
            Self::AutoQueue => "auto_queue",
            Self::Notifications => "notifications",
            Self::AutoPlayNext => "auto_play_next",
            Self::TrimSilence => "trim_silence",
        }
    }
}

/// The server's copy of yt-dlp.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct YtDlp {
    pub settings: YtDlpSettings,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct YtDlpSettings {
    pub auto_update: bool,
    /// `stable` or `nightly`.
    pub channel: String,
    pub last_result: Option<String>,
    pub last_updated: Option<String>,
}

/// An address on a private network the server may fetch from.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct TrustedNetwork {
    pub id: i64,
    pub value: String,
    pub label: Option<String>,
    pub address_count: Option<i64>,
}

/// A device or app that syncs through the server.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SyncDevice {
    pub id: i64,
    pub name: String,
    #[serde(deserialize_with = "null_default")]
    pub caption: String,
    #[serde(rename = "type", deserialize_with = "null_default")]
    pub kind: String,
    /// Unix seconds.
    pub last_seen: Option<i64>,
    /// PinePods itself, which can't be removed.
    pub protected: bool,
}

/// How the account reads dates and times.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AccountClock {
    #[serde(deserialize_with = "null_default")]
    pub timezone: String,
    /// 12 or 24.
    #[serde(deserialize_with = "null_default")]
    pub timeformat: i64,
    #[serde(deserialize_with = "null_default")]
    pub dateformat: String,
}

impl HttpApi {
    fn user(&self) -> i64 {
        PinepodsApi::user_id(self)
    }

    /// Whether the scheduled refresh includes a podcast.
    pub async fn auto_refresh(&self, podcast_id: i64) -> ApiResult<bool> {
        #[derive(Deserialize)]
        struct R {
            auto_refresh: bool,
        }
        let r: R = self
            .get(&format!("/api/data/podcast/{podcast_id}/auto_refresh"), &[])
            .await?;
        Ok(r.auto_refresh)
    }

    pub async fn set_auto_refresh(&self, podcast_id: i64, on: bool) -> ApiResult<()> {
        let path = format!("/api/data/podcast/{podcast_id}/auto_refresh");
        self.call(Method::PUT, &path, Some(&json!({ "auto_refresh": on })))
            .await
    }

    /// Looks for new episodes of one podcast now.
    pub async fn check_for_episodes(&self, podcast_id: i64) -> ApiResult<Refreshed> {
        self.post(
            &format!("/api/data/podcast/{podcast_id}/refresh"),
            &json!({}),
        )
        .await
    }

    pub async fn edit_podcast(&self, podcast_id: i64, edit: &PodcastEdit) -> ApiResult<()> {
        let mut body = serde_json::to_value(edit).unwrap_or_default();
        body["user_id"] = self.user().into();
        body["podcast_id"] = podcast_id.into();
        self.call(Method::PUT, "/api/data/update_podcast_info", Some(&body))
            .await
    }

    /// Has the server download every episode of a podcast.
    pub async fn download_all(&self, podcast_id: i64) -> ApiResult<()> {
        let body = json!({ "podcast_id": podcast_id, "user_id": self.user() });
        self.call(Method::POST, "/api/data/download_all_podcast", Some(&body))
            .await
    }

    /// Reads the whole feed again; with `reset`, over the user's own edits too.
    pub async fn reread_feed(&self, podcast_id: i64, reset: bool) -> ApiResult<()> {
        let body = json!({ "podcast_id": podcast_id, "reset_edits": reset });
        self.call(
            Method::POST,
            "/api/data/refresh_podcast_details",
            Some(&body),
        )
        .await
    }

    /// The podcasts whose episodes show under this one.
    pub async fn merged_podcasts(&self, podcast_id: i64) -> ApiResult<Vec<i64>> {
        #[derive(Deserialize)]
        struct R {
            #[serde(default, deserialize_with = "null_default")]
            merged_podcast_ids: Vec<i64>,
        }
        let r: R = self
            .get(&format!("/api/data/{podcast_id}/merged"), &[])
            .await?;
        Ok(r.merged_podcast_ids)
    }

    pub async fn merge_podcast(&self, into: i64, other: i64) -> ApiResult<()> {
        self.call(
            Method::POST,
            &format!("/api/data/{into}/merge"),
            Some(&json!({ "secondary_podcast_ids": [other] })),
        )
        .await
    }

    pub async fn unmerge_podcast(&self, from: i64, other: i64) -> ApiResult<()> {
        self.call(
            Method::POST,
            &format!("/api/data/{from}/unmerge/{other}"),
            None::<&Value>,
        )
        .await
    }

    pub async fn set_category(&self, podcast_id: i64, category: &str, on: bool) -> ApiResult<()> {
        let path = if on {
            "/api/data/add_category"
        } else {
            "/api/data/remove_category"
        };
        let body = json!({
            "podcast_id": podcast_id, "user_id": self.user(), "category": category,
        });
        self.call(Method::POST, path, Some(&body)).await
    }

    /// Whether episodes show their podcast's cover and not their own, for one podcast
    /// or the account.
    pub async fn uses_podcast_covers(&self, podcast_id: Option<i64>) -> ApiResult<bool> {
        #[derive(Deserialize)]
        struct R {
            #[serde(default, deserialize_with = "null_default")]
            use_podcast_covers: bool,
        }
        let mut query = vec![("user_id", self.user().to_string())];
        if let Some(id) = podcast_id {
            query.push(("podcast_id", id.to_string()));
        }
        let r: R = self
            .get("/api/data/user/get_podcast_cover_preference", &query)
            .await?;
        Ok(r.use_podcast_covers)
    }

    pub async fn use_podcast_covers(&self, podcast_id: Option<i64>, on: bool) -> ApiResult<()> {
        let path = if podcast_id.is_some() {
            "/api/data/podcast/set_cover_preference"
        } else {
            "/api/data/user/set_global_podcast_cover_preference"
        };
        let body = json!({
            "user_id": self.user(), "podcast_id": podcast_id, "use_podcast_covers": on,
        });
        self.call(Method::POST, path, Some(&body)).await
    }

    /// Gives every podcast an option, or takes it from them.
    pub async fn apply_to_all(&self, option: PodcastOption, on: bool) -> ApiResult<()> {
        let body = json!({ "user_id": self.user(), "option": option, "enabled": on });
        self.call(
            Method::POST,
            "/api/data/apply_option_to_podcasts",
            Some(&body),
        )
        .await
    }

    // Feeds to subscribe to in other apps

    pub async fn feeds_enabled(&self) -> ApiResult<bool> {
        self.get("/api/data/rss_feed_status", &[]).await
    }

    pub async fn toggle_feeds(&self) -> ApiResult<()> {
        self.call(Method::POST, "/api/data/toggle_rss_feeds", None::<&Value>)
            .await
    }

    /// The key in the account's feed addresses, or one podcast's. Fails while feeds are
    /// off.
    pub async fn feed_key(&self, podcast_id: Option<i64>) -> ApiResult<String> {
        #[derive(Deserialize)]
        struct R {
            rss_key: String,
        }
        let mut query = vec![("user_id", self.user().to_string())];
        if let Some(id) = podcast_id {
            query.push(("podcast_id", id.to_string()));
        }
        let r: R = self.get("/api/data/get_rss_key", &query).await?;
        Ok(r.rss_key)
    }

    // The server

    pub async fn ytdlp(&self) -> ApiResult<YtDlp> {
        self.get("/api/data/ytdlp_settings", &[]).await
    }

    pub async fn set_ytdlp(&self, auto_update: bool, channel: &str) -> ApiResult<()> {
        let body = json!({ "auto_update": auto_update, "channel": channel });
        self.call(Method::POST, "/api/data/ytdlp_settings", Some(&body))
            .await
    }

    pub async fn update_ytdlp(&self) -> ApiResult<()> {
        self.call(Method::POST, "/api/data/ytdlp_update", None::<&Value>)
            .await
    }

    pub async fn trusted_networks(&self) -> ApiResult<Vec<TrustedNetwork>> {
        #[derive(Deserialize)]
        struct R {
            entries: Vec<TrustedNetwork>,
        }
        let r: R = self.get("/api/data/trusted_networks", &[]).await?;
        Ok(r.entries)
    }

    /// Adds an address; `Ok(Some(why))` when the server won't have it.
    pub async fn trust_network(&self, value: &str, label: &str) -> ApiResult<Option<String>> {
        #[derive(Deserialize)]
        struct R {
            error: Option<String>,
        }
        let label = Some(label).filter(|l| !l.is_empty());
        let r: R = self
            .post(
                "/api/data/trusted_networks",
                &json!({ "value": value, "label": label }),
            )
            .await?;
        Ok(r.error)
    }

    pub async fn distrust_network(&self, id: i64) -> ApiResult<()> {
        self.call(
            Method::DELETE,
            &format!("/api/data/trusted_networks/{id}"),
            None::<&Value>,
        )
        .await
    }

    // Sync devices

    pub async fn sync_devices(&self) -> ApiResult<Vec<SyncDevice>> {
        self.get("/api/sync/devices", &[]).await
    }

    pub async fn rename_sync_device(&self, id: i64, name: &str) -> ApiResult<()> {
        self.call(
            Method::PUT,
            &format!("/api/sync/devices/{id}"),
            Some(&json!({ "caption": name })),
        )
        .await
    }

    pub async fn remove_sync_device(&self, id: i64) -> ApiResult<()> {
        self.call(
            Method::DELETE,
            &format!("/api/sync/devices/{id}"),
            None::<&Value>,
        )
        .await
    }

    // The account

    pub async fn account_clock(&self) -> ApiResult<AccountClock> {
        self.get(&format!("/api/data/my_user_info/{}", self.user()), &[])
            .await
    }

    pub async fn set_timezone(&self, timezone: &str) -> ApiResult<()> {
        let body = json!({ "user_id": self.user(), "timezone": timezone });
        self.call(Method::PUT, "/api/data/update_timezone", Some(&body))
            .await
    }

    pub async fn set_time_format(&self, hours: i64) -> ApiResult<()> {
        let body = json!({ "user_id": self.user(), "hour_pref": hours });
        self.call(Method::PUT, "/api/data/update_time_format", Some(&body))
            .await
    }

    pub async fn set_date_format(&self, format: &str) -> ApiResult<()> {
        let body = json!({ "user_id": self.user(), "date_format": format });
        self.call(Method::PUT, "/api/data/update_date_format", Some(&body))
            .await
    }

    /// How many days an episode stays in the inbox.
    pub async fn inbox_days(&self) -> ApiResult<i64> {
        #[derive(Deserialize)]
        struct R {
            days: i64,
        }
        let r: R = self.get("/api/data/inbox/settings", &[]).await?;
        Ok(r.days)
    }

    pub async fn set_inbox_days(&self, days: i64) -> ApiResult<()> {
        self.call(
            Method::PUT,
            "/api/data/inbox/settings",
            Some(&json!({ "days": days })),
        )
        .await
    }
}
