// Admin: what server downloads are called, a preview of a naming template, and renaming the
// downloads that are there already.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    response::Json,
};
use serde::{Deserialize, Serialize};

use crate::{
    database::{NamingRow, NamingScope, PodcastTemplate, SamplePick},
    error::{AppError, AppResult},
    handlers::require_admin,
    services::{
        download_files::{self, PlannedRename, RenameJob, RenameOutcome},
        download_naming::{EpisodeValues, Template, TemplateError, Var, DEFAULT_TEMPLATE, PRESETS, VARIABLES},
    },
    AppState,
};

#[derive(Serialize, utoipa::ToSchema)]
pub struct NamingVariable {
    pub name: &'static str,
    /// text, number, date or duration: what can follow the variable's name.
    pub kind: &'static str,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct NamingPreset {
    pub id: &'static str,
    pub template: &'static str,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct DownloadNaming {
    /// The template in use.
    pub template: String,
    pub default_template: &'static str,
    /// Podcasts with a template of their own.
    pub podcasts: Vec<PodcastTemplate>,
    pub presets: Vec<NamingPreset>,
    pub variables: Vec<NamingVariable>,
    /// Whether existing downloads are being renamed now.
    pub renaming: bool,
}

#[utoipa::path(
    get,
    path = "/download_naming",
    tag = "settings",
    summary = "Get how downloads are named",
    description = "Admin only. The template server downloads are named with, and what a template can use.",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = DownloadNaming),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
    ),
)]
pub async fn get_download_naming(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Json<DownloadNaming>> {
    let user_id = require_admin(&state, &headers).await?;
    Ok(Json(DownloadNaming {
        template: state.db_pool.download_template().await?.unwrap_or_else(|| DEFAULT_TEMPLATE.to_string()),
        default_template: DEFAULT_TEMPLATE,
        podcasts: state.db_pool.podcast_download_templates(user_id).await?,
        presets: PRESETS.iter().map(|(id, template)| NamingPreset { id, template }).collect(),
        variables: VARIABLES.iter().map(|(name, _, kind)| NamingVariable { name, kind: kind.as_str() }).collect(),
        renaming: RenameJob::is_running(),
    }))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetDownloadNaming {
    /// Empty for the default.
    pub template: String,
}

/// The template as it is stored: `None` when it is empty.
fn checked(template: &str) -> AppResult<Option<String>> {
    if template.trim().is_empty() {
        return Ok(None);
    }
    match Template::parse(template) {
        Ok(template) => Ok(Some(template.source().to_string())),
        Err(e) => Err(AppError::bad_request(e.message())),
    }
}

#[utoipa::path(
    post,
    path = "/download_naming",
    tag = "settings",
    summary = "Set how downloads are named",
    description = "Admin only. Applies to new downloads; existing ones keep their names until they are renamed.",
    request_body = SetDownloadNaming,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = DownloadNaming),
        (status = 400, description = "The template has a mistake"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
    ),
)]
pub async fn set_download_naming(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetDownloadNaming>,
) -> AppResult<Json<DownloadNaming>> {
    require_admin(&state, &headers).await?;
    let template = checked(&request.template)?.filter(|t| t != DEFAULT_TEMPLATE);
    state.db_pool.set_download_template(template.as_deref()).await?;
    get_download_naming(State(state), headers).await
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetPodcastDownloadNaming {
    /// A podcast you follow. The template applies to everyone who follows its feed.
    pub podcast_id: Option<i32>,
    /// Or the feed, as listed in `podcasts`.
    pub feed_id: Option<i32>,
    /// Empty or left out to name it like the rest.
    pub template: Option<String>,
}

#[utoipa::path(
    post,
    path = "/download_naming/podcast",
    tag = "settings",
    summary = "Set how one podcast's downloads are named",
    description = "Admin only. Give `podcast_id` or `feed_id`.",
    request_body = SetPodcastDownloadNaming,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = DownloadNaming),
        (status = 400, description = "The template has a mistake"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
        (status = 404, description = "No such podcast"),
    ),
)]
pub async fn set_podcast_download_naming(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetPodcastDownloadNaming>,
) -> AppResult<Json<DownloadNaming>> {
    require_admin(&state, &headers).await?;
    let template = checked(request.template.as_deref().unwrap_or_default())?;
    let feed_id = match (request.feed_id, request.podcast_id) {
        (Some(feed_id), _) => feed_id,
        (None, Some(podcast_id)) => state.db_pool.feed_of_podcast(podcast_id).await?,
        (None, None) => return Err(AppError::bad_request("Say which podcast")),
    };
    if !state.db_pool.set_feed_download_template(feed_id, template.as_deref()).await? {
        return Err(AppError::not_found("Podcast not found"));
    }
    get_download_naming(State(state), headers).await
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct PreviewDownloadNaming {
    pub template: String,
    /// Show this podcast's episodes only.
    pub podcast_id: Option<i32>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct NamingError {
    /// Which mistake it is, such as `unknown_variable`.
    pub code: &'static str,
    /// The part of the template it's about.
    pub text: String,
    /// The character it starts at, counted from 0.
    pub position: usize,
    /// How many characters it covers; 0 when something is missing there.
    pub length: usize,
    /// The mistake in plain English.
    pub message: String,
}

impl From<TemplateError> for NamingError {
    fn from(e: TemplateError) -> Self {
        Self { message: e.message(), code: e.code, text: e.text, position: e.position, length: e.length }
    }
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct NamingSample {
    pub path: String,
    pub podcast: String,
    pub title: String,
    /// Why it was picked: recent, numbered, unnumbered, special, unusual, long or example.
    pub reason: &'static str,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct DownloadNamingPreview {
    /// What is wrong with the template, if anything.
    pub error: Option<NamingError>,
    /// `same_names`: most episodes of a podcast would have the same name, so they get their ID.
    pub warnings: Vec<&'static str>,
    pub samples: Vec<NamingSample>,
}

#[utoipa::path(
    post,
    path = "/download_naming/preview",
    tag = "settings",
    summary = "Preview a naming template",
    description = "Admin only. Checks a template and shows what it makes of episodes from your own podcasts, awkward ones included. Changes nothing.",
    request_body = PreviewDownloadNaming,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = DownloadNamingPreview),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
    ),
)]
pub async fn preview_download_naming(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<PreviewDownloadNaming>,
) -> AppResult<Json<DownloadNamingPreview>> {
    let user_id = require_admin(&state, &headers).await?;
    let template = match Template::parse(&request.template) {
        Ok(template) => template,
        Err(e) => return Ok(Json(DownloadNamingPreview { error: Some(e.into()), warnings: Vec::new(), samples: Vec::new() })),
    };
    let mut samples = Vec::new();
    let mut tracks: HashMap<i32, HashMap<i32, i32>> = HashMap::new();
    for (reason, mut row) in sample_episodes(&state, user_id, request.podcast_id).await? {
        if template.uses(Var::Track) && reason != "example" {
            if !tracks.contains_key(&row.feed_id) {
                tracks.insert(row.feed_id, state.db_pool.track_numbers(row.feed_id).await?);
            }
            row.values.track = tracks[&row.feed_id].get(&row.values.episode_id).copied();
        }
        samples.push(NamingSample {
            path: template.render(&row.values).display(),
            podcast: row.values.podcast,
            title: row.values.title,
            reason,
        });
    }
    let warnings = if template.tells_episodes_apart() { Vec::new() } else { vec!["same_names"] };
    Ok(Json(DownloadNamingPreview { error: None, warnings, samples }))
}

/// Characters that names can't have, or that not every system shows alike.
fn is_unusual(title: &str) -> bool {
    title.chars().any(|c| !c.is_ascii() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

/// A few episodes a template should be tried on, each with why.
async fn sample_episodes(state: &AppState, user_id: i32, podcast_id: Option<i32>) -> AppResult<Vec<(&'static str, NamingRow)>> {
    let read = async |pick| state.db_pool.naming_rows(NamingScope::Samples { user_id, podcast_id, pick }).await;
    let recent = read(SamplePick::Recent).await?;
    let unnumbered = |r: &&NamingRow| r.values.season.is_none() && r.values.episode.is_none();
    let candidates: [(&'static str, Vec<NamingRow>); 6] = [
        ("recent", recent.clone()),
        ("numbered", read(SamplePick::Numbered).await?),
        ("unnumbered", recent.iter().filter(unnumbered).cloned().collect()),
        ("special", read(SamplePick::Special).await?),
        ("unusual", recent.iter().filter(|r| is_unusual(&r.values.title)).cloned().collect()),
        ("long", read(SamplePick::Longest).await?),
    ];
    let mut episodes = HashSet::new();
    let mut podcasts = HashSet::new();
    let mut samples = Vec::new();
    for (reason, rows) in candidates {
        // From a podcast that isn't shown yet, if there is one.
        let free = |r: &&NamingRow| !episodes.contains(&r.values.episode_id);
        let row = rows.iter().filter(free).find(|r| !podcasts.contains(&r.feed_id)).or_else(|| rows.iter().find(free));
        let Some(row) = row.cloned() else { continue };
        episodes.insert(row.values.episode_id);
        podcasts.insert(row.feed_id);
        samples.push((reason, row));
    }
    if samples.is_empty() {
        samples = made_up_episodes(user_id).into_iter().map(|row| ("example", row)).collect();
    }
    Ok(samples)
}

/// For a server without episodes.
fn made_up_episodes(user_id: i32) -> Vec<NamingRow> {
    let day = |d| chrono::NaiveDate::from_ymd_opt(2026, 3, d).and_then(|d| d.and_hms_opt(8, 30, 0));
    let episode = |id: i32, title: &str, published, season, episode, kind: &str| NamingRow {
        values: EpisodeValues {
            episode_id: id,
            podcast_id: 1,
            user_id,
            username: "user".into(),
            podcast: "Example Podcast".into(),
            podcast_author: Some("Example Author".into()),
            title: title.into(),
            guid: Some(format!("example-{id}")),
            episode_type: Some(kind.into()),
            season,
            episode,
            track: Some(id),
            duration: Some(2712),
            published,
            downloaded: chrono::Utc::now().naive_utc(),
        },
        feed_id: 1,
        template: None,
        download_id: 0,
        location: String::new(),
        fingerprint: None,
    };
    vec![
        episode(41, "The One With the Garden", day(3), Some(2), Some(5), "full"),
        episode(42, "Questions & Answers: What's Next?", day(9), None, None, "bonus"),
    ]
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct RenamePreviewQuery {
    /// How many files to skip.
    pub offset: Option<usize>,
    /// How many files to list; 100 when left out, 500 at most.
    pub limit: Option<usize>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct RenameItem {
    /// Below the downloads folder.
    pub from: String,
    /// Where it goes; the same as `from` when it can't be renamed.
    pub to: String,
    pub outcome: RenameOutcome,
    /// Its name was taken, so the episode's ID is added.
    pub numbered: bool,
    /// It becomes one file with another user's download of the same episode.
    pub shared: bool,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct RenamePreview {
    /// Send it back to start the rename. It changes when the naming does.
    pub token: String,
    pub total: usize,
    pub renamed: usize,
    pub unchanged: usize,
    pub numbered: usize,
    pub missing: usize,
    /// Files outside the downloads folder.
    pub outside: usize,
    /// Those that are renamed or can't be, in order.
    pub items: Vec<RenameItem>,
    /// Whether a rename is running now.
    pub renaming: bool,
}

#[utoipa::path(
    get,
    path = "/download_naming/renames",
    tag = "settings",
    summary = "Preview renaming existing downloads",
    description = "Admin only. What renaming every download to the naming in use would do. Changes nothing. Downloaded videos from YouTube and local podcasts keep their names and aren't counted.",
    params(RenamePreviewQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = RenamePreview),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
    ),
)]
pub async fn preview_download_renames(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<RenamePreviewQuery>,
) -> AppResult<Json<RenamePreview>> {
    require_admin(&state, &headers).await?;
    let plan = download_files::plan(&state.db_pool).await?;
    let count = |outcome| plan.items.iter().filter(|i| i.outcome == outcome).count();
    let root = crate::paths::downloads_dir();
    let below = |path: &Path| path.strip_prefix(&root).unwrap_or(path).display().to_string();
    let item = |i: &PlannedRename| RenameItem {
        from: below(&i.from),
        to: below(&i.to),
        outcome: i.outcome,
        numbered: i.numbered,
        shared: i.shared,
    };
    Ok(Json(RenamePreview {
        total: plan.items.len(),
        renamed: count(RenameOutcome::Rename),
        unchanged: count(RenameOutcome::Unchanged),
        missing: count(RenameOutcome::Missing),
        outside: count(RenameOutcome::Outside),
        numbered: plan.items.iter().filter(|i| i.numbered).count(),
        items: plan
            .items
            .iter()
            .filter(|i| i.outcome != RenameOutcome::Unchanged)
            .skip(query.offset.unwrap_or(0))
            .take(query.limit.unwrap_or(100).min(500))
            .map(item)
            .collect(),
        renaming: RenameJob::is_running(),
        token: plan.token,
    }))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct StartRenames {
    /// From the preview.
    pub token: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct RenamesStarted {
    pub task_id: String,
}

#[utoipa::path(
    post,
    path = "/download_naming/renames",
    tag = "settings",
    summary = "Rename existing downloads",
    description = "Admin only. Starts a background task that renames every download to the naming in use. No file is ever overwritten.",
    request_body = StartRenames,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Started", body = RenamesStarted),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
        (status = 409, description = "The naming changed since the preview, or a rename is running already"),
    ),
)]
pub async fn start_download_renames(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<StartRenames>,
) -> AppResult<Json<RenamesStarted>> {
    let user_id = require_admin(&state, &headers).await?;
    let job = RenameJob::claim()?;
    if download_files::naming_token(&state.db_pool).await? != request.token {
        return Err(AppError::conflict(download_files::NAMING_CHANGED));
    }
    let task_id = state.task_spawner.spawn_rename_downloads(user_id, job, request.token).await?;
    Ok(Json(RenamesStarted { task_id }))
}
