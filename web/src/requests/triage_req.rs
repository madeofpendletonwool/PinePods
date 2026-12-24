//! Hidden episodes, podcasts left out of the feed, and completing a back catalogue. The server
//! acts for the user the API key belongs to.

use super::inbox_req::{get, send, EpisodeRef};
use anyhow::Error;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
struct Changed {
    changed: u64,
}

pub async fn call_set_episodes_hidden(server: &str, api_key: &str, episodes: &[EpisodeRef], hidden: bool) -> Result<u64, Error> {
    let action = if hidden { "hide" } else { "unhide" };
    let body = serde_json::json!({ "episodes": episodes });
    Ok(send::<_, Changed>("POST", &format!("{server}/api/data/episodes/{action}"), api_key, &body).await?.changed)
}

#[derive(Serialize, Deserialize)]
struct PodcastFeed {
    feed: bool,
}

pub async fn call_get_podcast_feed(server: &str, api_key: &str, podcast_id: i32) -> Result<bool, Error> {
    Ok(get::<PodcastFeed>(&format!("{server}/api/data/podcast/{podcast_id}/feed"), api_key).await?.feed)
}

pub async fn call_set_podcast_feed(server: &str, api_key: &str, podcast_id: i32, feed: bool) -> Result<bool, Error> {
    let url = format!("{server}/api/data/podcast/{podcast_id}/feed");
    Ok(send::<_, PodcastFeed>("PUT", &url, api_key, &PodcastFeed { feed }).await?.feed)
}

#[derive(Deserialize, Clone, Copy, PartialEq)]
pub struct PodcastCompleted {
    pub changed: u64,
    /// With a preview, the server downloads that get deleted as a result. Older servers don't say.
    #[serde(default)]
    pub downloads_deleted: u64,
}

/// Mark a podcast's episodes as completed, all of them or those published before a day
/// (`YYYY-MM-DD`). With `preview`, only count them.
pub async fn call_complete_podcast(server: &str, api_key: &str, podcast_id: i32, before: Option<&str>, preview: bool) -> Result<PodcastCompleted, Error> {
    let url = format!("{server}/api/data/podcast/{podcast_id}/complete");
    let body = serde_json::json!({ "before": before, "preview": preview });
    send("POST", &url, api_key, &body).await
}
