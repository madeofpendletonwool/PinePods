// Listening notes: a user's private marks, highlights and notes on episodes, videos and podcasts.
// Every call acts for the user the API key belongs to; nobody else's notes are reachable.

use std::collections::HashMap;

use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Json, Response},
};
use serde::{Deserialize, Serialize};

use crate::{
    database::listening_notes::{ListeningNote, NewNote, NoteFilter, NoteItem, CLIP_TITLE_MAX_CHARS, NOTES_MAX_PAGE, NOTE_MAX_CHARS},
    error::{AppError, AppResult},
    handlers::{extract_api_key, require_valid_api_key},
    services::{clips, highlight_audio, note_text},
    AppState,
};

/// Times beyond this (a week) are mistakes.
const MAX_TIME: f64 = 7.0 * 24.0 * 3600.0;

pub(super) async fn caller(state: &AppState, headers: &HeaderMap) -> AppResult<i32> {
    let api_key = extract_api_key(headers)?;
    require_valid_api_key(state, &api_key).await?;
    state.db_pool.get_user_id_from_api_key(&api_key).await
}

#[derive(Deserialize, Default, utoipa::IntoParams)]
pub struct NotesQuery {
    /// Only this episode's notes (a video's with `is_youtube`).
    pub episode_id: Option<i32>,
    #[serde(default)]
    pub is_youtube: bool,
    /// Only notes on this podcast and its episodes.
    pub podcast_id: Option<i32>,
    /// Only notes on whole podcasts, not on episodes.
    #[serde(default)]
    pub podcasts_only: bool,
    /// Only clips (highlights with a title), the newest first.
    #[serde(default)]
    pub clips: bool,
    /// Only clips with a working link, the newest first.
    #[serde(default)]
    pub shared: bool,
    /// Only notes with this in their text, the episode's title or the podcast's name.
    pub search: Option<String>,
    /// Include the words of the transcript around each note, where there is one.
    #[serde(default)]
    pub transcript: bool,
    /// Page size, at most 500 (default 100).
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

impl NotesQuery {
    fn filter(&self) -> NoteFilter {
        NoteFilter {
            item: match (self.episode_id, self.is_youtube) {
                (Some(_), true) => Some(NoteItem::Video),
                (Some(_), false) => Some(NoteItem::Episode),
                (None, _) => self.podcasts_only.then_some(NoteItem::Podcast),
            },
            item_id: self.episode_id,
            podcast_id: self.podcast_id,
            search: self.search.clone(),
            clips: self.clips,
            shared: self.shared,
        }
    }
}

/// Fill in `transcript` from the stored transcripts of the notes' episodes.
async fn add_transcripts(state: &AppState, user_id: i32, notes: &mut [ListeningNote]) -> AppResult<()> {
    let mut loaded: HashMap<(i32, bool), Vec<note_text::Line>> = HashMap::new();
    let mut previous = None;
    for note in notes {
        let (Some(id), Some(start), true) = (note.episode_id, note.start, note.available) else { continue };
        let key = (id, note.item == NoteItem::Video);
        // Notes come grouped by episode, so one transcript is held at a time.
        if previous != Some(key) {
            loaded.clear();
            previous = Some(key);
        }
        if let std::collections::hash_map::Entry::Vacant(slot) = loaded.entry(key) {
            let segments = state.db_pool.transcript_segments(Some(user_id), key.0, key.1).await?;
            slot.insert(segments.map(|s| note_text::lines(&s)).unwrap_or_default());
        }
        note.transcript = note_text::excerpt(&loaded[&key], start, note.end);
    }
    Ok(())
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct NotesResponse {
    pub notes: Vec<ListeningNote>,
    /// How many match in all.
    pub total: i64,
    /// True: this server can make clips. Older ones leave it out.
    pub clips: bool,
}

#[utoipa::path(
    get,
    path = "/notes",
    tag = "notes",
    summary = "List listening notes",
    description = "The user's marks (`start` only), highlights (`start` and `end`) and notes on whole episodes or podcasts (neither). Each episode's notes come together, by time; the episode with the newest note is first.",
    params(NotesQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = NotesResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn list_notes(
    State(state): State<AppState>,
    Query(query): Query<NotesQuery>,
    headers: HeaderMap,
) -> Result<Json<NotesResponse>, AppError> {
    let user_id = caller(&state, &headers).await?;
    state.db_pool.relink_notes(user_id).await?;
    let limit = query.limit.unwrap_or(100).clamp(1, NOTES_MAX_PAGE);
    let (mut notes, total) = state.db_pool.list_notes(user_id, &query.filter(), limit, query.offset.unwrap_or(0)).await?;
    if query.transcript {
        add_transcripts(&state, user_id, &mut notes).await?;
    }
    Ok(Json(NotesResponse { notes, total, clips: true }))
}

fn checked_times(start: Option<f64>, end: Option<f64>) -> AppResult<()> {
    let valid = |t: f64| t.is_finite() && (0.0..=MAX_TIME).contains(&t);
    match (start, end) {
        (None, Some(_)) => Err(AppError::bad_request("A highlight needs a start")),
        (Some(s), _) if !valid(s) => Err(AppError::bad_request("Bad start time")),
        (Some(s), Some(e)) if !valid(e) || e <= s => Err(AppError::bad_request("A highlight must end after it starts")),
        _ => Ok(()),
    }
}

/// A clip needs an end and a length that can be cut.
fn checked_clip(start: Option<f64>, end: Option<f64>) -> AppResult<()> {
    match (start, end) {
        (Some(s), Some(e)) if e - s > clips::MAX_SECONDS => {
            Err(AppError::bad_request(format!("A clip can be at most {} minutes", clips::MAX_SECONDS as i64 / 60)))
        }
        // Times are typed and rounded, so allow a hair under.
        (Some(s), Some(e)) if e - s >= clips::MIN_SECONDS - 0.001 => Ok(()),
        (Some(_), Some(_)) => Err(AppError::bad_request("A clip must be at least a second long")),
        _ => Err(AppError::bad_request("A clip needs a start and an end")),
    }
}

/// How long a new clip waits for a transcript that hasn't been fetched yet.
const SNAP_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// One line without control characters. Empty means the episode's title.
fn checked_title(title: Option<&str>) -> AppResult<String> {
    let title: String = title.unwrap_or_default().chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.chars().count() > CLIP_TITLE_MAX_CHARS {
        return Err(AppError::bad_request(format!("Titles can be at most {CLIP_TITLE_MAX_CHARS} characters")));
    }
    Ok(title)
}

fn checked_text(text: Option<&str>, start: Option<f64>) -> AppResult<String> {
    // PostgreSQL text can't hold NUL.
    let text = text.unwrap_or_default().replace('\0', "").trim().to_string();
    if text.chars().count() > NOTE_MAX_CHARS {
        return Err(AppError::bad_request(format!("Notes can be at most {NOTE_MAX_CHARS} characters")));
    }
    if text.is_empty() && start.is_none() {
        return Err(AppError::bad_request("A note on a whole episode or podcast needs text"));
    }
    Ok(text)
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct CreateNoteRequest {
    /// Chosen by the app (a UUID, say). Sending the same one again returns the note already
    /// stored instead of adding another, so a request whose answer was lost can be repeated.
    pub client_id: Option<String>,
    /// The episode, or video with `is_youtube`. Leave out for a note on a podcast.
    pub episode_id: Option<i32>,
    #[serde(default)]
    pub is_youtube: bool,
    /// The podcast, for a note on a podcast as a whole.
    pub podcast_id: Option<i32>,
    /// Seconds into the episode; leave out for a note on the whole episode.
    pub start: Option<f64>,
    /// Where a highlight ends; leave out to mark a moment.
    pub end: Option<f64>,
    pub text: Option<String>,
    /// Make it a clip: a highlight with a title that can be shared.
    #[serde(default)]
    pub clip: bool,
    /// The clip's title; the episode's when left out.
    pub title: Option<String>,
    /// Move the clip's start and end a few seconds to whole lines of the transcript, where there
    /// is one with times.
    #[serde(default)]
    pub snap: bool,
    /// When it was made (unix seconds), for notes sent later. Now if left out.
    pub created_at: Option<i64>,
}

#[utoipa::path(
    post,
    path = "/notes",
    tag = "notes",
    summary = "Add a mark, highlight or note",
    request_body = CreateNoteRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The note, new or already stored under `client_id`", body = ListeningNote),
        (status = 400, description = "Bad times, text or client id"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "The episode or podcast isn't in the user's library"),
    ),
)]
pub async fn create_note(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateNoteRequest>,
) -> Result<Json<ListeningNote>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let (item, item_id) = match (request.episode_id, request.podcast_id) {
        (Some(id), _) => (if request.is_youtube { NoteItem::Video } else { NoteItem::Episode }, id),
        (None, Some(id)) => (NoteItem::Podcast, id),
        (None, None) => return Err(AppError::bad_request("episode_id or podcast_id is required")),
    };
    if item == NoteItem::Podcast && (request.start.is_some() || request.end.is_some()) {
        return Err(AppError::bad_request("A note on a podcast has no time"));
    }
    checked_times(request.start, request.end)?;
    let (mut start, mut end) = (request.start, request.end);
    let clip_title = if request.clip {
        checked_clip(start, end)?;
        if let (true, Some(s), Some(e)) = (request.snap, start, end) {
            if item == NoteItem::Episode {
                clips::have_transcript(&state.db_pool, item_id, SNAP_WAIT).await;
            }
            let segments = state.db_pool.transcript_segments(Some(user_id), item_id, item == NoteItem::Video).await?;
            let (s, e) = segments.map(|json| note_text::snap(&note_text::lines(&json), s, e)).unwrap_or((s, e));
            if e - s <= clips::MAX_SECONDS {
                (start, end) = (Some(s), Some(e));
            }
        }
        Some(checked_title(request.title.as_deref())?)
    } else {
        None
    };
    let client_id = request.client_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    if client_id.is_empty() || client_id.len() > 64 || !client_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(AppError::bad_request("client_id must be 1 to 64 letters, digits, - or _"));
    }
    let now = chrono::Utc::now();
    let note = NewNote {
        client_id,
        item,
        item_id,
        start,
        end,
        clip_title,
        text: checked_text(request.text.as_deref(), request.start)?,
        created_at: request
            .created_at
            .filter(|t| *t > 0)
            .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
            .unwrap_or(now)
            .min(now)
            .naive_utc(),
    };
    let stored = state.db_pool.add_note(user_id, &note).await?;
    stored.map(Json).ok_or_else(|| AppError::not_found("Episode or podcast not found"))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdateNoteRequest {
    /// Replaces the start; leave out to put the note on the whole episode.
    pub start: Option<f64>,
    /// Replaces the end; leave out to turn a highlight into a mark.
    pub end: Option<f64>,
    /// Replaces the text; leave out to remove it.
    pub text: Option<String>,
    /// Turn a highlight into a clip, or a clip back into a highlight, which ends its link. Left
    /// out, a clip stays one as long as it has an end.
    pub clip: Option<bool>,
    /// Replaces a clip's title; an empty one becomes the episode's. Left out, it stays.
    pub title: Option<String>,
}

#[utoipa::path(
    put,
    path = "/notes/{note_id}",
    tag = "notes",
    summary = "Change a note's times and text",
    params(("note_id" = i32, Path)),
    request_body = UpdateNoteRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = ListeningNote),
        (status = 400, description = "Bad times or text"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such note"),
    ),
)]
pub async fn update_note(
    State(state): State<AppState>,
    Path(note_id): Path<i32>,
    headers: HeaderMap,
    Json(request): Json<UpdateNoteRequest>,
) -> Result<Json<ListeningNote>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let missing = || AppError::not_found("Note not found");
    let note = state.db_pool.get_note(user_id, note_id).await?.ok_or_else(missing)?;
    if note.item == NoteItem::Podcast && (request.start.is_some() || request.end.is_some()) {
        return Err(AppError::bad_request("A note on a podcast has no time"));
    }
    checked_times(request.start, request.end)?;
    let text = checked_text(request.text.as_deref(), request.start)?;
    let is_clip = match request.clip {
        Some(clip) => clip,
        None => note.title.is_some() && request.end.is_some(),
    };
    let title = if is_clip {
        checked_clip(request.start, request.end)?;
        Some(match &request.title {
            Some(title) => checked_title(Some(title))?,
            None => note.title.clone().unwrap_or_default(),
        })
    } else {
        None
    };
    state.db_pool.update_note(user_id, note_id, request.start, request.end, &text).await?;
    if title.is_some() || note.title.is_some() {
        state.db_pool.set_clip_title(user_id, note_id, title.as_deref()).await?;
    }
    let changed = state.db_pool.get_note(user_id, note_id).await?.ok_or_else(missing)?;
    if note.title.is_some() && (changed.title.is_none() || (changed.start, changed.end) != (note.start, note.end)) {
        clips::forget(&note).await;
        if changed.share.is_some() {
            super::clips::prepare(&state, user_id, &changed);
        }
    } else if note.title.is_some() && changed.title != note.title {
        clips::renamed(&changed).await;
    }
    Ok(Json(changed))
}

#[utoipa::path(
    delete,
    path = "/notes/{note_id}",
    tag = "notes",
    summary = "Delete a note",
    params(("note_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such note"),
    ),
)]
pub async fn delete_note(
    State(state): State<AppState>,
    Path(note_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let missing = || AppError::not_found("Note not found");
    let note = state.db_pool.get_note(user_id, note_id).await?.ok_or_else(missing)?;
    if !state.db_pool.delete_note(user_id, note_id).await? {
        return Err(missing());
    }
    if note.title.is_some() {
        clips::forget(&note).await;
    }
    Ok(Json(serde_json::json!({ "detail": "Note deleted" })))
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum NotesFormat {
    #[default]
    Markdown,
    Json,
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct ExportNotesQuery {
    /// `markdown` (default) or `json`.
    #[serde(default)]
    #[param(inline)]
    pub format: NotesFormat,
    /// Only this episode's notes (a video's with `is_youtube`).
    pub episode_id: Option<i32>,
    #[serde(default)]
    pub is_youtube: bool,
}

fn download(content_type: &str, filename: &str, body: Vec<u8>) -> AppResult<Response> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{filename}\""))
        .header(header::CACHE_CONTROL, "private, no-store")
        .body(axum::body::Body::from(body))
        .map_err(|e| AppError::internal(format!("Failed to build response: {e}")))
}

#[utoipa::path(
    get,
    path = "/notes/export",
    tag = "notes",
    summary = "Download listening notes as Markdown or JSON",
    description = "All of the user's notes, or one episode's, with the words of the transcript where there is one.",
    params(ExportNotesQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The file", content_type = "text/markdown"),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn export_notes(
    State(state): State<AppState>,
    Query(query): Query<ExportNotesQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let user_id = caller(&state, &headers).await?;
    state.db_pool.relink_notes(user_id).await?;
    let filter = NotesQuery { episode_id: query.episode_id, is_youtube: query.is_youtube, ..Default::default() }.filter();
    let (mut notes, _) = state.db_pool.list_notes(user_id, &filter, i64::from(i32::MAX), 0).await?;
    add_transcripts(&state, user_id, &mut notes).await?;
    match query.format {
        NotesFormat::Markdown => download("text/markdown; charset=utf-8", "listening-notes.md", note_text::markdown(&notes).into_bytes()),
        NotesFormat::Json => {
            // Whoever gets the file shouldn't get the clips' links with it.
            notes.iter_mut().for_each(|n| n.share = None);
            let body = serde_json::json!({ "exported_at": chrono::Utc::now().timestamp(), "notes": notes });
            download("application/json", "listening-notes.json", serde_json::to_vec_pretty(&body)?)
        }
    }
}

/// An ASCII file name for a highlight, e.g. `Episode_title_12-05.mp3`.
pub(super) fn media_filename(note: &ListeningNote, extension: &str) -> String {
    let title: String = note
        .title
        .as_deref()
        .or(note.episode_title.as_deref())
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .take(80)
        .collect();
    let time = note_text::clock(note.start.unwrap_or(0.0)).replace(':', "-");
    match title.trim_matches('_') {
        "" => format!("highlight_{time}.{extension}"),
        title => format!("{title}_{time}.{extension}"),
    }
}

#[utoipa::path(
    get,
    path = "/notes/audio/{note_id}",
    tag = "notes",
    summary = "Download a highlight as an MP3",
    description = "Cut when asked for; a clip's is kept for a while and can be read in ranges. Uses the server's download of the episode when there is one; otherwise the episode is fetched from its feed, and ads inserted on the fly can shift the times. Highlights up to 10 minutes; two are cut at a time.",
    params(("note_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The audio", content_type = "audio/mpeg"),
        (status = 400, description = "Not a highlight, or too long"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such note, or its audio isn't available"),
        (status = 429, description = "Other highlights are being cut"),
        (status = 503, description = "The audio couldn't be fetched in time"),
    ),
)]
pub async fn highlight_audio(
    State(state): State<AppState>,
    Path(note_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let user_id = caller(&state, &headers).await?;
    let note = state.db_pool.get_note(user_id, note_id).await?.ok_or_else(|| AppError::not_found("Note not found"))?;
    if note.title.is_some() {
        let audio = clips::audio(&state.db_pool, user_id, &note, clips::Asker::Owner).await?;
        return super::clips::attachment(&audio, axum::http::Method::GET, &headers, "audio/mpeg", &media_filename(&note, "mp3")).await;
    }
    let cut = highlight_audio::cut(&state.db_pool, user_id, &note).await?;
    download("audio/mpeg", &media_filename(&note, "mp3"), cut.audio)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_need_a_length_and_a_plain_title() {
        assert!(checked_clip(Some(5.0), Some(35.0)).is_ok());
        for (s, e) in [(None, None), (Some(5.0), None), (Some(5.0), Some(5.5)), (Some(0.0), Some(601.0))] {
            assert!(checked_clip(s, e).is_err(), "{s:?} {e:?}");
        }
        assert_eq!(checked_title(Some(" a\n b\0 ")).unwrap(), "a b");
        assert_eq!(checked_title(None).unwrap(), "");
        assert!(checked_title(Some(&"x".repeat(CLIP_TITLE_MAX_CHARS + 1))).is_err());
    }

    #[test]
    fn times_and_text_are_checked() {
        assert!(checked_times(None, None).is_ok());
        assert!(checked_times(Some(0.0), Some(0.5)).is_ok());
        for (s, e) in [(None, Some(1.0)), (Some(-1.0), None), (Some(f64::NAN), None), (Some(5.0), Some(5.0)), (Some(1.0), Some(f64::INFINITY))] {
            assert!(checked_times(s, e).is_err(), "{s:?} {e:?}");
        }
        assert_eq!(checked_text(Some(" a\0b "), None).unwrap(), "ab");
        assert_eq!(checked_text(None, Some(1.0)).unwrap(), "");
        assert!(checked_text(Some("  "), None).is_err());
        assert!(checked_text(Some(&"é".repeat(NOTE_MAX_CHARS)), None).is_ok());
        assert!(checked_text(Some(&"é".repeat(NOTE_MAX_CHARS + 1)), None).is_err());
    }
}
