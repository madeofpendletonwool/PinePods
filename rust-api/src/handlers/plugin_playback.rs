//! Playing an episode through a plugin: where its audio is, where to start and what to skip, and
//! saving how far the user got.
//!
//! A plugin's speakers get the feed's own address when anyone may have it. Everything else goes
//! through this server on a link with a random key of its own, which opens that one episode for
//! that one plugin until it expires. Links live in Valkey or in memory, only as a hash; after a
//! restart without Valkey the plugin asks again.

use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Json, Response},
};
use futures::StreamExt;
use serde::{Deserialize, Serialize};

use super::cast::MediaQuery;
use super::media_stream::serve_item;
use super::progress::{age_secs, record_updates, ProgressRequest, ProgressResponse, ProgressUpdate};
use crate::database::ListenClient;
use crate::error::{AppError, AppResult};
use crate::services::cast::{driver::hash_key, source};
use crate::services::plugins::{self, PluginCaller, Scope};
use crate::AppState;

/// Links a plugin can have at once; one more replaces its oldest.
const MAX_LINKS: i64 = 50;
/// A link lasts three times the episode, for pauses and slow listening, within these.
const MIN_LINK_SECS: u64 = 12 * 3600;
const MAX_LINK_SECS: u64 = 48 * 3600;
/// Updates a plugin can send in one request.
const MAX_UPDATES: usize = 100;
/// A plugin's starts of one episode within this are one play.
const ONE_PLAY_SECS: u64 = 12 * 3600;
/// A start reported later than this doesn't touch the queue any more.
const LATE_START_SECS: i64 = 10 * 60;

#[derive(Deserialize, utoipa::ToSchema)]
pub struct PlaybackRequest {
    pub episode_id: i32,
    #[serde(default)]
    pub is_youtube: bool,
    /// The player can show video. Otherwise it gets a video's sound where possible.
    #[serde(default)]
    pub video: bool,
    /// Always give a link through this server, for a player without internet access.
    #[serde(default)]
    pub via_server: bool,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct PlaybackResponse {
    /// The feed's own address, for an episode anyone can fetch, unless `via_server` was asked for. Either this or `path` is set.
    pub url: Option<String>,
    /// A link through this server: append it to the address the plugin uses for PinePods. Anyone
    /// who has it can play the episode, so it's as secret as the episode.
    pub path: Option<String>,
    /// When `path` stops working, in unix seconds.
    pub expires_at: Option<i64>,
    pub content_type: String,
    pub title: String,
    pub podcast: String,
    /// An address, or a path on this server when it starts with `/`. `null` for private feeds.
    pub artwork: Option<String>,
    /// Seconds; 0 when it isn't known.
    pub duration: f64,
    /// Where to start, in seconds: where the user left off, past the start they skip.
    pub resume: f64,
    /// Seconds the user skips at the start of this podcast.
    pub start_skip: f64,
    /// Seconds the user skips at the end: the episode is finished this long before its end.
    pub end_skip: f64,
    pub speed: f64,
    /// Parts to jump over, in order.
    pub skips: Vec<source::Skip>,
    /// The length in seconds of the copy the `ad` skips were timed on, when the copy being played
    /// may be another one. Skip ads only if the player's length is about the same.
    pub ads_from_length: Option<f64>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct PlaybackError {
    /// `not_found`, `not_downloaded` or `unplayable`.
    pub error: String,
    pub message: String,
    pub status_code: u16,
}

/// The same codes a speaker's `play_episode` is refused with.
fn refused(code: &str) -> Response {
    let (status, message) = match code {
        "not_found" => (StatusCode::NOT_FOUND, "The user has no such episode"),
        "not_downloaded" => (StatusCode::CONFLICT, "YouTube videos have to be downloaded to the server first"),
        _ => (StatusCode::UNPROCESSABLE_ENTITY, "There's nothing to play for this episode"),
    };
    let body = PlaybackError { error: code.into(), message: message.into(), status_code: status.as_u16() };
    (status, Json(body)).into_response()
}

#[derive(Serialize, Deserialize)]
struct Link {
    key_hash: String,
    user_id: i32,
    episode_id: i32,
    is_youtube: bool,
    /// Only the sound of a video.
    sound_only: bool,
}

fn link_key(plugin_id: i32, slot: i64) -> String {
    format!("plugin_link:{plugin_id}:{slot}")
}

fn link_secs(duration: f64) -> u64 {
    ((duration * 3.0) as u64).clamp(MIN_LINK_SECS, MAX_LINK_SECS)
}

/// The link a media path names: which plugin's, and which of its places.
fn parse_name(name: &str) -> Option<(i32, i64)> {
    let (plugin_id, slot) = name.split('.').next()?.split_once('-')?;
    Some((plugin_id.parse().ok()?, slot.parse().ok().filter(|s| (0..MAX_LINKS).contains(s))?))
}

/// A link to the episode: its path, and when it ends.
async fn create_link(state: &AppState, caller: &PluginCaller, item: &source::Item) -> AppResult<Result<(String, i64), &'static str>> {
    let redis = &state.redis_client;
    // Links take turns in a fixed number of places, so there are never more.
    let turns = format!("plugin_links:{}", caller.plugin_id);
    let slot = redis.incr(&turns).await?.rem_euclid(MAX_LINKS);
    redis.expire(&turns, MAX_LINK_SECS).await?;
    let name = match item.link_name(format!("{}-{slot}", caller.plugin_id)) {
        Ok(name) => name,
        Err(code) => return Ok(Err(code)),
    };
    let key = hex::encode(rand::random::<[u8; 32]>());
    let link = Link {
        key_hash: hash_key(&key),
        user_id: caller.user_id,
        episode_id: item.episode_id,
        is_youtube: item.is_youtube,
        sound_only: item.sound_only,
    };
    let secs = link_secs(item.duration);
    redis.set_ex(&link_key(caller.plugin_id, slot), serde_json::to_string(&link)?, secs).await?;
    Ok(Ok((format!("/api/plugin/v1/media/{name}?token={key}"), chrono::Utc::now().timestamp() + secs as i64)))
}

#[utoipa::path(
    post,
    path = "/playback",
    tag = "plugins",
    summary = "Play an episode",
    description = "Where a player gets the episode, where to start and what to skip. Needs the `playback` scope.",
    request_body = PlaybackRequest,
    security(("plugin_token" = [])),
    responses(
        (status = 200, description = "What to play", body = PlaybackResponse),
        (status = 401, description = "Invalid or missing plugin token"),
        (status = 403, description = "The token doesn't have the scope"),
        (status = 404, description = "`not_found`: the user has no such episode", body = PlaybackError),
        (status = 409, description = "`not_downloaded`: a YouTube video that isn't on the server", body = PlaybackError),
        (status = 422, description = "`unplayable`: there's nothing a player could fetch", body = PlaybackError),
    ),
)]
pub async fn plugin_playback(State(state): State<AppState>, headers: HeaderMap, Json(request): Json<PlaybackRequest>) -> AppResult<Response> {
    let caller = plugins::authorize(&state, &headers, Scope::Playback).await?;
    let item = match source::resolve(&state, caller.user_id, request.episode_id, request.is_youtube, request.video).await? {
        Ok(item) => item,
        Err(code) => return Ok(refused(code)),
    };
    let url = item.own_address().filter(|_| !request.via_server).map(str::to_string);
    let (path, expires_at) = match url {
        Some(_) => (None, None),
        None => match create_link(&state, &caller, &item).await? {
            Ok((path, expires_at)) => (Some(path), Some(expires_at)),
            Err(code) => return Ok(refused(code)),
        },
    };
    let playback = PlaybackResponse {
        url,
        path,
        expires_at,
        content_type: item.content_type.into(),
        artwork: item.art_for_device(Some("")),
        title: item.title,
        podcast: item.podcast,
        duration: item.duration,
        resume: item.resume,
        start_skip: item.start_skip,
        end_skip: item.end_skip,
        speed: item.speed,
        skips: item.skips,
        ads_from_length: item.ads_from_length,
    };
    Ok(Json(playback).into_response())
}

#[utoipa::path(
    get,
    path = "/media/{name}",
    tag = "plugins",
    summary = "Fetch an episode from a playback link",
    description = "For the player itself. The key opens the one episode the link was made for, while the plugin may still use this server.",
    params(
        ("name" = String, Path, description = "The link's name, with a file ending for players that go by it"),
        ("token" = String, Query, description = "The link's key"),
    ),
    responses(
        (status = 200, description = "The audio or video"),
        (status = 206, description = "The requested part of it"),
        (status = 404, description = "The link isn't valid (any more)"),
    ),
)]
pub async fn plugin_media(State(state): State<AppState>, Path(name): Path<String>, Query(q): Query<MediaQuery>, method: Method, headers: HeaderMap) -> AppResult<Response> {
    let gone = || AppError::not_found("This link isn't valid any more");
    let (plugin_id, slot) = parse_name(&name).filter(|_| q.token.len() == 64).ok_or_else(gone)?;
    let stored = state.redis_client.get::<String>(&link_key(plugin_id, slot)).await?.ok_or_else(gone)?;
    let link: Link = serde_json::from_str(&stored)?;
    if link.key_hash != hash_key(&q.token) || !plugins::is_active_for(&state, plugin_id, link.user_id).await? {
        return Err(gone());
    }
    let item = source::resolve(&state, link.user_id, link.episode_id, link.is_youtube, !link.sound_only).await?.map_err(|_| gone())?;
    let head = method == Method::HEAD;
    let response = serve_item(&item, link.sound_only, method, &headers).await?;
    if head {
        return Ok(response);
    }
    // A long episode stops when the plugin is revoked, not when it ends.
    let caller = PluginCaller { plugin_id, user_id: link.user_id, name: String::new() };
    // Watched for on its own: a body isn't polled while its player doesn't read.
    let (mut watched, revoked) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        tokio::select! {
            _ = plugins::until_revoked(&state, &caller) => {}
            _ = watched.closed() => {}
        }
    });
    Ok(response.map(|body| Body::from_stream(body.into_data_stream().take_until(revoked))))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct PluginProgressRequest {
    /// The plugin's clock when it sent this, in unix milliseconds. Only its difference from each
    /// update's `at` is used.
    #[serde(default)]
    pub sent_at: Option<i64>,
    /// `music_assistant` or `speaker`, for the user's statistics.
    #[serde(default)]
    pub client: Option<String>,
    pub updates: Vec<PluginProgressUpdate>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct PluginProgressUpdate {
    #[serde(flatten)]
    pub progress: ProgressUpdate,
    /// The episode was started: count the play and put the episode at the top of the queue.
    #[serde(default)]
    pub started: bool,
    /// The playlist it was started from; the queue is left alone.
    #[serde(default)]
    pub playlist_id: Option<i32>,
    /// It was started because it came next, not picked by the user; the queue is left alone.
    #[serde(default)]
    pub from_next: bool,
}

impl PluginProgressUpdate {
    /// What a cast device does when an episode starts.
    async fn start(&self, state: &AppState, caller: &PluginCaller, age: i64) -> AppResult<()> {
        let (db, redis, user_id) = (&state.db_pool, &state.redis_client, caller.user_id);
        let (id, is_youtube) = (self.progress.episode_id, self.progress.is_youtube);
        if id <= 0 || !db.episode_belongs_to_user(id, user_id, is_youtube).await? {
            return Ok(());
        }
        let counted = format!("plugin_started:{}:{}:{id}", caller.plugin_id, if is_youtube { "video" } else { "episode" });
        if redis.set_nx_ex(&counted, 1, ONE_PLAY_SECS).await? {
            if let Err(e) = db.increment_played(user_id).await {
                let _ = redis.delete(&counted).await;
                return Err(e);
            }
        }
        if self.playlist_id.is_none() && !self.from_next && age <= LATE_START_SECS {
            let podcast_id = db.get_podcast_id_from_episode(id, user_id, is_youtube).await?.unwrap_or(0);
            db.queue_started_episode(id, podcast_id, user_id, is_youtube).await?;
        }
        Ok(())
    }
}

#[utoipa::path(
    post,
    path = "/progress",
    tag = "plugins",
    summary = "Save how far the user got",
    description = "Works like `POST /api/data/progress`, for the token's user: the newest observation of an episode wins. With `started`, also what starting an episode does: a play is counted, once in 12 hours per episode, and the episode goes to the top of the queue. Needs the `progress` scope.",
    request_body = PluginProgressRequest,
    security(("plugin_token" = [])),
    responses(
        (status = 200, description = "The stored state of each episode after its update", body = ProgressResponse),
        (status = 400, description = "No updates, or more than 100"),
        (status = 401, description = "Invalid or missing plugin token"),
        (status = 403, description = "The token doesn't have the scope"),
        (status = 404, description = "The user has none of these episodes, or not one of the playlists"),
    ),
)]
pub async fn plugin_progress(State(state): State<AppState>, headers: HeaderMap, Json(request): Json<PluginProgressRequest>) -> AppResult<Json<ProgressResponse>> {
    let caller = plugins::authorize(&state, &headers, Scope::Progress).await?;
    let missing = || AppError::not_found("The user has no such episode or playlist");
    if request.updates.is_empty() || request.updates.len() > MAX_UPDATES {
        return Err(AppError::bad_request(format!("Send 1 to {MAX_UPDATES} updates")));
    }
    for playlist in request.updates.iter().filter_map(|u| u.playlist_id) {
        if !state.db_pool.playlist_belongs_to_user(playlist, caller.user_id).await? {
            return Err(missing());
        }
    }
    // Never one of the apps.
    let client = match request.client.as_deref() {
        Some("music_assistant") => ListenClient::MusicAssistant,
        Some("speaker") => ListenClient::Speaker,
        _ => ListenClient::Unknown,
    };
    // Starts come first: one that also finished leaves the queue again below.
    let mut starts: Vec<_> = request.updates.iter().filter(|u| u.started).map(|u| (age_secs(request.sent_at, u.progress.at), u)).collect();
    starts.sort_by_key(|(age, _)| std::cmp::Reverse(*age));
    for (age, update) in starts {
        update.start(&state, &caller, age).await?;
    }
    let updates = request.updates.into_iter().map(|u| u.progress).collect();
    let progress = ProgressRequest { sent_at: request.sent_at, client: None, updates };
    let results = record_updates(&state, caller.user_id, client, &progress).await?;
    if results.iter().all(|r| !r.found) {
        return Err(missing());
    }
    Ok(Json(ProgressResponse { results }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_outlast_the_episode_but_not_for_long() {
        assert_eq!(link_secs(0.0), MIN_LINK_SECS);
        assert_eq!(link_secs(3600.0), MIN_LINK_SECS);
        assert_eq!(link_secs(6.0 * 3600.0), 18 * 3600);
        assert_eq!(link_secs(1e12), MAX_LINK_SECS);
        assert_eq!(link_secs(f64::NAN), MIN_LINK_SECS);
    }

    #[test]
    fn only_a_links_own_name_is_read() {
        assert_eq!(parse_name("12-3.mp3"), Some((12, 3)));
        for junk in ["", "x", "12", "12-", "-3", "12-50.mp3", "12--1.mp3", "99999999999-1.mp3", "12-3:x.mp3"] {
            assert_eq!(parse_name(junk), None, "{junk}");
        }
    }

    #[test]
    fn the_status_follows_the_code() {
        for (code, status) in [("not_found", 404), ("not_downloaded", 409), ("unplayable", 422)] {
            assert_eq!(refused(code).status().as_u16(), status);
        }
    }
}
