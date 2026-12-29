//! A podcast's own details (name, artwork, author, description, website) as its feed currently
//! gives them. Adding a podcast stores them, and every refresh that reads a changed feed brings
//! the stored ones up to date, so a rebranded show follows its feed. A field the user edited is
//! theirs: refreshes leave it alone until they reset it.

use quick_xml::events::{BytesStart, Event};
use sqlx::Row;
use tracing::{debug, warn};

use crate::database::DatabasePool;
use crate::error::AppResult;
use crate::database::dialect::dialect_match;

/// The fields a refresh keeps in step with the feed, by their `Podcasts` column (lowercase).
/// `Podcasts.EditedMetadata` lists the ones the user edited, comma-separated.
pub const FIELDS: [&str; 5] = ["podcastname", "description", "author", "artworkurl", "websiteurl"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedMetadata {
    pub name: Option<String>,
    pub description: Option<String>,
    pub author: Option<String>,
    pub artwork: Option<String>,
    pub website: Option<String>,
}

impl FeedMetadata {
    /// `(column, value)` for each field the feed gives.
    fn fields(&self) -> Vec<(&'static str, &str)> {
        [
            ("podcastname", &self.name),
            ("description", &self.description),
            ("author", &self.author),
            ("artworkurl", &self.artwork),
            ("websiteurl", &self.website),
        ]
        .into_iter()
        .filter_map(|(col, v)| v.as_deref().map(|v| (col, v)))
        .collect()
    }
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Read a feed's details. None when it isn't a feed; a field the feed leaves out or empty is None.
pub fn parse(body: &str) -> Option<FeedMetadata> {
    let feed = feed_rs::parser::parse(body.as_bytes()).ok()?;
    // The <link> to the show's site, not the feed's own atom:link rel="self".
    let website = feed
        .links
        .iter()
        .find(|l| matches!(l.rel.as_deref(), None | Some("alternate")))
        .map(|l| l.href.clone());
    // <itunes:image> is what podcast apps show and what shows update when they rebrand; feed-rs
    // prefers the RSS <image>, which is often older or smaller.
    let artwork = channel_itunes_image(body)
        .or_else(|| feed.logo.as_ref().map(|l| l.uri.clone()))
        .or_else(|| feed.icon.as_ref().map(|i| i.uri.clone()));
    Some(FeedMetadata {
        name: non_empty(feed.title.map(|t| t.content)),
        description: non_empty(feed.description.map(|d| d.content)),
        // feed-rs names an Atom author without a <name> "unknown".
        author: non_empty(feed.authors.first().map(|a| a.name.clone()).filter(|n| n != "unknown")),
        artwork: non_empty(artwork),
        website: non_empty(website),
    })
}

/// The channel's `<itunes:image href>`, ignoring the ones on episodes.
fn channel_itunes_image(body: &str) -> Option<String> {
    let mut reader = quick_xml::Reader::from_str(body);
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let name = e.name();
                if matches!(name.as_ref(), "item" | "entry") {
                    return None;
                }
                if name.prefix().is_some_and(|p| p.as_ref() == "itunes") && name.local_name().as_ref() == "image" {
                    if let Some(href) = attr(&e, "href") {
                        return Some(href);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => return None,
            _ => {}
        }
    }
}

/// Removes `<media:player>` elements from a feed. feed-rs replaces a `<media:content>` URL with its
/// nested player's URL, a web page rather than audio, and then discards the item's `<enclosure>`.
pub fn strip_media_player(body: &str) -> std::borrow::Cow<'_, str> {
    const OPEN: &str = "<media:player";
    const CLOSE: &str = "</media:player>";
    let mut out = String::new();
    let mut rest = body;
    while let Some(start) = rest.find(OPEN) {
        let after_name = &rest[start + OPEN.len()..];
        let is_element = after_name.starts_with(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>');
        let tag_end = after_name.find('>').filter(|_| is_element);
        let element_len = tag_end.and_then(|end| {
            if after_name[..end].ends_with('/') {
                Some(end + 1)
            } else {
                after_name[end..].find(CLOSE).map(|close| end + close + CLOSE.len())
            }
        });
        let keep_to = start + OPEN.len();
        match element_len {
            Some(len) => {
                out.push_str(&rest[..start]);
                rest = &after_name[len..];
            }
            None => {
                out.push_str(&rest[..keep_to]);
                rest = after_name;
            }
        }
    }
    if out.is_empty() {
        return std::borrow::Cow::Borrowed(rest);
    }
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

/// What a feed says about each episode that feed-rs doesn't pass on: it drops an item's iTunes tags
/// unless the item also has an iTunes title or summary, so these are read from the XML directly.
#[derive(Debug, Default)]
pub struct ItemDetails {
    images: PerItem<String>,
    numbers: PerItem<EpisodeNumbers>,
    player_by_title: std::collections::HashMap<String, String>,
}

/// An episode's place in its show (`itunes:season`, `itunes:episode`, `itunes:episodeType`, or
/// their Podcasting 2.0 namesakes).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EpisodeNumbers {
    pub season: Option<i32>,
    pub episode: Option<i32>,
    /// `full`, `bonus` or `trailer`.
    pub kind: Option<String>,
}

#[derive(Debug)]
struct PerItem<T> {
    by_guid: std::collections::HashMap<String, T>,
    by_enclosure: std::collections::HashMap<String, T>,
    by_title: std::collections::HashMap<String, T>,
}

impl<T> Default for PerItem<T> {
    fn default() -> Self {
        Self { by_guid: Default::default(), by_enclosure: Default::default(), by_title: Default::default() }
    }
}

impl<T: Clone> PerItem<T> {
    fn insert(&mut self, item: &Item, value: T) {
        for (map, key) in [(&mut self.by_guid, &item.guid), (&mut self.by_enclosure, &item.enclosure), (&mut self.by_title, &item.title)] {
            if let Some(key) = key {
                map.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
    }

    fn find(&self, guid: Option<&str>, enclosure: Option<&str>, title: Option<&str>) -> Option<&T> {
        guid.and_then(|g| self.by_guid.get(g.trim()))
            .or_else(|| enclosure.and_then(|e| self.by_enclosure.get(e.trim())))
            .or_else(|| title.and_then(|t| self.by_title.get(t.trim())))
    }
}

impl ItemDetails {
    /// The `<media:player>` URL of the episode with this title. 0.9.1 stored it as the episode URL,
    /// so it identifies those rows when the feed has no GUIDs.
    pub fn player(&self, title: &str) -> Option<&str> {
        self.player_by_title.get(title.trim()).map(String::as_str)
    }

    /// The image of the episode with this GUID, else this enclosure URL, else this title.
    pub fn image(&self, guid: Option<&str>, enclosure: Option<&str>, title: Option<&str>) -> Option<&str> {
        self.images.find(guid, enclosure, title).map(String::as_str)
    }

    /// The numbers of the episode with this GUID, else this enclosure URL, else this title.
    pub fn numbers(&self, guid: Option<&str>, enclosure: Option<&str>, title: Option<&str>) -> EpisodeNumbers {
        self.numbers.find(guid, enclosure, title).cloned().unwrap_or_default()
    }
}

#[derive(Default)]
struct Item {
    guid: Option<String>,
    enclosure: Option<String>,
    title: Option<String>,
    image: Option<String>,
    player: Option<String>,
    /// From the iTunes tags, and from the Podcasting 2.0 ones for what those leave out.
    numbers: EpisodeNumbers,
    numbers_p20: EpisodeNumbers,
}

/// A season or episode number. Podcasting 2.0 allows parts (`12.5`), of which the whole counts.
fn whole_number(text: &str) -> Option<i32> {
    let text = text.trim();
    let whole = text.split_once('.').map_or(text, |(whole, _)| whole);
    whole.parse::<i32>().ok().filter(|n| (0..=9_999_999).contains(n))
}

fn episode_kind(text: &str) -> Option<String> {
    let kind = text.trim().to_ascii_lowercase();
    matches!(kind.as_str(), "full" | "bonus" | "trailer").then_some(kind)
}

fn attr(e: &BytesStart, key: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.as_ref() == key)
        .and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok().map(|v| v.trim().to_string()))
        .filter(|v| !v.is_empty())
}

/// An item's direct child carrying an attribute we keep.
fn read_item_tag(e: &BytesStart, depth: usize, item: &mut Item) {
    // Nested inside <media:content>, unlike the rest.
    if e.name().as_ref() == "media:player" {
        item.player = item.player.take().or_else(|| attr(e, "url"));
    }
    if depth != 1 {
        return;
    }
    let name = e.name();
    if name.prefix().is_none() && name.as_ref() == "enclosure" {
        item.enclosure = item.enclosure.take().or_else(|| attr(e, "url"));
    } else if name.prefix().is_some_and(|p| p.as_ref() == "itunes") && name.local_name().as_ref() == "image" {
        item.image = item.image.take().or_else(|| attr(e, "href"));
    }
}

pub fn item_details(body: &str) -> ItemDetails {
    let mut details = ItemDetails::default();
    let mut reader = quick_xml::Reader::from_str(body);
    let mut item: Option<Item> = None;
    // Depth inside the current <item>: 1 for its direct children.
    let mut depth = 0usize;
    // The direct child whose text is being read.
    let mut capture: Option<&'static str> = None;
    let mut text = String::new();
    loop {
        let event = match reader.read_event() {
            Ok(Event::Eof) | Err(_) => break,
            Ok(ev) => ev,
        };
        match event {
            Event::Start(e) => {
                let name = e.name();
                if item.is_none() {
                    if name.as_ref() == "item" {
                        item = Some(Item::default());
                        depth = 0;
                    }
                    continue;
                }
                depth += 1;
                if depth == 1 {
                    capture = match name.as_ref() {
                        "title" => Some("title"),
                        "guid" => Some("guid"),
                        "itunes:season" => Some("season"),
                        "itunes:episode" => Some("episode"),
                        "itunes:episodeType" => Some("kind"),
                        "podcast:season" => Some("p20 season"),
                        "podcast:episode" => Some("p20 episode"),
                        _ => None,
                    };
                    text.clear();
                }
                read_item_tag(&e, depth, item.as_mut().unwrap());
            }
            Event::Empty(e) => {
                if let Some(it) = item.as_mut() {
                    read_item_tag(&e, depth + 1, it);
                }
            }
            Event::Text(t) if capture.is_some() => text.push_str(&t.xml10_content()),
            Event::GeneralRef(r) if capture.is_some() => {
                text.push('&');
                text.push_str(&r.xml10_content());
                text.push(';');
            }
            Event::CData(c) if capture.is_some() => text.push_str(&quick_xml::escape::escape(c.into_inner().into_owned())),
            Event::End(e) => {
                let Some(it) = item.as_mut() else { continue };
                if depth == 0 {
                    if e.name().as_ref() == "item" {
                        let it = item.take().unwrap();
                        if let (Some(p), Some(t)) = (&it.player, &it.title) {
                            details.player_by_title.entry(t.clone()).or_insert_with(|| p.clone());
                        }
                        if let Some(image) = &it.image {
                            details.images.insert(&it, image.clone());
                        }
                        let numbers = EpisodeNumbers {
                            season: it.numbers.season.or(it.numbers_p20.season),
                            episode: it.numbers.episode.or(it.numbers_p20.episode),
                            kind: it.numbers.kind.clone(),
                        };
                        // Also when it has none, so another episode with its title isn't found instead.
                        details.numbers.insert(&it, numbers);
                    }
                    continue;
                }
                if depth == 1 {
                    if let Some(field) = capture.take() {
                        let raw = std::mem::take(&mut text);
                        let v = quick_xml::escape::unescape(&raw).map(|c| c.trim().to_string()).unwrap_or_else(|_| raw.trim().to_string());
                        if !v.is_empty() {
                            match field {
                                "title" => it.title = Some(v),
                                "season" => it.numbers.season = whole_number(&v),
                                "episode" => it.numbers.episode = whole_number(&v),
                                "kind" => it.numbers.kind = episode_kind(&v),
                                "p20 season" => it.numbers_p20.season = whole_number(&v),
                                "p20 episode" => it.numbers_p20.episode = whole_number(&v),
                                _ => it.guid = Some(v),
                            }
                        }
                    }
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    details
}

/// Add `fields` to an `EditedMetadata` list, keeping known fields only.
pub fn merge_edited(current: Option<&str>, fields: &[&str]) -> Option<String> {
    let mut all: Vec<&str> = current.unwrap_or("").split(',').map(str::trim).filter(|f| FIELDS.contains(f)).collect();
    for f in fields {
        if FIELDS.contains(f) && !all.contains(f) {
            all.push(f);
        }
    }
    (!all.is_empty()).then(|| all.join(","))
}

impl DatabasePool {
    /// Bring these podcast rows' details up to the feed's, skipping fields their owner edited.
    /// Episodes of the feed still showing a replaced podcast artwork (they had none of their own)
    /// get the new one. Failures are logged and never fail the refresh.
    pub async fn store_feed_metadata(&self, feed_id: Option<i32>, podcast_ids: &[i32], meta: &FeedMetadata) {
        if podcast_ids.is_empty() {
            return;
        }
        if let Err(e) = self.apply_feed_metadata(feed_id, podcast_ids, meta).await {
            warn!("Updating podcast details from the feed failed for podcasts {:?}: {}", podcast_ids, e);
        }
    }

    async fn apply_feed_metadata(&self, feed_id: Option<i32>, podcast_ids: &[i32], meta: &FeedMetadata) -> AppResult<()> {
        let feed_id = match feed_id {
            Some(id) => Some(id),
            None => self.feed_of_podcast(podcast_ids[0]).await.ok(),
        };
        // Every podcast artwork this feed's rows hold, so episodes that took one as their
        // fallback follow the new artwork too.
        let old_artwork: Vec<String> = match &meta.artwork {
            Some(new) => self
                .podcast_artworks(podcast_ids)
                .await?
                .into_iter()
                .filter(|a| a != new && !a.is_empty())
                .collect(),
            None => Vec::new(),
        };

        let mut changed = 0u64;
        for (column, value) in meta.fields() {
            changed += dialect_match!(self, {
                pg(pool) => {
                    // Column names come from FIELDS, never from input.
                    q::query(sqlx::AssertSqlSafe(format!(
                        r#"UPDATE "Podcasts" SET {column} = $1
                           WHERE podcastid = ANY($2)
                             AND {column} IS DISTINCT FROM $1
                             AND NOT ($3 = ANY(string_to_array(COALESCE(editedmetadata, ''), ',')))"#
                    )))
                    .bind(value)
                    .bind(podcast_ids)
                    .bind(column)
                    .execute(pool)
                    .await?
                    .rows_affected()
                },
                mysql(pool) => {
                    let marks = vec!["?"; podcast_ids.len()].join(", ");
                    let sql = format!(
                        "UPDATE Podcasts SET {column} = ? \
                         WHERE PodcastID IN ({marks}) \
                           AND NOT ({column} <=> ?) \
                           AND FIND_IN_SET(?, COALESCE(EditedMetadata, '')) = 0"
                    );
                    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.as_str())).bind(value);
                    for id in podcast_ids {
                        q = q.bind(id);
                    }
                    q.bind(value).bind(column).execute(pool).await?.rows_affected()
                },
            });
        }

        if let (Some(feed_id), Some(new), false) = (feed_id, &meta.artwork, old_artwork.is_empty()) {
            let n = dialect_match!(self, {
                pg(pool) => {
                    q::query(r#"UPDATE "Episodes" SET episodeartwork = $1 WHERE feedid = $2 AND episodeartwork = ANY($3)"#)
                        .bind(new)
                        .bind(feed_id)
                        .bind(&old_artwork)
                        .execute(pool)
                        .await?
                        .rows_affected()
                },
                mysql(pool) => {
                    let marks = vec!["?"; old_artwork.len()].join(", ");
                    let sql = format!("UPDATE Episodes SET EpisodeArtwork = ? WHERE FeedID = ? AND EpisodeArtwork IN ({marks})");
                    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.as_str())).bind(new).bind(feed_id);
                    for a in &old_artwork {
                        q = q.bind(a);
                    }
                    q.execute(pool).await?.rows_affected()
                },
            });
            debug!("Feed {}: {} episodes moved to the new podcast artwork", feed_id, n);
        }
        if changed > 0 {
            debug!("Updated {} podcast details from the feed for podcasts {:?}", changed, podcast_ids);
        }
        Ok(())
    }

    async fn podcast_artworks(&self, podcast_ids: &[i32]) -> AppResult<Vec<String>> {
        Ok(dialect_match!(self, {
            pg(pool) => {
                q::query_scalar(r#"SELECT DISTINCT artworkurl FROM "Podcasts" WHERE podcastid = ANY($1) AND artworkurl IS NOT NULL"#)
                    .bind(podcast_ids)
                    .fetch_all(pool)
                    .await?
            },
            mysql(pool) => {
                let marks = vec!["?"; podcast_ids.len()].join(", ");
                let sql = format!("SELECT DISTINCT ArtworkURL FROM Podcasts WHERE PodcastID IN ({marks}) AND ArtworkURL IS NOT NULL");
                let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.as_str()));
                for id in podcast_ids {
                    q = q.bind(id);
                }
                q.fetch_all(pool).await?
            },
        }))
    }

    /// Mark the details a user is about to change by hand as theirs, so refreshes keep them.
    /// `edits` are `(column, new value)`; only values that differ from the stored ones count.
    pub async fn mark_metadata_edited(&self, podcast_id: i32, user_id: i32, edits: &[(&str, &str)]) -> AppResult<()> {
        if edits.is_empty() {
            return Ok(());
        }
        let current = dialect_match!(self, {
            pg(pool) => {
                q::query(
                    r#"SELECT podcastname, description, author, artworkurl, websiteurl, editedmetadata
                       FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#,
                )
                .bind(podcast_id)
                .bind(user_id)
                .fetch_optional(pool)
                .await?
                .map(|r| {
                    let cols: Vec<Option<String>> = (0..6).map(|i| r.try_get::<Option<String>, _>(i).ok().flatten()).collect();
                    cols
                })
            },
            mysql(pool) => {
                sqlx::query(
                    "SELECT PodcastName, Description, Author, ArtworkURL, WebsiteURL, EditedMetadata
                     FROM Podcasts WHERE PodcastID = ? AND UserID = ?",
                )
                .bind(podcast_id)
                .bind(user_id)
                .fetch_optional(pool)
                .await?
                .map(|r| (0..6).map(|i| r.try_get::<Option<String>, _>(i).ok().flatten()).collect())
            },
        });
        let Some(current) = current else { return Ok(()) };
        let edited: Vec<&str> = edits
            .iter()
            .filter(|(col, value)| {
                FIELDS
                    .iter()
                    .position(|f| f == col)
                    .is_some_and(|i| current[i].as_deref() != Some(*value))
            })
            .map(|(col, _)| *col)
            .collect();
        if edited.is_empty() {
            return Ok(());
        }
        let merged = merge_edited(current[5].as_deref(), &edited);
        self.set_edited_metadata(podcast_id, user_id, merged.as_deref()).await
    }

    /// Hand every detail of a podcast back to its feed (the next feed read restores them).
    pub async fn clear_metadata_edits(&self, podcast_id: i32, user_id: i32) -> AppResult<()> {
        self.set_edited_metadata(podcast_id, user_id, None).await
    }

    async fn set_edited_metadata(&self, podcast_id: i32, user_id: i32, value: Option<&str>) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET editedmetadata = $1 WHERE podcastid = $2 AND userid = $3"#)
                    .bind(value)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Podcasts SET EditedMetadata = ? WHERE PodcastID = ? AND UserID = ?")
                    .bind(value)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUDIO_URL: &str = "https://cdn.example/audio.mp3";

    fn audio_urls(body: &str) -> std::collections::BTreeSet<String> {
        let feed = feed_rs::parser::parse(strip_media_player(body).as_bytes()).unwrap();
        feed.entries[0]
            .media
            .iter()
            .flat_map(|m| &m.content)
            .filter(|c| c.content_type.as_ref().is_some_and(|t| t.to_string().starts_with("audio/")))
            .filter_map(|c| c.url.as_ref().map(|u| u.to_string()))
            .collect()
    }

    fn item_feed(item: &str) -> String {
        format!(
            r#"<rss version="2.0" xmlns:media="http://search.yahoo.com/mrss/"><channel><title>S</title>
            <item><title>E</title>{item}</item></channel></rss>"#
        )
    }

    #[test]
    fn a_nested_player_does_not_replace_the_audio_url() {
        let body = item_feed(&format!(
            r#"<media:content url="{AUDIO_URL}" type="audio/mpeg"><media:player url="https://host.example/embed?media=Audio" /></media:content>
            <enclosure url="{AUDIO_URL}" length="1" type="audio/mpeg"/>"#
        ));
        assert_eq!(audio_urls(&body), [AUDIO_URL.to_string()].into());
    }

    #[test]
    fn a_content_with_only_a_player_falls_back_to_the_enclosure() {
        let body = item_feed(&format!(
            r#"<media:content type="audio/mpeg"><media:player url="https://host.example/embed"></media:player></media:content>
            <enclosure url="{AUDIO_URL}" length="1" type="audio/mpeg"/>"#
        ));
        assert_eq!(audio_urls(&body), [AUDIO_URL.to_string()].into());
    }

    #[test]
    fn stripping_leaves_everything_else_alone() {
        let plain = "<item><title>a &lt; b</title></item>";
        assert!(matches!(strip_media_player(plain), std::borrow::Cow::Borrowed(_)));
        assert_eq!(strip_media_player("<media:playerish/>"), "<media:playerish/>");
        assert_eq!(strip_media_player("a<media:player url=\"x\"/>b<media:player>y</media:player>c"), "abc");
        assert_eq!(strip_media_player("a<media:player url=\"x\">b"), "a<media:player url=\"x\">b");
    }

    const FEED: &str = r#"<?xml version="1.0"?>
<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd" xmlns:atom="http://www.w3.org/2005/Atom">
<channel>
  <atom:link href="https://feeds.example/show.xml" rel="self" type="application/rss+xml"/>
  <title>New Name</title>
  <link>https://show.example</link>
  <description><![CDATA[<p>About the show</p>]]></description>
  <itunes:author>The Hosts</itunes:author>
  <image><url>https://cdn.example/old-small.jpg</url><title>New Name</title><link>https://show.example</link></image>
  <itunes:image href="https://cdn.example/new.jpg"/>
  <item>
    <title>E1</title>
    <itunes:image href="https://cdn.example/e1.jpg"/>
    <enclosure url="https://cdn.example/e1.mp3" type="audio/mpeg" length="1"/>
  </item>
</channel>
</rss>"#;

    #[test]
    fn reads_channel_details() {
        let m = parse(FEED).unwrap();
        assert_eq!(m.name.as_deref(), Some("New Name"));
        assert_eq!(m.author.as_deref(), Some("The Hosts"));
        assert_eq!(m.website.as_deref(), Some("https://show.example/"));
        assert_eq!(m.artwork.as_deref(), Some("https://cdn.example/new.jpg"));
        assert_eq!(m.description.as_deref(), Some("<p>About the show</p>"));
    }

    #[test]
    fn episode_image_is_not_the_podcast_artwork() {
        let feed = FEED.replace(r#"<itunes:image href="https://cdn.example/new.jpg"/>"#, "");
        assert_eq!(parse(&feed).unwrap().artwork.as_deref(), Some("https://cdn.example/old-small.jpg"));
    }

    #[test]
    fn empty_fields_are_left_out() {
        let feed = FEED.replace("<title>New Name</title>", "<title>  </title>").replace("<itunes:author>The Hosts</itunes:author>", "");
        let m = parse(&feed).unwrap();
        assert_eq!(m.name, None);
        assert_eq!(m.author, None);
        assert!(m.fields().iter().all(|(col, _)| *col != "podcastname" && *col != "author"));
    }

    #[test]
    fn not_a_feed() {
        assert_eq!(parse("<html><body>nope</body></html>"), None);
    }

    #[test]
    fn reads_each_episodes_own_image() {
        let feed = r#"<rss xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd"><channel>
<title>Show</title><itunes:image href="https://cdn.example/show.jpg"/>
<item><title><![CDATA[Tom & Jerry]]></title><guid isPermaLink="false"> g-1 </guid>
  <enclosure url="https://cdn.example/1.mp3" type="audio/mpeg"/>
  <itunes:image href="https://img.example/abc123"/></item>
<item><title>Bits &amp; Bobs</title><enclosure url="https://cdn.example/2.mp3" type="audio/mpeg"/>
  <podcast:images xmlns:podcast="x"><itunes:image href="https://wrong.example/nested.jpg"/></podcast:images>
  <itunes:image href="https://img.example/2.jpg"/></item>
<item><title>No Image</title><guid>g-3</guid></item>
</channel></rss>"#;
        let images = item_details(feed);
        assert_eq!(images.image(Some("g-1"), None, None), Some("https://img.example/abc123"));
        assert_eq!(images.image(None, Some("https://cdn.example/1.mp3"), None), Some("https://img.example/abc123"));
        assert_eq!(images.image(None, None, Some("Tom & Jerry")), Some("https://img.example/abc123"));
        assert_eq!(images.image(None, Some("https://cdn.example/2.mp3"), None), Some("https://img.example/2.jpg"));
        assert_eq!(images.image(None, None, Some("Bits & Bobs")), Some("https://img.example/2.jpg"));
        assert_eq!(images.image(Some("g-3"), None, Some("No Image")), None);
    }

    #[test]
    fn reads_each_episodes_numbers() {
        let feed = r#"<rss xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd" xmlns:podcast="https://podcastindex.org/namespace/1.0"><channel>
<title>Show</title>
<item><title>Interview</title><guid>g-1</guid><itunes:season>2</itunes:season><itunes:episode> 05 </itunes:episode><itunes:episodeType>Full</itunes:episodeType>
  <podcast:season name="Two">9</podcast:season></item>
<item><title>Interview</title><guid>g-2</guid></item>
<item><title>Part</title><guid>g-3</guid><podcast:season>3</podcast:season><podcast:episode display="Ch.4">4.5</podcast:episode><itunes:episode>soon</itunes:episode></item>
<item><title>Odd</title><guid>g-4</guid><itunes:season>-1</itunes:season><itunes:episode>99999999999</itunes:episode><itunes:episodeType>other</itunes:episodeType></item>
</channel></rss>"#;
        let details = item_details(feed);
        let numbers = |guid| details.numbers(Some(guid), None, Some("Interview"));
        let of = |season, episode, kind: Option<&str>| EpisodeNumbers { season, episode, kind: kind.map(str::to_string) };
        assert_eq!(numbers("g-1"), of(Some(2), Some(5), Some("full")));
        assert_eq!(numbers("g-2"), of(None, None, None));
        assert_eq!(numbers("g-3"), of(Some(3), Some(4), None));
        assert_eq!(numbers("g-4"), of(None, None, None));
    }

    #[test]
    fn merges_edited_fields() {
        assert_eq!(merge_edited(None, &["podcastname"]).as_deref(), Some("podcastname"));
        assert_eq!(merge_edited(Some("podcastname"), &["artworkurl", "podcastname"]).as_deref(), Some("podcastname,artworkurl"));
        assert_eq!(merge_edited(Some("bogus"), &["feedurl"]), None);
    }
}
