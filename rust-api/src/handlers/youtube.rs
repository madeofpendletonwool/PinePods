use axum::{
    extract::{Query, State},
    http::HeaderMap,
    response::Json,
};
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use std::collections::{HashMap, HashSet};
use tracing::{debug, error, info, warn};

use crate::services::media::MediaRef;
use crate::{
    error::AppError,
    handlers::{extract_api_key, require_valid_api_key},
    services::sponsorblock::{self, SponsorBlockSettings},
    services::ytdlp::ytdlp_binary,
    AppState,
};
use crate::database::dialect::dialect_match;

// Query struct for YouTube channel search
#[derive(Deserialize, utoipa::IntoParams)]
pub struct YouTubeSearchQuery {
    pub query: String,
    pub max_results: Option<i32>,
    pub user_id: i32,
}

// YouTube channel struct for search results - matches Python response exactly
#[derive(Serialize, Debug, utoipa::ToSchema)]
pub struct YouTubeChannel {
    pub channel_id: String,
    pub name: String,
    pub description: String,
    pub subscriber_count: Option<i64>,
    pub url: String,
    pub video_count: Option<i64>,
    pub thumbnail_url: String,
    pub recent_videos: Vec<YouTubeVideo>,
}

// YouTube video struct for recent videos in channel - matches Python response exactly
#[derive(Serialize, Debug, Clone, utoipa::ToSchema)]
pub struct YouTubeVideo {
    pub id: String,
    pub title: String,
    pub duration: Option<f64>,  // Note: Python uses float, not i64
    pub url: String,
}

// Query struct for YouTube subscription endpoint
#[derive(Deserialize, utoipa::IntoParams)]
pub struct YouTubeSubscribeQuery {
    pub channel_id: String,
    pub user_id: i32,
    pub feed_cutoff: Option<i32>,
}

// Query struct for check YouTube channel endpoint
#[derive(Deserialize, utoipa::IntoParams)]
pub struct CheckYouTubeChannelQuery {
    pub user_id: i32,
    pub channel_name: String,
    pub channel_url: String,
}

// Search YouTube channels - matches Python search_youtube_channels function exactly
#[utoipa::path(
    get,
    path = "/search_youtube_channels",
    tag = "youtube",
    summary = "Search youtube channels",
    params(YouTubeSearchQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn search_youtube_channels(
    State(state): State<AppState>,
    Query(query): Query<YouTubeSearchQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only search for themselves  
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != query.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only search with your own account."));
    }

    let max_results = query.max_results.unwrap_or(5);
    
    // First get channel ID using a search - matches Python exactly  
    let search_url = format!("ytsearch{}:{}", max_results * 4, query.query);
    
    info!("Searching YouTube with query: {}", query.query);
    
    // Use the local yt-dlp binary to search
    let bin = ytdlp_binary();
    let output = Command::new(&bin)
        .args(&[
            "--quiet",
            "--no-warnings",
            "--flat-playlist",
            "--skip-download",
            "--dump-json",
            &search_url
        ])
        .output()
        .await
        .map_err(|e| {
            error!("yt-dlp search: failed to execute {}: {}", bin, e);
            AppError::external_error(&format!("Failed to execute yt-dlp: {}", e))
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        error!("yt-dlp search failed for '{}': {}", query.query, stderr.trim());
        return Err(ytdlp_failure("YouTube search failed", &stderr));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    
    // Parse each line as a separate JSON object (yt-dlp outputs one JSON per line for search results)
    let mut entries = Vec::new();
    for line in stdout.lines() {
        if let Ok(entry) = serde_json::from_str::<serde_json::Value>(line) {
            entries.push(entry);
        }
    }

    if entries.is_empty() {
        return Ok(Json(serde_json::json!({"results": []})));
    }

    let mut processed_results = Vec::new();
    let mut seen_channels = HashSet::new();
    let mut channel_videos: HashMap<String, Vec<YouTubeVideo>> = HashMap::new();

    // Process entries to collect videos by channel - matches Python logic exactly
    for entry in &entries {
        if let Some(channel_id) = entry.get("channel_id").and_then(|v| v.as_str())
            .or_else(|| entry.get("uploader_id").and_then(|v| v.as_str())) {
            
            // First collect the video regardless of whether we've seen the channel
            if !channel_videos.contains_key(channel_id) {
                channel_videos.insert(channel_id.to_string(), Vec::new());
            }
            
            if let Some(videos) = channel_videos.get_mut(channel_id) {
                if videos.len() < 3 {  // Limit to 3 videos like Python
                    if let Some(video_id) = entry.get("id").and_then(|v| v.as_str()) {
                        let video = YouTubeVideo {
                            id: video_id.to_string(),
                            title: entry.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                            duration: entry.get("duration").and_then(|v| v.as_f64()),
                            url: format!("https://www.youtube.com/watch?v={}", video_id),
                        };
                        videos.push(video);
                        debug!("Added video to channel {}, now has {} videos", channel_id, videos.len());
                    }
                }
            }
        }
    }

    // Now process channels - matches Python logic exactly
    for entry in &entries {
        if let Some(channel_id) = entry.get("channel_id").and_then(|v| v.as_str())
            .or_else(|| entry.get("uploader_id").and_then(|v| v.as_str())) {
            
            // Check if we've already processed this channel
            if seen_channels.contains(channel_id) {
                continue;
            }
            seen_channels.insert(channel_id.to_string());

            // Get minimal channel info
            let channel_url = format!("https://www.youtube.com/channel/{}", channel_id);
            
            // Get thumbnail from search result - much faster than individual channel lookups
            let thumbnail_url = entry.get("channel_thumbnail").and_then(|v| v.as_str())
                .or_else(|| entry.get("thumbnail").and_then(|v| v.as_str()))
                .unwrap_or("").to_string();

            let channel_name = entry.get("channel").and_then(|v| v.as_str())
                .or_else(|| entry.get("uploader").and_then(|v| v.as_str()))
                .unwrap_or("").to_string();

            info!("Creating channel {} with {} videos", channel_id, 
                channel_videos.get(channel_id).map(|v| v.len()).unwrap_or(0));

            let channel = YouTubeChannel {
                channel_id: channel_id.to_string(),
                name: channel_name,
                description: entry.get("description").and_then(|v| v.as_str())
                    .unwrap_or("").chars().take(500).collect::<String>(),
                subscriber_count: None,  // Always null like Python
                url: channel_url,
                video_count: None,       // Always null like Python
                thumbnail_url,
                recent_videos: channel_videos.get(channel_id).cloned().unwrap_or_default(),
            };

            if processed_results.len() < max_results as usize {
                processed_results.push(channel);
            } else {
                break;
            }
        }
    }

    debug!("Found {} channels", processed_results.len());
    Ok(Json(serde_json::json!({"results": processed_results})))
}


// Subscribe to YouTube channel - matches Python subscribe_to_youtube_channel function exactly
#[utoipa::path(
    post,
    path = "/youtube/subscribe",
    tag = "youtube",
    summary = "Subscribe to youtube channel",
    params(YouTubeSubscribeQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn subscribe_to_youtube_channel(
    State(state): State<AppState>,
    Query(query): Query<YouTubeSubscribeQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only subscribe for themselves
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != query.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only subscribe for yourself!"));
    }

    let feed_cutoff = query.feed_cutoff.unwrap_or(30);
    let (podcast_id, existed) = subscribe_channel(&state, query.user_id, &query.channel_id, feed_cutoff).await?;
    Ok(Json(serde_json::json!({
        "success": true,
        "podcast_id": podcast_id,
        "message": if existed { "Already subscribed to this channel" } else { "Successfully subscribed to YouTube channel" }
    })))
}

/// Subscribe a user to a channel by its ID (`UC…`) and import its videos in the background.
/// Returns the podcast ID and whether the user already had it.
pub async fn subscribe_channel(
    state: &AppState,
    user_id: i32,
    channel_id: &str,
    feed_cutoff: i32,
) -> Result<(i32, bool), AppError> {
    if let Some(podcast_id) = state.db_pool.check_existing_channel_subscription(channel_id, user_id).await? {
        return Ok((podcast_id, true));
    }
    let channel_info = get_youtube_channel_info(channel_id).await?;
    let podcast_id = state.db_pool.add_youtube_channel(&channel_info, user_id, feed_cutoff).await?;

    let state_clone = state.clone();
    let channel_id = channel_id.to_string();
    let channel_name = channel_info.get("name").cloned().unwrap_or_default();
    let artwork = channel_info.get("thumbnail_url").cloned().filter(|u| !u.is_empty());
    tokio::spawn(async move {
        if let Err(e) = crate::handlers::refresh::import_added_channel(&state_clone, podcast_id, &channel_id, feed_cutoff).await {
            warn!("Error processing YouTube channel {}: {}", channel_id, e);
            // The subscription went through, so say why it has no videos yet.
            let _ = state_clone
                .task_manager
                .push_notification(
                    user_id,
                    "youtube",
                    crate::services::task_manager::MsgSeverity::Warning,
                    format!("Couldn't load videos for {}", channel_name),
                    Some(e.to_string()),
                    None,
                    Some(podcast_id),
                    artwork,
                    None,
                )
                .await;
        }
    });
    Ok((podcast_id, false))
}

/// What a pasted YouTube channel reference points at.
#[derive(Debug, PartialEq)]
pub enum ChannelRef {
    /// A channel ID (`UC…`), usable as is.
    Id(String),
    /// A handle, custom or legacy user URL that yt-dlp has to resolve; always a canonical
    /// youtube.com URL built from validated parts, never the user's text.
    Url(String),
}

/// Recognise a YouTube channel: a channel ID, `@handle`, or a youtube.com `/channel/`, `/@`,
/// `/c/` or `/user/` URL. Anything else (video links, other sites) is `None`.
pub fn parse_channel_ref(input: &str) -> Option<ChannelRef> {
    let input = input.trim();
    let safe = |s: &str| !s.is_empty() && s.len() <= 100 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    let is_id = |s: &str| s.len() == 24 && s.starts_with("UC") && safe(s);
    if is_id(input) {
        return Some(ChannelRef::Id(input.to_string()));
    }
    if let Some(handle) = input.strip_prefix('@') {
        return safe(handle).then(|| ChannelRef::Url(format!("https://www.youtube.com/@{handle}")));
    }
    let rest = input
        .strip_prefix("https://")
        .or_else(|| input.strip_prefix("http://"))
        .unwrap_or(input);
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.to_ascii_lowercase();
    if !matches!(host.as_str(), "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com") {
        return None;
    }
    let path = path.split(['?', '#']).next().unwrap_or("");
    let mut parts = path.split('/').filter(|p| !p.is_empty());
    let first = parts.next()?;
    if let Some(handle) = first.strip_prefix('@') {
        return safe(handle).then(|| ChannelRef::Url(format!("https://www.youtube.com/@{handle}")));
    }
    let second = parts.next()?;
    match first {
        "channel" if is_id(second) => Some(ChannelRef::Id(second.to_string())),
        "c" | "user" if safe(second) => Some(ChannelRef::Url(format!("https://www.youtube.com/{first}/{second}"))),
        _ => None,
    }
}

/// The channel ID behind a channel reference, asking yt-dlp for handles and custom URLs.
pub async fn resolve_channel_id(channel: ChannelRef) -> Result<String, AppError> {
    let url = match channel {
        ChannelRef::Id(id) => return Ok(id),
        ChannelRef::Url(url) => url,
    };
    let output = run_ytdlp(&[
        "--quiet",
        "--no-warnings",
        "--flat-playlist",
        "--playlist-items", "0",
        "--dump-single-json",
        &url,
    ])
    .await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("does not exist") || stderr.contains("404") {
            return Err(AppError::not_found("YouTube channel not found"));
        }
        return Err(ytdlp_failure("Couldn't read the YouTube channel", &stderr));
    }
    let channel: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| AppError::external_error(&format!("Unreadable yt-dlp channel data: {}", e)))?;
    channel
        .get("channel_id")
        .and_then(|v| v.as_str())
        .filter(|id| id.starts_with("UC"))
        .map(str::to_string)
        .ok_or_else(|| AppError::not_found("YouTube channel not found"))
}

// Run the local yt-dlp binary (#793).
async fn run_ytdlp(args: &[&str]) -> Result<std::process::Output, AppError> {
    let bin = ytdlp_binary();
    Command::new(&bin).args(args).output().await.map_err(|e| {
        error!("Failed to execute yt-dlp {}: {}", bin, e);
        AppError::external_error(&format!("Failed to execute yt-dlp: {}", e))
    })
}

/// yt-dlp's output shows YouTube refusing this server (its bot check, or rate limiting).
fn ytdlp_blocked(stderr: &str) -> bool {
    let lower = stderr.to_lowercase();
    lower.contains("not a bot") || lower.contains("sign in to confirm") || lower.contains("http error 429")
}

/// A yt-dlp failure as an error the user can act on. YouTube's bot check is called out,
/// since it means the server's IP is blocked rather than anything wrong in Pinepods.
fn ytdlp_failure(context: &str, stderr: &str) -> AppError {
    let reason = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .find(|l| l.starts_with("ERROR"))
        .or_else(|| stderr.lines().map(str::trim).filter(|l| !l.is_empty()).last())
        .unwrap_or("yt-dlp gave no reason")
        .to_string();
    if ytdlp_blocked(stderr) {
        AppError::service_unavailable(format!(
            "{context}: YouTube is blocking requests from this server's IP address, which is common behind a VPN or on a datacenter connection. yt-dlp said: {reason}"
        ))
    } else {
        AppError::service_unavailable(format!("{context}: {reason}"))
    }
}

// yt-dlp prints one JSON object per line for --dump-json.
fn json_lines(stdout: &[u8]) -> Vec<serde_json::Value> {
    String::from_utf8_lossy(stdout)
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn video_thumbnail(entry: &serde_json::Value, video_id: &str) -> String {
    entry.get("thumbnail").and_then(|v| v.as_str()).map(str::to_string)
        .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", video_id))
}

// Channel name, description and avatar for a new subscription, from the channel page alone.
// No video is extracted, so members-only or age-gated uploads can't break subscribing.
pub async fn get_youtube_channel_info(channel_id: &str) -> Result<HashMap<String, String>, AppError> {
    debug!("Getting channel info for {} via local yt-dlp", channel_id);
    let channel_url = format!("https://www.youtube.com/channel/{}", channel_id);
    let output = run_ytdlp(&[
        "--quiet",
        "--no-warnings",
        "--flat-playlist",
        "--playlist-items", "0",
        "--dump-single-json",
        &channel_url,
    ]).await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("does not exist") {
            return Err(AppError::not_found("Channel not found"));
        }
        error!("yt-dlp channel fetch failed for {}: {}", channel_id, stderr.trim());
        return Err(ytdlp_failure("Couldn't read the YouTube channel", &stderr));
    }
    let channel: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| AppError::external_error(&format!("Unreadable yt-dlp channel data: {}", e)))?;
    let channel_info = parse_channel_info(channel_id, &channel);
    debug!("Extracted channel info for: {}", channel_info["name"]);
    Ok(channel_info)
}

fn parse_channel_info(channel_id: &str, channel: &serde_json::Value) -> HashMap<String, String> {
    let text = |key: &str| channel.get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    let name = text("channel").or_else(|| text("uploader")).or_else(|| text("title")).unwrap_or("");
    let description = text("description").unwrap_or("");
    // The channel page's thumbnails are banners and avatars; the uncropped avatar is the artwork.
    let thumbnails = channel.get("thumbnails").and_then(|v| v.as_array());
    fn url(t: &serde_json::Value) -> Option<&str> {
        t.get("url").and_then(|v| v.as_str())
    }
    let avatar = thumbnails.and_then(|thumbs| {
        thumbs.iter().find(|t| t.get("id").and_then(|v| v.as_str()) == Some("avatar_uncropped")).and_then(url)
            .or_else(|| thumbs.last().and_then(url))
    }).unwrap_or("");

    let mut channel_info = HashMap::new();
    channel_info.insert("channel_id".to_string(), channel_id.to_string());
    channel_info.insert("name".to_string(), name.to_string());
    channel_info.insert("description".to_string(), description.to_string());
    channel_info.insert("thumbnail_url".to_string(), avatar.to_string());
    channel_info
}


/// The channel ID in a YouTube channel podcast's feed URL (`https://www.youtube.com/channel/<id>`).
pub fn channel_id_from_url(feed_url: &str) -> &str {
    match feed_url.split_once("channel/") {
        Some((_, rest)) => rest.split(['/', '?']).next().unwrap_or(rest),
        None => feed_url,
    }
}

/// One of a channel's newest videos.
#[derive(Debug, Clone)]
pub struct ListedVideo {
    pub id: String,
    pub title: Option<String>,
    /// Unknown when the list came from yt-dlp's flat listing.
    pub published: Option<chrono::DateTime<chrono::Utc>>,
    pub is_short: bool,
}

/// What a look at a channel found (see `list_channel_videos`).
pub enum ChannelListing {
    /// The feed hasn't changed since its subscribers last applied it.
    Unchanged { etag: Option<String>, last_modified: Option<String> },
    /// The newest videos, with the validators and body hash to store once they're applied (no
    /// hash when the list came from yt-dlp).
    Listed {
        videos: Vec<ListedVideo>,
        etag: Option<String>,
        last_modified: Option<String>,
        content_hash: Option<String>,
    },
    /// 429/503 from YouTube.
    Throttled { status: u16, retry_after: Option<std::time::Duration> },
}

/// A channel's newest videos from its RSS feed (conditional GET, body hash), or from yt-dlp's flat
/// listing when the feed can't be read. Err when neither works, with the feed's error.
pub async fn list_channel_videos(
    state: &AppState,
    channel_id: &str,
    prev: crate::database::FeedValidators<'_>,
) -> Result<ChannelListing, AppError> {
    use crate::database::{FeedFetch, FeedValidators};
    let url = state.config.api.youtube_feed_url.replace("{channel_id}", channel_id);
    // The body hash is our own (see channel_feed_hash), so it's compared here.
    let validators = FeedValidators { content_hash: None, ..prev };
    let error = match state.db_pool.fetch_feed_conditional(&url, None, None, validators).await {
        Ok(FeedFetch::NotModified { etag, last_modified, .. }) => {
            return Ok(ChannelListing::Unchanged { etag, last_modified });
        }
        Ok(FeedFetch::Fetched { body, etag, last_modified, .. }) => {
            let hash = channel_feed_hash(&body);
            if prev.content_hash == Some(hash.as_str()) {
                debug!("Channel feed unchanged (hash match): {}", channel_id);
                return Ok(ChannelListing::Unchanged { etag, last_modified });
            }
            match parse_channel_feed(&body) {
                Ok(videos) => {
                    return Ok(ChannelListing::Listed { videos, etag, last_modified, content_hash: Some(hash) });
                }
                Err(e) => e,
            }
        }
        Ok(FeedFetch::Throttled { status, retry_after }) => {
            return Ok(ChannelListing::Throttled { status, retry_after });
        }
        Err(e) => e,
    };
    warn!("Feed of YouTube channel {} failed ({}), listing it with yt-dlp", channel_id, error);
    match list_channel_videos_flat(channel_id).await {
        Ok(videos) => Ok(ChannelListing::Listed { videos, etag: None, last_modified: None, content_hash: None }),
        Err(e) => {
            warn!("yt-dlp listing of YouTube channel {} failed too: {}", channel_id, e);
            Err(error)
        }
    }
}

/// Hash of a channel feed without its view counts and ratings, which change on every fetch.
fn channel_feed_hash(body: &str) -> String {
    const OPEN: &str = "<media:community>";
    const CLOSE: &str = "</media:community>";
    let mut stable = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(start) = rest.find(OPEN) {
        stable.push_str(&rest[..start]);
        match rest[start..].find(CLOSE) {
            Some(end) => rest = &rest[start + end + CLOSE.len()..],
            None => {
                rest = "";
                break;
            }
        }
    }
    stable.push_str(rest);
    crate::services::http::content_hash(&stable)
}

/// The videos in a channel's Atom feed, newest first.
fn parse_channel_feed(body: &str) -> Result<Vec<ListedVideo>, AppError> {
    let feed = feed_rs::parser::parse(body.as_bytes())
        .map_err(|e| AppError::external_error(&format!("Not a valid feed: {}", e)))?;
    Ok(feed
        .entries
        .iter()
        .filter_map(|entry| {
            let id = entry.id.strip_prefix("yt:video:")?;
            Some(ListedVideo {
                id: id.to_string(),
                title: entry.title.as_ref().map(|t| t.content.clone()),
                published: entry.published.or(entry.updated),
                // YouTube links a Short as /shorts/<id> and anything else as /watch?v=<id>.
                is_short: entry.links.iter().any(|l| l.href.contains("youtube.com/shorts/")),
            })
        })
        .collect())
}

/// A channel's 15 newest videos from yt-dlp, without fetching each one.
async fn list_channel_videos_flat(channel_id: &str) -> Result<Vec<ListedVideo>, AppError> {
    let channel_url = format!("https://www.youtube.com/channel/{}/videos", channel_id);
    let _permit = crate::services::ytdlp::refresh_permit().await;
    let output = run_ytdlp(&[
        "--quiet",
        "--no-warnings",
        "--flat-playlist",
        "--dump-json",
        "--playlist-end", "15",
        &channel_url,
    ]).await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::external_error(&format!("yt-dlp channel listing failed: {}", stderr.trim())));
    }
    Ok(json_lines(&output.stdout)
        .iter()
        .filter_map(|entry| {
            let id = entry.get("id").and_then(|v| v.as_str())?;
            let title = entry.get("title").and_then(|v| v.as_str()).map(str::to_string);
            // The channel's Videos tab, which leaves Shorts out.
            Some(ListedVideo { id: id.to_string(), title, published: None, is_short: false })
        })
        .collect())
}

/// A video's details from `yt-dlp --dump-json`.
#[derive(Debug, Clone)]
pub struct VideoDetails {
    pub id: String,
    pub title: String,
    pub description: String,
    pub thumbnail: String,
    pub published: chrono::DateTime<chrono::Utc>,
    /// Seconds.
    pub duration: i32,
    pub channel: String,
    pub is_short: bool,
    /// Live, still to start, or just ended with no recording yet.
    pub waiting: bool,
}

impl VideoDetails {
    fn from_json(entry: &serde_json::Value) -> Option<VideoDetails> {
        let id = entry.get("id").and_then(|v| v.as_str())?.to_string();
        let text = |key: &str| entry.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string();
        // A stream or premiere counts from when it went out, not from when its page was made.
        let published = entry
            .get("release_timestamp")
            .and_then(|v| v.as_i64())
            .or_else(|| entry.get("timestamp")?.as_i64())
            .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
            .or_else(|| {
                let date = chrono::NaiveDate::parse_from_str(entry.get("upload_date")?.as_str()?, "%Y%m%d").ok()?;
                Some(date.and_hms_opt(0, 0, 0)?.and_utc())
            })
            .unwrap_or_else(chrono::Utc::now);
        let duration = entry.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0) as i32;
        let waiting = match entry.get("live_status").and_then(|v| v.as_str()) {
            Some("is_live" | "is_upcoming" | "post_live") => true,
            Some("was_live") => duration <= 0,
            _ => entry.get("is_live").and_then(|v| v.as_bool()).unwrap_or(false),
        };
        Some(VideoDetails {
            waiting,
            thumbnail: video_thumbnail(entry, &id),
            title: text("title"),
            description: text("description"),
            published,
            duration,
            is_short: entry.get("media_type").and_then(|v| v.as_str()) == Some("short"),
            channel: entry.get("channel").or_else(|| entry.get("uploader")).and_then(|v| v.as_str()).unwrap_or("").to_string(),
            id,
        })
    }
}

// Details of recently fetched videos, so a video a subscriber's filter turned down isn't fetched
// again each time its channel's feed changes.
const DETAILS_CACHE_SIZE: usize = 10_000;
static DETAILS_CACHE: std::sync::LazyLock<std::sync::Mutex<HashMap<String, VideoDetails>>> =
    std::sync::LazyLock::new(Default::default);

/// A video that can't be added yet.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Waiting {
    /// Live or still to come.
    Live,
    /// Over, with no recording. Some never get one.
    Ended,
}

/// The videos yt-dlp reported as errors because they haven't started or have no recording yet.
fn waiting_ids(stderr: &str) -> HashMap<String, Waiting> {
    const UPCOMING: &[&str] = &["live event will begin", "premieres in", "premiere will begin"];
    const ENDED: &[&str] = &["live event has ended", "recording is not available"];
    stderr
        .lines()
        .filter_map(|line| line.trim().strip_prefix("ERROR: [youtube] ")?.split_once(": "))
        .filter_map(|(id, reason)| {
            let reason = reason.to_lowercase();
            let is = |list: &[&str]| list.iter().any(|r| reason.contains(r));
            let why = if is(UPCOMING) {
                Waiting::Live
            } else if is(ENDED) {
                Waiting::Ended
            } else {
                return None;
            };
            Some((id.to_string(), why))
        })
        .collect()
}

/// Details of these videos from a single yt-dlp run, and the ones that are live or still to come.
/// Other videos yt-dlp can't read (members-only, private) are left out; Err only when yt-dlp
/// itself failed.
async fn fetch_video_details(ids: &[String]) -> Result<(HashMap<String, VideoDetails>, HashMap<String, Waiting>), AppError> {
    let mut details: HashMap<String, VideoDetails> = {
        let cache = DETAILS_CACHE.lock().unwrap();
        ids.iter().filter_map(|id| cache.get(id).map(|d| (id.clone(), d.clone()))).collect()
    };
    let ids: Vec<&String> = ids.iter().filter(|id| !details.contains_key(*id)).collect();
    if ids.is_empty() {
        return Ok((details, HashMap::new()));
    }
    let urls: Vec<String> = ids.iter().map(|id| format!("https://www.youtube.com/watch?v={}", id)).collect();
    let mut args = vec!["--quiet", "--no-warnings", "--skip-download", "--ignore-errors", "--socket-timeout", "30", "--dump-json"];
    args.extend(urls.iter().map(String::as_str));
    let _permit = crate::services::ytdlp::refresh_permit().await;
    let output = run_ytdlp(&args).await?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    let (live, fetched): (Vec<VideoDetails>, Vec<VideoDetails>) =
        json_lines(&output.stdout).iter().filter_map(VideoDetails::from_json).partition(|d| d.waiting);
    let mut waiting = waiting_ids(&stderr);
    waiting.extend(live.into_iter().map(|d| (d.id, Waiting::Live)));
    // A failing video makes yt-dlp exit non-zero; only a run with no per-video errors to show for
    // it is a broken yt-dlp. Nothing read because YouTube is blocking this server fails too, so the
    // refresh is retried instead of caching a feed that added nothing. Members-only videos and
    // premieres alone are skipped.
    if fetched.is_empty() && waiting.is_empty() && ytdlp_blocked(&stderr) {
        return Err(ytdlp_failure("Couldn't read the channel's new videos", &stderr));
    }
    if !output.status.success() && fetched.is_empty() && waiting.is_empty() && !stderr.contains("ERROR: [youtube]") {
        return Err(AppError::external_error(&format!("yt-dlp video fetch failed: {}", stderr.trim())));
    }
    if fetched.len() + waiting.len() < ids.len() {
        debug!("yt-dlp skipped {} of {} videos: {}", ids.len() - fetched.len() - waiting.len(), ids.len(), stderr.trim());
    }
    {
        let mut cache = DETAILS_CACHE.lock().unwrap();
        if cache.len() + fetched.len() > DETAILS_CACHE_SIZE {
            cache.clear();
        }
        cache.extend(fetched.iter().map(|d| (d.id.clone(), d.clone())));
    }
    details.extend(fetched.into_iter().map(|d| (d.id.clone(), d)));
    Ok((details, waiting))
}

/// Which new videos a channel subscription adds. `None` means no limit.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, utoipa::ToSchema)]
pub struct YouTubeVideoFilter {
    /// Shortest video, in minutes.
    pub min_minutes: Option<i32>,
    /// Longest video, in minutes.
    pub max_minutes: Option<i32>,
    /// Text the title must contain (any case).
    pub title_contains: Option<String>,
    /// Leave Shorts out.
    #[serde(default)]
    pub exclude_shorts: bool,
}

impl YouTubeVideoFilter {
    /// Zeros and blank text mean no limit; Err for values that can't be right.
    pub fn normalized(self) -> Result<YouTubeVideoFilter, AppError> {
        let minutes = |m: Option<i32>| match m {
            Some(m) if m < 0 => Err(AppError::bad_request("Video lengths can't be negative")),
            Some(0) | None => Ok(None),
            Some(m) => Ok(Some(m)),
        };
        let (min_minutes, max_minutes) = (minutes(self.min_minutes)?, minutes(self.max_minutes)?);
        if let (Some(min), Some(max)) = (min_minutes, max_minutes) {
            if min > max {
                return Err(AppError::bad_request("The shortest length is longer than the longest"));
            }
        }
        let title_contains = self.title_contains.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        if title_contains.as_ref().is_some_and(|t| t.chars().count() > 255) {
            return Err(AppError::bad_request("The title filter is too long (255 characters at most)"));
        }
        Ok(YouTubeVideoFilter { min_minutes, max_minutes, title_contains, exclude_shorts: self.exclude_shorts })
    }

    pub fn title_ok(&self, title: &str) -> bool {
        self.title_contains.as_ref().map_or(true, |t| title.to_lowercase().contains(&t.to_lowercase()))
    }

    pub fn shorts_ok(&self, is_short: bool) -> bool {
        !(self.exclude_shorts && is_short)
    }

    /// A video with no known length only passes when no length limit is set.
    pub fn length_ok(&self, seconds: i32) -> bool {
        if self.min_minutes.is_none() && self.max_minutes.is_none() {
            return true;
        }
        seconds > 0
            && self.min_minutes.map_or(true, |m| seconds >= m * 60)
            && self.max_minutes.map_or(true, |m| seconds <= m * 60)
    }
}

/// A channel subscription brought up to date by `process_youtube_channel`.
pub struct ChannelSubscriber {
    pub podcast_id: i32,
    /// Days of videos to keep; 0 or less keeps everything the channel lists.
    pub feed_cutoff: i32,
    pub filter: YouTubeVideoFilter,
}

/// How long a stream yt-dlp can't read any more is still asked for: recordings can take a while.
const WAITING_GRACE_SECS: i64 = 7 * 24 * 3600;

/// Bring a channel's subscriptions up to date with its newest videos: drop videos past each
/// subscriber's cutoff and Shorts a subscriber doesn't want, fetch the details of the listed videos a subscriber is missing and would
/// take (one yt-dlp run, never past the longest cutoff), insert the ones its filter lets through,
/// and download their audio. Returns the inserted rows.
///
/// Live streams and premieres aren't added until their recording is up. They're remembered
/// meanwhile (`YouTubeWaitingVideos`), so they aren't lost when the channel's list moves on.
pub async fn process_youtube_channel(
    state: &AppState,
    subscribers: &[ChannelSubscriber],
    listed: &[ListedVideo],
) -> Result<Vec<crate::handlers::podcasts::Episode>, AppError> {
    let now = chrono::Utc::now();
    let cutoff = |sub: &ChannelSubscriber| (sub.feed_cutoff > 0).then(|| now - chrono::Duration::days(sub.feed_cutoff as i64));
    let in_cutoff = |sub: &ChannelSubscriber, published| cutoff(sub).map_or(true, |c| published > c);

    let shorts: Vec<String> = listed.iter().filter(|v| v.is_short).map(|v| v.id.clone()).collect();
    state.db_pool.mark_youtube_shorts(&shorts).await?;

    let mut have: Vec<HashSet<String>> = Vec::with_capacity(subscribers.len());
    for sub in subscribers {
        if let Some(cutoff) = cutoff(sub) {
            state.db_pool.remove_old_youtube_videos(sub.podcast_id, cutoff).await?;
        }
        if sub.filter.exclude_shorts {
            state.db_pool.remove_unused_shorts(sub.podcast_id).await?;
        }
        have.push(state.db_pool.youtube_video_ids(sub.podcast_id).await?);
    }
    let Some(first_sub) = subscribers.first() else { return Ok(Vec::new()) };
    let feed_id = state.db_pool.feed_of_podcast(first_sub.podcast_id).await?;
    let waiting = state.db_pool.waiting_youtube_videos(feed_id).await?;
    // A waiting video goes by the date it aired, not the one its page was made on.
    let listed: Vec<ListedVideo> = waiting
        .keys()
        .map(|id| ListedVideo { id: id.clone(), title: None, published: None, is_short: shorts.contains(id) })
        .chain(listed.iter().filter(|v| !waiting.contains_key(&v.id)).cloned())
        .collect();
    let missing = |video: &ListedVideo, sub: &ChannelSubscriber, have: &HashSet<String>| {
        !have.contains(&video.id)
            && video.published.map_or(true, |p| in_cutoff(sub, p))
            && video.title.as_deref().map_or(true, |t| sub.filter.title_ok(t))
            && sub.filter.shorts_ok(video.is_short)
    };
    let wanted: Vec<String> = listed
        .iter()
        .filter(|v| subscribers.iter().zip(&have).any(|(sub, have)| missing(v, sub, have)))
        .map(|v| v.id.clone())
        .collect();
    let (mut details, still_waiting) = if wanted.is_empty() { Default::default() } else { fetch_video_details(&wanted).await? };
    for id in &shorts {
        if let Some(d) = details.get_mut(id) {
            d.is_short = true;
        }
    }

    let mut new_episodes = Vec::new();
    let mut arrived = Vec::new();
    let mut stored: HashSet<String> = have.iter().flatten().cloned().collect();
    for (sub, have) in subscribers.iter().zip(&have) {
        let videos: Vec<&VideoDetails> = wanted
            .iter()
            .filter(|id| !have.contains(*id))
            .filter_map(|id| details.get(id))
            .filter(|d| in_cutoff(sub, d.published) && sub.filter.title_ok(&d.title) && sub.filter.length_ok(d.duration))
            .filter(|d| sub.filter.shorts_ok(d.is_short))
            .collect();
        if let Some(first) = videos.first() {
            heal_channel_metadata(state, sub.podcast_id, first).await;
            let inserted = state.db_pool.add_youtube_videos(sub.podcast_id, &videos).await?;
            debug!("Podcast {}: {} new videos", sub.podcast_id, inserted.len());
            stored.extend(videos.iter().map(|d| d.id.clone()));
            // The videos a channel starts out with aren't new.
            if !have.is_empty() {
                arrived.extend(inserted.iter().map(|v| MediaRef::Video(v.episodeid)));
            }
            new_episodes.extend(inserted);
        }
        state.db_pool.update_episode_count(sub.podcast_id).await?;
    }

    let given_up = now.timestamp() - WAITING_GRACE_SECS;
    let settled: Vec<&str> = waiting
        .iter()
        .filter(|(id, last_live)| {
            still_waiting.get(*id) != Some(&Waiting::Live)
                && (details.contains_key(*id) || !wanted.contains(id) || **last_live < given_up)
        })
        .map(|(id, _)| id.as_str())
        .collect();
    let recent = |id: &str| listed.iter().any(|v| v.id == id && v.published.map_or(true, |p| p.timestamp() >= given_up));
    let live: Vec<&str> = still_waiting
        .iter()
        .filter(|(id, why)| **why == Waiting::Live || (!waiting.contains_key(*id) && recent(id)))
        .map(|(id, _)| id.as_str())
        .collect();
    state.db_pool.update_waiting_youtube_videos(feed_id, &live, &settled, now.timestamp()).await?;

    // Audio of the listed videos a subscriber keeps (so never past the longest cutoff).
    let keep: Vec<&str> = listed.iter().map(|v| v.id.as_str()).filter(|id| stored.contains(*id)).collect();
    // A public demo never writes YouTube audio to the server.
    if !state.config.demo.enabled {
        download_missing_audio(state, &keep).await;
        for media in arrived {
            crate::services::transcription::maybe_transcribe_new_episode(state.db_pool.clone(), media, false);
        }
    }

    Ok(new_episodes)
}

// Fill in a podcast's name/artwork if they were empty from a broken initial subscription.
async fn heal_channel_metadata(state: &AppState, podcast_id: i32, video: &VideoDetails) {
    if video.channel.is_empty() && video.thumbnail.is_empty() {
        return;
    }
    let result = dialect_match!(&state.db_pool, {
        pg(pool) => {
            q::query(r#"
                UPDATE "Podcasts"
                SET podcastname = CASE WHEN podcastname = '' OR podcastname IS NULL THEN $2 ELSE podcastname END,
                    artworkurl   = CASE WHEN artworkurl  = '' OR artworkurl  IS NULL THEN $3 ELSE artworkurl  END,
                    author       = CASE WHEN author      = '' OR author      IS NULL THEN $2 ELSE author      END
                WHERE podcastid = $1
            "#)
            .bind(podcast_id)
            .bind(&video.channel)
            .bind(&video.thumbnail)
            .execute(pool)
            .await
            .map(|r| r.rows_affected())
        },
        mysql(pool) => {
            sqlx::query(r#"
                UPDATE Podcasts
                SET PodcastName = CASE WHEN PodcastName = '' OR PodcastName IS NULL THEN ? ELSE PodcastName END,
                    ArtworkURL  = CASE WHEN ArtworkURL  = '' OR ArtworkURL  IS NULL THEN ? ELSE ArtworkURL  END,
                    Author      = CASE WHEN Author      = '' OR Author      IS NULL THEN ? ELSE Author      END
                WHERE PodcastID = ?
            "#)
            .bind(&video.channel)
            .bind(&video.thumbnail)
            .bind(&video.channel)
            .bind(podcast_id)
            .execute(pool)
            .await
            .map(|r| r.rows_affected())
        },
    });
    if let Err(e) = result {
        warn!("Updating metadata of YouTube podcast {} failed: {}", podcast_id, e);
    }
}

// Download the audio of these videos where it isn't on disk yet.
async fn download_missing_audio(state: &AppState, video_ids: &[&str]) {
    let (mut downloaded, mut failed) = (0, 0);
    for video_id in video_ids {
        let output_path = format!("{}/{}.mp3", crate::paths::youtube_downloads_dir(), video_id);
        let output_path_double = format!("{}.mp3", output_path);
        if tokio::fs::metadata(&output_path).await.is_ok() || tokio::fs::metadata(&output_path_double).await.is_ok() {
            continue;
        }
        debug!("Downloading audio of video {} to {}", video_id, output_path);
        let result = {
            let _permit = crate::services::ytdlp::refresh_permit().await;
            download_youtube_audio(video_id, &output_path).await
        };
        match result {
            Ok(_) => {
                downloaded += 1;
                match crate::services::audio_duration::audio_duration(std::path::Path::new(&output_path)) {
                    Some(duration) => {
                        if let Err(e) = state.db_pool.update_youtube_video_duration(video_id, duration).await {
                            warn!("Failed to update duration for video {}: {}", video_id, e);
                        }
                    }
                    None => debug!("Could not read duration from MP3 file: {}", output_path),
                }
            }
            Err(e) => {
                failed += 1;
                let error_msg = e.to_string().to_lowercase();
                if ["members-only", "private", "unavailable"].iter().any(|w| error_msg.contains(w)) {
                    debug!("Skipping video {}: {}", video_id, e);
                } else {
                    warn!("Failed to download video {}: {}", video_id, e);
                }
            }
        }
    }
    if downloaded + failed > 0 {
        debug!("YouTube audio downloads: {} successful, {} failed", downloaded, failed);
    }
}


// Download YouTube audio using yt-dlp binary
pub async fn download_youtube_audio(video_id: &str, output_path: &str) -> Result<(), AppError> {
    // Remove .mp3 extension if present to prevent double extension
    let base_path = if output_path.ends_with(".mp3") {
        &output_path[..output_path.len() - 4]
    } else {
        output_path
    };

    let video_url = format!("https://www.youtube.com/watch?v={}", video_id);

    let bin = ytdlp_binary();
    let output = Command::new(&bin)
        .args(&[
            "--format", "bestaudio/best",
            "--extract-audio",
            "--audio-format", "mp3",
            "--output", base_path,
            "--ignore-errors",
            "--socket-timeout", "30",
            &video_url
        ])
        .output()
        .await
        .map_err(|e| {
            error!("yt-dlp download: failed to execute {} for {}: {}", bin, video_id, e);
            AppError::external_error(&format!("Failed to execute yt-dlp: {}", e))
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        error!("yt-dlp download failed for {}: {}", video_id, stderr.trim());
        return Err(AppError::external_error(&format!("yt-dlp download failed: {}", stderr.trim())));
    }

    Ok(())
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct YouTubeVideoFilterQuery {
    pub podcast_id: i32,
    pub user_id: i32,
}

// The video filter of a YouTube channel subscription.
#[utoipa::path(
    get,
    path = "/youtube_video_filter",
    tag = "youtube",
    summary = "Get a channel's video filter",
    params(YouTubeVideoFilterQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The filter; unset fields mean no limit", body = YouTubeVideoFilter),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not your podcast"),
        (status = 404, description = "No such YouTube channel"),
    ),
)]
pub async fn get_youtube_video_filter(
    State(state): State<AppState>,
    Query(query): Query<YouTubeVideoFilterQuery>,
    headers: HeaderMap,
) -> Result<Json<YouTubeVideoFilter>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    if !crate::handlers::check_user_access(&state, &api_key, query.user_id).await? {
        return Err(AppError::forbidden("You can only see settings of your own podcasts!"));
    }
    if !state.db_pool.owns_youtube_channel(query.podcast_id, query.user_id).await? {
        return Err(AppError::not_found("YouTube channel not found"));
    }
    let mut filters = state.db_pool.youtube_video_filters(&[query.podcast_id]).await?;
    Ok(Json(filters.remove(&query.podcast_id).unwrap_or_default()))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdateYouTubeVideoFilterRequest {
    pub podcast_id: i32,
    pub user_id: i32,
    /// Shortest video to add, in minutes; empty or 0 for no limit.
    pub min_minutes: Option<i32>,
    /// Longest video to add, in minutes; empty or 0 for no limit.
    pub max_minutes: Option<i32>,
    /// Only add videos whose title contains this (any case); empty for all.
    pub title_contains: Option<String>,
    /// Leave Shorts out. Left out itself, the stored choice stays.
    #[serde(default)]
    pub exclude_shorts: Option<bool>,
}

// Set which new videos a YouTube channel subscription adds. Videos already added stay, except
// Shorts nobody has touched when Shorts are left out.
#[utoipa::path(
    post,
    path = "/update_youtube_video_filter",
    tag = "youtube",
    summary = "Set a channel's video filter",
    request_body = UpdateYouTubeVideoFilterRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The filter as stored", body = YouTubeVideoFilter),
        (status = 400, description = "Negative lengths, shortest longer than longest, or title filter too long"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not your podcast"),
        (status = 404, description = "No such YouTube channel"),
    ),
)]
pub async fn update_youtube_video_filter(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UpdateYouTubeVideoFilterRequest>,
) -> Result<Json<YouTubeVideoFilter>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    if !crate::handlers::check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only modify settings of your own podcasts!"));
    }
    let exclude_shorts = match request.exclude_shorts {
        Some(exclude) => exclude,
        None => state
            .db_pool
            .youtube_video_filters(&[request.podcast_id])
            .await?
            .get(&request.podcast_id)
            .is_some_and(|f| f.exclude_shorts),
    };
    let filter = YouTubeVideoFilter {
        min_minutes: request.min_minutes,
        max_minutes: request.max_minutes,
        title_contains: request.title_contains,
        exclude_shorts,
    }
    .normalized()?;
    if !state.db_pool.set_youtube_video_filter(request.podcast_id, request.user_id, &filter).await? {
        return Err(AppError::not_found("YouTube channel not found"));
    }
    if filter.exclude_shorts && state.db_pool.remove_unused_shorts(request.podcast_id).await? > 0 {
        state.db_pool.update_episode_count(request.podcast_id).await?;
    }
    Ok(Json(filter))
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct SponsorBlockSettingsQuery {
    pub user_id: i32,
}

// Whether a user skips SponsorBlock segments in YouTube videos, and which.
#[utoipa::path(
    get,
    path = "/sponsorblock_settings",
    tag = "youtube",
    summary = "Get a user's SponsorBlock settings",
    params(SponsorBlockSettingsQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = SponsorBlockSettings),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's settings"),
    ),
)]
pub async fn get_sponsorblock_settings(
    State(state): State<AppState>,
    Query(query): Query<SponsorBlockSettingsQuery>,
    headers: HeaderMap,
) -> Result<Json<SponsorBlockSettings>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    if !crate::handlers::check_user_access(&state, &api_key, query.user_id).await? {
        return Err(AppError::forbidden("You can only see your own settings!"));
    }
    let (enabled, categories) = sponsorblock::get_settings(&state.db_pool, query.user_id).await?;
    Ok(Json(SponsorBlockSettings { available: sponsorblock::available(&state.config), enabled, categories }))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdateSponsorBlockSettingsRequest {
    pub user_id: i32,
    pub enabled: bool,
    /// Categories to skip (see the settings); left out, the stored ones stay.
    #[serde(default)]
    pub categories: Option<Vec<String>>,
}

// Turn SponsorBlock on or off for a user and pick the categories to skip.
#[utoipa::path(
    post,
    path = "/update_sponsorblock_settings",
    tag = "youtube",
    summary = "Set a user's SponsorBlock settings",
    request_body = UpdateSponsorBlockSettingsRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The settings as stored", body = SponsorBlockSettings),
        (status = 400, description = "Unknown category"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's settings, or SponsorBlock is turned off on this server"),
    ),
)]
pub async fn update_sponsorblock_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UpdateSponsorBlockSettingsRequest>,
) -> Result<Json<SponsorBlockSettings>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    if !crate::handlers::check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only change your own settings!"));
    }
    let available = sponsorblock::available(&state.config);
    if request.enabled && !available {
        return Err(AppError::forbidden("SponsorBlock is turned off on this server"));
    }
    let categories = request.categories.as_deref().map(sponsorblock::normalize_categories).transpose()?;
    sponsorblock::set_settings(&state.db_pool, request.user_id, request.enabled, categories.as_deref()).await?;
    let (enabled, categories) = sponsorblock::get_settings(&state.db_pool, request.user_id).await?;
    Ok(Json(SponsorBlockSettings { available, enabled, categories }))
}

// Check if YouTube channel exists - matches Python api_check_youtube_channel function exactly
#[utoipa::path(
    get,
    path = "/check_youtube_channel",
    tag = "youtube",
    summary = "Check youtube channel",
    params(CheckYouTubeChannelQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn check_youtube_channel(
    State(state): State<AppState>,
    Query(query): Query<CheckYouTubeChannelQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only check for themselves
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != query.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only check channels for yourself!"));
    }

    let exists = state.db_pool.check_youtube_channel(
        query.user_id,
        &query.channel_name,
        &query.channel_url,
    ).await?;

    Ok(Json(serde_json::json!({ "exists": exists })))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ytdlp_bot_check_names_the_blocked_ip() {
        let stderr = "WARNING: [youtube] something\nERROR: [youtube] UCabc: Sign in to confirm you're not a bot. Use --cookies\n";
        let msg = ytdlp_failure("Couldn't read the YouTube channel", stderr).to_string();
        assert!(msg.contains("blocking requests from this server's IP"), "{msg}");
        assert!(msg.contains("ERROR: [youtube] UCabc: Sign in to confirm"), "{msg}");

        let msg = ytdlp_failure("YouTube search failed", "ERROR: Unable to download webpage: timed out\n").to_string();
        assert!(msg.ends_with("YouTube search failed: ERROR: Unable to download webpage: timed out"), "{msg}");
    }

    #[test]
    fn channel_ids_from_feed_urls() {
        assert_eq!(channel_id_from_url("https://www.youtube.com/channel/UCabc"), "UCabc");
        assert_eq!(channel_id_from_url("https://www.youtube.com/channel/UCabc/videos?x=1"), "UCabc");
        assert_eq!(channel_id_from_url("UCabc"), "UCabc");
    }

    #[test]
    fn channel_info_from_channel_page() {
        let page = serde_json::json!({
            "channel": "The Linux Experiment",
            "title": "The Linux Experiment - Home",
            "description": "Making Linux accessible",
            "thumbnails": [
                {"id": "banner_uncropped", "url": "https://example.com/banner"},
                {"id": "avatar_uncropped", "url": "https://example.com/avatar"},
                {"id": "9", "url": "https://example.com/other"}
            ]
        });
        let info = parse_channel_info("UCabc", &page);
        assert_eq!(info["channel_id"], "UCabc");
        assert_eq!(info["name"], "The Linux Experiment");
        assert_eq!(info["description"], "Making Linux accessible");
        assert_eq!(info["thumbnail_url"], "https://example.com/avatar");

        let bare = parse_channel_info("UCabc", &serde_json::json!({"uploader": "Someone", "thumbnails": [{"url": "https://example.com/t"}]}));
        assert_eq!(info.len(), bare.len());
        assert_eq!((bare["name"].as_str(), bare["description"].as_str(), bare["thumbnail_url"].as_str()), ("Someone", "", "https://example.com/t"));
    }

    #[test]
    fn view_counts_dont_change_the_feed_hash() {
        let feed = |views: u32, title: &str| {
            format!("<entry><title>{title}</title><media:community><media:statistics views=\"{views}\"/></media:community></entry>")
        };
        assert_eq!(channel_feed_hash(&feed(1, "A")), channel_feed_hash(&feed(999, "A")));
        assert_ne!(channel_feed_hash(&feed(1, "A")), channel_feed_hash(&feed(1, "B")));
    }

    #[test]
    fn waits_for_recordings() {
        let video = |extra: serde_json::Value| {
            let mut v = serde_json::json!({ "id": "v", "title": "T", "timestamp": 100 });
            v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            VideoDetails::from_json(&v).unwrap()
        };
        assert!(video(serde_json::json!({ "live_status": "is_live", "is_live": true })).waiting);
        assert!(video(serde_json::json!({ "live_status": "is_upcoming" })).waiting);
        assert!(video(serde_json::json!({ "live_status": "post_live", "duration": 60 })).waiting);
        assert!(video(serde_json::json!({ "live_status": "was_live" })).waiting);
        assert!(!video(serde_json::json!({ "live_status": "not_live", "duration": 60 })).waiting);
        assert!(!video(serde_json::json!({})).waiting);
        let done = video(serde_json::json!({ "live_status": "was_live", "duration": 60, "release_timestamp": 200 }));
        assert!(!done.waiting);
        assert_eq!((done.duration, done.published.timestamp()), (60, 200));

        let stderr = "ERROR: [youtube] aa: Premieres in 5 hours\nERROR: [youtube] bb: This live event will begin in 3 days.\n\
            ERROR: [youtube] cc: Join this channel to get access\nERROR: [youtube] dd: This live stream recording is not available.";
        let found = waiting_ids(stderr);
        assert_eq!(found.len(), 3);
        assert_eq!((found["aa"], found["bb"], found["dd"]), (Waiting::Live, Waiting::Live, Waiting::Ended));
    }

    #[test]
    fn video_filters() {
        let any = YouTubeVideoFilter::default();
        assert!(any.length_ok(0) && any.length_ok(30) && any.title_ok("anything"));

        let long = YouTubeVideoFilter { min_minutes: Some(45), ..Default::default() };
        assert!(long.length_ok(45 * 60) && !long.length_ok(45 * 60 - 1));
        assert!(!long.length_ok(0), "unknown length doesn't pass a length limit");
        let short = YouTubeVideoFilter { max_minutes: Some(120), ..Default::default() };
        assert!(short.length_ok(120 * 60) && !short.length_ok(120 * 60 + 1));

        let titled = YouTubeVideoFilter { title_contains: Some("The Standup".into()), ..Default::default() };
        assert!(titled.title_ok("Monday: THE STANDUP #12") && !titled.title_ok("Shorts"));
    }

    #[test]
    fn video_filter_normalization() {
        let f = |min, max, title: &str| YouTubeVideoFilter { min_minutes: min, max_minutes: max, title_contains: Some(title.into()), exclude_shorts: false };
        assert_eq!(f(Some(0), Some(0), "  ").normalized().unwrap(), YouTubeVideoFilter::default());
        assert_eq!(f(Some(5), None, " Pod ").normalized().unwrap().title_contains.as_deref(), Some("Pod"));
        assert!(f(Some(-1), None, "").normalized().is_err());
        assert!(f(Some(60), Some(30), "").normalized().is_err());
        assert!(f(None, None, &"x".repeat(256)).normalized().is_err());
    }

    #[test]
    fn video_ids_from_a_channel_feed() {
        let body = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns:yt="http://www.youtube.com/xml/schemas/2015" xmlns="http://www.w3.org/2005/Atom">
<id>yt:channel:UCabc</id><title>Chan</title>
<entry><id>yt:video:vid1</id><yt:videoId>vid1</yt:videoId><title>One</title><link rel="alternate" href="https://www.youtube.com/watch?v=vid1"/><published>2026-10-20T10:00:00+00:00</published></entry>
<entry><id>yt:video:vid2</id><yt:videoId>vid2</yt:videoId><title>Two</title><link rel="alternate" href="https://www.youtube.com/shorts/vid2"/><published>2026-10-19T10:00:00+00:00</published></entry>
</feed>"#;
        let videos = parse_channel_feed(body).unwrap();
        assert_eq!(videos.len(), 2);
        assert_eq!(videos[0].id, "vid1");
        assert!(!videos[0].is_short && videos[1].is_short);
        assert_eq!(videos[0].title.as_deref(), Some("One"));
        assert_eq!(videos[0].published.unwrap().to_rfc3339(), "2026-10-20T10:00:00+00:00");
        assert!(parse_channel_feed("<html>nope</html>").is_err());
    }
}

#[cfg(test)]
mod channel_ref_tests {
    use super::{parse_channel_ref, ChannelRef};

    const ID: &str = "UCXuqSBlHAE6Xw-yeJA0Tunw";

    #[test]
    fn recognises_channel_references() {
        let id = || Some(ChannelRef::Id(ID.to_string()));
        assert_eq!(parse_channel_ref(ID), id());
        assert_eq!(parse_channel_ref(&format!("https://www.youtube.com/channel/{ID}")), id());
        assert_eq!(parse_channel_ref(&format!("youtube.com/channel/{ID}/videos?x=1")), id());
        let handle = || Some(ChannelRef::Url("https://www.youtube.com/@LinusTechTips".into()));
        assert_eq!(parse_channel_ref("@LinusTechTips"), handle());
        assert_eq!(parse_channel_ref("https://www.youtube.com/@LinusTechTips/videos"), handle());
        assert_eq!(parse_channel_ref("https://m.youtube.com/@LinusTechTips?si=abc"), handle());
        assert_eq!(
            parse_channel_ref("https://youtube.com/c/Some.Name"),
            Some(ChannelRef::Url("https://www.youtube.com/c/Some.Name".into()))
        );
    }

    #[test]
    fn ignores_everything_else() {
        for input in [
            "https://feeds.example.com/podcast.xml",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/channel/not-an-id",
            "https://evil.example/@handle",
            "https://www.youtube.com.evil.example/@handle",
            "@--exec=rm",
            "@bad handle",
        ] {
            assert_eq!(parse_channel_ref(input), None, "{input}");
        }
    }
}
