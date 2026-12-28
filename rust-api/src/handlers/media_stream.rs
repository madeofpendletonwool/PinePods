use std::sync::LazyLock;
use std::time::Duration;

use axum::{
    body::Body,
    http::{header, HeaderMap, Method, Request, StatusCode},
    response::Response,
};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::error::{AppError, AppResult};
use crate::services::{
    audio_only,
    cast::{self, source},
    url_guard,
};

// The caller must authorize access to this path before serving it.
pub(super) async fn serve_episode_file(
    path: &str,
    method: Method,
    headers: &HeaderMap,
) -> Result<Response, AppError> {
    let mut request = Request::builder().method(method.clone()).uri("/");
    for name in [
        header::RANGE,
        header::IF_RANGE,
        header::IF_MODIFIED_SINCE,
        header::IF_NONE_MATCH,
        header::IF_UNMODIFIED_SINCE,
        header::IF_MATCH,
    ] {
        // RFC 9110 defines Range only for GET, including when HEAD probes a file.
        if method != Method::GET && (name == header::RANGE || name == header::IF_RANGE) {
            continue;
        }
        for value in headers.get_all(&name) {
            request = request.header(name.clone(), value);
        }
    }
    let request = request
        .body(Body::empty())
        .map_err(|e| AppError::external_error(format!("Failed to build request: {e}")))?;
    let retry_headers = request.headers().clone();
    let response = ServeFile::new(path)
        .oneshot(request)
        .await
        .map_err(|e| AppError::external_error(format!("Failed to serve file: {e}")))?;
    // ServeFile evaluates cache preconditions but does not implement If-Range.
    // Only a matching strong validator permits combining partial responses.
    if let Some(validator) = headers.get(header::IF_RANGE) {
        let matching = !validator.as_bytes().starts_with(b"W/")
            && (response.headers().get(header::ETAG) == Some(validator)
                || response.headers().get(header::LAST_MODIFIED) == Some(validator));
        if !matching
            && matches!(
                response.status(),
                StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE
            )
        {
            let mut request = Request::builder()
                .method(method)
                .uri("/")
                .body(Body::empty())
                .map_err(|e| AppError::external_error(format!("Failed to build request: {e}")))?;
            *request.headers_mut() = retry_headers;
            request.headers_mut().remove(header::RANGE);
            request.headers_mut().remove(header::IF_RANGE);
            return ServeFile::new(path)
                .oneshot(request)
                .await
                .map(|response| response.map(Body::new))
                .map_err(|e| AppError::external_error(format!("Failed to serve file: {e}")));
        }
    }
    Ok(response.map(Body::new))
}

static MEDIA_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    url_guard::guarded_client()
        .user_agent(crate::services::http::PINEPODS_USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(60))
        .build()
        .expect("media client")
});

/// Serve an episode to a speaker or TV: its file, or what its feed's server sends. `sound_only`
/// takes the sound of a video file. The caller must have checked the link.
pub(super) async fn serve_item(item: &source::Item, sound_only: bool, method: Method, headers: &HeaderMap) -> AppResult<Response> {
    let mut response = match &item.origin {
        source::Origin::File(path) => {
            let sound;
            let path = if sound_only {
                sound = audio_only::sound_of(path).await?;
                &sound
            } else {
                path
            };
            serve_episode_file(&path.to_string_lossy(), method, headers).await?
        }
        source::Origin::Remote { url, login } => pass_on(url, login.as_ref(), item.content_type, method, headers).await?,
    };
    let h = response.headers_mut();
    // The type it was announced with; a file's own guess goes by its name.
    if let (source::Origin::File(_), Ok(value)) = (&item.origin, item.content_type.parse()) {
        h.insert(header::CONTENT_TYPE, value);
    }
    h.insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    h.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    h.insert("transferMode.dlna.org", header::HeaderValue::from_static("Streaming"));
    h.insert("contentFeatures.dlna.org", header::HeaderValue::from_static(cast::upnp::DLNA));
    Ok(response)
}

/// Send an episode that has no file here from its host. The caller must have checked access to it.
pub(super) async fn serve_remote_episode(url: &str, login: Option<&(String, String)>, video: bool, method: Method, headers: &HeaderMap) -> AppResult<Response> {
    let kind = source::content_type(url, video);
    // A stream's playlist names its parts relative to its own address.
    if !url.starts_with("http") || kind == "application/x-mpegurl" {
        return Err(AppError::not_found("Episode not found, or its file is missing"));
    }
    let mut response = pass_on(url, login, kind, method, headers).await?;
    let h = response.headers_mut();
    h.insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    h.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    Ok(response)
}

/// Fetch an episode for a player that can't, or mustn't, do it itself.
async fn pass_on(url: &str, login: Option<&(String, String)>, announced: &str, method: Method, headers: &HeaderMap) -> AppResult<Response> {
    let failed = |why: String| {
        tracing::warn!("Fetching an episode from its host failed: {why}");
        AppError::external_error("The episode couldn't be fetched")
    };
    url_guard::ensure_safe_public_url_async(url).await.map_err(failed)?;
    let ask = async |method: Method| {
        let mut request = MEDIA_CLIENT.request(method, url).header(header::ACCEPT_ENCODING, "identity");
        if let Some((user, password)) = login {
            request = request.basic_auth(user, Some(password));
        }
        for name in [header::RANGE, header::IF_RANGE] {
            if let Some(value) = headers.get(&name) {
                request = request.header(name, value);
            }
        }
        request.send().await.map_err(|e| failed(e.without_url().to_string()))
    };
    let usable = |status: StatusCode| matches!(status, StatusCode::OK | StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE);
    let head = method == Method::HEAD;
    let mut upstream = ask(method).await?;
    if head && !usable(upstream.status()) {
        // Some hosts refuse to be asked about a file they do send.
        upstream = ask(Method::GET).await?;
    }
    let status = upstream.status();
    if !usable(status) {
        return Err(failed(format!("HTTP {status}")));
    }
    let kind = crate::services::http::content_type_of(&upstream);
    if kind.starts_with("text/") || kind.contains("html") || kind.contains("xml") {
        return Err(failed(format!("it's {}", cast::driver::clean_text(&kind, 60))));
    }
    let mut response = Response::builder().status(status);
    let known = ["audio/", "video/", "application/ogg"].iter().any(|k| kind.starts_with(k));
    let kind = if known { kind } else { announced.to_string() };
    response = response.header(header::CONTENT_TYPE, kind);
    for name in [header::CONTENT_LENGTH, header::CONTENT_RANGE, header::ACCEPT_RANGES, header::ETAG, header::LAST_MODIFIED] {
        if let Some(value) = upstream.headers().get(&name) {
            response = response.header(name, value);
        }
    }
    let body = if head { Body::empty() } else { Body::from_stream(upstream.bytes_stream()) };
    response.body(body).map_err(|e| failed(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::to_bytes, http::StatusCode};
    use std::path::PathBuf;

    struct EpisodeFile(PathBuf);

    impl EpisodeFile {
        async fn new() -> Self {
            let path = std::env::temp_dir().join(format!("pinepods-{}.mp3", uuid::Uuid::new_v4()));
            tokio::fs::write(&path, b"0123456789").await.unwrap();
            Self(path)
        }

        async fn request(&self, method: Method, pairs: &[(&str, &str)]) -> Response {
            let mut headers = HeaderMap::new();
            for &(name, value) in pairs {
                headers.append(
                    name.parse::<header::HeaderName>().unwrap(),
                    value.parse().unwrap(),
                );
            }
            serve_episode_file(self.0.to_str().unwrap(), method, &headers)
                .await
                .unwrap()
        }
    }

    impl Drop for EpisodeFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[tokio::test]
    async fn full_file_and_seek_ranges_return_the_requested_bytes() {
        let file = EpisodeFile::new().await;
        let full = file.request(Method::GET, &[]).await;
        assert_eq!(full.status(), StatusCode::OK);
        assert_eq!(full.headers()[header::CONTENT_LENGTH], "10");
        assert_eq!(to_bytes(full.into_body(), 10).await.unwrap(), "0123456789");

        for (range, content_range, expected) in [
            ("bytes=2-5", "bytes 2-5/10", "2345"),
            ("bytes=7-", "bytes 7-9/10", "789"),
            ("bytes=-2", "bytes 8-9/10", "89"),
        ] {
            let response = file.request(Method::GET, &[("range", range)]).await;
            assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(response.headers()[header::CONTENT_RANGE], content_range);
            assert_eq!(to_bytes(response.into_body(), 10).await.unwrap(), expected);
        }
    }

    #[tokio::test]
    async fn head_ignores_bounded_and_unsatisfiable_ranges() {
        let file = EpisodeFile::new().await;
        for range in ["bytes=2-5", "bytes=20-"] {
            let response = file.request(Method::HEAD, &[("range", range)]).await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[header::CONTENT_LENGTH], "10");
            assert!(!response.headers().contains_key(header::CONTENT_RANGE));
            assert!(to_bytes(response.into_body(), 10).await.unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn if_range_requires_a_matching_strong_etag() {
        let file = EpisodeFile::new().await;
        let full = file.request(Method::HEAD, &[]).await;
        let etag = full.headers()[header::ETAG].to_str().unwrap();
        let weak = format!("W/{etag}");
        for (validator, expected) in [
            (etag, StatusCode::PARTIAL_CONTENT),
            (weak.as_str(), StatusCode::OK),
            ("\"stale\"", StatusCode::OK),
        ] {
            let response = file
                .request(
                    Method::GET,
                    &[("range", "bytes=2-5"), ("if-range", validator)],
                )
                .await;
            assert_eq!(response.status(), expected);
            let expected_body = if expected == StatusCode::PARTIAL_CONTENT {
                "2345"
            } else {
                "0123456789"
            };
            assert_eq!(
                to_bytes(response.into_body(), 10).await.unwrap(),
                expected_body
            );
        }
        for (validator, expected) in [
            (etag, StatusCode::RANGE_NOT_SATISFIABLE),
            ("\"stale\"", StatusCode::OK),
        ] {
            let response = file
                .request(
                    Method::GET,
                    &[("range", "bytes=20-"), ("if-range", validator)],
                )
                .await;
            assert_eq!(response.status(), expected);
        }
    }

    #[tokio::test]
    async fn cache_preconditions_take_precedence_over_ranges() {
        let file = EpisodeFile::new().await;
        let full = file.request(Method::HEAD, &[]).await;
        let etag = full.headers()[header::ETAG].to_str().unwrap();
        let cached = file
            .request(
                Method::GET,
                &[("range", "bytes=2-5"), ("if-none-match", etag)],
            )
            .await;
        assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
        let failed = file
            .request(
                Method::GET,
                &[("range", "bytes=2-5"), ("if-match", "\"stale\"")],
            )
            .await;
        assert_eq!(failed.status(), StatusCode::PRECONDITION_FAILED);
    }

    #[tokio::test]
    async fn out_of_bounds_range_is_rejected() {
        let file = EpisodeFile::new().await;
        let response = file.request(Method::GET, &[("range", "bytes=20-")]).await;
        assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes */10");
    }

    #[tokio::test]
    async fn stale_if_range_returns_the_full_resource() {
        let file = EpisodeFile::new().await;
        let response = file
            .request(
                Method::GET,
                &[
                    ("range", "bytes=2-5"),
                    ("if-range", "Thu, 01 Jan 1970 00:00:00 GMT"),
                ],
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!response.headers().contains_key(header::CONTENT_RANGE));
        assert_eq!(
            to_bytes(response.into_body(), 10).await.unwrap(),
            "0123456789"
        );
    }

    #[tokio::test]
    async fn matching_validator_and_head_preserve_file_semantics() {
        let file = EpisodeFile::new().await;
        let response = file.request(Method::HEAD, &[]).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "10");
        let modified = response.headers()[header::LAST_MODIFIED]
            .to_str()
            .unwrap()
            .to_owned();
        assert!(to_bytes(response.into_body(), 10).await.unwrap().is_empty());

        let partial = file
            .request(
                Method::GET,
                &[("range", "bytes=2-5"), ("if-range", &modified)],
            )
            .await;
        assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(to_bytes(partial.into_body(), 10).await.unwrap(), "2345");

        let cached = file
            .request(Method::GET, &[("if-modified-since", &modified)])
            .await;
        assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
        assert!(to_bytes(cached.into_body(), 10).await.unwrap().is_empty());
    }
}
