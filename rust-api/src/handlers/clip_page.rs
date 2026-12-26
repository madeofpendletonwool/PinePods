// The public page of a shared clip, for people without an account, and what it loads. It's drawn
// here rather than by the web app so that chat apps find the title and picture for their previews.
//
// Whoever has the link sees the clip's title, artwork, podcast, episode and audio. Never add
// whose clip it is, its note, transcript words, or an address of the feed or its files.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};

use crate::{
    database::listening_notes::{ListeningNote, NoteItem},
    error::{AppError, AppResult},
    handlers::{media_stream::serve_episode_file, sync_settings::public_server_url},
    services::{
        clips::{self, Asker},
        demo::client_address,
        feed_privacy::is_plain_link,
        note_text::clock,
        rate_limit::RateLimiter,
    },
    AppState,
};

const CSS: &str = include_str!("clip_page/page.css");
const JS: &str = include_str!("clip_page/player.js");
/// Only what this server serves, and no page may frame it.
const POLICY: &str = "default-src 'none'; img-src 'self'; media-src 'self'; style-src 'self'; font-src 'self'; script-src 'self'; \
                      base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// Playing a clip takes a handful of requests.
static PER_VISITOR: RateLimiter<String> = RateLimiter::new(240, Duration::from_secs(60));
/// Visitors can forge the address they're counted by, so all of them together have a limit too.
static TOGETHER: RateLimiter<()> = RateLimiter::new(6000, Duration::from_secs(60));

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/clip/{key}", get(page))
        .route("/clip/{key}/audio.mp3", get(audio))
        .route("/clip/{key}/cover.jpg", get(cover))
        .route("/clip/assets/page.css", get(|| async { asset("text/css; charset=utf-8", CSS) }))
        .route("/clip/assets/player.js", get(|| async { asset("text/javascript; charset=utf-8", JS) }))
}

fn asset(content_type: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, content_type), (header::CACHE_CONTROL, "public, max-age=3600")], body).into_response()
}

fn admit(headers: &HeaderMap) -> AppResult<()> {
    let visitor = client_address(headers).unwrap_or_default().chars().take(64).collect();
    if PER_VISITOR.allow(visitor) && TOGETHER.allow(()) {
        Ok(())
    } else {
        Err(AppError::too_many_requests("Too many requests. Try again in a minute."))
    }
}

/// The clip behind `key` and whose it is.
async fn shared(state: &AppState, key: &str) -> AppResult<(i32, ListeningNote)> {
    let missing = || AppError::not_found("This clip isn't available");
    if key.len() != 32 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(missing());
    }
    state.db_pool.clip_by_share_key(key).await?.ok_or_else(missing)
}

/// Links get passed around, so nothing keeps a copy that outlives one.
fn keep_private(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    headers.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    response
}

async fn audio(State(state): State<AppState>, Path(key): Path<String>, method: Method, headers: HeaderMap) -> AppResult<Response> {
    admit(&headers)?;
    let (user_id, clip) = shared(&state, &key).await?;
    let path = clips::audio(&state.db_pool, user_id, &clip, Asker::Public).await.map_err(|e| {
        tracing::warn!("The audio of shared clip {} isn't available: {}", clip.note_id, e);
        // Why is nobody else's business.
        AppError::service_unavailable("This clip's audio isn't available right now")
    })?;
    // Cutting can take minutes, in which the link may have been removed.
    shared(&state, &key).await?;
    let mut response = serve_episode_file(&path.to_string_lossy(), method, &headers).await?;
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/mpeg"));
    Ok(keep_private(response))
}

async fn cover(State(state): State<AppState>, Path(key): Path<String>, method: Method, headers: HeaderMap) -> AppResult<Response> {
    admit(&headers)?;
    let (_, clip) = shared(&state, &key).await?;
    let (path, kind) = match clips::cover(&state, &clip).await {
        Some(path) => (path.to_string_lossy().into_owned(), "image/jpeg"),
        None => (crate::paths::logo_file(), "image/png"),
    };
    let mut response = serve_episode_file(&path, method, &headers).await?;
    if response.status().is_success() {
        response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    }
    Ok(keep_private(response))
}

/// Words of the page by language: English here, others from the web app's translations.
const ENGLISH: &[(&str, &str)] = &[
    ("play", "Play"),
    ("pause", "Pause"),
    ("position", "Position"),
    ("from", "From {time} in the episode"),
    ("full_episode", "Go to the full episode"),
    ("watch_video", "Watch the full video"),
    ("shared_with", "Shared with"),
    ("no_audio", "The audio isn't available right now. Try again in a few minutes."),
    ("gone_title", "This clip isn't available"),
    ("gone_message", "The link has expired or was removed, or it's incomplete."),
    ("busy_title", "Too many visits"),
    ("busy_message", "Try again in a minute."),
];

type Words = Arc<HashMap<String, String>>;

struct Text {
    lang: String,
    words: Words,
}

impl Text {
    fn get(&self, key: &str) -> &str {
        let english = || ENGLISH.iter().find(|(k, _)| *k == key).map_or("", |(_, v)| v);
        self.words.get(key).map(String::as_str).filter(|v| !v.trim().is_empty()).unwrap_or_else(english)
    }

    /// The first language the browser asks for that there is a translation in.
    async fn for_visitor(headers: &HeaderMap) -> Self {
        let wanted = headers.get(header::ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok()).unwrap_or_default();
        for tag in wanted.split(',').filter_map(|part| part.split(';').next()).map(str::trim).take(5) {
            if tag.is_empty() || tag.len() > 12 || !tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                continue;
            }
            let main = tag.split('-').next().unwrap_or(tag);
            if main.eq_ignore_ascii_case("en") {
                break;
            }
            for lang in [tag, translation_for(tag, main)] {
                if let Some(words) = translated(lang).await {
                    return Self { lang: lang.to_string(), words };
                }
            }
        }
        Self { lang: "en".to_string(), words: Default::default() }
    }
}

/// The translation for a language that has none under its own tag. Browsers name Chinese by its
/// place, the files by its script.
fn translation_for<'a>(tag: &str, main: &'a str) -> &'a str {
    match main.to_ascii_lowercase().as_str() {
        "zh" => {
            let traditional = tag.split('-').any(|part| ["hant", "tw", "hk", "mo"].iter().any(|t| part.eq_ignore_ascii_case(t)));
            if traditional { "zh-Hant" } else { "zh-Hans" }
        }
        "no" => "nb",
        _ => main,
    }
}

/// The page's words in `lang`, None when there are none.
async fn translated(lang: &str) -> Option<Words> {
    static LOADED: LazyLock<Mutex<HashMap<String, Option<Words>>>> = LazyLock::new(Default::default);
    if let Some(known) = LOADED.lock().unwrap_or_else(|e| e.into_inner()).get(lang) {
        return known.clone();
    }
    let file = std::path::Path::new(&crate::paths::translations_dir()).join(format!("{lang}.json"));
    let words = tokio::fs::read(file)
        .await
        .ok()
        .and_then(|json| serde_json::from_slice::<serde_json::Value>(&json).ok())
        .and_then(|all| serde_json::from_value::<HashMap<String, String>>(all.get("clip_page")?.clone()).ok())
        .map(Arc::new);
    let mut loaded = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    if loaded.len() < 200 {
        loaded.insert(lang.to_string(), words.clone());
    }
    words
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Where the whole episode is: its video, or its web page for a public podcast.
async fn episode_link(state: &AppState, clip: &ListeningNote) -> Option<String> {
    let id = clip.episode_id.filter(|_| clip.available)?;
    if clip.item == NoteItem::Video {
        let video = state.db_pool.youtube_id_of(id).await.ok().flatten()?;
        let plain = !video.is_empty() && video.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        return plain.then(|| format!("https://www.youtube.com/watch?v={video}&t={}s", clip.start.unwrap_or(0.0) as i64));
    }
    if clip.private_feed {
        return None;
    }
    state.db_pool.episode_page_link(id).await.ok().flatten().filter(|url| is_plain_link(url))
}

struct Page<'a> {
    text: &'a Text,
    clip: &'a ListeningNote,
    /// This page's address, without the last part's children.
    url: String,
    episode_link: Option<String>,
    peaks: Vec<u8>,
    /// The audio can be sent at once.
    ready: bool,
}

fn wave(peaks: &[u8], class: &str) -> String {
    let flat = [6u8; 48];
    let peaks = if peaks.is_empty() { &flat[..] } else { peaks };
    let bars: String = peaks
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let height = f64::from(*p).max(6.0);
            format!(r#"<rect x="{}" y="{:.1}" width="6" height="{height:.1}" rx="2"/>"#, i * 10, 50.0 - height / 2.0)
        })
        .collect();
    format!(r#"<svg class="{class}" viewBox="0 0 {} 100" preserveAspectRatio="none" aria-hidden="true">{bars}</svg>"#, peaks.len() * 10 - 4)
}

fn head(lang: &str, title: &str, more: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="{lang}" dir="{dir}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex, nofollow">
<title>{title}</title>
<link rel="icon" href="/static/assets/favicon.png">
<link rel="stylesheet" href="/static/fonts/text/fonts.css">
<link rel="stylesheet" href="/clip/assets/page.css">
{more}</head>
"#,
        lang = escape(lang),
        dir = if matches!(lang.split('-').next(), Some("ar" | "fa" | "he" | "ur")) { "rtl" } else { "ltr" },
        title = escape(title),
    )
}

impl Page<'_> {
    fn html(&self) -> String {
        let (clip, text) = (self.clip, self.text);
        let title = clip.title.clone().unwrap_or_default();
        let episode = clip.episode_title.clone().unwrap_or_default();
        let start = clip.start.unwrap_or(0.0);
        let seconds = ((clip.end.unwrap_or(start) - start) * 10.0).round() / 10.0;
        let summary = [episode.as_str(), clip.podcast_name.as_str(), &clock(seconds)]
            .into_iter()
            .filter(|s| !s.is_empty() && *s != title)
            .collect::<Vec<_>>()
            .join(" · ");
        let meta: String = [
            ("og:type", "website"),
            ("og:site_name", clip.podcast_name.as_str()),
            ("og:title", &title),
            ("og:description", &summary),
            ("og:url", &self.url),
            ("og:image", &format!("{}/cover.jpg", self.url)),
            ("og:image:alt", &clip.podcast_name),
            ("og:audio", &format!("{}/audio.mp3", self.url)),
            ("og:audio:type", "audio/mpeg"),
            ("twitter:card", "summary"),
        ]
        .into_iter()
        .map(|(name, value)| {
            let attribute = if name.starts_with("og:") { "property" } else { "name" };
            format!("<meta {attribute}=\"{name}\" content=\"{}\">\n", escape(value))
        })
        .chain([format!("<meta name=\"description\" content=\"{}\">\n", escape(&summary))])
        .collect();
        let path = self.url.rfind("/clip/").map_or("", |i| &self.url[i..]);
        let link = match &self.episode_link {
            Some(url) => {
                let label = text.get(if clip.item == NoteItem::Video { "watch_video" } else { "full_episode" });
                format!("<a class=\"link\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{}</a>\n", escape(url), escape(label))
            }
            None => String::new(),
        };
        let episode_line = if episode.is_empty() || episode == title { String::new() } else { format!("<p class=\"episode\">{}</p>\n", escape(&episode)) };
        format!(
            r#"{head}<body>
<main>
<img class="cover" src="{path}/cover.jpg" alt="">
<h1>{title}</h1>
<p class="podcast">{podcast}</p>
{episode_line}<audio controls preload="{preload}" src="{path}/audio.mp3"></audio>
<div class="player" data-seconds="{seconds:.1}" hidden>
<button type="button" aria-label="{play} / {pause}"><svg class="play" viewBox="0 0 24 24" aria-hidden="true"><path d="M7 4.5v15a1 1 0 0 0 1.5.86l12-7.5a1 1 0 0 0 0-1.72l-12-7.5A1 1 0 0 0 7 4.5z"/></svg><svg class="pause" viewBox="0 0 24 24" aria-hidden="true"><path d="M6 4h4v16H6zM14 4h4v16h-4z"/></svg><span class="spinner"></span></button>
<div class="track" role="slider" tabindex="0" aria-label="{position}" aria-valuemin="0" aria-valuemax="{max}" aria-valuenow="0">{bars}{done}</div>
</div>
<div class="times" hidden><span>0:00</span><span>{length}</span></div>
<p class="error" role="alert" hidden>{no_audio}</p>
<p class="from">{from}</p>
{link}<footer>{shared_with} <a href="https://pinepods.online" target="_blank" rel="noopener noreferrer">PinePods</a></footer>
</main>
<script src="/clip/assets/player.js" defer></script>
</body>
</html>
"#,
            head = head(&text.lang, &format!("{title} · {}", clip.podcast_name), &meta),
            title = escape(&title),
            podcast = escape(&clip.podcast_name),
            preload = if self.ready { "metadata" } else { "none" },
            play = escape(text.get("play")),
            pause = escape(text.get("pause")),
            position = escape(text.get("position")),
            max = seconds.round(),
            bars = wave(&self.peaks, "all"),
            done = wave(&self.peaks, "done"),
            length = clock(seconds),
            no_audio = escape(text.get("no_audio")),
            from = escape(&text.get("from").replace("{time}", &clock(start))),
            shared_with = escape(text.get("shared_with")),
        )
    }
}

fn message(text: &Text, title: &str, words: &str) -> String {
    let (title, words) = (text.get(title), text.get(words));
    format!("{}<body>\n<main>\n<h1>{}</h1>\n<p class=\"gone\">{}</p>\n</main>\n</body>\n</html>\n", head(&text.lang, title, ""), escape(title), escape(words))
}

fn respond(status: StatusCode, html: String) -> Response {
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CONTENT_SECURITY_POLICY, POLICY),
        // The link is the secret, so other sites don't get to see it.
        (header::REFERRER_POLICY, "no-referrer"),
        (header::VARY, "Accept-Language"),
    ];
    keep_private((status, headers, html).into_response())
}

async fn page(State(state): State<AppState>, Path(key): Path<String>, headers: HeaderMap) -> Response {
    let text = Text::for_visitor(&headers).await;
    if admit(&headers).is_err() {
        return respond(StatusCode::TOO_MANY_REQUESTS, message(&text, "busy_title", "busy_message"));
    }
    let clip = match shared(&state, &key).await {
        Ok((_, clip)) => clip,
        Err(AppError::NotFound(_)) => return respond(StatusCode::NOT_FOUND, message(&text, "gone_title", "gone_message")),
        Err(e) => {
            tracing::error!("Opening a shared clip failed: {}", e);
            return respond(StatusCode::INTERNAL_SERVER_ERROR, message(&text, "gone_title", "no_audio"));
        }
    };
    let ready = clips::ready_audio(&clip).await;
    let page = Page {
        text: &text,
        clip: &clip,
        url: clip.share.as_ref().and_then(|s| s.url.clone()).unwrap_or_else(|| format!("{}/clip/{key}", public_server_url(&headers).0)),
        episode_link: episode_link(&state, &clip).await,
        peaks: match &ready {
            Some(path) => clips::peaks(path).await,
            None => Vec::new(),
        },
        ready: ready.is_some(),
    };
    respond(StatusCode::OK, page.html())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_can_not_break_out_of_the_page() {
        assert_eq!(escape(r#"<script>"a" & 'b'"#), "&lt;script&gt;&quot;a&quot; &amp; &#39;b&#39;");
    }

    #[test]
    fn languages_find_their_translation() {
        for (tag, main, file) in [("zh-CN", "zh", "zh-Hans"), ("zh", "zh", "zh-Hans"), ("zh-TW", "zh", "zh-Hant"), ("zh-Hant-HK", "zh", "zh-Hant"), ("no", "no", "nb"), ("de-AT", "de", "de")] {
            assert_eq!(translation_for(tag, main), file, "{tag}");
        }
    }

    #[test]
    fn the_english_words_match_the_translation_file() {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../web/src/translations/en.json");
        let all: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        let words: HashMap<String, String> = serde_json::from_value(all["clip_page"].clone()).unwrap();
        assert_eq!(words, ENGLISH.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
    }
}
