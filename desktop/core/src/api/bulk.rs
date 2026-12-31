//! Changes to several podcasts or episodes at once, and what a podcast keeps by age.

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{ApiResult, HttpApi, PinepodsApi as _};

/// What to change on every chosen podcast; what's `None` stays as it is.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PodcastChanges {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub add_category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_download: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_queue: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_refresh: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inbox: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notifications: Option<bool>,
}

/// After how many days a server download goes; 0 never.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct DeleteAfter {
    pub days: i64,
    /// The podcast's own choice, not the account's.
    pub customized: bool,
}

/// What the server saves next to the episodes it downloads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadExtras {
    pub folder_cover: bool,
    pub episode_cover: bool,
    pub metadata_sidecar: bool,
    pub metadata_format: String,
    pub metadata_subfolder: bool,
}

impl HttpApi {
    /// Returns the podcasts that changed.
    pub async fn change_podcasts(
        &self,
        podcast_ids: &[i64],
        changes: &PodcastChanges,
    ) -> ApiResult<Vec<i64>> {
        #[derive(Serialize)]
        struct Body<'a> {
            podcast_ids: &'a [i64],
            #[serde(flatten)]
            changes: &'a PodcastChanges,
        }
        let body = Body {
            podcast_ids,
            changes,
        };
        let changed: Podcasts = self.post("/api/data/podcasts/bulk_update", &body).await?;
        Ok(changed.podcast_ids)
    }

    /// Unfollows podcasts; returns the ones that are gone.
    pub async fn remove_podcasts(&self, podcast_ids: &[i64]) -> ApiResult<Vec<i64>> {
        let body = json!({ "podcast_ids": podcast_ids });
        let gone: Podcasts = self.post("/api/data/podcasts/bulk_remove", &body).await?;
        Ok(gone.podcast_ids)
    }

    /// Asks the server for transcripts; it makes them one at a time.
    pub async fn transcribe_episodes(&self, episode_ids: &[i64]) -> ApiResult<()> {
        let body = json!({ "episode_ids": episode_ids, "user_id": self.user_id(), "force": false });
        self.call(
            Method::POST,
            "/api/data/bulk_transcribe_episodes",
            Some(&body),
        )
        .await
    }

    /// The transcript the server made, as a `srt`, `vtt` or `txt` file.
    pub async fn transcript_file(&self, episode_id: i64, format: &str) -> ApiResult<Vec<u8>> {
        let path = "/api/data/episode_transcript_export";
        let request = self.request(Method::GET, path).query(&[
            ("episode_id", episode_id.to_string()),
            ("user_id", self.user_id().to_string()),
            ("format", format.to_string()),
        ]);
        Ok(self.send(request, path).await?.to_vec())
    }

    /// The account's choice, or one podcast's.
    pub async fn delete_after(&self, podcast_id: Option<i64>) -> ApiResult<DeleteAfter> {
        let body = json!({ "user_id": self.user_id(), "podcast_id": podcast_id });
        self.post("/api/data/get_auto_download_delete_days", &body)
            .await
    }

    pub async fn set_delete_after(&self, days: i64) -> ApiResult<()> {
        let body = json!({ "user_id": self.user_id(), "days": days });
        self.call(
            Method::POST,
            "/api/data/user/set_auto_download_delete_days",
            Some(&body),
        )
        .await
    }

    /// `None` goes back to the account's choice.
    pub async fn set_podcast_delete_after(
        &self,
        podcast_id: i64,
        days: Option<i64>,
    ) -> ApiResult<()> {
        let mut body = json!({ "user_id": self.user_id(), "podcast_id": podcast_id });
        let path = match days {
            Some(days) => {
                body["days"] = days.into();
                "/api/data/podcast/set_auto_download_delete_days"
            }
            None => "/api/data/clear_podcast_auto_download_delete_days",
        };
        self.call(Method::POST, path, Some(&body)).await
    }

    /// How many days back a channel's videos go; 0 is all of them.
    pub async fn video_days(&self, podcast_id: i64) -> ApiResult<i64> {
        let query = [
            ("podcast_id", podcast_id.to_string()),
            ("user_id", self.user_id().to_string()),
        ];
        let raw: Value = self.get("/api/data/get_feed_cutoff_days", &query).await?;
        Ok(raw["feed_cutoff_days"].as_i64().unwrap_or(0))
    }

    pub async fn set_video_days(&self, podcast_id: i64, days: i64) -> ApiResult<()> {
        let body = json!({
            "podcast_id": podcast_id,
            "user_id": self.user_id(),
            "feed_cutoff_days": days,
        });
        self.call(
            Method::POST,
            "/api/data/update_feed_cutoff_days",
            Some(&body),
        )
        .await
    }

    pub async fn download_extras(&self) -> ApiResult<DownloadExtras> {
        self.get("/api/data/download_metadata_settings", &[]).await
    }

    pub async fn set_download_extras(&self, extras: &DownloadExtras) -> ApiResult<()> {
        self.call(
            Method::POST,
            "/api/data/download_metadata_settings",
            Some(extras),
        )
        .await
    }
}

#[derive(Deserialize)]
struct Podcasts {
    podcast_ids: Vec<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_changes_is_sent() {
        let changes = PodcastChanges {
            inbox: Some(false),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(changes).unwrap(),
            json!({ "inbox": false })
        );
    }
}
