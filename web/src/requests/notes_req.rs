//! Listening notes calls: private marks, highlights and notes on episodes, videos and podcasts.
//! The server acts for the user the API key belongs to.

use anyhow::Error;
use gloo_net::http::{Request, Response};
use serde::{Deserialize, Serialize};

/// What a note is attached to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoteTarget {
    Episode(i32),
    Video(i32),
    Podcast(i32),
}

impl NoteTarget {
    pub fn of_episode(episode_id: i32, is_youtube: bool) -> Self {
        if is_youtube { NoteTarget::Video(episode_id) } else { NoteTarget::Episode(episode_id) }
    }

    /// `(episode_id, podcast_id, is_youtube)` as the server takes them.
    fn ids(self) -> (Option<i32>, Option<i32>, bool) {
        match self {
            NoteTarget::Episode(id) => (Some(id), None, false),
            NoteTarget::Video(id) => (Some(id), None, true),
            NoteTarget::Podcast(id) => (None, Some(id), false),
        }
    }
}

/// `start` alone marks a moment, `start` and `end` a stretch; neither is a note on the whole item.
#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Note {
    pub note_id: i32,
    /// `episode`, `video` or `podcast`.
    pub item: String,
    pub episode_id: Option<i32>,
    pub podcast_id: Option<i32>,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub text: String,
    pub episode_title: Option<String>,
    pub podcast_name: Option<String>,
    pub artwork: Option<String>,
    pub created_at: i64,
    /// Whether the episode or podcast is still on the server.
    pub available: bool,
    pub transcript: Option<String>,
    /// Set when it's a clip.
    pub title: Option<String>,
    pub share: Option<ClipShare>,
    /// Sharing it has to be confirmed.
    pub private_feed: bool,
}

/// A clip's public link.
#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct ClipShare {
    pub path: String,
    /// The full address, when the server knows its own.
    pub url: Option<String>,
    /// Unix seconds; None when it doesn't expire.
    pub expires_at: Option<i64>,
}

impl ClipShare {
    pub fn address(&self, server: &str) -> String {
        self.url.clone().unwrap_or_else(|| format!("{}{}", server.trim_end_matches('/'), self.path))
    }

    pub fn is_live(&self, now: i64) -> bool {
        self.expires_at.is_none_or(|t| t > now)
    }
}

impl Note {
    pub fn target(&self) -> Option<NoteTarget> {
        match self.item.as_str() {
            "podcast" => self.podcast_id.map(NoteTarget::Podcast),
            "video" => self.episode_id.map(NoteTarget::Video),
            _ => self.episode_id.map(NoteTarget::Episode),
        }
    }
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
pub struct NotesPage {
    pub notes: Vec<Note>,
    pub total: i64,
    /// Whether the server can make clips; older ones don't say.
    #[serde(default)]
    pub clips: bool,
}

async fn fail(response: Response) -> Error {
    #[derive(Deserialize)]
    struct Body {
        message: Option<String>,
        detail: Option<String>,
        error: Option<String>,
    }
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    let message = serde_json::from_str::<Body>(&text)
        .ok()
        .and_then(|b| b.message.or(b.detail).or(b.error))
        .unwrap_or_else(|| format!("Request failed ({status})"));
    Error::msg(message)
}

fn item_query(target: NoteTarget) -> String {
    match target {
        NoteTarget::Episode(id) => format!("episode_id={id}"),
        NoteTarget::Video(id) => format!("episode_id={id}&is_youtube=true"),
        NoteTarget::Podcast(id) => format!("podcast_id={id}&podcasts_only=true"),
    }
}

/// The notes on one item, with the transcript's words. None when the server is too old for notes.
pub async fn call_get_item_notes(server: &str, api_key: &str, target: NoteTarget) -> Result<Option<NotesPage>, Error> {
    let url = format!("{server}/api/data/notes?{}&transcript=true&limit=500", item_query(target));
    let response = Request::get(&url).header("Api-Key", api_key).send().await?;
    match response.status() {
        404 | 405 => Ok(None),
        _ if response.ok() => Ok(Some(response.json().await?)),
        _ => Err(fail(response).await),
    }
}

/// A page of all the user's notes, grouped by episode, or of the clips alone.
pub async fn call_get_notes(server: &str, api_key: &str, search: &str, clips: bool, limit: i64, offset: i64) -> Result<NotesPage, Error> {
    let mut url = format!("{server}/api/data/notes?transcript=true&limit={limit}&offset={offset}");
    if clips {
        url.push_str("&clips=true");
    }
    if !search.trim().is_empty() {
        url.push_str(&format!("&search={}", urlencoding::encode(search.trim())));
    }
    let response = Request::get(&url).header("Api-Key", api_key).send().await?;
    if response.ok() { Ok(response.json().await?) } else { Err(fail(response).await) }
}

/// The user's clips that have a working link; there can be 200 of them. Servers too old to pick
/// them out answer with every note.
pub async fn call_get_shared_clips(server: &str, api_key: &str, now: i64) -> Result<Vec<Note>, Error> {
    let response = Request::get(&format!("{server}/api/data/notes?shared=true&clips=true&limit=500")).header("Api-Key", api_key).send().await?;
    match response.status() {
        404 | 405 => Ok(Vec::new()),
        _ if response.ok() => {
            let page: NotesPage = response.json().await?;
            Ok(page.notes.into_iter().filter(|n| n.share.as_ref().is_some_and(|s| s.is_live(now))).collect())
        }
        _ => Err(fail(response).await),
    }
}

#[derive(Serialize)]
struct CreateBody<'a> {
    client_id: &'a str,
    episode_id: Option<i32>,
    podcast_id: Option<i32>,
    is_youtube: bool,
    start: Option<f64>,
    end: Option<f64>,
    text: &'a str,
}

/// Add a note. Sending the same `client_id` again doesn't add another.
pub async fn call_add_note(
    server: &str,
    api_key: &str,
    client_id: &str,
    target: NoteTarget,
    start: Option<f64>,
    end: Option<f64>,
    text: &str,
) -> Result<Note, Error> {
    let (episode_id, podcast_id, is_youtube) = target.ids();
    let response = Request::post(&format!("{server}/api/data/notes"))
        .header("Api-Key", api_key)
        .json(&CreateBody { client_id, episode_id, podcast_id, is_youtube, start, end, text })?
        .send()
        .await?;
    if response.ok() { Ok(response.json().await?) } else { Err(fail(response).await) }
}

pub async fn call_update_note(
    server: &str,
    api_key: &str,
    note_id: i32,
    start: Option<f64>,
    end: Option<f64>,
    text: &str,
) -> Result<Note, Error> {
    let response = Request::put(&format!("{server}/api/data/notes/{note_id}"))
        .header("Api-Key", api_key)
        .json(&serde_json::json!({ "start": start, "end": end, "text": text }))?
        .send()
        .await?;
    if response.ok() { Ok(response.json().await?) } else { Err(fail(response).await) }
}

pub async fn call_delete_note(server: &str, api_key: &str, note_id: i32) -> Result<(), Error> {
    let response = Request::delete(&format!("{server}/api/data/notes/{note_id}")).header("Api-Key", api_key).send().await?;
    // Already gone is as good as deleted.
    if response.ok() || response.status() == 404 { Ok(()) } else { Err(fail(response).await) }
}

/// The file name the server gave a download.
fn file_name(response: &Response) -> Option<String> {
    let header = response.headers().get("content-disposition")?;
    let name = header.split("filename=\"").nth(1)?.split('"').next()?;
    (!name.is_empty()).then(|| name.to_string())
}

async fn download(url: String, api_key: &str) -> Result<(Option<String>, Vec<u8>), Error> {
    let response = Request::get(&url).header("Api-Key", api_key).send().await?;
    if !response.ok() {
        return Err(fail(response).await);
    }
    Ok((file_name(&response), response.binary().await?))
}

/// All notes as a file; `format` is `markdown` or `json`.
pub async fn call_export_notes(server: &str, api_key: &str, format: &str) -> Result<(Option<String>, Vec<u8>), Error> {
    download(format!("{server}/api/data/notes/export?format={format}"), api_key).await
}

/// A highlight's audio as an MP3.
pub async fn call_highlight_audio(server: &str, api_key: &str, note_id: i32) -> Result<(Option<String>, Vec<u8>), Error> {
    download(format!("{server}/api/data/notes/audio/{note_id}"), api_key).await
}

/// Make a clip. With `snap` the server moves its ends to whole lines of the transcript.
pub async fn call_add_clip(server: &str, api_key: &str, client_id: &str, target: NoteTarget, start: f64, end: f64, snap: bool) -> Result<Note, Error> {
    let (episode_id, _, is_youtube) = target.ids();
    let body = serde_json::json!({
        "client_id": client_id, "episode_id": episode_id, "is_youtube": is_youtube,
        "start": start, "end": end, "clip": true, "snap": snap,
    });
    json(Request::post(&format!("{server}/api/data/notes")).header("Api-Key", api_key).json(&body)?).await
}

/// Change a clip, or make a highlight one.
pub async fn call_update_clip(server: &str, api_key: &str, note: &Note, start: f64, end: f64, title: &str) -> Result<Note, Error> {
    let body = serde_json::json!({ "start": start, "end": end, "text": note.text, "clip": true, "title": title });
    json(Request::put(&format!("{server}/api/data/notes/{}", note.note_id)).header("Api-Key", api_key).json(&body)?).await
}

async fn json<T: serde::de::DeserializeOwned>(request: Request) -> Result<T, Error> {
    let response = request.send().await?;
    if response.ok() { Ok(response.json().await?) } else { Err(fail(response).await) }
}

/// Give a clip a link lasting `days`, or for good.
pub async fn call_share_clip(server: &str, api_key: &str, note_id: i32, days: Option<i64>, allow_private: bool) -> Result<Note, Error> {
    let body = serde_json::json!({ "expires_days": days, "never_expires": days.is_none(), "allow_private": allow_private });
    json(Request::put(&format!("{server}/api/data/notes/share/{note_id}")).header("Api-Key", api_key).json(&body)?).await
}

pub async fn call_unshare_clip(server: &str, api_key: &str, note_id: i32) -> Result<Note, Error> {
    json(Request::delete(&format!("{server}/api/data/notes/share/{note_id}")).header("Api-Key", api_key).build()?).await
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct TranscriptLine {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// The transcript's lines between two times; empty without a transcript.
pub async fn call_get_lines(server: &str, api_key: &str, target: NoteTarget, from: f64, to: f64) -> Result<Vec<TranscriptLine>, Error> {
    #[derive(Deserialize)]
    struct Lines {
        lines: Vec<TranscriptLine>,
    }
    let url = format!("{server}/api/data/notes/lines?{}&from={from:.1}&to={to:.1}", item_query(target));
    Ok(json::<Lines>(Request::get(&url).header("Api-Key", api_key).build()?).await?.lines)
}

/// Which captions a clip's video can have.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Default)]
pub struct ClipCaptions {
    pub transcript: bool,
    pub uploaded: bool,
}

pub async fn call_clip_captions(server: &str, api_key: &str, note_id: i32) -> Result<ClipCaptions, Error> {
    json(Request::get(&format!("{server}/api/data/notes/captions/{note_id}")).header("Api-Key", api_key).build()?).await
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct VideoStatus {
    /// `ready`, `rendering` or `failed`.
    pub status: String,
    pub progress: u8,
}

/// Start making a clip's video, or see how far it is.
pub async fn call_make_video(server: &str, api_key: &str, note_id: i32, shape: &str, captions: &str) -> Result<VideoStatus, Error> {
    let body = serde_json::json!({ "shape": shape, "captions": captions });
    json(Request::post(&format!("{server}/api/data/notes/video/{note_id}")).header("Api-Key", api_key).json(&body)?).await
}

pub async fn call_get_video(server: &str, api_key: &str, note_id: i32, shape: &str, captions: &str) -> Result<(Option<String>, Vec<u8>), Error> {
    download(format!("{server}/api/data/notes/video/{note_id}?shape={shape}&captions={captions}"), api_key).await
}
