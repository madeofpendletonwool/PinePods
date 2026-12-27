//! Changing several podcasts at once.

use crate::requests::cache;
use crate::requests::inbox_req::send;
use anyhow::Error;
use serde::{Deserialize, Serialize};

/// Only what's set changes.
#[derive(Serialize, Debug, Clone, PartialEq, Default)]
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

#[derive(Deserialize)]
struct Changed {
    podcast_ids: Vec<i32>,
}

fn forget_podcasts(server: &str) {
    cache::invalidate_prefix(&format!("{server}/api/data/get_podcast_details"));
    cache::invalidate_prefix(&format!("{server}/api/data/return_pods"));
}

/// The podcasts that were changed.
pub async fn call_bulk_update_podcasts(
    server: &str,
    api_key: &str,
    podcast_ids: &[i32],
    changes: &PodcastChanges,
) -> Result<Vec<i32>, Error> {
    #[derive(Serialize)]
    struct Body<'a> {
        podcast_ids: &'a [i32],
        #[serde(flatten)]
        changes: &'a PodcastChanges,
    }
    let url = format!("{server}/api/data/podcasts/bulk_update");
    let changed: Changed = send("POST", &url, api_key, &Body { podcast_ids, changes }).await?;
    forget_podcasts(server);
    Ok(changed.podcast_ids)
}

/// Unsubscribe. Returns the podcasts that are gone.
pub async fn call_bulk_remove_podcasts(server: &str, api_key: &str, podcast_ids: &[i32]) -> Result<Vec<i32>, Error> {
    let url = format!("{server}/api/data/podcasts/bulk_remove");
    let body = serde_json::json!({ "podcast_ids": podcast_ids });
    let removed: Changed = send("POST", &url, api_key, &body).await?;
    forget_podcasts(server);
    Ok(removed.podcast_ids)
}
