//! Podcasting 2.0 tags, read once per feed at refresh time and stored, so podcast and episode
//! pages never fetch a feed to show hosts, guests, podroll, funding, value, chapters or
//! transcripts.
//!
//! One streaming pass with quick-xml: tag order, line layout, namespace prefix and escaping don't
//! matter, and a malformed tail still yields everything before it.

use quick_xml::events::{BytesStart, Event};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FeedPerson {
    pub name: String,
    pub role: Option<String>,
    pub group: Option<String>,
    pub img: Option<String>,
    pub href: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Transcript {
    pub url: String,
    pub mime_type: Option<String>,
    pub language: Option<String>,
    pub rel: Option<String>,
}

/// A chapter written in the feed itself (Podlove Simple Chapters, `psc:chapters`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct InlineChapter {
    pub start_ms: u64,
    pub title: String,
    pub href: Option<String>,
    pub image: Option<String>,
}

impl InlineChapter {
    /// In the shape of a Podcasting 2.0 chapters file, which is what clients read.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "startTime": self.start_ms as f64 / 1000.0,
            "title": self.title,
            "url": self.href,
            "img": self.image,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ItemTags {
    pub guid: Option<String>,
    pub enclosure_url: Option<String>,
    pub people: Vec<FeedPerson>,
    pub chapters_url: Option<String>,
    pub inline_chapters: Vec<InlineChapter>,
    pub transcripts: Vec<Transcript>,
    /// The episode's own web page.
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PodrollItem {
    pub feed_guid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Funding {
    pub url: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ValueRecipient {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub address: String,
    pub split: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ValueBlock {
    #[serde(rename = "type")]
    pub kind: String,
    pub method: String,
    pub suggested: Option<String>,
    pub recipients: Vec<ValueRecipient>,
}

/// Channel-level data stored as JSON on the podcast row (`Podcasts.Podcasting2Data`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChannelExtras {
    pub podroll: Vec<PodrollItem>,
    pub funding: Vec<Funding>,
    pub value: Vec<ValueBlock>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct FeedTags {
    pub podcast_guid: Option<String>,
    pub people: Vec<FeedPerson>,
    pub extras: ChannelExtras,
    /// Only items carrying at least one tag we store.
    pub items: Vec<ItemTags>,
}

impl FeedTags {
    /// Stable fingerprint, stored with the podcast so an unchanged feed costs no writes.
    pub fn fingerprint(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.hash(&mut h);
        format!("{:016x}", h.finish())
    }

    pub fn has_people(&self) -> bool {
        !self.people.is_empty() || self.items.iter().any(|i| !i.people.is_empty())
    }
}

fn attr(e: &BytesStart, key: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.as_ref() == key)
        .and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok().map(|v| v.trim().to_string()))
        .filter(|v| !v.is_empty())
}

/// `podcast:<local>` under any namespace prefix.
fn is_p20(e: &BytesStart, local: &str) -> bool {
    let q = e.name();
    q.prefix().is_some() && q.local_name().as_ref() == local
}

fn http_url(raw: Option<String>) -> Option<String> {
    let raw = raw?;
    let lower = raw.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://")).then_some(raw)
}

fn clean_name(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect()
}

/// Inline chapters kept per episode, and the longest title and link kept.
const MAX_INLINE_CHAPTERS: usize = 1000;
const MAX_CHAPTER_TITLE: usize = 500;
const MAX_CHAPTER_LINK: usize = 2048;

/// A chapter start in Normal Play Time (`HH:MM:SS.mmm`, `MM:SS`, or plain seconds) -> ms.
fn chapter_start(raw: &str) -> Option<u64> {
    let raw = raw.trim();
    let raw = raw.strip_prefix("npt=").unwrap_or(raw);
    let (clock, fraction) = match raw.split_once(['.', ',']) {
        Some((c, f)) => (c, f),
        None => (raw, ""),
    };
    let digits = |s: &str| !s.is_empty() && s.len() <= 7 && s.bytes().all(|b| b.is_ascii_digit());
    if !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let parts: Vec<&str> = clock.split(':').take(4).collect();
    if parts.len() > 3 || !parts.iter().all(|p| digits(p)) {
        return None;
    }
    let seconds = parts.iter().try_fold(0u64, |acc, p| Some(acc * 60 + p.parse::<u64>().ok()?))?;
    let ms = format!("{:0<3}", fraction.chars().take(3).collect::<String>()).parse::<u64>().ok()?;
    // Clients hold start times as 32-bit seconds; nothing real is anywhere near that long.
    (seconds < 10_000_000).then_some(seconds * 1000 + ms)
}

/// `<psc:chapter start title href image>`; None without a usable start and title.
fn inline_chapter(e: &BytesStart) -> Option<InlineChapter> {
    let start_ms = chapter_start(&attr(e, "start")?)?;
    let title: String = attr(e, "title")?.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_CHAPTER_TITLE).collect();
    let link = |key: &str| http_url(attr(e, key)).filter(|u| u.len() <= MAX_CHAPTER_LINK && !u.contains(char::is_control));
    (!title.is_empty()).then(|| InlineChapter { start_ms, title, href: link("href"), image: link("image") })
}

/// An opening `<psc:chapters>`: like other tags here under any prefix, or as the default
/// namespace. `<podcast:chapters>` has a `url` instead of children.
fn opens_inline_chapters(e: &BytesStart) -> bool {
    e.name().local_name().as_ref() == "chapters"
        && attr(e, "url").is_none()
        && (e.name().prefix().is_some() || attr(e, "xmlns").is_some_and(|ns| ns.contains("podlove.org/simple-chapters")))
}

pub fn parse(feed: &str) -> FeedTags {
    let mut reader = quick_xml::Reader::from_str(feed);
    let mut tags = FeedTags::default();
    let mut item: Option<ItemTags> = None;
    // Text of the element currently being captured (person name, guid, funding label).
    let mut text = String::new();
    let mut capturing = false;
    let mut open_person: Option<BytesStart<'static>> = None;
    let mut open_funding: Option<String> = None;
    let mut in_guid = false;
    let mut in_link = false;
    let mut in_podroll = false;
    let mut in_chapters = false;
    let mut open_value: Option<ValueBlock> = None;

    loop {
        let event = match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(ev) => ev,
            Err(e) => {
                tracing::debug!("Podcasting 2.0 parse stopped early: {e}");
                break;
            }
        };
        match event {
            Event::Start(e) => {
                let name = e.name();
                if name.as_ref() == "item" {
                    item = Some(ItemTags::default());
                } else if in_chapters {
                    add_inline_chapter(&e, &mut item);
                } else if opens_inline_chapters(&e) {
                    // Only the first list counts.
                    in_chapters = item.as_ref().is_some_and(|it| it.inline_chapters.is_empty());
                } else if name.as_ref() == "guid" && item.is_some() {
                    in_guid = true;
                    capturing = true;
                    text.clear();
                } else if name.as_ref() == "link" && item.as_ref().is_some_and(|it| it.link.is_none()) {
                    in_link = true;
                    capturing = true;
                    text.clear();
                } else if is_p20(&e, "person") {
                    open_person = Some(e.into_owned());
                    capturing = true;
                    text.clear();
                } else if is_p20(&e, "funding") && item.is_none() {
                    open_funding = http_url(attr(&e, "url"));
                    capturing = true;
                    text.clear();
                } else if is_p20(&e, "guid") && item.is_none() {
                    capturing = true;
                    text.clear();
                } else if is_p20(&e, "podroll") && item.is_none() {
                    in_podroll = true;
                } else if is_p20(&e, "value") && item.is_none() {
                    open_value = Some(value_block(&e));
                } else {
                    handle_empty(&e, &mut item, &mut tags, in_podroll, &mut open_value);
                }
            }
            Event::Empty(e) => {
                if in_chapters {
                    add_inline_chapter(&e, &mut item);
                } else if is_p20(&e, "value") && item.is_none() {
                    // A value block with no recipients isn't useful; skip it.
                } else if is_p20(&e, "funding") && item.is_none() {
                    if let Some(url) = http_url(attr(&e, "url")) {
                        tags.extras.funding.push(Funding { url, description: String::new() });
                    }
                } else {
                    handle_empty(&e, &mut item, &mut tags, in_podroll, &mut open_value);
                }
            }
            Event::Text(t) if capturing => text.push_str(&t.xml10_content()),
            Event::GeneralRef(r) if capturing => {
                text.push('&');
                text.push_str(&r.xml10_content());
                text.push(';');
            }
            Event::CData(c) if capturing => text.push_str(&quick_xml::escape::escape(c.into_inner().into_owned())),
            Event::End(e) => {
                let name = e.name();
                let take = |text: &mut String| {
                    let raw = std::mem::take(text);
                    let v = quick_xml::escape::unescape(&raw).map(|c| c.into_owned()).unwrap_or(raw);
                    v.trim().to_string()
                };
                if name.as_ref() == "item" {
                    in_chapters = false;
                    if let Some(mut it) = item.take() {
                        it.inline_chapters.sort_by_key(|c| c.start_ms);
                        it.inline_chapters.dedup();
                        if !it.people.is_empty()
                            || it.chapters_url.is_some()
                            || !it.inline_chapters.is_empty()
                            || !it.transcripts.is_empty()
                            || it.link.is_some()
                        {
                            tags.items.push(it);
                        }
                    }
                } else if in_chapters {
                    in_chapters = name.local_name().as_ref() != "chapters";
                } else if in_guid && name.as_ref() == "guid" {
                    in_guid = false;
                    capturing = false;
                    let v = take(&mut text);
                    if let Some(it) = item.as_mut() {
                        it.guid = (!v.is_empty()).then_some(v);
                    }
                } else if in_link && name.as_ref() == "link" {
                    in_link = false;
                    capturing = false;
                    let v = take(&mut text);
                    if let Some(it) = item.as_mut() {
                        it.link = http_url(Some(v)).filter(|u| u.len() <= MAX_CHAPTER_LINK && !u.contains(char::is_control));
                    }
                } else if name.local_name().as_ref() == "person" && open_person.is_some() {
                    capturing = false;
                    let start = open_person.take().unwrap();
                    let n = clean_name(&take(&mut text));
                    if !n.is_empty() {
                        let p = FeedPerson {
                            name: n,
                            role: attr(&start, "role"),
                            group: attr(&start, "group"),
                            img: http_url(attr(&start, "img")),
                            href: http_url(attr(&start, "href")),
                        };
                        let list = match item.as_mut() {
                            Some(it) => &mut it.people,
                            None => &mut tags.people,
                        };
                        if !list.contains(&p) {
                            list.push(p);
                        }
                    }
                } else if name.local_name().as_ref() == "funding" && item.is_none() && capturing {
                    capturing = false;
                    let description = take(&mut text);
                    if let Some(url) = open_funding.take() {
                        tags.extras.funding.push(Funding { url, description });
                    }
                } else if name.local_name().as_ref() == "guid" && name.prefix().is_some() && item.is_none() && capturing {
                    capturing = false;
                    let v = take(&mut text);
                    tags.podcast_guid = (!v.is_empty()).then_some(v);
                } else if name.local_name().as_ref() == "podroll" {
                    in_podroll = false;
                } else if name.local_name().as_ref() == "value" && item.is_none() {
                    if let Some(block) = open_value.take() {
                        if !block.recipients.is_empty() {
                            tags.extras.value.push(block);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    tags
}

fn value_block(e: &BytesStart) -> ValueBlock {
    ValueBlock {
        kind: attr(e, "type").unwrap_or_default(),
        method: attr(e, "method").unwrap_or_default(),
        suggested: attr(e, "suggested"),
        recipients: Vec::new(),
    }
}

fn add_inline_chapter(e: &BytesStart, item: &mut Option<ItemTags>) {
    let Some(it) = item.as_mut() else { return };
    if e.name().local_name().as_ref() == "chapter" && it.inline_chapters.len() < MAX_INLINE_CHAPTERS {
        it.inline_chapters.extend(inline_chapter(e));
    }
}

/// Self-closing (or childless) elements we read attributes from.
fn handle_empty(e: &BytesStart, item: &mut Option<ItemTags>, tags: &mut FeedTags, in_podroll: bool, open_value: &mut Option<ValueBlock>) {
    if let Some(it) = item.as_mut() {
        if e.name().as_ref() == "enclosure" {
            if it.enclosure_url.is_none() {
                it.enclosure_url = attr(e, "url");
            }
        } else if is_p20(e, "chapters") {
            if it.chapters_url.is_none() {
                it.chapters_url = http_url(attr(e, "url"));
            }
        } else if is_p20(e, "transcript") {
            if let Some(url) = http_url(attr(e, "url")) {
                it.transcripts.push(Transcript { url, mime_type: attr(e, "type"), language: attr(e, "language"), rel: attr(e, "rel") });
            }
        }
        return;
    }
    if in_podroll && is_p20(e, "remoteItem") {
        if let Some(feed_guid) = attr(e, "feedGuid") {
            tags.extras.podroll.push(PodrollItem { feed_guid });
        }
    } else if is_p20(e, "valueRecipient") {
        if let Some(block) = open_value.as_mut() {
            block.recipients.push(ValueRecipient {
                name: attr(e, "name").unwrap_or_default(),
                kind: attr(e, "type").unwrap_or_default(),
                address: attr(e, "address").unwrap_or_default(),
                split: attr(e, "split").unwrap_or_default(),
            });
        }
    }
}

/// Name key for matching people: accent-folded, lowercased, punctuation dropped, whitespace
/// collapsed. Must stay identical to `normalize_name` in database_functions/migration_definitions.py
/// (which backfills existing rows) and to PodPeopleDB's.
pub fn normalize_name(name: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let folded: String = name
        .nfkd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .flat_map(|c| c.to_lowercase())
        .map(|c| match c {
            'ß' => 's',
            'ø' => 'o',
            'æ' => 'a',
            'đ' | 'ð' => 'd',
            'ł' => 'l',
            other => other,
        })
        .collect();
    let mut out = String::with_capacity(folded.len());
    for c in folded.chars() {
        if c.is_alphanumeric() {
            out.push(c);
        } else if c.is_whitespace() || c == '-' || c == '_' {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Lowercased Podcasting 2.0 role; missing means "host" per the spec.
pub fn normalize_role(role: Option<&str>) -> String {
    let r = role.unwrap_or("").trim().to_lowercase();
    let r = r.split_whitespace().collect::<Vec<_>>().join(" ");
    match r.as_str() {
        "" | "hosts" => "host".into(),
        "cohost" | "co host" => "co-host".into(),
        "guests" => "guest".into(),
        _ => r.chars().take(60).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED: &str = r#"<rss xmlns:podcast="https://podcastindex.org/namespace/1.0"><channel>
<title>T</title>
<podcast:guid>abc-123</podcast:guid>
<podcast:person role="host" img="https://x/a.jpg">Alice &amp; Co</podcast:person>
<podcast:person
   role="Guest">Bob
   Builder</podcast:person>
<podcast:person href="javascript:alert(1)">Mallory</podcast:person>
<podcast:funding url="https://fund.example">Support us</podcast:funding>
<podcast:podroll><podcast:remoteItem feedGuid="g-1"/><podcast:remoteItem feedGuid="g-2"/></podcast:podroll>
<podcast:value type="lightning" method="keysend" suggested="0.00000005000">
  <podcast:valueRecipient name="Alice" type="node" address="03ab" split="90"/>
  <podcast:valueRecipient name="App" type="node" address="02cd" split="10"/>
</podcast:value>
<item><title>E2</title><link>https://show.example/e2?a=1&amp;b=2</link><guid isPermaLink="false">e-2</guid><enclosure url="https://cdn/e2.mp3?a=1&amp;b=2"/>
  <podcast:person role="guest">Carol</podcast:person>
  <podcast:chapters url="https://cdn/e2.json" type="application/json+chapters"/>
  <podcast:transcript url="https://cdn/e2.srt" type="application/srt" language="en"/>
</item>
<item><title>E1</title><guid>e-1</guid><enclosure url="https://cdn/e1.mp3"/></item>
</channel></rss>"#;

    #[test]
    fn parses_everything() {
        let t = parse(FEED);
        assert_eq!(t.podcast_guid.as_deref(), Some("abc-123"));
        assert_eq!(t.people.len(), 3);
        assert_eq!(t.people[0].name, "Alice & Co");
        assert_eq!(t.people[0].img.as_deref(), Some("https://x/a.jpg"));
        assert_eq!(t.people[1].name, "Bob Builder");
        assert_eq!(t.people[2].href, None, "non-http links are dropped");
        assert_eq!(t.extras.funding, vec![Funding { url: "https://fund.example".into(), description: "Support us".into() }]);
        assert_eq!(t.extras.podroll.len(), 2);
        assert_eq!(t.extras.value[0].recipients.len(), 2);
        assert_eq!(t.items.len(), 1, "items without tags aren't kept");
        let it = &t.items[0];
        assert_eq!(it.link.as_deref(), Some("https://show.example/e2?a=1&b=2"));
        assert_eq!(it.guid.as_deref(), Some("e-2"));
        assert_eq!(it.enclosure_url.as_deref(), Some("https://cdn/e2.mp3?a=1&b=2"));
        assert_eq!(it.people[0].name, "Carol");
        assert_eq!(it.chapters_url.as_deref(), Some("https://cdn/e2.json"));
        assert_eq!(it.transcripts[0].language.as_deref(), Some("en"));
        assert!(t.has_people());
        assert_eq!(parse(&FEED.replace('\n', "")).fingerprint(), t.fingerprint(), "layout doesn't matter");
    }

    fn inline(chapters: &str) -> Vec<InlineChapter> {
        let feed = format!(
            r#"<rss><channel><item><guid>e</guid>{chapters}<podcast:person>Zoe</podcast:person></item></channel></rss>"#
        );
        let t = parse(&feed);
        assert_eq!(t.items[0].people.len(), 1, "tags after the chapters are still read");
        t.items[0].inline_chapters.clone()
    }

    #[test]
    fn reads_podlove_simple_chapters() {
        let c = inline(
            r#"<psc:chapters version="1.2" xmlns:psc="http://podlove.org/simple-chapters">
                <psc:chapter start="00:03:07.250" title="Podlove &amp; more" href="http://podlove.org/" image="https://x/i.png"/>
                <psc:chapter start="0" title="Welcome"></psc:chapter>
                <psc:chapter start="8:26.2" title="Script" href="javascript:alert(1)" image="data:image/png;base64,AA"/>
            </psc:chapters>"#,
        );
        let brief: Vec<(u64, &str)> = c.iter().map(|c| (c.start_ms, c.title.as_str())).collect();
        assert_eq!(brief, [(0, "Welcome"), (187_250, "Podlove & more"), (506_200, "Script")], "in order of time");
        assert_eq!(c[1].href.as_deref(), Some("http://podlove.org/"));
        assert_eq!(c[1].image.as_deref(), Some("https://x/i.png"));
        assert_eq!((&c[2].href, &c[2].image), (&None, &None), "only http links are kept");
        assert_eq!(
            c[1].to_json(),
            serde_json::json!({ "startTime": 187.25, "title": "Podlove & more", "url": "http://podlove.org/", "img": "https://x/i.png" })
        );
        // The default namespace, and another prefix.
        assert_eq!(inline(r#"<chapters xmlns="http://podlove.org/simple-chapters"><chapter start="1" title="A"/></chapters>"#).len(), 1);
        assert_eq!(inline(r#"<sc:chapters><sc:chapter start="1" title="A"/></sc:chapters>"#).len(), 1);
        // Outside a list, or an element that only links to a file, there are none.
        assert!(inline(r#"<psc:chapter start="1" title="A"/>"#).is_empty());
        assert!(inline(r#"<podcast:chapters url="https://x/c.json"></podcast:chapters>"#).is_empty());
    }

    #[test]
    fn chapter_start_formats() {
        for (raw, ms) in [
            ("0", 0), ("95", 95_000), ("95.5", 95_500), ("1:05", 65_000), ("90:00", 5_400_000), ("01:02:03", 3_723_000),
            ("01:02:03.4", 3_723_400), ("01:02:03,045", 3_723_045), ("00:00:01.123456", 1_123), (" npt=12 ", 12_000),
        ] {
            assert_eq!(chapter_start(raw), Some(ms), "{raw}");
        }
        for raw in ["", "now", "-5", "1:-2", "1:2:3:4", "NaN", "inf", "1e9", "::", "12:", "99999999999", "9999999:00:00", "1.2.3"] {
            assert_eq!(chapter_start(raw), None, "{raw}");
        }
    }

    #[test]
    fn bad_chapters_are_dropped_and_huge_lists_cut() {
        let long = "x".repeat(5_000);
        let c = inline(&format!(
            r#"<psc:chapters><psc:chapter title="No start"/><psc:chapter start="1"/><psc:chapter start="soon" title="Bad"/>
               <psc:chapter start="2" title="  &#10; "/><psc:chapter start="3" title="{long}" href="https://x/{long}"/>
               <psc:chapter start="4" title="Twice"/><psc:chapter start="4" title="Twice"/></psc:chapters>"#
        ));
        assert_eq!(c.len(), 2, "{c:?}");
        assert_eq!(c[0].title.len(), MAX_CHAPTER_TITLE);
        assert_eq!(c[0].href, None);

        let many: String = (0..5_000).map(|i| format!(r#"<psc:chapter start="{i}" title="c{i}"/>"#)).collect();
        assert_eq!(inline(&format!("<psc:chapters>{many}</psc:chapters>")).len(), MAX_INLINE_CHAPTERS);
    }

    #[test]
    fn unclosed_chapters_dont_swallow_the_next_episode() {
        let t = parse(
            r#"<rss><channel><item><guid>a</guid><psc:chapters><psc:chapter start="0" title="A"/>
               </item><item><guid>b</guid><podcast:chapters url="https://x/c.json"/></item></channel></rss>"#,
        );
        assert!(t.items.len() <= 2);
        assert!(t.items.iter().all(|i| i.inline_chapters.len() <= 1));
    }

    #[test]
    fn normalizes() {
        assert_eq!(normalize_name("  Griffin   McElroy "), "griffin mcelroy");
        assert_eq!(normalize_name("Beyoncé"), "beyonce");
        assert_eq!(normalize_name("J.R.R. Tolkien"), "jrr tolkien");
        assert_eq!(normalize_role(Some("Host")), "host");
        assert_eq!(normalize_role(None), "host");
        assert_eq!(normalize_role(Some("CoHost")), "co-host");
    }
}
