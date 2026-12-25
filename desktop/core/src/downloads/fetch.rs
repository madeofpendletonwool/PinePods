//! Fetching one file to disk, resuming a partial copy with a range request.

use std::path::Path;

use reqwest::StatusCode;
use reqwest::header::{CONTENT_RANGE, CONTENT_TYPE, RANGE};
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
    let have = tokio::fs::metadata(part)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    let mut request = http.get(url);
    if have > 0 {
        request = request.header(RANGE, format!("bytes={have}-"));
    }
    let mut response = request
        .send()
        .await
        .map_err(|e| FetchError::new(network_message(e), true))?;
    let status = response.status();

    // A finished part file: the server says there's nothing after it.
    if status == StatusCode::RANGE_NOT_SATISFIABLE && have > 0 {
        let total = response
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit('/').next())
            .and_then(|v| v.parse::<u64>().ok());
        if total == Some(have) {
            return Ok(Fetched {
                bytes: have,
                mime_type: None,
            });
        }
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
