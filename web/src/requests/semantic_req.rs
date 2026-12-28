//! Searching transcripts by meaning: the admin's switch, its embedding model and the state of its
//! index, the choice of a podcast, and what else is about the same.

use gloo_net::http::{Request, Response};
use serde::{Deserialize, Serialize};

use crate::components::labels::creds;
use crate::requests::ask_req::AskEpisode;

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct SemanticStatus {
    pub enabled: bool,
    /// There's something to do it with.
    pub supported: bool,
    /// `off`, `indexing`, `ready` or `waiting`.
    pub state: String,
    /// Why indexing stopped: `unreachable`, `refused` or `failed`.
    pub problem: Option<String>,
    pub indexed: i64,
    pub transcripts: i64,
    pub bytes: i64,
    pub chosen_only: bool,
    pub chosen_podcasts: i64,
    /// None on servers that only know the AI container's.
    pub model: Option<EmbeddingModel>,
}

/// Where the vectors come from: the AI container, unless `remote`.
#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct EmbeddingModel {
    pub remote: bool,
    pub url: Option<String>,
    pub model: Option<String>,
    pub has_api_key: bool,
    pub asked_dimensions: Option<i32>,
}

#[derive(Serialize, Clone, Default)]
pub struct ModelChange {
    pub remote: bool,
    pub url: Option<String>,
    pub model: Option<String>,
    /// None keeps the stored one.
    pub api_key: Option<String>,
    pub clear_api_key: bool,
    pub dimensions: Option<i32>,
    /// Another model may replace the index.
    pub rebuild: bool,
}

/// Whether a podcast is indexed, where that's up to its listeners.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Default)]
#[serde(default)]
pub struct PodcastChoice {
    pub available: bool,
    pub enabled: bool,
}

#[derive(Serialize)]
struct Switch {
    enabled: bool,
    delete_index: bool,
    /// None keeps it as it is.
    chosen_only: Option<bool>,
}

fn url(server: &str) -> String {
    format!("{server}/api/data/semantic_search")
}

/// The server's own words when it refuses.
async fn read(sent: Result<Response, gloo_net::Error>) -> Result<SemanticStatus, String> {
    let response = sent.map_err(|e| e.to_string())?;
    if response.ok() {
        return response.json().await.map_err(|e| e.to_string());
    }
    #[derive(Deserialize)]
    struct Body {
        message: Option<String>,
        error: Option<String>,
    }
    let body = response.json::<Body>().await.ok();
    Err(body.and_then(|b| b.message.or(b.error)).unwrap_or_else(|| response.status().to_string()))
}

/// Fails for users who aren't admins, and on older servers.
pub async fn call_semantic_status() -> Result<SemanticStatus, String> {
    let (server, key, _) = creds().ok_or("not signed in")?;
    read(Request::get(&url(&server)).header("Api-Key", &key).send().await).await
}

pub async fn call_set_semantic(enabled: bool, delete_index: bool, chosen_only: Option<bool>) -> Result<SemanticStatus, String> {
    let (server, key, _) = creds().ok_or("not signed in")?;
    let request =
        Request::post(&url(&server)).header("Api-Key", &key).json(&Switch { enabled, delete_index, chosen_only }).map_err(|e| e.to_string())?;
    read(request.send().await).await
}

pub async fn call_delete_semantic_index() -> Result<SemanticStatus, String> {
    let (server, key, _) = creds().ok_or("not signed in")?;
    read(Request::delete(&url(&server)).header("Api-Key", &key).send().await).await
}

pub async fn call_set_semantic_model(change: &ModelChange) -> Result<SemanticStatus, String> {
    let (server, key, _) = creds().ok_or("not signed in")?;
    let request = Request::post(&format!("{}/model", url(&server))).header("Api-Key", &key).json(change).map_err(|e| e.to_string())?;
    read(request.send().await).await
}

fn choice_url(server: &str) -> String {
    format!("{server}/api/data/podcast_semantic_search")
}

/// Nothing to choose on older servers.
pub async fn call_podcast_semantic(podcast_id: i32) -> PodcastChoice {
    let Some((server, key, _)) = creds() else { return PodcastChoice::default() };
    let sent = Request::get(&format!("{}?podcast_id={podcast_id}", choice_url(&server))).header("Api-Key", &key).send().await;
    match sent {
        Ok(response) if response.ok() => response.json().await.unwrap_or_default(),
        _ => PodcastChoice::default(),
    }
}

pub async fn call_choose_podcast_semantic(podcast_id: i32, enabled: bool) -> Result<(), String> {
    let (server, key, _) = creds().ok_or("not signed in")?;
    let body = serde_json::json!({ "podcast_id": podcast_id, "enabled": enabled });
    let request = Request::post(&choice_url(&server)).header("Api-Key", &key).json(&body).map_err(|e| e.to_string())?;
    let response = request.send().await.map_err(|e| e.to_string())?;
    if response.ok() { Ok(()) } else { Err(response.status().to_string()) }
}

/// Something said about what was searched for, in other words.
#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct RelatedMoment {
    pub episode: AskEpisode,
    /// `generated`, `feed` or `upload`.
    pub source: String,
    pub start: Option<f64>,
    pub text: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Related {
    moments: Vec<RelatedMoment>,
    episodes: Vec<AskEpisode>,
}

/// Nothing when it fails, as on older servers.
async fn related(path: &str) -> Related {
    let Some((server, key, _)) = creds() else { return Related::default() };
    match Request::get(&format!("{server}/api/data/transcripts/{path}")).header("Api-Key", &key).send().await {
        Ok(response) if response.ok() => response.json().await.unwrap_or_default(),
        _ => Related::default(),
    }
}

pub async fn call_related_moments(query: &str) -> Vec<RelatedMoment> {
    if query.is_empty() {
        return Vec::new();
    }
    related(&format!("related?q={}", urlencoding::encode(query))).await.moments
}

/// Other episodes about the same as this one.
pub async fn call_similar_episodes(episode_id: i32) -> Vec<AskEpisode> {
    if episode_id == 0 {
        return Vec::new();
    }
    related(&format!("similar_episodes?episode_id={episode_id}")).await.episodes
}
