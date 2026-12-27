use axum::{extract::State, http::HeaderMap, response::Json};
use serde::{Deserialize, Serialize};

use crate::{
    database::NewSingleEpisode,
    error::{AppError, AppResult},
    handlers::{check_user_access, extract_api_key, require_valid_api_key},
    services::episode_link::{self, LinkError, LinkKind, LinkResult},
    AppState,
};

#[derive(Deserialize, utoipa::ToSchema)]
pub struct FindLinkedEpisodeRequest {
    pub user_id: i32,
    /// An audio or video file, a podcast feed, or a web page about an episode.
    pub url: String,
}

/// What a link leads to. When it couldn't be opened, `kind` is `nothing` and `problem` says why.
#[derive(Serialize, utoipa::ToSchema)]
pub struct FindLinkedEpisodeResponse {
    #[serde(flatten)]
    pub result: LinkResult,
    pub problem: Option<LinkProblem>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LinkProblem {
    /// Not a web address.
    Invalid,
    /// The server isn't allowed to open that address.
    Blocked,
    /// The site didn't answer, or answered with an error.
    Unreachable,
}

#[utoipa::path(
    post,
    path = "/find_linked_episode",
    tag = "podcasts",
    summary = "Find the episode behind a link",
    description = "Opens the address and looks for one episode: the file itself, an item of a podcast feed, or the audio a web page names. Nothing is stored. Keep an episode that has a `feed_url` with `resolve_feed_episode`, any other with `add_single_episode`.",
    request_body = FindLinkedEpisodeRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = FindLinkedEpisodeResponse),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not your user"),
    ),
)]
pub async fn find_linked_episode(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<FindLinkedEpisodeRequest>,
) -> AppResult<Json<FindLinkedEpisodeResponse>> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only add episodes for yourself!"));
    }
    let response = match episode_link::find(&state.db_pool, &request.url).await {
        Ok(result) => FindLinkedEpisodeResponse { result, problem: None },
        Err(e) => FindLinkedEpisodeResponse {
            result: LinkResult { kind: LinkKind::Nothing, episodes: Vec::new() },
            problem: Some(match e {
                LinkError::Invalid => LinkProblem::Invalid,
                LinkError::Blocked => LinkProblem::Blocked,
                LinkError::Unreachable | LinkError::Status(_) => LinkProblem::Unreachable,
            }),
        },
    };
    Ok(Json(response))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct AddSingleEpisodeRequest {
    pub user_id: i32,
    /// The audio or video address (http or https).
    pub audio_url: String,
    pub title: String,
    /// Plain text.
    pub description: Option<String>,
    /// The show it's from, when known.
    pub podcast_title: Option<String>,
    pub artwork_url: Option<String>,
    /// The page it was found on.
    pub page_url: Option<String>,
    /// Seconds.
    pub duration: Option<i32>,
    /// RFC 3339; now when missing.
    pub pub_date: Option<String>,
    #[serde(default)]
    pub is_video: bool,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct AddSingleEpisodeResponse {
    pub episode_id: i32,
    pub podcast_id: i32,
}

/// Keep an episode that is in no feed, so it can be played with progress kept, queued, saved or
/// downloaded. It goes under the user's own "Single episodes", which isn't a subscription.
#[utoipa::path(
    post,
    path = "/add_single_episode",
    tag = "podcasts",
    summary = "Add an episode without a podcast",
    request_body = AddSingleEpisodeRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = AddSingleEpisodeResponse),
        (status = 400, description = "Not a usable audio address"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not your user"),
    ),
)]
pub async fn add_single_episode(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<AddSingleEpisodeRequest>,
) -> AppResult<Json<AddSingleEpisodeResponse>> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only add episodes for yourself!"));
    }
    // The client only passes back what it was shown, so nothing here is trusted either.
    let url = |raw: &str| raw.contains("://").then(|| episode_link::parse_link(raw).ok()).flatten();
    let audio = url(&request.audio_url).ok_or_else(|| AppError::bad_request("The audio address must be a web address"))?;
    if let Err(reason) = crate::services::url_guard::ensure_safe_public_url_async(audio.as_str()).await {
        tracing::info!("Not adding a single episode: {}", reason);
        return Err(AppError::bad_request("The server isn't allowed to open that address"));
    }
    let page = request.page_url.as_deref().and_then(url);
    let text = |t: &Option<String>, max: usize| t.as_deref().and_then(|t| episode_link::clean(t, max));

    let mut description = String::new();
    if let Some(show) = text(&request.podcast_title, episode_link::MAX_TITLE) {
        description.push_str(&format!("<p>{}</p>", episode_link::escape_html(&show)));
    }
    if let Some(body) = text(&request.description, episode_link::MAX_DESCRIPTION) {
        description.push_str(&format!("<p>{}</p>", episode_link::escape_html(&body)));
    }
    if let Some(page) = &page {
        let href = episode_link::escape_html(page.as_str());
        description.push_str(&format!(r#"<p><a href="{href}">{href}</a></p>"#));
    }
    let now = chrono::Utc::now();
    let episode = NewSingleEpisode {
        title: episode_link::clean(&request.title, episode_link::MAX_TITLE).unwrap_or_else(|| episode_link::file_title(&audio)),
        description,
        audio_url: audio.to_string(),
        artwork_url: request.artwork_url.as_deref().and_then(url).map(String::from).unwrap_or_default(),
        pub_date: request
            .pub_date
            .as_deref()
            .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
            .map(|d| d.with_timezone(&chrono::Utc))
            .filter(|d| d.timestamp() > 0 && *d <= now)
            .unwrap_or(now),
        duration: request.duration.filter(|d| (1..1_000_000).contains(d)).unwrap_or(0),
        is_video: request.is_video,
    };
    let (episode_id, podcast_id) = state.db_pool.add_single_episode(request.user_id, &episode).await?;
    Ok(Json(AddSingleEpisodeResponse { episode_id, podcast_id }))
}
