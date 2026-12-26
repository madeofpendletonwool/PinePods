// Clips: highlights with a title. Making and editing them goes through the notes endpoints; here
// are their public links and their videos. Every call acts for the API key's user.

use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderValue, Method},
    response::{Json, Response},
};
use serde::{Deserialize, Serialize};

use crate::{
    database::listening_notes::ListeningNote,
    error::{AppError, AppResult},
    handlers::{
        listening_notes::{caller, media_filename},
        media_stream::serve_episode_file,
    },
    services::{
        clip_video::Shape,
        clips::{self, Asker, Captions, VideoStatus},
        note_text,
    },
    AppState,
};

/// Days a link lasts when nothing is said, like the links of whole episodes.
const DEFAULT_DAYS: i64 = 60;
const MAX_DAYS: i64 = 3650;

async fn own_clip(state: &AppState, user_id: i32, note_id: i32) -> AppResult<ListeningNote> {
    let note = state.db_pool.get_note(user_id, note_id).await?;
    note.filter(|n| n.title.is_some() && n.end.is_some()).ok_or_else(|| AppError::not_found("Clip not found"))
}

/// Serve a file made from a clip as a download, with ranges.
pub(super) async fn attachment(
    path: &std::path::Path,
    method: Method,
    headers: &HeaderMap,
    content_type: &'static str,
    filename: &str,
) -> AppResult<Response> {
    let mut response = serve_episode_file(&path.to_string_lossy(), method, headers).await?;
    let answer = response.headers_mut();
    answer.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    answer.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        answer.insert(header::CONTENT_DISPOSITION, value);
    }
    Ok(response)
}

/// Get a shared clip's audio and cover ready before the first visitor.
pub(super) fn prepare(state: &AppState, user_id: i32, clip: &ListeningNote) {
    let (state, clip) = (state.clone(), clip.clone());
    tokio::spawn(async move {
        if let Err(e) = clips::audio(&state.db_pool, user_id, &clip, Asker::Owner).await {
            tracing::warn!("The audio of shared clip {} isn't ready: {}", clip.note_id, e);
        }
        clips::cover(&state, &clip).await;
    });
}

#[derive(Deserialize, Default, utoipa::ToSchema)]
pub struct ShareClipRequest {
    /// Days until the link stops working, 1 to 3650 (default 60).
    pub expires_days: Option<i64>,
    /// Keep the link working until it's removed.
    #[serde(default)]
    pub never_expires: bool,
    /// Needed when the clip has `private_feed`: anyone with the link can hear it.
    #[serde(default)]
    pub allow_private: bool,
}

#[utoipa::path(
    put,
    path = "/notes/share/{note_id}",
    tag = "notes",
    summary = "Give a clip a public link",
    description = "Anyone with the link can open a page with the clip's title, artwork, podcast, episode and audio. Nothing else is shown: not whose it is, no note, no transcript. A clip that has a working link keeps it and only gets the new end date.",
    params(("note_id" = i32, Path)),
    request_body = ShareClipRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The clip with its link in `share`", body = ListeningNote),
        (status = 400, description = "Bad number of days, or too many links"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "The podcast's feed is private and `allow_private` isn't set"),
        (status = 404, description = "No such clip, or its episode is no longer in the library"),
    ),
)]
pub async fn share_clip(
    State(state): State<AppState>,
    Path(note_id): Path<i32>,
    headers: HeaderMap,
    Json(request): Json<ShareClipRequest>,
) -> Result<Json<ListeningNote>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let clip = own_clip(&state, user_id, note_id).await?;
    if !clip.available {
        return Err(AppError::not_found("The episode is no longer in your library"));
    }
    if clip.private_feed && !request.allow_private {
        return Err(AppError::forbidden("This podcast's feed is private. Confirm that anyone with the link may hear the clip."));
    }
    let days = request.expires_days.unwrap_or(DEFAULT_DAYS);
    if !(1..=MAX_DAYS).contains(&days) {
        return Err(AppError::bad_request(format!("Days must be 1 to {MAX_DAYS}")));
    }
    let expires = (!request.never_expires).then(|| (chrono::Utc::now() + chrono::Duration::days(days)).naive_utc());
    let key = match clip.share.as_ref().filter(|s| s.is_live()) {
        Some(share) => share.key.clone(),
        None if state.db_pool.count_clip_links(user_id).await? >= clips::MAX_LINKS => {
            return Err(AppError::bad_request(format!("You can have at most {} clip links. Remove some first.", clips::MAX_LINKS)));
        }
        None => uuid::Uuid::new_v4().simple().to_string(),
    };
    state.db_pool.set_clip_share(user_id, note_id, Some((&key, expires))).await?;
    let shared = own_clip(&state, user_id, note_id).await?;
    prepare(&state, user_id, &shared);
    Ok(Json(shared))
}

#[utoipa::path(
    delete,
    path = "/notes/share/{note_id}",
    tag = "notes",
    summary = "Remove a clip's public link",
    description = "The link stops working at once and never comes back: sharing the clip again makes a new one.",
    params(("note_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The clip without a link", body = ListeningNote),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such clip"),
    ),
)]
pub async fn unshare_clip(
    State(state): State<AppState>,
    Path(note_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<ListeningNote>, AppError> {
    let user_id = caller(&state, &headers).await?;
    own_clip(&state, user_id, note_id).await?;
    state.db_pool.set_clip_share(user_id, note_id, None).await?;
    own_clip(&state, user_id, note_id).await.map(Json)
}

/// How long the editor's lines wait for a transcript that hasn't been fetched yet.
const LINES_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// The longest stretch of transcript given for an editor.
const MAX_LINES_SECONDS: f64 = 3600.0;

#[derive(Deserialize, utoipa::IntoParams)]
pub struct LinesQuery {
    pub episode_id: i32,
    #[serde(default)]
    pub is_youtube: bool,
    /// Seconds into the episode.
    pub from: f64,
    /// At most an hour after `from`.
    pub to: f64,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct TranscriptLines {
    pub lines: Vec<TranscriptLine>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct TranscriptLine {
    /// Seconds into the episode.
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[utoipa::path(
    get,
    path = "/notes/lines",
    tag = "notes",
    summary = "The transcript's lines around a clip",
    description = "For choosing where a clip starts and ends. Empty without a transcript with times. A transcript the user uploaded counts, somebody else's doesn't.",
    params(LinesQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = TranscriptLines),
        (status = 400, description = "Bad times"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "The episode isn't in the user's library"),
    ),
)]
pub async fn clip_lines(
    State(state): State<AppState>,
    Query(query): Query<LinesQuery>,
    headers: HeaderMap,
) -> Result<Json<TranscriptLines>, AppError> {
    let user_id = caller(&state, &headers).await?;
    crate::handlers::require_episode_owner(&state, user_id, query.episode_id, query.is_youtube).await?;
    if !(query.from.is_finite() && query.to.is_finite() && query.from <= query.to && query.to - query.from <= MAX_LINES_SECONDS) {
        return Err(AppError::bad_request("Bad times"));
    }
    if !query.is_youtube {
        clips::have_transcript(&state.db_pool, query.episode_id, LINES_WAIT).await;
    }
    let segments = state.db_pool.transcript_segments(Some(user_id), query.episode_id, query.is_youtube).await?;
    let lines = segments.map(|s| note_text::within(&note_text::lines(&s), query.from, query.to)).unwrap_or_default();
    let line = |l: note_text::Line| TranscriptLine { start: l.start + query.from, end: l.end.unwrap_or(l.start) + query.from, text: l.text };
    Ok(Json(TranscriptLines { lines: lines.into_iter().map(line).collect() }))
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct ClipCaptions {
    /// The podcast's own or the server's transcript has words with times during the clip.
    pub transcript: bool,
    /// So does the transcript the user uploaded, which is only used when asked for.
    pub uploaded: bool,
}

#[utoipa::path(
    get,
    path = "/notes/captions/{note_id}",
    tag = "notes",
    summary = "Which captions a clip's video can have",
    params(("note_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = ClipCaptions),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such clip"),
    ),
)]
pub async fn clip_captions(
    State(state): State<AppState>,
    Path(note_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<ClipCaptions>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let clip = own_clip(&state, user_id, note_id).await?;
    Ok(Json(ClipCaptions {
        transcript: !clips::caption_lines(&state.db_pool, user_id, &clip, Captions::Transcript).await?.is_empty(),
        uploaded: !clips::caption_lines(&state.db_pool, user_id, &clip, Captions::Uploaded).await?.is_empty(),
    }))
}

#[derive(Deserialize, Default, utoipa::ToSchema, utoipa::IntoParams)]
#[serde(default)]
pub struct ClipVideoRequest {
    /// `square` (default) or `vertical`.
    #[param(inline)]
    pub shape: Shape,
    /// `transcript` (default), `uploaded` or `none`.
    #[param(inline)]
    pub captions: Captions,
}

#[utoipa::path(
    post,
    path = "/notes/video/{note_id}",
    tag = "notes",
    summary = "Make a video of a clip",
    description = "Starts making the video and returns at once. Send the same request again to see how far it is; once it's `ready`, get it with GET. After `failed`, the next request starts over. One video per user is made at a time, of clips up to 3 minutes.",
    params(("note_id" = i32, Path)),
    request_body = ClipVideoRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = VideoStatus),
        (status = 400, description = "The clip is too long"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such clip"),
        (status = 429, description = "Another video is being made, or too many were"),
    ),
)]
pub async fn make_clip_video(
    State(state): State<AppState>,
    Path(note_id): Path<i32>,
    headers: HeaderMap,
    Json(request): Json<ClipVideoRequest>,
) -> Result<Json<VideoStatus>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let clip = own_clip(&state, user_id, note_id).await?;
    clips::video(&state, user_id, &clip, request.shape, request.captions).await.map(Json)
}

#[utoipa::path(
    get,
    path = "/notes/video/{note_id}",
    tag = "notes",
    summary = "Download a clip's video",
    description = "An MP4 made earlier with POST. Videos are kept for about a week.",
    params(("note_id" = i32, Path), ClipVideoRequest),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The video", content_type = "video/mp4"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such clip, or the video isn't made yet"),
    ),
)]
pub async fn get_clip_video(
    State(state): State<AppState>,
    Path(note_id): Path<i32>,
    Query(request): Query<ClipVideoRequest>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let user_id = caller(&state, &headers).await?;
    let clip = own_clip(&state, user_id, note_id).await?;
    let path = clips::ready_video(&state.db_pool, user_id, &clip, request.shape, request.captions)
        .await?
        .ok_or_else(|| AppError::not_found("The video isn't ready"))?;
    attachment(&path, Method::GET, &headers, "video/mp4", &media_filename(&clip, "mp4")).await
}
