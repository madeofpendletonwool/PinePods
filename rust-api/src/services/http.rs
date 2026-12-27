// Shared outbound HTTP clients. A reqwest::Client holds a connection pool, so building one per
// request (what the refresh path used to do) threw away keep-alive and TLS sessions on every
// feed. These are process-wide and cheap to clone; DatabasePool methods use them directly since
// they have no AppState.

use std::sync::LazyLock;
use std::time::Duration;

pub const PINEPODS_USER_AGENT: &str = "PinePods/1.0";

/// Some hosts block podcast-app user agents; feeds retry once with this on 403/406.
pub const BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

const FEED_TIMEOUT: Duration = Duration::from_secs(30);
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

static FEED_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| feed_builder(PINEPODS_USER_AGENT).build().expect("feed HTTP client"));

static BROWSER_FEED_CLIENT: LazyLock<reqwest::Client> =
    LazyLock::new(|| feed_builder(BROWSER_USER_AGENT).build().expect("browser feed HTTP client"));

static PROBE_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    crate::services::url_guard::guarded_client()
        .user_agent(BROWSER_USER_AGENT)
        .timeout(PROBE_TIMEOUT)
        // HEAD probes read Content-Length, which reqwest drops when it decodes a compressed body.
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .build()
        .expect("probe HTTP client")
});

static SERVICE_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .user_agent(PINEPODS_USER_AGENT)
        .timeout(FEED_TIMEOUT)
        .build()
        .expect("service HTTP client")
});

fn feed_builder(user_agent: &str) -> reqwest::ClientBuilder {
    // gzip/brotli/deflate/zstd are enabled crate-wide, so Accept-Encoding is sent and bodies are
    // decoded transparently.
    crate::services::url_guard::guarded_client()
        .user_agent(user_agent)
        .timeout(FEED_TIMEOUT)
}

/// A podcast's stored feed login, or None when there isn't one. Blank fields count as absent:
/// sending `Authorization: Basic Og==` for a public feed gets a 401 from some hosts (#1128).
pub fn feed_credentials<'a>(username: Option<&'a str>, password: Option<&'a str>) -> Option<(&'a str, &'a str)> {
    let username = username.unwrap_or_default();
    let password = password.unwrap_or_default();
    (!username.trim().is_empty() || !password.is_empty()).then_some((username, password))
}

/// The feed login for a request to `target_url`, only when that address is on the feed's own site,
/// so a feed can't point an enclosure elsewhere and collect the login.
pub fn feed_credentials_for<'a>(
    target_url: &str,
    feed_url: &str,
    username: Option<&'a str>,
    password: Option<&'a str>,
) -> Option<(&'a str, &'a str)> {
    let creds = feed_credentials(username, password)?;
    (site_of(target_url)? == site_of(feed_url)?).then_some(creds)
}

/// Host with only its last two labels kept (feeds.example.com and media.example.com match);
/// IP addresses and single-label hosts as they are.
fn site_of(raw_url: &str) -> Option<String> {
    let url = url::Url::parse(raw_url).ok()?;
    match url.host()? {
        url::Host::Domain(d) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            let labels: Vec<&str> = d.split('.').collect();
            Some(labels[labels.len().saturating_sub(2)..].join("."))
        }
        other => Some(other.to_string()),
    }
}

/// RSS feed fetches: PinePods UA, 30s timeout, redirects re-checked by the SSRF guard.
pub fn feed_client() -> &'static reqwest::Client {
    &FEED_CLIENT
}

/// Feed fetches retried with a browser UA after a 403/406.
pub fn browser_feed_client() -> &'static reqwest::Client {
    &BROWSER_FEED_CLIENT
}

/// HEAD requests against enclosure URLs (duration estimates): 10s timeout, no decompression.
pub fn probe_client() -> &'static reqwest::Client {
    &PROBE_CLIENT
}

/// Calls to user-configured services (ntfy, Gotify). These are often on the LAN, so redirects are
/// not SSRF-guarded; callers set a per-request timeout.
pub fn service_client() -> &'static reqwest::Client {
    &SERVICE_CLIENT
}

/// Builder for clients that need their own state, e.g. a cookie jar per sync run.
pub fn sync_client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(PINEPODS_USER_AGENT)
        .timeout(FEED_TIMEOUT)
        .cookie_store(true)
}

/// Largest feed read when adding a podcast or one of its episodes.
pub const MAX_FEED_BYTES: usize = 64 * 1024 * 1024;

/// A response body as text, or `None` when it's longer than `max` bytes.
pub async fn text_up_to(response: reqwest::Response, max: usize) -> reqwest::Result<Option<String>> {
    if response.content_length().is_some_and(|n| n > max as u64) {
        return Ok(None);
    }
    let content_type = content_type_of(&response);
    let (body, whole) = read_up_to(response, max).await?;
    Ok(whole.then(|| decode_text(&body, &content_type)))
}

/// At most `max` bytes of a response body, and whether that was all of it.
pub async fn read_up_to(mut response: reqwest::Response, max: usize) -> reqwest::Result<(Vec<u8>, bool)> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        let room = max - body.len();
        if chunk.len() > room {
            body.extend_from_slice(&chunk[..room]);
            return Ok((body, false));
        }
        body.extend_from_slice(&chunk);
    }
    Ok((body, true))
}

/// The `Content-Type` header in lower case, or "".
pub fn content_type_of(response: &reqwest::Response) -> String {
    let header = response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok());
    header.unwrap_or_default().trim().to_ascii_lowercase()
}

/// Text in the charset its `Content-Type` names, UTF-8 when it names none.
pub fn decode_text(body: &[u8], content_type: &str) -> String {
    let charset = content_type.split(';').filter_map(|p| p.trim().strip_prefix("charset=")).next();
    let encoding = charset
        .and_then(|c| encoding_rs::Encoding::for_label(c.trim_matches(['"', '\'']).as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    encoding.decode(body).0.into_owned()
}

/// Longest `Retry-After` we honour; anything beyond is clamped.
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// Parse a `Retry-After` header (delta-seconds or an HTTP date) into a wait from now.
pub fn parse_retry_after(value: &str, now: chrono::DateTime<chrono::Utc>) -> Option<Duration> {
    let value = value.trim();
    let wait = if let Ok(secs) = value.parse::<u64>() {
        Duration::from_secs(secs)
    } else {
        let at = chrono::DateTime::parse_from_rfc2822(value).ok()?.with_timezone(&chrono::Utc);
        (at - now).to_std().unwrap_or(Duration::ZERO)
    };
    Some(wait.min(MAX_RETRY_AFTER))
}

/// Hex SHA-256 of a feed body, compared across refreshes to skip unchanged feeds whose host
/// sends no usable ETag/Last-Modified.
pub fn content_hash(body: &str) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(body.as_bytes()))
}

#[cfg(test)]
mod tests {

    #[test]
    fn feed_login_only_goes_to_the_feeds_site() {
        let creds = (Some("user"), Some("pass"));
        let feed = "https://feeds.example.com/private.xml";
        assert_eq!(feed_credentials_for("https://media.example.com/a.mp3", feed, creds.0, creds.1), Some(("user", "pass")));
        assert_eq!(feed_credentials_for("https://FEEDS.example.com/a.mp3", feed, creds.0, creds.1), Some(("user", "pass")));
        assert_eq!(feed_credentials_for("https://example.net/a.mp3", feed, creds.0, creds.1), None);
        assert_eq!(feed_credentials_for("https://example.com.evil.test/a.mp3", feed, creds.0, creds.1), None);
        assert_eq!(feed_credentials_for("http://10.0.0.5/a.mp3", "http://10.0.0.5:8080/feed", creds.0, creds.1), Some(("user", "pass")));
        assert_eq!(feed_credentials_for("http://10.0.0.6/a.mp3", "http://10.0.0.5/feed", creds.0, creds.1), None);
        assert_eq!(feed_credentials_for("not a url", feed, creds.0, creds.1), None);
    }

    #[test]
    fn blank_feed_credentials_are_none() {
        assert_eq!(feed_credentials(None, None), None);
        assert_eq!(feed_credentials(Some(""), Some("")), None);
        assert_eq!(feed_credentials(Some("  "), None), None);
        assert_eq!(feed_credentials(Some("user"), Some("")), Some(("user", "")));
        assert_eq!(feed_credentials(Some(""), Some("token")), Some(("", "token")));
        assert_eq!(feed_credentials(Some("user"), Some("pass")), Some(("user", "pass")));
    }
    use super::*;

    #[test]
    fn retry_after_seconds_and_dates() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-10-21T12:00:00Z").unwrap().with_timezone(&chrono::Utc);
        assert_eq!(parse_retry_after("120", now), Some(Duration::from_secs(120)));
        assert_eq!(parse_retry_after(" 0 ", now), Some(Duration::ZERO));
        assert_eq!(parse_retry_after("Wed, 21 Oct 2026 12:05:00 GMT", now), Some(Duration::from_secs(300)));
        assert_eq!(parse_retry_after("Wed, 21 Oct 2026 11:00:00 GMT", now), Some(Duration::ZERO), "past dates mean now");
        assert_eq!(parse_retry_after("999999999", now), Some(MAX_RETRY_AFTER));
        assert_eq!(parse_retry_after("soon", now), None);
    }

    #[test]
    fn content_hash_is_stable_hex_sha256() {
        assert_eq!(content_hash("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
