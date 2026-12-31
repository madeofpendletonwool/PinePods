//! Episode transcripts: the files feeds link to (WebVTT, SRT, Podcasting 2.0 JSON,
//! HTML or plain text) and the server's generated ones, turned into lines to show.

use serde::Deserialize;

use crate::api::TranscriptLink;

/// One stretch of speech, with when it starts and ends in seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub speaker: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Transcript {
    /// Lines with times, to follow along and jump around in.
    Timed(Vec<Cue>),
    /// Paragraphs without times.
    Text(Vec<String>),
}

impl Transcript {
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Timed(cues) => cues.is_empty(),
            Self::Text(paragraphs) => paragraphs.is_empty(),
        }
    }
}

/// The link worth fetching when a feed offers several: timed formats first.
pub fn best_link(links: &[TranscriptLink]) -> Option<&TranscriptLink> {
    let rank = |link: &TranscriptLink| {
        let mime = link.mime_type.to_ascii_lowercase();
        let url = link.url.to_ascii_lowercase();
        if mime.contains("vtt") || url.ends_with(".vtt") {
            0
        } else if mime.contains("srt") || url.ends_with(".srt") {
            1
        } else if mime.contains("json") || url.ends_with(".json") {
            2
        } else if mime.contains("html") {
            3
        } else {
            4
        }
    };
    links
        .iter()
        .filter(|l| !l.url.trim().is_empty())
        .min_by_key(|l| rank(l))
}

/// Parses a transcript file. The format comes from the content where it can, since
/// feeds often label a WebVTT file `text/plain`.
pub fn parse(content: &str, mime_type: &str) -> Transcript {
    let trimmed = content.trim_start_matches('\u{feff}').trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        let cues = parse_json(trimmed);
        if !cues.is_empty() {
            return Transcript::Timed(group(cues));
        }
    }
    if trimmed.contains("-->") {
        let cues = parse_cues(trimmed);
        if !cues.is_empty() {
            return Transcript::Timed(group(cues));
        }
    }
    let html = mime_type.contains("html") || (trimmed.starts_with('<') && trimmed.contains("</"));
    Transcript::Text(if html {
        html_paragraphs(trimmed)
    } else {
        text_paragraphs(trimmed)
    })
}

/// The server's generated transcript: JSON `[{"start", "end", "text"}]`.
pub fn from_segments(json: &str) -> Vec<Cue> {
    #[derive(Deserialize)]
    struct Segment {
        start: f64,
        #[serde(default)]
        end: f64,
        #[serde(default)]
        text: String,
        #[serde(default)]
        speaker: Option<String>,
    }
    let segments: Vec<Segment> = serde_json::from_str(json).unwrap_or_default();
    let cues = segments
        .into_iter()
        .filter(|s| !s.text.trim().is_empty())
        .map(|s| Cue {
            start: s.start,
            end: s.end.max(s.start),
            text: s.text.trim().to_string(),
            speaker: s.speaker.filter(|s| !s.trim().is_empty()),
        })
        .collect();
    group(cues)
}

/// The line playing at `position` seconds: the last one that has started.
pub fn current(cues: &[Cue], position: f64) -> Option<usize> {
    let after = cues.partition_point(|c| c.start <= position);
    after.checked_sub(1)
}

/// `01:02:03.500`, `02:03,5` or `3.5` in seconds.
fn timestamp(raw: &str) -> Option<f64> {
    let raw = raw.trim().replace(',', ".");
    let mut seconds = 0.0;
    for part in raw.split(':') {
        let value: f64 = part.trim().parse().ok()?;
        seconds = seconds * 60.0 + value;
    }
    Some(seconds)
}

/// WebVTT and SRT: a `start --> end` line, then the text up to a blank line.
fn parse_cues(content: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let mut lines = content.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((start, rest)) = line.split_once("-->") else {
            continue;
        };
        // VTT cue settings (`align:start`) follow the end time.
        let end = rest.split_whitespace().next().unwrap_or_default();
        let (Some(start), Some(end)) = (timestamp(start), timestamp(end)) else {
            continue;
        };
        let mut speaker = None;
        let mut text = Vec::new();
        while let Some(next) = lines.peek() {
            if next.trim().is_empty() || next.contains("-->") {
                break;
            }
            let next = lines.next().unwrap_or_default();
            let (who, said) = strip_voice(next);
            if speaker.is_none() {
                speaker = who;
            }
            let said = strip_tags(&said);
            if !said.trim().is_empty() {
                text.push(said.trim().to_string());
            }
        }
        if !text.is_empty() {
            cues.push(Cue {
                start,
                end: end.max(start),
                text: text.join(" "),
                speaker,
            });
        }
    }
    cues
}

/// Takes the speaker out of a VTT `<v Name>text</v>` line.
fn strip_voice(line: &str) -> (Option<String>, String) {
    let Some(open) = line.find("<v") else {
        return (None, line.to_string());
    };
    let after = &line[open + 2..];
    if !after.starts_with([' ', '.']) {
        return (None, line.to_string());
    }
    let Some(close) = after.find('>') else {
        return (None, line.to_string());
    };
    // `<v.loud Name>`: classes come before the space.
    let name = after[..close]
        .split_once(' ')
        .map(|(_, n)| n.trim().to_string())
        .filter(|n| !n.is_empty());
    let text = format!("{}{}", &line[..open], &after[close + 1..]);
    (name, text)
}

/// Podcasting 2.0 JSON: `{"segments": [{"speaker", "startTime", "endTime", "body"}]}`.
fn parse_json(content: &str) -> Vec<Cue> {
    #[derive(Deserialize)]
    struct File {
        #[serde(default)]
        segments: Vec<Segment>,
    }
    #[derive(Deserialize)]
    struct Segment {
        #[serde(rename = "startTime", alias = "start")]
        start: f64,
        #[serde(rename = "endTime", alias = "end", default)]
        end: f64,
        #[serde(alias = "text", default)]
        body: String,
        #[serde(default)]
        speaker: Option<String>,
    }
    let segments = serde_json::from_str::<File>(content)
        .map(|f| f.segments)
        .or_else(|_| serde_json::from_str::<Vec<Segment>>(content))
        .unwrap_or_default();
    segments
        .into_iter()
        .filter(|s| !s.body.trim().is_empty())
        .map(|s| Cue {
            start: s.start,
            end: s.end.max(s.start),
            text: s.body.trim().to_string(),
            speaker: s.speaker.filter(|s| !s.trim().is_empty()),
        })
        .collect()
}

/// Joins the short pieces caption files are cut into (a few words each) into lines
/// that read as sentences. A line ends at a new speaker, a pause, a sentence end once
/// it's long enough, or when it gets long.
fn group(cues: Vec<Cue>) -> Vec<Cue> {
    const ENOUGH: usize = 60;
    const MAX: usize = 280;
    /// Seconds of quiet that end a line whatever was said.
    const PAUSE: f64 = 2.0;
    let mut lines: Vec<Cue> = Vec::new();
    let mut open = false;
    for cue in cues {
        if open && let Some(last) = lines.last_mut() {
            let same_speaker = cue.speaker.is_none() || cue.speaker == last.speaker;
            let pause = cue.start - last.end > PAUSE;
            if same_speaker && !pause && last.text.len() + cue.text.len() < MAX {
                last.text.push(' ');
                last.text.push_str(&cue.text);
                last.end = cue.end.max(last.end);
                open = !ends_line(&last.text, ENOUGH);
                continue;
            }
        }
        open = !ends_line(&cue.text, ENOUGH);
        lines.push(cue);
    }
    lines
}

fn ends_line(text: &str, enough: usize) -> bool {
    let text = text.trim_end_matches(['"', '\'', '”', '’', ')']);
    text.len() >= enough && text.ends_with(['.', '?', '!', '…'])
}

fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    decode_entities(&out)
}

fn decode_entities(text: &str) -> String {
    text.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Paragraphs from HTML: block tags and line breaks start a new one.
fn html_paragraphs(html: &str) -> Vec<String> {
    let mut marked = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        marked.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[open + 1..open + close]
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(
            tag.as_str(),
            "p" | "br" | "div" | "li" | "h1" | "h2" | "h3" | "h4" | "tr" | "section"
        ) {
            marked.push('\n');
        } else {
            marked.push(' ');
        }
        rest = &rest[open + close + 1..];
    }
    marked.push_str(rest);
    text_paragraphs(&decode_entities(&marked))
}

fn text_paragraphs(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(url: &str, mime: &str) -> TranscriptLink {
        TranscriptLink {
            url: url.into(),
            mime_type: mime.into(),
            language: None,
        }
    }

    #[test]
    fn parses_vtt_with_voices_and_settings() {
        let vtt = "WEBVTT\n\nNOTE made by hand\n\n00:00:01.500 --> 00:00:04.000 align:start\n<v Host>Welcome</v> back\nto the show.\n\n1\n01:02:03,000 --> 01:02:05,000\n<i>Later</i> on &amp; on\n";
        let Transcript::Timed(cues) = parse(vtt, "text/vtt") else {
            panic!("expected timed lines");
        };
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].start, 1.5);
        assert_eq!(cues[0].end, 4.0);
        assert_eq!(cues[0].text, "Welcome back to the show.");
        assert_eq!(cues[0].speaker.as_deref(), Some("Host"));
        assert_eq!(cues[1].start, 3723.0);
        assert_eq!(cues[1].text, "Later on & on");
    }

    #[test]
    fn a_vtt_labelled_plain_text_is_still_timed() {
        let vtt = "WEBVTT\n\n00:01.000 --> 00:02.000\nHello\n";
        assert!(matches!(parse(vtt, "text/plain"), Transcript::Timed(_)));
    }

    #[test]
    fn parses_srt() {
        let srt = "1\n00:00:00,000 --> 00:00:02,500\nFirst line\nsecond half\n\n2\n00:00:02,500 --> 00:00:05,000\nNext\n";
        let Transcript::Timed(cues) = parse(srt, "application/srt") else {
            panic!("expected timed lines");
        };
        // Short pieces without a sentence end join into one line.
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "First line second half Next");
        assert_eq!((cues[0].start, cues[0].end), (0.0, 5.0));
    }

    #[test]
    fn groups_short_cues_into_sentences() {
        let cue = |start: f64, text: &str, speaker: Option<&str>| Cue {
            start,
            end: start + 1.0,
            text: text.into(),
            speaker: speaker.map(str::to_string),
        };
        let lines = group(vec![
            cue(
                0.0,
                "Have you ever tried installing an app on your computer",
                None,
            ),
            cue(1.0, "but ended up with something else?", None),
            cue(2.0, "Like, you downloaded it.", None),
            cue(3.0, "I did.", Some("Guest")),
        ]);
        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines[0].text,
            "Have you ever tried installing an app on your computer but ended up with something else?"
        );
        assert_eq!(lines[0].end, 2.0);
        assert_eq!(lines[2].speaker.as_deref(), Some("Guest"));
    }

    #[test]
    fn parses_podcasting_json() {
        let json = r#"{"version":"1.0.0","segments":[
            {"speaker":"Ann","startTime":0.5,"endTime":2.0,"body":"Hi there, this is a test of the JSON transcript format."},
            {"speaker":"Bob","startTime":2.0,"endTime":3.0,"body":"Hello."}]}"#;
        let Transcript::Timed(cues) = parse(json, "application/json") else {
            panic!("expected timed lines");
        };
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[1].speaker.as_deref(), Some("Bob"));
        assert_eq!(cues[1].start, 2.0);
    }

    #[test]
    fn html_and_text_become_paragraphs() {
        let html =
            "<html><body><p>First &amp; <b>bold</b></p><p>Second</p>Third<br>Fourth</body></html>";
        assert_eq!(
            parse(html, "text/html"),
            Transcript::Text(vec![
                "First & bold".into(),
                "Second".into(),
                "Third".into(),
                "Fourth".into()
            ])
        );
        assert_eq!(
            parse("one\n\n  two  words \n", "text/plain"),
            Transcript::Text(vec!["one".into(), "two words".into()])
        );
    }

    #[test]
    fn reads_generated_segments() {
        let cues = from_segments(
            r#"[{"start":0,"end":1.5,"text":" Hello there."},{"start":1.5,"end":3,"text":""}]"#,
        );
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "Hello there.");
        assert!(from_segments("not json").is_empty());
    }

    #[test]
    fn finds_the_current_line() {
        let cues: Vec<Cue> = [0.0, 5.0, 10.0]
            .into_iter()
            .map(|start| Cue {
                start,
                end: start + 5.0,
                text: "x".into(),
                speaker: None,
            })
            .collect();
        assert_eq!(current(&cues, 0.0), Some(0));
        assert_eq!(current(&cues, 7.0), Some(1));
        assert_eq!(current(&cues, 99.0), Some(2));
        assert_eq!(current(&cues[1..], 1.0), None);
    }

    #[test]
    fn prefers_timed_links() {
        let links = vec![
            link("https://x/t.html", "text/html"),
            link("https://x/t.srt", "application/srt"),
            link("https://x/t.vtt", "text/vtt"),
        ];
        assert_eq!(best_link(&links).unwrap().url, "https://x/t.vtt");
        assert!(best_link(&[link(" ", "text/vtt")]).is_none());
    }
}
