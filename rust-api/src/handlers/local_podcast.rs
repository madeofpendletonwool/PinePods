use axum::{
    extract::{Multipart, Query, State},
    http::HeaderMap,
    response::Json,
};
use chrono::{DateTime, NaiveDateTime, Utc};
use id3::TagLike;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use tracing::{debug, info};

use crate::{
    error::AppError,
    handlers::{extract_api_key, require_valid_api_key},
    AppState,
};

const ARTWORK_DIR: &str = "_artwork";
const AUDIO_EXTENSIONS: &[&str] = &["mp3", "m4a", "ogg", "flac", "wav", "aac", "opus"];

#[derive(Deserialize, utoipa::ToSchema)]
pub struct AddLocalPodcastRequest {
    pub user_id: i32,
    pub directory_path: String,
    pub podcast_name: String,
    pub description: Option<String>,
    pub author: Option<String>,
    pub explicit: Option<bool>,
    /// Check the folder for new files on the refresh schedule (default true).
    pub auto_refresh: Option<bool>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct RefreshLocalPodcastRequest {
    pub user_id: i32,
    pub podcast_id: i32,
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct ListLocalDirectoriesQuery {
    #[serde(default)]
    pub path: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct LocalDirectoryEntry {
    pub name: String,
    pub path: String,
    pub audio_count: usize,
}

#[derive(Serialize, Deserialize, Debug, Clone, utoipa::ToSchema)]
pub struct LocalEpisodeCandidate {
    pub file_path: String,
    pub title: String,
    pub description: String,
    pub pub_date: NaiveDateTime,
    pub duration: i32,
    pub track_num: Option<u32>,
    pub artwork_url: Option<String>,
}

pub(crate) fn validate_local_media_path(input: &str) -> Result<PathBuf, AppError> {
    let root = PathBuf::from(crate::paths::local_media_dir());
    // Canonicalize resolves symlinks and `..` segments, blocking traversal
    let candidate = root.join(input);
    let canonical = candidate
        .canonicalize()
        .map_err(|_| AppError::bad_request("Directory does not exist or is not accessible"))?;
    if !canonical.starts_with(root) {
        return Err(AppError::bad_request("Path traversal detected"));
    }
    Ok(canonical)
}

fn ensure_artwork_dir() -> Result<PathBuf, AppError> {
    let artwork_dir = PathBuf::from(crate::paths::local_media_dir()).join(ARTWORK_DIR);
    std::fs::create_dir_all(&artwork_dir)
        .map_err(|e| AppError::internal(format!("Failed to create artwork directory: {}", e)))?;
    Ok(artwork_dir)
}

fn save_artwork_bytes(data: &[u8], artwork_dir: &Path) -> Option<String> {
    if data.is_empty() {
        return None;
    }
    // Named by content, so scanning the same image again reuses its file.
    let filename = format!("{}.jpg", &hex::encode(Sha256::digest(data))[..32]);
    let path = artwork_dir.join(&filename);
    if path.exists() || (std::fs::create_dir_all(artwork_dir).is_ok() && std::fs::write(&path, data).is_ok()) {
        Some(format!("/{}/{}/{}", "api/local-media", ARTWORK_DIR, filename))
    } else {
        None
    }
}

fn extract_id3_artwork(tag: &id3::Tag, artwork_dir: &Path) -> Option<String> {
    for pic in tag.pictures() {
        if !pic.data.is_empty() {
            return save_artwork_bytes(&pic.data, artwork_dir);
        }
    }
    None
}

fn find_cover_art_in_dir(dir: &Path, artwork_dir: &Path) -> Option<String> {
    for name in &["cover.jpg", "cover.jpeg", "cover.png", "folder.jpg", "folder.jpeg", "artwork.jpg", "artwork.png"] {
        let candidate = dir.join(name);
        if candidate.exists() {
            if let Ok(data) = std::fs::read(&candidate) {
                return save_artwork_bytes(&data, artwork_dir);
            }
        }
    }
    None
}

/// One audio file as an episode: what its tags say, else its name and date. The artwork is only
/// the file's own.
fn read_local_file(path: &Path, artwork_dir: &Path) -> LocalEpisodeCandidate {
    // Try to read ID3 tags (works for MP3/M4A/most formats)
    let (title, description, pub_date, duration, track_num, episode_artwork) =
        if let Ok(tag) = id3::Tag::read_from_path(path) {
            let title = tag
                .title()
                .map(|t| t.to_string())
                .unwrap_or_else(|| {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Unknown")
                        .to_string()
                });

            // iTunes keeps gapless and volume data (iTunNORM, iTunSMPB, ...) in comment
            // frames named after it; those are hex, not a description.
            let description = tag
                .comments()
                .find(|c| !c.description.starts_with("iTun"))
                .map(|c| c.text.trim_end_matches('\0').to_string())
                .unwrap_or_default();

            let pub_date = tag
                .date_recorded()
                .and_then(|d| {
                    NaiveDateTime::parse_from_str(
                        &format!(
                            "{:04}-{:02}-{:02} 00:00:00",
                            d.year,
                            d.month.unwrap_or(1),
                            d.day.unwrap_or(1)
                        ),
                        "%Y-%m-%d %H:%M:%S",
                    )
                    .ok()
                })
                .or_else(|| {
                    // Fallback: file modification time
                    std::fs::metadata(path)
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| {
                            let secs = t
                                .duration_since(std::time::UNIX_EPOCH)
                                .ok()?
                                .as_secs() as i64;
                            DateTime::from_timestamp(secs, 0).map(|dt| dt.naive_utc())
                        })
                })
                .unwrap_or_else(|| Utc::now().naive_utc());

            let track_num = tag.track();

            let duration = crate::services::audio_duration::audio_duration(path).unwrap_or(0);

            let episode_artwork = extract_id3_artwork(&tag, artwork_dir);

            (title, description, pub_date, duration, track_num, episode_artwork)
        } else {
            // No ID3 tags — use filename and file metadata
            let title = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Unknown")
                .to_string();

            let pub_date = std::fs::metadata(path)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| {
                    let secs = t
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()?
                        .as_secs() as i64;
                    DateTime::from_timestamp(secs, 0).map(|dt| dt.naive_utc())
                })
                .unwrap_or_else(|| Utc::now().naive_utc());

            let duration = crate::services::audio_duration::audio_duration(path).unwrap_or(0);

            (title, String::new(), pub_date, duration, None, None)
        };

    LocalEpisodeCandidate {
        file_path: path.to_string_lossy().to_string(),
        title,
        description,
        pub_date,
        duration,
        track_num,
        artwork_url: episode_artwork,
    }
}

/// The details a scan gives this file, including its folder's cover when it has no artwork.
pub fn read_local_episode(path: &Path) -> LocalEpisodeCandidate {
    let artwork_dir = PathBuf::from(crate::paths::local_media_dir()).join(ARTWORK_DIR);
    let mut candidate = read_local_file(path, &artwork_dir);
    if candidate.artwork_url.is_none() {
        candidate.artwork_url = path.parent().and_then(|dir| find_cover_art_in_dir(dir, &artwork_dir));
    }
    candidate
}

/// The audio files in `dir` (not its subfolders) as episodes, skipping the paths in `known`
/// before their tags are read.
pub fn scan_local_directory(dir: &Path, known: &HashSet<String>) -> Result<Vec<LocalEpisodeCandidate>, AppError> {
    // Created when there's an image to save.
    let artwork_dir = PathBuf::from(crate::paths::local_media_dir()).join(ARTWORK_DIR);

    // The folder's cover, looked up once and only when there's a new file.
    let mut dir_artwork: Option<Option<String>> = None;

    let mut candidates: Vec<LocalEpisodeCandidate> = Vec::new();

    let entries = std::fs::read_dir(dir).map_err(|e| {
        AppError::bad_request(format!("Cannot read directory: {}", e))
    })?;

    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };

        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        // Filter by audio extension
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
            .unwrap_or_default();
        if !AUDIO_EXTENSIONS.contains(&ext.as_str()) {
            continue;
        }

        let path_str = path.to_string_lossy().to_string();
        if known.contains(&path_str) {
            continue;
        }

        let mut candidate = read_local_file(&path, &artwork_dir);
        if candidate.artwork_url.is_none() {
            candidate.artwork_url = dir_artwork.get_or_insert_with(|| find_cover_art_in_dir(dir, &artwork_dir)).clone();
        }
        candidates.push(candidate);
    }

    // Sort: by track number first, then filename alphanumerically
    candidates.sort_by(|a, b| {
        match (a.track_num, b.track_num) {
            (Some(ta), Some(tb)) => ta.cmp(&tb),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => {
                let fa = Path::new(&a.file_path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("");
                let fb = Path::new(&b.file_path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("");
                fa.cmp(fb)
            }
        }
    });

    Ok(candidates)
}

#[utoipa::path(
    post,
    path = "/add_local_podcast",
    tag = "local",
    summary = "Add local podcast",
    request_body = AddLocalPodcastRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn add_local_podcast(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AddLocalPodcastRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let user_id_from_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if request.user_id != user_id_from_key && !is_web_key {
        return Err(AppError::forbidden("You can only add podcasts for yourself"));
    }

    let canonical_path = validate_local_media_path(&request.directory_path)?;
    let feed_url = format!("local://{}", canonical_path.display());

    // Check for duplicate
    if state.db_pool.local_podcast_exists(&feed_url, request.user_id).await? {
        return Err(AppError::bad_request("A local podcast for this directory already exists"));
    }

    let scan_path = canonical_path.clone();
    let candidates = tokio::task::spawn_blocking(move || scan_local_directory(&scan_path, &HashSet::new()))
        .await
        .map_err(|e| AppError::internal(format!("Scanning the folder failed: {}", e)))??;
    if candidates.is_empty() {
        return Err(AppError::bad_request(
            "No audio files found in the specified directory. Supported formats: mp3, m4a, ogg, flac, wav, aac, opus",
        ));
    }

    // Use cover art from the first episode that has artwork, or directory cover art
    let podcast_artwork = candidates
        .iter()
        .find_map(|c| c.artwork_url.clone());

    let podcast_id = state
        .db_pool
        .add_local_podcast(
            &request.podcast_name,
            &feed_url,
            request.description.as_deref().unwrap_or(""),
            request.author.as_deref().unwrap_or(""),
            podcast_artwork.as_deref().unwrap_or(""),
            request.explicit.unwrap_or(false),
            request.user_id,
        )
        .await?;

    state
        .db_pool
        .add_local_episodes(podcast_id, request.user_id, &candidates)
        .await?;
    if request.auto_refresh == Some(false) {
        state.db_pool.set_auto_refresh(podcast_id, request.user_id, false).await?;
    }

    let podcast_details = state
        .db_pool
        .get_podcast_details(request.user_id, podcast_id)
        .await?;

    info!(
        "✅ Local podcast '{}' added with {} episodes",
        request.podcast_name,
        candidates.len()
    );

    Ok(Json(serde_json::json!({ "data": podcast_details })))
}

#[utoipa::path(
    post,
    path = "/refresh_local_podcast",
    tag = "local",
    summary = "Refresh local podcast",
    request_body = RefreshLocalPodcastRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn refresh_local_podcast(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<RefreshLocalPodcastRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let user_id_from_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if request.user_id != user_id_from_key && !is_web_key {
        return Err(AppError::forbidden("You can only refresh your own podcasts"));
    }

    let feed_url = state
        .db_pool
        .get_feed_url_for_podcast(request.podcast_id, request.user_id)
        .await?
        .ok_or_else(|| AppError::not_found("Podcast not found"))?;
    if !feed_url.starts_with("local://") {
        return Err(AppError::bad_request("This is not a local podcast"));
    }

    use crate::handlers::refresh::{refresh_podcast_now, PodcastRefresh};
    let new_count = match refresh_podcast_now(&state, request.user_id, request.podcast_id).await? {
        PodcastRefresh::Done(new_episodes) => new_episodes.len(),
        PodcastRefresh::Failed(e) => return Err(e),
        PodcastRefresh::NotFound | PodcastRefresh::Throttled => return Err(AppError::not_found("Podcast not found")),
    };
    Ok(Json(serde_json::json!({
        "detail": format!("Refresh complete: {} new episode(s) added", new_count),
        "new_episodes": new_count
    })))
}

/// Add the audio files that appeared in a local podcast's folder since its last scan as
/// episodes, and return them. Fails when the folder is gone.
pub async fn rescan_local_podcast(
    state: &AppState,
    podcast_id: i32,
    user_id: i32,
    feed_url: &str,
) -> Result<Vec<crate::handlers::podcasts::Episode>, AppError> {
    let dir = PathBuf::from(feed_url.strip_prefix("local://").unwrap_or(feed_url));
    if !dir.is_dir() {
        return Err(AppError::not_found(format!("Local folder {} is missing", dir.display())));
    }

    let known: HashSet<String> = state.db_pool.get_local_episode_paths(podcast_id).await?.into_iter().collect();
    let candidates = tokio::task::spawn_blocking(move || scan_local_directory(&dir, &known))
        .await
        .map_err(|e| AppError::internal(format!("Scanning the folder failed: {}", e)))??;
    if candidates.is_empty() {
        debug!("No new files for local podcast {}", podcast_id);
        return Ok(Vec::new());
    }

    let inserted = state.db_pool.add_local_episodes(podcast_id, user_id, &candidates).await?;
    if !inserted.is_empty() {
        info!("Local podcast {}: {} new episodes", podcast_id, inserted.len());
    }
    Ok(inserted
        .into_iter()
        .map(|(index, episode_id)| {
            let c = &candidates[index];
            crate::handlers::podcasts::Episode {
                podcastid: podcast_id,
                podcastname: String::new(),
                episodetitle: c.title.clone(),
                episodepubdate: c.pub_date.format("%Y-%m-%dT%H:%M:%S").to_string(),
                episodedescription: c.description.clone(),
                episodeartwork: c.artwork_url.clone().unwrap_or_default(),
                episodeurl: format!("local://{}", c.file_path),
                episodeduration: c.duration,
                listenduration: None,
                episodeid: episode_id,
                completed: false,
                saved: false,
                queued: false,
                downloaded: true,
                is_youtube: false,
                is_video: false,
            }
        })
        .collect())
}

#[utoipa::path(
    post,
    path = "/add_local_podcast_artwork",
    tag = "local",
    summary = "Add local podcast artwork",
    request_body(content = String, content_type = "multipart/form-data", description = "Uploaded file"),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn add_local_podcast_artwork(
    State(state): State<AppState>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let mut podcast_id: Option<i32> = None;
    let mut user_id: Option<i32> = None;
    let mut artwork_data: Option<Vec<u8>> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::bad_request(format!("Multipart error: {}", e)))?
    {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "podcast_id" => {
                let text = field
                    .text()
                    .await
                    .map_err(|e| AppError::bad_request(format!("Failed to read podcast_id: {}", e)))?;
                podcast_id = text
                    .parse::<i32>()
                    .ok();
            }
            "user_id" => {
                let text = field
                    .text()
                    .await
                    .map_err(|e| AppError::bad_request(format!("Failed to read user_id: {}", e)))?;
                user_id = text.parse::<i32>().ok();
            }
            "artwork" => {
                let data = field
                    .bytes()
                    .await
                    .map_err(|e| AppError::bad_request(format!("Failed to read artwork: {}", e)))?;
                artwork_data = Some(data.to_vec());
            }
            _ => {
                // Consume unknown fields
                let _ = field.bytes().await;
            }
        }
    }

    let podcast_id = podcast_id.ok_or_else(|| AppError::bad_request("Missing podcast_id"))?;
    let user_id = user_id.ok_or_else(|| AppError::bad_request("Missing user_id"))?;
    let data = artwork_data.ok_or_else(|| AppError::bad_request("Missing artwork file"))?;

    // Verify user owns this podcast
    let user_id_from_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if user_id != user_id_from_key && !is_web_key {
        return Err(AppError::forbidden("You can only update your own podcasts"));
    }
    // The file is named after the podcast, so this has to come before the write.
    crate::handlers::require_podcast_owner(&state, user_id, podcast_id).await?;

    // Validate it's actually an image (check magic bytes)
    if data.len() < 4 {
        return Err(AppError::bad_request("Invalid image file"));
    }
    // The extension decides the served content type, so it comes from the bytes and never
    // from the client's filename.
    let artwork_ext = if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "jpg"
    } else if data.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        "png"
    } else if data.starts_with(b"GIF") {
        "gif"
    } else if data.len() >= 12 && &data[8..12] == b"WEBP" {
        "webp"
    } else {
        return Err(AppError::bad_request("File does not appear to be a valid image"));
    };

    let artwork_dir = ensure_artwork_dir()?;
    let filename = format!("podcast_{}.{}", podcast_id, artwork_ext);
    let file_path = artwork_dir.join(&filename);
    std::fs::write(&file_path, &data)
        .map_err(|e| AppError::internal(format!("Failed to save artwork: {}", e)))?;

    let artwork_url = format!("/{}/{}/{}", "api/local-media", ARTWORK_DIR, filename);

    state
        .db_pool
        .update_podcast_artwork(podcast_id, user_id, &artwork_url)
        .await?;

    Ok(Json(serde_json::json!({
        "detail": "Artwork updated successfully",
        "artwork_url": artwork_url
    })))
}

// Count immediate audio files in a directory (non-recursive)
fn count_audio_files(dir: &Path) -> usize {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return 0,
    };
    entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            let path = entry.path();
            if !path.is_file() {
                return false;
            }
            path.extension()
                .and_then(|e| e.to_str())
                .map(|e| AUDIO_EXTENSIONS.contains(&e.to_lowercase().as_str()))
                .unwrap_or(false)
        })
        .count()
}

// Detect the cover art a directory would use (cover.jpg/embedded ID3 art), so the
// frontend can preview it before adding. Mirrors the artwork the add flow auto-selects.
#[utoipa::path(
    get,
    path = "/detect_local_cover",
    tag = "local",
    summary = "Detect local cover",
    params(ListLocalDirectoriesQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn detect_local_cover(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListLocalDirectoriesQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    if query.path.trim().is_empty() {
        return Ok(Json(serde_json::json!({ "artwork_url": serde_json::Value::Null })));
    }

    let canonical_path = validate_local_media_path(&query.path)?;
    if !canonical_path.is_dir() {
        return Ok(Json(serde_json::json!({ "artwork_url": serde_json::Value::Null })));
    }

    // Reuse the same scan the add flow uses, then pick the first available artwork —
    // exactly how add_local_podcast chooses the podcast artwork.
    let artwork_url = tokio::task::spawn_blocking(move || scan_local_directory(&canonical_path, &HashSet::new()))
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(|candidates| candidates.iter().find_map(|c| c.artwork_url.clone()));

    Ok(Json(serde_json::json!({ "artwork_url": artwork_url })))
}

// List immediate subdirectories under the local-media root (optionally within a
// relative subpath), with an audio-file count for each, so the frontend can browse.
#[utoipa::path(
    get,
    path = "/list_local_directories",
    tag = "local",
    summary = "List local directories",
    params(ListLocalDirectoriesQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn list_local_directories(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListLocalDirectoriesQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Resolve the directory to list. Empty path = the local-media root (create it if it
    // does not exist yet so first-time users get an empty list rather than an error).
    let target = if query.path.trim().is_empty() {
        let root = PathBuf::from(crate::paths::local_media_dir());
        std::fs::create_dir_all(&root)
            .map_err(|e| AppError::internal(format!("Failed to access local-media root: {}", e)))?;
        root.canonicalize()
            .map_err(|_| AppError::internal("local-media root is not accessible"))?
    } else {
        validate_local_media_path(&query.path)?
    };

    if !target.is_dir() {
        return Err(AppError::bad_request("Path is not a directory"));
    }

    // Canonical root, used to compute paths relative to the local-media mount.
    let root_canonical = PathBuf::from(crate::paths::local_media_dir())
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(crate::paths::local_media_dir()));

    let mut directories: Vec<LocalDirectoryEntry> = Vec::new();

    let entries = std::fs::read_dir(&target)
        .map_err(|e| AppError::bad_request(format!("Cannot read directory: {}", e)))?;

    for entry in entries.filter_map(|e| e.ok()) {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        // Skip the internal artwork directory
        if path.file_name().and_then(|n| n.to_str()) == Some(ARTWORK_DIR) {
            continue;
        }

        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            continue;
        }

        // Relative path the frontend can pass straight back as directory_path
        let relative = path
            .strip_prefix(&root_canonical)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| name.clone());

        directories.push(LocalDirectoryEntry {
            name,
            path: relative,
            audio_count: count_audio_files(&path),
        });
    }

    // Alphabetical, case-insensitive
    directories.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

    // Current path relative to root (empty string at the root)
    let current_path = target
        .strip_prefix(&root_canonical)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    Ok(Json(serde_json::json!({
        "current_path": current_path,
        "directories": directories,
    })))
}
