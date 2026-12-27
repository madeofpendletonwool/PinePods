//! Questions about transcripts, episode summaries, chapters and recaps, and catching up. The server acts for the user
//! the API key belongs to, and answers 503 while AI is off or has no language model.

use gloo_net::http::{Request, Response};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::components::labels::creds;

#[derive(Debug, Clone, PartialEq)]
pub enum AskError {
    /// The feature isn't there (anymore).
    Gone,
    NotFound,
    /// The server's own words, when it had any.
    Refused(Option<String>),
    Network,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Claim {
    pub text: String,
    /// Numbers of entries in `sources`, from 1.
    pub sources: Vec<usize>,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Source {
    pub episode_id: i32,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub text: String,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct AskEpisode {
    pub episode_id: i32,
    pub podcast_id: i32,
    pub title: String,
    pub podcast: String,
    pub artwork: String,
    pub audio_url: String,
    pub duration: i64,
    pub published: String,
    pub downloaded: bool,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Answer {
    pub claims: Vec<Claim>,
    pub sources: Vec<Source>,
    pub episodes: Vec<AskEpisode>,
    pub nothing: Option<String>,
    pub searched: usize,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Question {
    pub ask_id: i32,
    pub thread_id: i32,
    pub question: String,
    pub podcast_id: Option<i32>,
    pub episode_id: Option<i32>,
    pub status: String,
    pub stage: Option<String>,
    pub error: Option<String>,
    pub answer: Option<Answer>,
    /// While running: matching moments (no claims yet), then a draft of the answer.
    pub so_far: Option<Answer>,
    pub created_at: i64,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Thread {
    pub thread_id: i32,
    pub questions: Vec<Question>,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct ThreadInfo {
    pub thread_id: i32,
    pub question: String,
    pub questions: i64,
    pub about: Option<String>,
    pub created_at: i64,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Threads {
    pub threads: Vec<ThreadInfo>,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct SummaryPoint {
    pub text: String,
    pub start: Option<f64>,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Summary {
    pub episode_id: i32,
    /// `no_transcript`, `none`, `running`, `ready` or `failed`.
    pub status: String,
    pub progress: f64,
    pub stage: Option<String>,
    pub error: Option<String>,
    pub summary: Option<String>,
    pub points: Vec<SummaryPoint>,
    pub source: Option<String>,
}

/// How far the chapters made from a transcript are. The chapters themselves come with the
/// Podcasting 2.0 data.
#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Chapters {
    /// As for [`Summary`].
    pub status: String,
    pub progress: f64,
    pub stage: Option<String>,
    pub error: Option<String>,
}

/// Whether to offer a recap of an episode the user goes on with.
#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct RecapOffer {
    pub offer: bool,
    /// `ask`, or `auto` to make it right away.
    pub mode: String,
    /// Since it was last played.
    pub days: i64,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Recap {
    /// As for [`Summary`].
    pub status: String,
    pub stage: Option<String>,
    pub error: Option<String>,
    pub earlier: Option<String>,
    pub recent: Option<String>,
    pub moments: Vec<SummaryPoint>,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct RecapSettings {
    /// `off`, `ask` or `auto`.
    pub mode: String,
    pub after_days: i32,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct CatchUpEpisode {
    pub episode: AskEpisode,
    pub summary: Summary,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct CatchUp {
    pub episodes: Vec<CatchUpEpisode>,
}

#[derive(Deserialize, Debug, Clone, Default)]
pub struct Started {
    pub ask_id: i32,
    pub thread_id: i32,
}

#[derive(Serialize, Debug, Clone, Default)]
pub struct NewQuestion {
    pub question: String,
    pub podcast_id: Option<i32>,
    pub episode_id: Option<i32>,
    pub thread_id: Option<i32>,
}

async fn read<T: DeserializeOwned>(sent: Result<Response, gloo_net::Error>) -> Result<T, AskError> {
    let response = sent.map_err(|_| AskError::Network)?;
    match response.status() {
        // An older server has none of this either.
        503 | 405 => {
            crate::components::ask::gone();
            Err(AskError::Gone)
        }
        404 => Err(AskError::NotFound),
        _ if response.ok() => response.json().await.map_err(|_| AskError::Network),
        _ => {
            #[derive(Deserialize)]
            struct Body {
                message: Option<String>,
                error: Option<String>,
            }
            let body = response.json::<Body>().await.ok();
            Err(AskError::Refused(body.and_then(|b| b.message.or(b.error))))
        }
    }
}

async fn get<T: DeserializeOwned>(path: &str) -> Result<T, AskError> {
    let (server, key, _) = creds().ok_or(AskError::Network)?;
    read(Request::get(&format!("{server}/api/data/ask{path}")).header("Api-Key", &key).send().await).await
}

async fn post<T: DeserializeOwned>(path: &str, body: &impl Serialize) -> Result<T, AskError> {
    let (server, key, _) = creds().ok_or(AskError::Network)?;
    let request = Request::post(&format!("{server}/api/data/ask{path}")).header("Api-Key", &key).json(body).map_err(|_| AskError::Network)?;
    read(request.send().await).await
}

async fn delete(path: &str) -> Result<(), AskError> {
    let (server, key, _) = creds().ok_or(AskError::Network)?;
    let sent = Request::delete(&format!("{server}/api/data/ask{path}")).header("Api-Key", &key).send().await;
    read::<serde_json::Value>(sent).await.map(|_| ())
}

pub async fn call_ask(question: &NewQuestion) -> Result<Started, AskError> {
    post("", question).await
}

pub async fn call_get_question(ask_id: i32) -> Result<Question, AskError> {
    get(&format!("/{ask_id}")).await
}

pub async fn call_get_threads() -> Result<Vec<ThreadInfo>, AskError> {
    get::<Threads>("/threads?limit=30").await.map(|t| t.threads)
}

pub async fn call_get_thread(thread_id: i32) -> Result<Thread, AskError> {
    get(&format!("/threads/{thread_id}")).await
}

/// Delete one conversation, or all of them.
pub async fn call_delete_threads(thread_id: Option<i32>) -> Result<(), AskError> {
    delete(&thread_id.map_or("/threads".to_string(), |id| format!("/threads/{id}"))).await
}

pub async fn call_get_summary(episode_id: i32) -> Result<Summary, AskError> {
    get(&format!("/summary?episode_id={episode_id}")).await
}

pub async fn call_start_summary(episode_id: i32) -> Result<Summary, AskError> {
    post("/summary", &serde_json::json!({ "episode_id": episode_id })).await
}

pub async fn call_get_chapters(episode_id: i32) -> Result<Chapters, AskError> {
    get(&format!("/chapters?episode_id={episode_id}")).await
}

/// `again` replaces the ones made before.
pub async fn call_make_chapters(episode_id: i32, again: bool) -> Result<Chapters, AskError> {
    post("/chapters", &serde_json::json!({ "episode_id": episode_id, "again": again })).await
}

/// Ask before reporting progress: that ends the break.
pub async fn call_get_recap_offer(episode_id: i32, position: i32) -> Result<RecapOffer, AskError> {
    get(&format!("/recap_offer?episode_id={episode_id}&position={position}")).await
}

pub async fn call_get_recap(episode_id: i32, position: i32) -> Result<Recap, AskError> {
    get(&format!("/recap?episode_id={episode_id}&position={position}")).await
}

pub async fn call_start_recap(episode_id: i32, position: i32) -> Result<Recap, AskError> {
    post("/recap", &serde_json::json!({ "episode_id": episode_id, "position": position })).await
}

pub async fn call_get_recap_settings() -> Result<RecapSettings, AskError> {
    get("/recap_settings").await
}

/// `change` has `mode`, `after_days` or both.
pub async fn call_update_recap_settings(change: &serde_json::Value) -> Result<RecapSettings, AskError> {
    post("/recap_settings", change).await
}

pub async fn call_get_catch_up(podcast_id: i32) -> Result<CatchUp, AskError> {
    get(&format!("/catch_up?podcast_id={podcast_id}")).await
}

pub async fn call_start_catch_up(podcast_id: i32) -> Result<CatchUp, AskError> {
    post("/catch_up", &serde_json::json!({ "podcast_id": podcast_id })).await
}
