// Editing the details of an episode from a local folder, whose tags are often missing or wrong.
// Only local podcasts: every user has their own copy of those episodes, while a feed's episodes
// are shared by everyone who follows it.

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::Json,
};
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};

use crate::{
    database::LocalEpisode,
    error::{AppError, AppResult},
    handlers::{extract_api_key, local_podcast::read_local_episode, require_valid_api_key},
    AppState,
};

const MAX_TITLE_CHARS: usize = 1000;
const MAX_DESCRIPTION_BYTES: usize = 200_000;
const MAX_ARTWORK_CHARS: usize = 2000;

/// The editable details of a local episode.
#[derive(Serialize, utoipa::ToSchema)]
pub struct EpisodeDetails {
    pub episode_id: i32,
    pub title: String,
    pub description: String,
    /// UTC, `YYYY-MM-DDTHH:MM:SS`.
    pub pub_date: String,
    pub artwork_url: String,
    /// The details edited by hand: `title`, `description`, `pub_date`, `artwork_url`.
    pub edited: Vec<String>,
}

impl EpisodeDetails {
    fn new(episode_id: i32, e: &LocalEpisode) -> Self {
        Self {
            episode_id,
            title: e.title.clone(),
            description: e.description.clone(),
            pub_date: e.pub_date.format("%Y-%m-%dT%H:%M:%S").to_string(),
            artwork_url: e.artwork_url.clone(),
            edited: FIELDS.iter().filter(|(_, col)| e.edited.iter().any(|c| c == col)).map(|(name, _)| name.to_string()).collect(),
        }
    }
}

/// API field and the `Episodes` column it's stored in (as `EditedMetadata` lists it).
const FIELDS: [(&str, &str); 4] = [
    ("title", "episodetitle"),
    ("description", "episodedescription"),
    ("pub_date", "episodepubdate"),
    ("artwork_url", "episodeartwork"),
];

/// Fields left out stay as they are.
#[derive(Deserialize, Default, utoipa::ToSchema)]
pub struct UpdateEpisodeDetails {
    pub title: Option<String>,
    /// Plain text or HTML, shown like a feed's episode notes.
    pub description: Option<String>,
    /// ISO 8601; UTC unless it carries an offset. A date alone means midnight.
    pub pub_date: Option<String>,
    /// An `http(s)` address or one of this server's `/api/local-media/` images. Empty for none.
    pub artwork_url: Option<String>,
}

async fn caller(state: &AppState, headers: &HeaderMap) -> AppResult<i32> {
    let api_key = extract_api_key(headers)?;
    require_valid_api_key(state, &api_key).await?;
    state.db_pool.get_user_id_from_api_key(&api_key).await
}

/// The caller's episode: 404 when they have no such episode, 400 when it's from a feed.
async fn local_episode(state: &AppState, user_id: i32, episode_id: i32) -> AppResult<LocalEpisode> {
    crate::handlers::require_episode_owner(state, user_id, episode_id, false).await?;
    state
        .db_pool
        .get_local_episode(episode_id, user_id)
        .await?
        .ok_or_else(|| AppError::bad_request("Only episodes of local podcasts can be edited"))
}

fn parse_date(value: &str) -> Option<NaiveDateTime> {
    let value = value.trim();
    let date = DateTime::parse_from_rfc3339(value)
        .map(|d| d.naive_utc())
        .ok()
        .or_else(|| {
            ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S"]
                .iter()
                .find_map(|f| NaiveDateTime::parse_from_str(value, f).ok())
        })
        .or_else(|| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok().and_then(|d| d.and_hms_opt(0, 0, 0)))?;
    (1000..=9999).contains(&date.year()).then_some(date)
}

fn valid_artwork(url: &str) -> bool {
    if url.is_empty() {
        return true;
    }
    if url.chars().count() > MAX_ARTWORK_CHARS || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    if url.starts_with("/api/local-media/") {
        return !url.contains("..");
    }
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// Apply a request to an episode, returning the columns that changed.
fn apply(episode: &mut LocalEpisode, request: UpdateEpisodeDetails) -> AppResult<Vec<&'static str>> {
    let mut changed = Vec::new();
    // Postgres can't store NUL characters in text.
    let clean = |s: String| s.replace('\0', "").trim().to_string();
    if let Some(title) = request.title.map(clean) {
        if title.is_empty() || title.chars().count() > MAX_TITLE_CHARS {
            return Err(AppError::bad_request(format!("A title needs 1 to {MAX_TITLE_CHARS} characters")));
        }
        if title != episode.title {
            episode.title = title;
            changed.push("episodetitle");
        }
    }
    if let Some(description) = request.description.map(clean) {
        if description.len() > MAX_DESCRIPTION_BYTES {
            return Err(AppError::bad_request("The description is too long"));
        }
        if description != episode.description {
            episode.description = description;
            changed.push("episodedescription");
        }
    }
    if let Some(value) = request.pub_date {
        let date = parse_date(&value).ok_or_else(|| AppError::bad_request("Invalid date"))?;
        if date != episode.pub_date {
            episode.pub_date = date;
            changed.push("episodepubdate");
        }
    }
    if let Some(url) = request.artwork_url.map(clean) {
        if !valid_artwork(&url) {
            return Err(AppError::bad_request("The artwork needs an http(s) address"));
        }
        if url != episode.artwork_url {
            episode.artwork_url = url;
            changed.push("episodeartwork");
        }
    }
    Ok(changed)
}

#[utoipa::path(
    get,
    path = "/episode/{episode_id}/details",
    tag = "local",
    summary = "Get a local episode's editable details",
    params(("episode_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = EpisodeDetails),
        (status = 400, description = "The episode is from a feed"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such episode"),
    ),
)]
pub async fn get_episode_details(
    State(state): State<AppState>,
    Path(episode_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<EpisodeDetails>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let episode = local_episode(&state, user_id, episode_id).await?;
    Ok(Json(EpisodeDetails::new(episode_id, &episode)))
}

#[utoipa::path(
    put,
    path = "/episode/{episode_id}/details",
    tag = "local",
    summary = "Edit a local episode's details",
    description = "Changes the title, description, date or artwork of an episode from a local folder. The audio file isn't touched, and later scans of the folder keep the edits.",
    params(("episode_id" = i32, Path)),
    request_body = UpdateEpisodeDetails,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = EpisodeDetails),
        (status = 400, description = "Invalid value, or the episode is from a feed"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such episode"),
    ),
)]
pub async fn update_episode_details(
    State(state): State<AppState>,
    Path(episode_id): Path<i32>,
    headers: HeaderMap,
    Json(request): Json<UpdateEpisodeDetails>,
) -> Result<Json<EpisodeDetails>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let mut episode = local_episode(&state, user_id, episode_id).await?;
    let changed = apply(&mut episode, request)?;
    if !changed.is_empty() {
        for column in changed {
            if !episode.edited.iter().any(|c| c == column) {
                episode.edited.push(column.to_string());
            }
        }
        state.db_pool.set_local_episode(episode_id, &episode).await?;
    }
    Ok(Json(EpisodeDetails::new(episode_id, &episode)))
}

#[utoipa::path(
    post,
    path = "/episode/{episode_id}/details/reset",
    tag = "local",
    summary = "Undo the edits to a local episode",
    description = "Reads the edited details from the file's tags again.",
    params(("episode_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = EpisodeDetails),
        (status = 400, description = "The episode is from a feed"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such episode, or its file is missing"),
    ),
)]
pub async fn reset_episode_details(
    State(state): State<AppState>,
    Path(episode_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<EpisodeDetails>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let mut episode = local_episode(&state, user_id, episode_id).await?;
    if !episode.edited.is_empty() {
        let raw = episode.url.strip_prefix("local://").unwrap_or_default();
        let path = crate::handlers::local_podcast::validate_local_media_path(raw)
            .map_err(|_| AppError::not_found("The episode's file is missing"))?;
        let file = tokio::task::spawn_blocking(move || read_local_episode(&path))
            .await
            .map_err(|e| AppError::internal(format!("Reading the file failed: {}", e)))?;
        for column in std::mem::take(&mut episode.edited) {
            match column.as_str() {
                "episodetitle" => episode.title = file.title.clone(),
                "episodedescription" => episode.description = file.description.clone(),
                "episodepubdate" => episode.pub_date = file.pub_date,
                "episodeartwork" => episode.artwork_url = file.artwork_url.clone().unwrap_or_default(),
                _ => {}
            }
        }
        state.db_pool.set_local_episode(episode_id, &episode).await?;
    }
    Ok(Json(EpisodeDetails::new(episode_id, &episode)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        let at = |s: &str| parse_date(s).map(|d| d.to_string());
        assert_eq!(at("1938-10-30").as_deref(), Some("1938-10-30 00:00:00"));
        assert_eq!(at("2024-05-01T18:30").as_deref(), Some("2024-05-01 18:30:00"));
        assert_eq!(at("2024-05-01T18:30:00+02:00").as_deref(), Some("2024-05-01 16:30:00"));
        assert_eq!(at("0001-01-01"), None);
        assert_eq!(at("yesterday"), None);
    }

    #[test]
    fn artwork_addresses() {
        for ok in ["", "https://example.com/a.jpg", "HTTP://example.com/a", "/api/local-media/_artwork/a.jpg"] {
            assert!(valid_artwork(ok), "{ok}");
        }
        for bad in ["javascript:alert(1)", "data:image/png;base64,AA", "/etc/passwd", "/api/local-media/../x", "https://a b"] {
            assert!(!valid_artwork(bad), "{bad}");
        }
    }
}
