//! Fetching one file to disk, resuming a partial copy with a range request.
//!
//! Next to the partial copy is a note of which file it's a part of, so the rest of
//! another one (a feed that swapped its ads, say) is never added to it.

use std::path::{Path, PathBuf};

use reqwest::StatusCode;
use reqwest::header::{
    CONTENT_RANGE, CONTENT_TYPE, ETAG, HeaderMap, HeaderName, IF_RANGE, LAST_MODIFIED, RANGE,
};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt as _;

#[derive(Debug, Clone, PartialEq)]
pub struct FetchError {
    pub message: String,
    /// False for answers that won't change, like a 404 or a web page instead of audio.
    pub retryable: bool,
}

impl FetchError {
    fn new(message: impl Into<String>, retryable: bool) -> Self {
        Self {
            message: message.into(),
            retryable,
        }
    }
}

#[derive(Debug)]
pub struct Fetched {
    pub bytes: u64,
    pub mime_type: Option<String>,
}

/// Which file a partial copy belongs to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Origin {
    /// Its strong `ETag`, or else its `Last-Modified`.
    tag: Option<String>,
    total: Option<u64>,
    mime_type: Option<String>,
}

impl Origin {
    fn path(part: &Path) -> PathBuf {
        let mut name = part.file_stem().unwrap_or_default().to_os_string();
        name.push(".from");
        name.push(super::index::PART_SUFFIX);
        part.with_file_name(name)
    }

    /// Only when it says enough to recognize the file by.
    async fn load(part: &Path) -> Option<Self> {
        let bytes = tokio::fs::read(Self::path(part)).await.ok()?;
        let origin: Self = serde_json::from_slice(&bytes).ok()?;
        (origin.tag.is_some() || origin.total.is_some()).then_some(origin)
    }

    async fn save(&self, part: &Path) {
        let Ok(json) = serde_json::to_vec(self) else {
            return;
        };
        if let Err(e) = tokio::fs::write(Self::path(part), json).await {
            tracing::debug!("a partial download will start over if interrupted: {e}");
        }
    }

    /// Whether an answer that continues at `start` is about the same file.
    fn continues(&self, start: u64, headers: &HeaderMap) -> bool {
        let (from, total) = content_range(headers);
        from == Some(start)
            && (self.total.is_none() || total.is_none() || self.total == total)
            && (self.tag.is_none() || tag(headers).is_none() || self.tag == tag(headers))
            && (self.total.is_some() && total.is_some() || self.tag.is_some())
    }
}

/// Deletes the note next to `part`.
pub fn forget(part: &Path) {
    super::remove_file(&Origin::path(part));
}

fn text(headers: &HeaderMap, name: HeaderName) -> Option<String> {
    Some(headers.get(name)?.to_str().ok()?.to_string())
}

fn tag(headers: &HeaderMap) -> Option<String> {
    text(headers, ETAG)
        .filter(|t| !t.starts_with("W/"))
        .or_else(|| text(headers, LAST_MODIFIED))
}

/// Where the answer starts and how long the whole file is.
fn content_range(headers: &HeaderMap) -> (Option<u64>, Option<u64>) {
    let Some(range) = text(headers, CONTENT_RANGE) else {
        return (None, None);
    };
    let (part, total) = range
        .trim_start_matches("bytes")
        .trim()
        .split_once('/')
        .unwrap_or_default();
    let start = part.split('-').next().and_then(|v| v.parse().ok());
    (start, total.parse().ok())
}

/// Downloads `url` into `part`, continuing from what's already there when the server
/// supports ranges. `progress` gets (bytes so far, total if known).
///
/// `url` may carry the API key (the server's stream URL), so errors are reported
/// without it.
pub async fn fetch(
    http: &crate::net::Client,
    url: &str,
    part: &Path,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<Fetched, FetchError> {
    let mut have = tokio::fs::metadata(part)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    let origin = Origin::load(part).await;
    if origin.is_none() {
        have = 0;
    }
    let origin = origin.unwrap_or_default();
    let ask = |have: u64| {
        let mut request = http.get(url);
        if have > 0 {
            request = request.header(RANGE, format!("bytes={have}-"));
            if let Some(tag) = &origin.tag {
                request = request.header(IF_RANGE, tag);
            }
        }
        request.send()
    };
    let failed = |e| FetchError::new(network_message(e), true);
    let mut response = ask(have).await.map_err(failed)?;
    if response.status() == StatusCode::PARTIAL_CONTENT
        && have > 0
        && !origin.continues(have, response.headers())
    {
        tracing::info!("the file changed since the download began; starting over");
        have = 0;
        response = ask(have).await.map_err(failed)?;
    }
    let status = response.status();

    // A finished part file: the server says there's nothing after it.
    if status == StatusCode::RANGE_NOT_SATISFIABLE && have > 0 {
        let total = content_range(response.headers()).1;
        if total == Some(have) && origin.total.is_none_or(|t| t == have) {
            forget(part);
            return Ok(Fetched {
                bytes: have,
                mime_type: origin.mime_type,
            });
        }
        forget(part);
        let _ = tokio::fs::remove_file(part).await;
        return Err(FetchError::new("the partial download didn't match", true));
    }
    if !status.is_success() {
        let retryable = status.is_server_error()
            || status == StatusCode::TOO_MANY_REQUESTS
            || status == StatusCode::REQUEST_TIMEOUT;
        return Err(FetchError::new(
            format!("the server answered {status}"),
            retryable,
        ));
    }
    let mime_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    // A feed URL that leads to a web page (a paywall, a YouTube watch page) isn't audio.
    if mime_type
        .as_deref()
        .is_some_and(|m| m.starts_with("text/html"))
    {
        return Err(FetchError::new(
            "the episode's link is a web page, not audio",
            false,
        ));
    }

    // A playlist names the audio's pieces; saving it saves no audio.
    let kind = mime_type
        .as_deref()
        .and_then(|m| m.split(';').next())
        .map(|m| m.trim().to_ascii_lowercase());
    if crate::audio::is_hls(url_extension(url).as_deref(), kind.as_deref()) {
        return Err(FetchError::new(
            "this episode is a stream, which can't be downloaded",
            false,
        ));
    }

    let resuming = status == StatusCode::PARTIAL_CONTENT && have > 0;
    let start = if resuming { have } else { 0 };
    let total = response.content_length().map(|len| start + len);
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(resuming)
        .truncate(!resuming)
        .open(part)
        .await
        .map_err(|e| FetchError::new(format!("couldn't write the file: {e}"), false))?;
    if !resuming {
        // Only once what was there before is gone.
        let origin = Origin {
            tag: tag(response.headers()),
            total,
            mime_type: mime_type.clone(),
        };
        origin.save(part).await;
    }

    let mut received = start;
    progress(received, total);
    loop {
        let chunk = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(e) => {
                // Keep what arrived, so the next attempt picks up from here.
                let _ = file.flush().await;
                return Err(FetchError::new(network_message(e.into()), true));
            }
        };
        file.write_all(&chunk)
            .await
            .map_err(|e| FetchError::new(format!("couldn't write the file: {e}"), false))?;
        received += chunk.len() as u64;
        progress(received, total);
    }
    file.flush()
        .await
        .map_err(|e| FetchError::new(format!("couldn't write the file: {e}"), false))?;
    file.sync_all().await.ok();

    if total.is_some_and(|t| received < t) {
        return Err(FetchError::new("the connection closed early", true));
    }
    forget(part);
    if received == 0 {
        return Err(FetchError::new("the server sent an empty file", false));
    }
    Ok(Fetched {
        bytes: received,
        mime_type,
    })
}

fn url_extension(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    Some(path.rsplit_once('.')?.1.to_ascii_lowercase())
}

fn network_message(e: crate::net::NetError) -> String {
    format!("couldn't reach the audio: {}", e.without_url())
}
