//! Editing the details of a local podcast's episode.

use crate::requests::inbox_req::{get, send};
use anyhow::Error;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
pub struct EpisodeDetails {
    pub title: String,
    pub description: String,
    /// UTC, without an offset.
    pub pub_date: String,
    pub artwork_url: String,
    /// Which of the fields were edited by hand.
    #[serde(default)]
    pub edited: Vec<String>,
}

/// Only the fields that are set change.
#[derive(Serialize, Debug, Clone, PartialEq, Default)]
pub struct EpisodeDetailsEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pub_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artwork_url: Option<String>,
}

pub async fn call_get_episode_details(server: &str, api_key: &str, episode_id: i32) -> Result<EpisodeDetails, Error> {
    get(&format!("{server}/api/data/episode/{episode_id}/details"), api_key).await
}

pub async fn call_update_episode_details(
    server: &str,
    api_key: &str,
    episode_id: i32,
    edit: &EpisodeDetailsEdit,
) -> Result<EpisodeDetails, Error> {
    send("PUT", &format!("{server}/api/data/episode/{episode_id}/details"), api_key, edit).await
}

pub async fn call_reset_episode_details(server: &str, api_key: &str, episode_id: i32) -> Result<EpisodeDetails, Error> {
    send("POST", &format!("{server}/api/data/episode/{episode_id}/details/reset"), api_key, &serde_json::json!({})).await
}
