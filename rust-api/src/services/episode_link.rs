//! Finding the one episode a link the user pasted points at: an audio or video file, an item of
//! a podcast feed, or a web page about an episode.
//!
//! The server fetches an address a person typed, and then addresses that page names, so every
//! request goes through [`fetch`]: the outbound guard (redirects included), http(s) only, and
//! limits on time and size. Nothing of the page is trusted: text comes out plain and shortened,
//! and only http(s) links are kept.

use std::time::Duration;

use reqwest::Url;
use serde::Serialize;

use crate::database::{DatabasePool, EpisodeData};
use crate::services::http::{content_type_of, decode_text, read_up_to, text_up_to};
use crate::services::search_text::plain_text;
use crate::services::url_guard;

/// The feed address of the podcast row holding a user's episodes that came without a feed. Not a
/// web address, so it is the user's own (see `feeds::credential_key`) and never fetched or shared.
pub const SINGLE_EPISODES_FEED: &str = "single://episodes";
pub const SINGLE_EPISODES_NAME: &str = "Single episodes";

/// The part of a page that is read. What identifies an episode is near the top.
const MAX_PAGE_BYTES: usize = 3 * 1024 * 1024;
const MAX_FEED_BYTES: usize = 32 * 1024 * 1024;
/// The part of an audio file read for its tags.
const MAX_TAG_BYTES: usize = 512 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(45);
/// Feeds and audio addresses tried for one page.
const MAX_FEEDS: usize = 3;
const MAX_AUDIO: usize = 4;
/// Newest episodes listed when the link is a whole podcast.
const MAX_LISTED: usize = 50;

pub const MAX_URL: usize = 4096;
pub const MAX_TITLE: usize = 300;
pub const MAX_DESCRIPTION: usize = 5000;

/// An episode a link leads to. All text is plain text.
#[derive(Debug, Clone, Default, PartialEq, Serialize, utoipa::ToSchema)]
pub struct LinkedEpisode {
    pub title: String,
    pub podcast_title: Option<String>,
    pub description: Option<String>,
    pub artwork_url: Option<String>,
    pub audio_url: String,
    /// Seconds, when known.
    pub duration: Option<i32>,
    /// When it was published (RFC 3339), when known.
    pub pub_date: Option<String>,
    pub is_video: bool,
    /// The podcast's feed, when the episode is in one: keep it with `resolve_feed_episode`.
    /// Otherwise keep it with `add_single_episode`.
    pub feed_url: Option<String>,
    /// The page or file the link led to.
    pub page_url: Option<String>,
}

/// What a link turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    /// One episode.
    Episode,
    /// A podcast: its newest episodes, to pick from.
    Podcast,
    /// Nothing playable.
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Serialize, utoipa::ToSchema)]
pub struct LinkResult {
    pub kind: LinkKind,
    pub episodes: Vec<LinkedEpisode>,
}

impl LinkResult {
    fn nothing() -> Self {
        Self { kind: LinkKind::Nothing, episodes: Vec::new() }
    }

    fn episode(episode: LinkedEpisode) -> Self {
        Self { kind: LinkKind::Episode, episodes: vec![episode] }
    }
}

/// Why a link couldn't be opened.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    #[error("That isn't a web address")]
    Invalid,
    /// The outbound guard refused it. The reason stays in the log: it names internal addresses.
    #[error("The server isn't allowed to open that address")]
    Blocked,
    #[error("The server couldn't open that address")]
    Unreachable,
    #[error("The site answered with an error (HTTP {0})")]
    Status(u16),
}

static CLIENT: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
    url_guard::guarded_client()
        .user_agent(crate::services::http::BROWSER_USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .timeout(REQUEST_TIMEOUT)
        .build()
        .expect("link HTTP client")
});

/// The http(s) address a person typed; `https://` may be left out.
pub fn parse_link(raw: &str) -> Result<Url, LinkError> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_URL || raw.contains(char::is_whitespace) {
        return Err(LinkError::Invalid);
    }
    let url = match Url::parse(raw) {
        Ok(url) if raw.contains("://") => url,
        _ => Url::parse(&format!("https://{raw}")).map_err(|_| LinkError::Invalid)?,
    };
    if !matches!(url.scheme(), "http" | "https") || !url.host_str().is_some_and(|h| h.contains(['.', ':']) || h == "localhost") {
        return Err(LinkError::Invalid);
    }
    Ok(url)
}

/// GET `url` through the outbound guard.
async fn fetch(url: &Url) -> Result<reqwest::Response, LinkError> {
    if let Err(reason) = url_guard::ensure_safe_public_url_async(url.as_str()).await {
        tracing::info!("Not opening a linked address: {}", reason);
        return Err(if reason.contains("could not resolve") { LinkError::Unreachable } else { LinkError::Blocked });
    }
    let response = CLIENT
        .get(url.clone())
        .header(reqwest::header::ACCEPT, "text/html,application/xhtml+xml,application/rss+xml,application/xml;q=0.9,audio/*,video/*,*/*;q=0.8")
        .send()
        .await
        .map_err(|e| {
            tracing::info!("Opening a linked address failed: {}", e);
            // A redirect target the guard's resolver turned down is a connection error here.
            LinkError::Unreachable
        })?;
    let status = response.status();
    if status.is_redirection() {
        // The guard stops at a redirect it won't follow.
        return Err(LinkError::Blocked);
    }
    if !status.is_success() {
        return Err(LinkError::Status(status.as_u16()));
    }
    Ok(response)
}

/// Whether a response with this type, at this address, is audio or video; `Some(true)` for video.
fn media_kind(content_type: &str, url: &Url) -> Option<bool> {
    let mime = content_type.split(';').next().unwrap_or_default().trim();
    let path = url.path().to_ascii_lowercase();
    let extension = path.rsplit_once('.').map_or("", |(_, e)| e);
    let by_name = match extension {
        "mp3" | "m4a" | "m4b" | "aac" | "ogg" | "oga" | "opus" | "flac" | "wav" | "m3u8" => Some(false),
        "mp4" | "m4v" | "webm" | "mov" => Some(true),
        _ => None,
    };
    match mime {
        _ if mime.starts_with("audio/") => Some(false),
        _ if mime.starts_with("video/") => Some(true),
        "application/ogg" | "application/vnd.apple.mpegurl" | "application/x-mpegurl" => Some(false),
        "" | "application/octet-stream" | "binary/octet-stream" | "application/mp4" | "application/force-download" => by_name,
        _ => None,
    }
}

fn is_feed(text: &str) -> bool {
    let start: String = text.trim_start_matches('\u{feff}').chars().take(2000).collect::<String>().to_ascii_lowercase();
    ["<rss", "<feed", "<rdf:rdf"].iter().any(|tag| start.contains(tag)) && !start.contains("<html")
}

/// Find what `raw` links to.
pub async fn find(db: &DatabasePool, raw: &str) -> Result<LinkResult, LinkError> {
    let link = parse_link(raw)?;
    tokio::time::timeout(TOTAL_TIMEOUT, find_at(db, link)).await.unwrap_or(Err(LinkError::Unreachable))
}

async fn find_at(db: &DatabasePool, link: Url) -> Result<LinkResult, LinkError> {
    let response = fetch(&link).await?;
    let mut landed = response.url().clone();
    if landed.fragment().is_none() {
        landed.set_fragment(link.fragment());
    }
    let content_type = content_type_of(&response);

    if let Some(is_video) = media_kind(&content_type, &landed) {
        return Ok(LinkResult::episode(media_file(response, &link, is_video).await));
    }
    let mime = content_type.split(';').next().unwrap_or_default().trim().to_string();
    let readable = mime.is_empty() || mime.starts_with("text/") || mime.ends_with("xml");
    if !readable {
        return Ok(LinkResult::nothing());
    }
    let (body, _) = read_up_to(response, if mime.contains("html") { MAX_PAGE_BYTES } else { MAX_FEED_BYTES })
        .await
        .map_err(|_| LinkError::Unreachable)?;
    let text = decode_text(&body, &content_type);
    drop(body);

    if is_feed(&text) {
        let Some(feed) = Feed::parse(db, link.as_str(), &text).await else { return Ok(LinkResult::nothing()) };
        let page = Page { links: vec![landed.clone(), link.clone()], guids: landed.fragment().map(str::to_string).into_iter().collect(), ..Default::default() };
        return Ok(match (feed.find(&page), feed.episodes.is_empty()) {
            (Some(episode), _) if landed.fragment().is_some() => LinkResult::episode(episode),
            (_, true) => LinkResult::nothing(),
            _ => LinkResult { kind: LinkKind::Podcast, episodes: feed.newest() },
        });
    }

    let mut text = text;
    if text.len() > MAX_PAGE_BYTES {
        text.truncate(text.floor_char_boundary(MAX_PAGE_BYTES));
    }
    let base = landed.clone();
    let mut page = tokio::task::spawn_blocking(move || Page::parse(&text, &base)).await.map_err(|_| LinkError::Unreachable)?;
    page.links.push(landed.clone());
    page.links.push(link);

    let mut listed = None;
    for feed_url in page.feeds.iter().take(MAX_FEEDS) {
        let Some(feed) = Feed::fetch(db, feed_url).await else { continue };
        if let Some(mut episode) = feed.find(&page) {
            episode.page_url = Some(landed.to_string());
            return Ok(LinkResult::episode(episode));
        }
        if listed.is_none() && !feed.episodes.is_empty() {
            listed = Some(feed.newest());
        }
    }
    for audio in page.audio.iter().take(MAX_AUDIO) {
        let Ok(response) = fetch(audio).await else { continue };
        let Some(is_video) = media_kind(&content_type_of(&response), response.url()) else { continue };
        return Ok(LinkResult::episode(page.standalone(audio, &landed, is_video)));
    }
    Ok(match listed {
        Some(episodes) => LinkResult { kind: LinkKind::Podcast, episodes },
        None => LinkResult::nothing(),
    })
}

/// A linked file, named by its own tags or else its file name.
async fn media_file(response: reqwest::Response, link: &Url, is_video: bool) -> LinkedEpisode {
    let landed = response.url().clone();
    let mut episode = LinkedEpisode { title: file_title(link), audio_url: link.to_string(), is_video, ..Default::default() };
    let is_mp3 = content_type_of(&response).contains("mp") && !is_video;
    if is_mp3 {
        if let Ok((start, _)) = read_up_to(response, MAX_TAG_BYTES).await {
            if start.starts_with(b"ID3") {
                use id3::TagLike;
                let tag = match id3::Tag::read_from2(std::io::Cursor::new(&start)) {
                    Ok(tag) => Some(tag),
                    Err(e) => e.partial_tag,
                };
                if let Some(tag) = tag {
                    if let Some(title) = tag.title().and_then(|t| clean(t, MAX_TITLE)) {
                        episode.title = title;
                    }
                    episode.podcast_title = tag.album().or(tag.artist()).and_then(|t| clean(t, MAX_TITLE));
                }
            }
        }
    }
    if episode.title.is_empty() {
        episode.title = landed.host_str().unwrap_or_default().to_string();
    }
    episode
}

/// A title from an address: its file name without the extension.
pub fn file_title(url: &Url) -> String {
    let name = url.path_segments().and_then(|mut s| s.next_back()).unwrap_or_default();
    let name = urlencoding::decode_binary(name.as_bytes());
    let name = String::from_utf8_lossy(&name);
    let stem = name.rsplit_once('.').map_or(name.as_ref(), |(s, _)| s);
    clean(&stem.replace('_', " "), MAX_TITLE).unwrap_or_else(|| url.host_str().unwrap_or_default().to_string())
}

/// Plain, single-spaced text of at most `max` characters; None when there is none.
pub fn clean(text: &str, max: usize) -> Option<String> {
    let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > max {
        text = text.chars().take(max - 1).collect::<String>().trim_end().to_string() + "…";
    }
    (!text.is_empty()).then_some(text)
}

/// `raw` (relative to `base`) as an http(s) address.
fn web_url(base: &Url, raw: &str) -> Option<Url> {
    let url = base.join(raw.trim()).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.has_host() && url.as_str().len() <= MAX_URL).then_some(url)
}

/// Titles compared without case, spacing or punctuation.
fn title_key(title: &str) -> String {
    title.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Addresses compared without scheme, `www.`, a trailing slash, tracking parameters or fragment.
fn link_key(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let mut key = format!("{}{}", host.trim_start_matches("www."), url.path().trim_end_matches('/'));
    let mut query: Vec<String> = url
        .query_pairs()
        .filter(|(k, _)| !k.starts_with("utm_") && !matches!(k.as_ref(), "fbclid" | "gclid" | "mc_cid" | "mc_eid" | "ref" | "source"))
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    query.sort();
    if !query.is_empty() {
        key.push('?');
        key.push_str(&query.join("&"));
    }
    key
}

/// Audio addresses compared without scheme or query, which hosts fill with tokens.
fn audio_key(url: &Url) -> String {
    format!("{}{}", url.host_str().unwrap_or_default().to_ascii_lowercase(), url.path())
}

// ---------------------------------------------------------------------------------------------
// Feeds
// ---------------------------------------------------------------------------------------------

struct Feed {
    url: String,
    title: Option<String>,
    episodes: Vec<EpisodeData>,
    /// Each item's page address, with its GUID and title.
    links: Vec<(Url, Option<String>, String)>,
}

impl Feed {
    async fn fetch(db: &DatabasePool, url: &Url) -> Option<Feed> {
        let response = fetch(url).await.ok()?;
        let text = text_up_to(response, MAX_FEED_BYTES).await.ok()??;
        Feed::parse(db, url.as_str(), &text).await
    }

    async fn parse(db: &DatabasePool, url: &str, body: &str) -> Option<Feed> {
        let meta = crate::services::feed_metadata::parse(body)?;
        let mut episodes = db.parse_feed_body(body, 0, meta.artwork.as_deref().unwrap_or_default()).await.ok()?;
        episodes.retain(|e| Url::parse(&e.url).is_ok_and(|u| matches!(u.scheme(), "http" | "https")));
        episodes.sort_by_key(|e| std::cmp::Reverse(e.pub_date));
        let parsed = feed_rs::parser::Builder::new()
            .id_generator(|_, _, _| String::new())
            .build()
            .parse(crate::services::feed_metadata::strip_media_player(body).as_bytes())
            .ok()?;
        let links = parsed
            .entries
            .iter()
            .filter_map(|e| {
                let link = e.links.iter().find(|l| l.media_type.as_deref().is_none_or(|t| t.contains("html")))?;
                let guid = (!e.id.trim().is_empty()).then(|| e.id.trim().to_string());
                Some((Url::parse(&link.href).ok()?, guid, e.title.as_ref().map(|t| title_key(&t.content)).unwrap_or_default()))
            })
            .collect();
        Some(Feed { url: url.to_string(), title: meta.name.and_then(|n| clean(&plain_text(&n), MAX_TITLE)), episodes, links })
    }

    /// The episode a page is about: by its audio, its address, its GUID, then its title.
    fn find(&self, page: &Page) -> Option<LinkedEpisode> {
        let audio: Vec<String> = page.audio.iter().map(audio_key).collect();
        let by_audio = || self.episodes.iter().find(|e| Url::parse(&e.url).is_ok_and(|u| audio.contains(&audio_key(&u))));
        // A show's own page is often every item's link; that says nothing about which one.
        let links: Vec<String> = page.links.iter().filter(|u| u.path().len() > 1 || u.query().is_some()).map(link_key).collect();
        let by_link = || {
            let mut hits = self.links.iter().filter(|(u, _, _)| links.contains(&link_key(u)));
            let (_, guid, title) = hits.next().filter(|_| hits.next().is_none())?;
            self.episodes.iter().find(|e| match guid {
                Some(guid) => e.guid.as_deref() == Some(guid.as_str()),
                None => title_key(&e.title) == *title,
            })
        };
        let by_guid = || {
            self.episodes.iter().find(|e| {
                let Some(guid) = e.guid.as_deref() else { return false };
                page.guids.iter().any(|g| g == guid) || Url::parse(guid).is_ok_and(|u| links.contains(&link_key(&u)))
            })
        };
        let titles: Vec<String> = page.titles.iter().map(|t| title_key(t)).filter(|t| !t.is_empty()).collect();
        let by_title = || self.episodes.iter().find(|e| titles.contains(&title_key(&e.title)));
        by_audio().or_else(by_link).or_else(by_guid).or_else(by_title).map(|e| self.linked(e))
    }

    fn newest(&self) -> Vec<LinkedEpisode> {
        self.episodes.iter().take(MAX_LISTED).map(|e| self.linked(e)).collect()
    }

    fn linked(&self, e: &EpisodeData) -> LinkedEpisode {
        let artwork = Url::parse(&e.artwork_url).ok().filter(|u| matches!(u.scheme(), "http" | "https"));
        LinkedEpisode {
            // As the feed gives it: `resolve_feed_episode` looks it up by address and title.
            title: e.title.clone(),
            podcast_title: self.title.clone(),
            description: clean(&plain_text(&e.description), MAX_DESCRIPTION),
            artwork_url: artwork.map(String::from),
            audio_url: e.url.clone(),
            duration: (e.duration > 0).then_some(e.duration),
            pub_date: Some(e.pub_date.to_rfc3339()),
            is_video: e.is_video,
            feed_url: Some(self.url.clone()),
            page_url: None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Pages
// ---------------------------------------------------------------------------------------------

/// What a page says about the episode it is for.
#[derive(Debug, Default)]
struct Page {
    /// Addresses the page is known by.
    links: Vec<Url>,
    guids: Vec<String>,
    /// Names it may go by, best first.
    titles: Vec<String>,
    podcast_title: Option<String>,
    description: Option<String>,
    artwork: Option<Url>,
    duration: Option<i32>,
    pub_date: Option<String>,
    feeds: Vec<Url>,
    /// Best first.
    audio: Vec<Url>,
}

/// The tags of a page that can say something about an episode, in page order. Read without
/// building the page's tree, so the time taken grows only with the page's length.
#[derive(Debug, Default)]
struct Tags {
    found: Vec<Tag>,
    json_ld: Vec<String>,
    title: String,
    /// The first `<h1>`.
    heading: String,
}

#[derive(Debug)]
struct Tag {
    /// A `<source>` inside an `<audio>` counts as an audio.
    name: &'static str,
    attributes: Vec<(String, String)>,
}

impl Tag {
    fn get(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

impl Tags {
    const MAX_FOUND: usize = 2000;
    const MAX_JSON_LD: usize = 20;

    fn read(html: &str) -> Tags {
        use html5ever::tokenizer::{BufferQueue, Tokenizer, TokenizerOpts};
        let tokenizer = Tokenizer::new(TagSink::default(), TokenizerOpts::default());
        let input = BufferQueue::default();
        input.push_back(html.into());
        // The sink never asks it to stop, so this reads everything.
        let _ = tokenizer.feed(&input);
        tokenizer.end();
        tokenizer.sink.tags.take()
    }

    fn named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Tag> {
        self.found.iter().filter(move |t| t.name == name)
    }

    fn first(&self, name: &str, attribute: &str) -> Option<&str> {
        self.found.iter().filter(|t| t.name == name).find_map(|t| t.get(attribute))
    }
}

#[derive(Default)]
struct TagSink {
    tags: std::cell::RefCell<Tags>,
    /// What the text being read belongs to.
    inside: std::cell::Cell<Inside>,
    in_audio: std::cell::Cell<bool>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Inside {
    #[default]
    Nothing,
    Title,
    Heading,
    JsonLd,
}

impl html5ever::tokenizer::TokenSink for TagSink {
    type Handle = ();

    fn process_token(&self, token: html5ever::tokenizer::Token, _line: u64) -> html5ever::tokenizer::TokenSinkResult<()> {
        use html5ever::tokenizer::states::{Rawtext, Rcdata, ScriptData};
        use html5ever::tokenizer::{TagKind, Token, TokenSinkResult};
        let mut tags = self.tags.borrow_mut();
        let tag = match token {
            Token::CharacterTokens(text) => {
                match self.inside.get() {
                    Inside::Title => tags.title.push_str(&text),
                    Inside::Heading => tags.heading.push_str(&text),
                    Inside::JsonLd => tags.json_ld.last_mut().expect("opened with its script").push_str(&text),
                    Inside::Nothing => {}
                }
                return TokenSinkResult::Continue;
            }
            Token::TagToken(tag) => tag,
            _ => return TokenSinkResult::Continue,
        };
        let name = tag.name.as_ref();
        if tag.kind == TagKind::EndTag {
            match name {
                "script" | "title" | "h1" => self.inside.set(Inside::Nothing),
                "audio" => self.in_audio.set(false),
                _ => {}
            }
            return TokenSinkResult::Continue;
        }
        let kept = match name {
            "audio" => {
                self.in_audio.set(true);
                Some("audio")
            }
            "source" if self.in_audio.get() => Some("audio"),
            "meta" => Some("meta"),
            "link" => Some("link"),
            "base" => Some("base"),
            _ => None,
        };
        if let Some(name) = kept.filter(|_| tags.found.len() < Tags::MAX_FOUND) {
            let attributes = tag.attrs.iter().map(|a| (a.name.local.to_string(), a.value.to_string())).collect();
            tags.found.push(Tag { name, attributes });
            return TokenSinkResult::Continue;
        }
        match name {
            "script" => {
                let json_ld = tag.attrs.iter().any(|a| &*a.name.local == "type" && a.value.trim().eq_ignore_ascii_case("application/ld+json"));
                if json_ld && tags.json_ld.len() < Tags::MAX_JSON_LD {
                    tags.json_ld.push(String::new());
                    self.inside.set(Inside::JsonLd);
                }
                TokenSinkResult::RawData(ScriptData)
            }
            "style" | "iframe" | "noembed" | "noframes" | "xmp" => TokenSinkResult::RawData(Rawtext),
            "title" => {
                if tags.title.is_empty() {
                    self.inside.set(Inside::Title);
                }
                TokenSinkResult::RawData(Rcdata)
            }
            "textarea" => TokenSinkResult::RawData(Rcdata),
            "h1" => {
                if tags.heading.is_empty() {
                    self.inside.set(Inside::Heading);
                }
                TokenSinkResult::Continue
            }
            _ => TokenSinkResult::Continue,
        }
    }
}

fn push_new<T: PartialEq>(list: &mut Vec<T>, item: Option<T>) {
    if let Some(item) = item.filter(|i| !list.contains(i)) {
        list.push(item);
    }
}

impl Page {
    fn parse(html: &str, landed: &Url) -> Page {
        let tags = Tags::read(html);
        let base = tags.first("base", "href").and_then(|h| web_url(landed, h)).unwrap_or_else(|| landed.clone());
        let metas: Vec<(String, &str)> = tags
            .named("meta")
            .filter_map(|m| Some((m.get("property").or_else(|| m.get("name"))?.trim().to_ascii_lowercase(), m.get("content")?)))
            .collect();
        let meta = |names: &[&str]| names.iter().find_map(|n| metas.iter().find(|(k, v)| k == n && !v.trim().is_empty()).map(|(_, v)| *v));

        let mut page = Page::default();
        for script in &tags.json_ld {
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(script) {
                page.read_json_ld(&json, &base, 0);
            }
        }

        for name in ["og:audio:secure_url", "og:audio", "og:audio:url"] {
            push_new(&mut page.audio, meta(&[name]).and_then(|v| web_url(&base, v)));
        }
        push_new(&mut page.audio, meta(&["twitter:player:stream"]).and_then(|v| web_url(&base, v)));
        for audio in tags.named("audio").take(MAX_AUDIO) {
            push_new(&mut page.audio, audio.get("src").and_then(|v| web_url(&base, v)));
        }

        for link in tags.named("link") {
            let rel = link.get("rel").unwrap_or_default().to_ascii_lowercase();
            let has = |word: &str| rel.split_whitespace().any(|r| r == word);
            let Some(url) = link.get("href").and_then(|h| web_url(&base, h)) else { continue };
            if has("canonical") {
                push_new(&mut page.links, Some(url));
            } else if has("alternate") {
                let kind = link.get("type").unwrap_or_default().to_ascii_lowercase();
                let title = link.get("title").unwrap_or_default().to_ascii_lowercase();
                if (kind.contains("rss") || kind.contains("atom")) && !url.path().contains("comments") && !title.contains("comments") {
                    push_new(&mut page.feeds, Some(url));
                }
            }
        }
        push_new(&mut page.links, meta(&["og:url"]).and_then(|v| web_url(&base, v)));

        let site = meta(&["og:site_name"]).and_then(|s| clean(s, MAX_TITLE));
        push_new(&mut page.titles, meta(&["og:title", "twitter:title"]).and_then(|t| clean(t, MAX_TITLE)));
        push_new(&mut page.titles, clean(&tags.heading, MAX_TITLE));
        push_new(&mut page.titles, clean(&tags.title, MAX_TITLE));
        // "Episode name | Show name"
        for title in page.titles.clone() {
            for separator in [" | ", " - ", " \u{2013} ", " \u{2014} ", " \u{b7} ", " \u{2022} "] {
                let parts: Vec<&str> = title.split(separator).collect();
                if parts.len() > 1 {
                    push_new(&mut page.titles, clean(parts[0], MAX_TITLE));
                    push_new(&mut page.titles, clean(&parts[..parts.len() - 1].join(separator), MAX_TITLE));
                }
            }
        }
        page.podcast_title = page.podcast_title.take().or(site);
        page.description = page.description.take().or_else(|| clean(&plain_text(meta(&["og:description", "description", "twitter:description"])?), MAX_DESCRIPTION));
        page.artwork = page.artwork.take().or_else(|| web_url(&base, meta(&["og:image:secure_url", "og:image", "twitter:image"])?));
        page.pub_date = page.pub_date.take().or_else(|| date(meta(&["article:published_time", "og:published_time"])?));
        page
    }

    /// Take what schema.org data says about a podcast episode, wherever it's nested.
    fn read_json_ld(&mut self, value: &serde_json::Value, base: &Url, depth: usize) {
        if depth > 8 {
            return;
        }
        let object = match value {
            serde_json::Value::Array(items) => {
                items.iter().take(200).for_each(|v| self.read_json_ld(v, base, depth + 1));
                return;
            }
            serde_json::Value::Object(object) => object,
            _ => return,
        };
        let is = |names: &[&str]| match &object["@type"] {
            serde_json::Value::String(t) => names.contains(&t.as_str()),
            serde_json::Value::Array(ts) => ts.iter().any(|t| t.as_str().is_some_and(|t| names.contains(&t))),
            _ => false,
        };
        if !object.contains_key("@type") {
            object.values().for_each(|v| self.read_json_ld(v, base, depth + 1));
            return;
        }
        let get = |key: &str| object.get(key).and_then(first_text);
        if is(&["PodcastEpisode", "RadioEpisode", "AudioObject"]) {
            let title = get("name").or_else(|| get("headline")).and_then(|t| clean(&plain_text(t), MAX_TITLE));
            push_new(&mut self.titles, title);
            self.description = self.description.take().or_else(|| clean(&plain_text(get("description")?), MAX_DESCRIPTION));
            self.artwork = self.artwork.take().or_else(|| web_url(base, object.get("image").or_else(|| object.get("thumbnailUrl")).and_then(first_url)?));
            self.pub_date = self.pub_date.take().or_else(|| date(get("datePublished").or_else(|| get("uploadDate"))?));
            self.duration = self.duration.or_else(|| iso_duration(get("duration").or_else(|| get("timeRequired"))?));
            push_new(&mut self.audio, object.get("contentUrl").and_then(first_url).and_then(|u| web_url(base, u)));
            push_new(&mut self.links, object.get("url").and_then(first_url).and_then(|u| web_url(base, u)));
            push_new(&mut self.guids, get("identifier").map(str::to_string));
            for series in ["partOfSeries", "isPartOf"].iter().filter_map(|k| object.get(*k)) {
                self.podcast_title = self.podcast_title.take().or_else(|| clean(&plain_text(first_text(series.get("name")?)?), MAX_TITLE));
                push_new(&mut self.feeds, series.get("webFeed").and_then(first_url).and_then(|u| web_url(base, u)));
            }
        }
        for key in ["@graph", "mainEntity", "mainEntityOfPage", "audio", "associatedMedia", "encoding"] {
            if let Some(nested) = object.get(key) {
                self.read_json_ld(nested, base, depth + 1);
            }
        }
    }

    /// The page's audio as an episode of its own.
    fn standalone(&self, audio: &Url, landed: &Url, is_video: bool) -> LinkedEpisode {
        LinkedEpisode {
            title: self.titles.first().cloned().unwrap_or_else(|| file_title(audio)),
            podcast_title: self.podcast_title.clone(),
            description: self.description.clone(),
            artwork_url: self.artwork.as_ref().map(Url::to_string),
            audio_url: audio.to_string(),
            duration: self.duration,
            pub_date: self.pub_date.clone(),
            is_video,
            feed_url: None,
            page_url: Some(landed.to_string()),
        }
    }
}

/// A JSON-LD value as text: a string, or the first of several.
fn first_text(value: &serde_json::Value) -> Option<&str> {
    match value {
        serde_json::Value::String(s) => Some(s),
        serde_json::Value::Array(items) => items.iter().find_map(first_text),
        serde_json::Value::Object(o) => o.get("@value").and_then(serde_json::Value::as_str),
        _ => None,
    }
}

/// A JSON-LD value as an address: a string, an object's `url`, or the first of several.
fn first_url(value: &serde_json::Value) -> Option<&str> {
    match value {
        serde_json::Value::String(s) => Some(s),
        serde_json::Value::Array(items) => items.iter().find_map(first_url),
        serde_json::Value::Object(o) => o.get("url").or_else(|| o.get("contentUrl")).or_else(|| o.get("@id")).and_then(serde_json::Value::as_str),
        _ => None,
    }
}

/// A date as RFC 3339; a day alone is midnight UTC.
pub fn date(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if let Ok(at) = chrono::DateTime::parse_from_rfc3339(raw).or_else(|_| chrono::DateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%z")) {
        return Some(at.to_rfc3339());
    }
    if let Ok(at) = chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S") {
        return Some(at.and_utc().to_rfc3339());
    }
    let day = chrono::NaiveDate::parse_from_str(raw.get(..10)?, "%Y-%m-%d").ok()?;
    Some(day.and_hms_opt(0, 0, 0)?.and_utc().to_rfc3339())
}

/// Seconds in an ISO 8601 duration ("PT1H2M3S").
fn iso_duration(raw: &str) -> Option<i32> {
    let raw = raw.trim().strip_prefix('P')?;
    let (days, time) = raw.split_once('T').unwrap_or((raw, ""));
    let mut total = 0f64;
    let mut read = |part: &str, units: &[(char, f64)]| -> Option<()> {
        let mut number = String::new();
        for c in part.chars() {
            if c.is_ascii_digit() || c == '.' {
                number.push(c);
            } else {
                let (_, seconds) = units.iter().find(|(u, _)| *u == c)?;
                total += std::mem::take(&mut number).parse::<f64>().ok()? * seconds;
            }
        }
        number.is_empty().then_some(())
    };
    read(days, &[('D', 86_400.0)])?;
    read(time, &[('H', 3600.0), ('M', 60.0), ('S', 1.0)])?;
    (total >= 1.0 && total < 1_000_000.0).then_some(total as i32)
}

/// Text for a page, with nothing in it read as markup.
pub fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(html: &str) -> Page {
        Page::parse(html, &Url::parse("https://show.example/episodes/one?utm_source=x").unwrap())
    }

    #[test]
    fn links_are_web_addresses() {
        assert_eq!(parse_link(" show.example/ep ").unwrap().as_str(), "https://show.example/ep");
        assert_eq!(parse_link("http://show.example:8080/ep").unwrap().as_str(), "http://show.example:8080/ep");
        for bad in ["", "hello", "two words.example", "file:///etc/passwd", "ftp://show.example/a.mp3", "javascript:alert(1)", "gopher://show.example/"] {
            assert_eq!(parse_link(bad), Err(LinkError::Invalid), "{bad}");
        }
    }

    #[test]
    fn media_by_type_and_name() {
        let at = |u: &str| Url::parse(u).unwrap();
        assert_eq!(media_kind("audio/mpeg", &at("https://a.example/x")), Some(false));
        assert_eq!(media_kind("video/mp4; codecs=x", &at("https://a.example/x")), Some(true));
        assert_eq!(media_kind("application/octet-stream", &at("https://a.example/x.MP3?t=1")), Some(false));
        assert_eq!(media_kind("application/octet-stream", &at("https://a.example/x.exe")), None);
        assert_eq!(media_kind("text/html", &at("https://a.example/x.mp3")), None);
        assert_eq!(media_kind("application/json", &at("https://a.example/x.mp3")), None);
    }

    #[test]
    fn reads_open_graph_and_audio_elements() {
        let p = page(
            r#"<html><head><title>One | The Show</title>
            <meta property="og:audio" content="/media/one.mp3">
            <meta name="twitter:player:stream" content="https://cdn.example/two.mp3">
            <meta property="og:description" content="A &lt;b&gt;bold&lt;/b&gt; story<script>x</script>">
            <meta property="og:image" content="javascript:alert(1)">
            <link rel="alternate" type="application/rss+xml" href="feed.xml">
            <link rel="alternate" type="application/rss+xml" title="Comments Feed" href="/comments/feed">
            <link rel="canonical" href="https://show.example/episodes/one">
            </head><body><h1>One</h1><audio><source src="data:audio/mpeg;base64,AAAA"><source src="//cdn.example/three.mp3"></audio></body></html>"#,
        );
        let audio: Vec<&str> = p.audio.iter().map(Url::as_str).collect();
        assert_eq!(audio, ["https://show.example/media/one.mp3", "https://cdn.example/two.mp3", "https://cdn.example/three.mp3"]);
        assert_eq!(p.feeds.iter().map(Url::as_str).collect::<Vec<_>>(), ["https://show.example/episodes/feed.xml"]);
        assert_eq!(p.titles, ["One", "One | The Show"]);
        assert_eq!(p.artwork, None);
        assert_eq!(p.description.as_deref(), Some("A bold story"));
    }

    #[test]
    fn reads_json_ld_episodes() {
        let p = page(
            r#"<script type="application/ld+json">{"@context":"https://schema.org","@graph":[{"@type":"WebSite","name":"Site"},
            {"@type":"PodcastEpisode","name":"L&#39;episode","datePublished":"2026-03-01","timeRequired":"PT1H2M3S","image":{"@type":"ImageObject","url":"/a.jpg"},
             "associatedMedia":{"@type":"MediaObject","contentUrl":"ignored"},
             "audio":[{"@type":"AudioObject","contentUrl":"https://cdn.example/ep.mp3","name":"File"}],
             "partOfSeries":{"@type":"PodcastSeries","name":"The Show","webFeed":"https://show.example/rss"}}]}</script>
            <script type="application/ld+json">{ broken</script>"#,
        );
        assert_eq!(p.titles[0], "L'episode");
        assert_eq!(p.duration, Some(3723));
        assert_eq!(p.pub_date.as_deref(), Some("2026-03-01T00:00:00+00:00"));
        assert_eq!(p.podcast_title.as_deref(), Some("The Show"));
        assert_eq!(p.audio[0].as_str(), "https://cdn.example/ep.mp3");
        assert_eq!(p.feeds[0].as_str(), "https://show.example/rss");
        assert_eq!(p.artwork.unwrap().as_str(), "https://show.example/a.jpg");
    }

    #[test]
    fn deeply_nested_pages_are_survived() {
        let html = "<div>".repeat(200_000) + "<audio src=\"https://cdn.example/a.mp3\">";
        assert_eq!(page(&html).audio.len(), 1);
        let nested = "<b><p><a href=x>".repeat(100_000);
        assert!(page(&nested).audio.is_empty());
        let json = "[".repeat(100_000);
        assert!(page(&format!("<script type=\"application/ld+json\">{json}</script>")).audio.is_empty());
    }

    #[test]
    fn compares_addresses_and_titles_loosely() {
        let key = |u: &str| link_key(&Url::parse(u).unwrap());
        assert_eq!(key("http://www.show.example/ep/1/?utm_source=a#t"), key("https://show.example/ep/1"));
        assert_ne!(key("https://show.example/?p=1"), key("https://show.example/?p=2"));
        assert_eq!(title_key("Ep. 1: “Hello”"), title_key("ep 1 – hello"));
    }

    #[test]
    fn text_is_plain_and_short() {
        assert_eq!(clean("a\u{0}\n b", 10).as_deref(), Some("a b"));
        assert_eq!(clean(" \n", 10), None);
        assert_eq!(clean(&"é".repeat(20), 5).as_deref(), Some("éééé…"));
        assert_eq!(escape_html("<a href='x'>&"), "&lt;a href=&#39;x&#39;&gt;&amp;");
        assert_eq!(iso_duration("PT30M"), Some(1800));
        assert_eq!(iso_duration("30 minutes"), None);
        assert_eq!(file_title(&Url::parse("https://a.example/My%20Talk_1.mp3").unwrap()), "My Talk 1");
    }
}
