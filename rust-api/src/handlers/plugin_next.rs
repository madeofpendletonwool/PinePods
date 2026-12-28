//! What a plugin should play after an episode, by the rules every app goes by. It's a question:
//! nothing changes by asking.

use std::time::Duration;

use axum::{extract::State, http::HeaderMap, response::Json};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::error::{AppError, AppResult};
use crate::services::plugins::{self, Scope};
use crate::services::rate_limit::RateLimiter;
use crate::services::up_next::{Id, Place, Source, PASS_OVER};
use crate::AppState;

const MAX_PASSED_OVER: usize = 20;
/// Per plugin; a player asks once an episode.
static ASKED: RateLimiter<i32> = RateLimiter::new(60, Duration::from_secs(60));

#[derive(Clone, Copy, Debug, Serialize, Deserialize, ToSchema)]
pub struct EpisodeRef {
    pub episode_id: i32,
    /// `episode_id` is a video's.
    #[serde(default)]
    pub is_youtube: bool,
}

impl EpisodeRef {
    fn id(self) -> Id {
        (self.episode_id, self.is_youtube)
    }
}

impl From<Id> for EpisodeRef {
    fn from((episode_id, is_youtube): Id) -> Self {
        EpisodeRef { episode_id, is_youtube }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct NextRequest {
    /// The episode that ended or is being skipped, or the last answer if that couldn't be played.
    pub episode_id: i32,
    #[serde(default)]
    pub is_youtube: bool,
    /// The playlist it's being played from.
    pub playlist_id: Option<i32>,
    /// Whether the user asked for the next one, rather than this one having ended.
    #[serde(default)]
    pub skip: bool,
    /// The last answer's `anchor`.
    pub anchor: Option<EpisodeRef>,
    /// Episodes that couldn't be played and the one that came before them. At most 20.
    #[serde(default)]
    pub passed_over: Vec<EpisodeRef>,
}

#[derive(Debug, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum NextSource {
    /// The next one in the playlist.
    Playlist,
    /// The next one of a podcast that plays on by itself.
    Podcast,
    Queue,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct NextEpisode {
    pub episode_id: i32,
    pub is_youtube: bool,
    /// Send this when asking what follows it.
    pub playlist_id: Option<i32>,
    pub source: NextSource,
    /// Where in the queue the user is. Send it when asking what follows this episode.
    pub anchor: Option<EpisodeRef>,
}

#[utoipa::path(
    post,
    path = "/next",
    tag = "plugins",
    summary = "What plays after an episode",
    description = "The playlist it was started from, the next episode of a podcast that plays on, or the queue: \
                   the same answer the apps go by. `null` when nothing follows. Asking changes nothing.",
    request_body = NextRequest,
    security(("plugin_token" = [])),
    responses(
        (status = 200, description = "The episode, or null", body = Option<NextEpisode>),
        (status = 400, description = "Too many episodes passed over"),
        (status = 401, description = "Missing, unknown or revoked plugin token"),
        (status = 403, description = "The plugin doesn't have the queue scope, or plugins are turned off"),
        (status = 404, description = "The user has no such episode or playlist"),
        (status = 429, description = "Asked too often"),
    ),
)]
pub async fn plugin_next(State(state): State<AppState>, headers: HeaderMap, Json(request): Json<NextRequest>) -> AppResult<Json<Option<NextEpisode>>> {
    let caller = plugins::authorize(&state, &headers, Scope::Queue).await?;
    if !ASKED.allow(caller.plugin_id) {
        return Err(AppError::too_many_requests("Asked too often"));
    }
    if request.passed_over.len() > MAX_PASSED_OVER {
        return Err(AppError::bad_request(format!("At most {MAX_PASSED_OVER} episodes can be passed over")));
    }
    let (db, user_id) = (&state.db_pool, caller.user_id);
    let theirs = async |(id, is_youtube): Id| AppResult::Ok(id > 0 && db.episode_belongs_to_user(id, user_id, is_youtube).await?);
    let missing = || AppError::not_found("Episode or playlist not found");

    let current = (request.episode_id, request.is_youtube);
    let mut passed: Vec<Id> = request.passed_over.iter().map(|e| e.id()).collect();
    passed.sort_unstable();
    passed.dedup();
    for episode in std::iter::once(current).chain(passed.iter().copied()) {
        if !theirs(episode).await? {
            return Err(missing());
        }
    }
    if let Some(playlist) = request.playlist_id {
        if !db.playlist_belongs_to_user(playlist, user_id).await? {
            return Err(missing());
        }
    }

    let podcast_id = db.get_podcast_id_from_episode(current.0, user_id, current.1).await?.ok_or_else(missing)?;
    let mut place = Place::after(user_id, current, podcast_id, request.playlist_id, request.skip);
    // Only ever looked for in their own queue.
    place.anchor = request.anchor.map(EpisodeRef::id);
    place.passed.extend(passed);
    for _ in 0..PASS_OVER {
        let Some(next) = place.next(db).await? else { break };
        if !theirs(next.episode).await? {
            place.pass_over(db, &next).await;
            continue;
        }
        let anchor = match next.anchor {
            Some(a) if theirs(a).await? => Some(a.into()),
            _ => None,
        };
        let source = match next.source {
            Source::Playlist => NextSource::Playlist,
            Source::Podcast => NextSource::Podcast,
            Source::Queue => NextSource::Queue,
        };
        let (episode_id, is_youtube) = next.episode;
        return Ok(Json(Some(NextEpisode { episode_id, is_youtube, playlist_id: next.playlist_id, source, anchor })));
    }
    Ok(Json(None))
}
