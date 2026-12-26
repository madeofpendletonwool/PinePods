//! Adding one episode from a link, without following its podcast.

use anyhow::{anyhow, Error};
use gloo_net::http::Request;
use serde::{Deserialize, Serialize};

use crate::requests::episode::Episode;
use crate::requests::pod_req::call_resolve_feed_episode;

/// The podcast the server keeps feedless episodes under.
const SINGLE_EPISODES_FEED: &str = "single://episodes";

#[derive(Deserialize, Serialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct LinkedEpisode {
    pub title: String,
    pub podcast_title: Option<String>,
    pub description: Option<String>,
    pub artwork_url: Option<String>,
    pub audio_url: String,
    pub duration: Option<i32>,
    pub pub_date: Option<String>,
    pub is_video: bool,
    pub feed_url: Option<String>,
    pub page_url: Option<String>,
}

#[derive(Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct LinkResult {
    /// "episode", "podcast" or "nothing".
    pub kind: String,
    pub episodes: Vec<LinkedEpisode>,
    /// "invalid", "blocked" or "unreachable" when the link couldn't be opened.
    pub problem: Option<String>,
}

/// The server predates this and has no such endpoint.
#[derive(Debug)]
pub struct OldServer;

impl std::fmt::Display for OldServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the server is too old")
    }
}

impl std::error::Error for OldServer {}

async fn post(server: &str, api_key: &str, path: &str, body: String) -> Result<gloo_net::http::Response, Error> {
    let resp = Request::post(&format!("{server}/api/data/{path}"))
        .header("Api-Key", api_key)
        .header("Content-Type", "application/json")
        .body(body)?
        .send()
        .await?;
    match resp.status() {
        200 => Ok(resp),
        404 | 405 => Err(OldServer.into()),
        _ => Err(anyhow!("{}", resp.status_text())),
    }
}

pub async fn call_find_linked_episode(server: &str, api_key: &str, user_id: i32, url: &str) -> Result<LinkResult, Error> {
    let body = serde_json::json!({ "user_id": user_id, "url": url }).to_string();
    Ok(post(server, api_key, "find_linked_episode", body).await?.json().await?)
}

/// Give the found episode a place on the server, so it can be played with progress kept, queued
/// and saved.
pub async fn keep_linked_episode(server: &str, api_key: &str, user_id: i32, found: &LinkedEpisode) -> Result<Episode, Error> {
    #[derive(Deserialize)]
    struct Ids {
        episode_id: i32,
        podcast_id: i32,
    }
    let ids = match &found.feed_url {
        Some(feed) => {
            let r = call_resolve_feed_episode(server, api_key, user_id, feed, &found.audio_url, &found.title).await?;
            Ids { episode_id: r.episode_id, podcast_id: r.podcast_id }
        }
        None => {
            let mut body = serde_json::to_value(found)?;
            body["user_id"] = user_id.into();
            post(server, api_key, "add_single_episode", body.to_string()).await?.json().await?
        }
    };
    Ok(Episode {
        episodeid: ids.episode_id,
        podcastid: ids.podcast_id,
        podcastname: found.podcast_title.clone().unwrap_or_default(),
        episodetitle: found.title.clone(),
        episodedescription: found.description.clone().unwrap_or_default(),
        episodeurl: found.audio_url.clone(),
        episodeartwork: found.artwork_url.clone().unwrap_or_default(),
        episodepubdate: found.pub_date.clone().unwrap_or_default(),
        episodeduration: found.duration.unwrap_or(0),
        feedurl: found.feed_url.clone().unwrap_or_else(|| SINGLE_EPISODES_FEED.to_string()),
        is_video: found.is_video,
        ..Default::default()
    })
}
