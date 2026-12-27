//! Uploading a transcript file for an episode, and removing it.

use axum::extract::{Multipart, Query, State};
use axum::http::HeaderMap;
use axum::Json;
use serde::Deserialize;

use crate::error::AppError;
use crate::handlers::{extract_api_key, require_episode_owner, require_valid_api_key};
use crate::services::transcription::StoredTranscript;
use crate::services::uploaded_transcripts;
use crate::AppState;

async fn require_self(state: &AppState, headers: &HeaderMap, user_id: i32) -> Result<(), AppError> {
    let api_key = extract_api_key(headers)?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if key_id != user_id && !state.db_pool.is_web_key(&api_key).await? {
        return Err(AppError::forbidden("You can only change your own transcripts."));
    }
    Ok(())
}

/// Upload a transcript for an episode, replacing the one uploaded before. Only the uploader sees
/// it. Multipart fields: `episode_id`, `user_id` and `file` (.txt, .vtt or .srt, up to 5 MB).
#[utoipa::path(
    post,
    path = "/uploaded_transcript",
    tag = "settings",
    summary = "Upload a transcript (txt, vtt or srt) for an episode",
    request_body(content = String, content_type = "multipart/form-data", description = "episode_id, user_id and the file"),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The stored transcript", body = StoredTranscript),
        (status = 400, description = "Not a transcript that can be read"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "Episode not found"),
    ),
)]
pub async fn upload_transcript(
    State(state): State<AppState>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<StoredTranscript>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let (mut episode_id, mut user_id, mut file) = (None, None, None);
    let bad = |e: axum::extract::multipart::MultipartError| AppError::bad_request(format!("Multipart error: {}", e));
    while let Some(mut field) = multipart.next_field().await.map_err(bad)? {
        let name = field.name().unwrap_or("").to_string();
        let file_name = field.file_name().unwrap_or("").to_string();
        // Read piece by piece, so a huge upload is refused without being held in memory.
        let mut data = Vec::new();
        while let Some(chunk) = field.chunk().await.map_err(bad)? {
            if data.len() + chunk.len() > uploaded_transcripts::MAX_BYTES {
                return Err(AppError::bad_request("This file is too large. A transcript can be up to 5 MB."));
            }
            data.extend_from_slice(&chunk);
        }
        let number = || std::str::from_utf8(&data).ok().and_then(|t| t.trim().parse::<i32>().ok());
        match name.as_str() {
            "episode_id" => episode_id = number(),
            "user_id" => user_id = number(),
            "file" => file = Some((file_name, data)),
            _ => {}
        }
    }
    let episode_id = episode_id.ok_or_else(|| AppError::bad_request("Missing episode_id"))?;
    let user_id = user_id.ok_or_else(|| AppError::bad_request("Missing user_id"))?;
    require_self(&state, &headers, user_id).await?;
    require_episode_owner(&state, user_id, episode_id, false).await?;
    let (file_name, data) = file.ok_or_else(|| AppError::bad_request("Missing file"))?;

    let parsed = uploaded_transcripts::read(&file_name, &data).map_err(AppError::bad_request)?;
    uploaded_transcripts::store(&state.db_pool, episode_id, user_id, &parsed).await?;
    let stored = uploaded_transcripts::get(&state.db_pool, episode_id, user_id)
        .await?
        .ok_or_else(|| AppError::internal("The transcript wasn't stored"))?;
    Ok(Json(stored))
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct UploadedTranscriptQuery {
    pub episode_id: i32,
    pub user_id: i32,
}

#[utoipa::path(
    delete,
    path = "/uploaded_transcript",
    tag = "settings",
    summary = "Remove the transcript the user uploaded for an episode",
    params(UploadedTranscriptQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "`removed` is false when there was none", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "Episode not found"),
    ),
)]
pub async fn remove_uploaded_transcript(
    State(state): State<AppState>,
    Query(query): Query<UploadedTranscriptQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    require_self(&state, &headers, query.user_id).await?;
    require_episode_owner(&state, query.user_id, query.episode_id, false).await?;
    let removed = uploaded_transcripts::remove(&state.db_pool, query.episode_id, query.user_id).await?;
    Ok(Json(serde_json::json!({ "removed": removed })))
}
