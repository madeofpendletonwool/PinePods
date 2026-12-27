//! Text around listening notes: the transcript words at a mark or in a highlight, and the
//! Markdown export.

use serde::Deserialize;

use crate::database::listening_notes::{ListeningNote, NoteItem};

/// A mark is usually made just after the words that prompted it, so more is kept before it.
const BEFORE_MARK: f64 = 15.0;
const AFTER_MARK: f64 = 5.0;
/// Longest excerpt, in characters.
const EXCERPT_CHARS: usize = 1200;

/// One timed line of a stored transcript.
#[derive(Debug, Clone, Deserialize)]
pub struct Line {
    #[serde(default)]
    pub start: f64,
    pub end: Option<f64>,
    #[serde(default)]
    pub text: String,
}

/// How far a clip's start and end may move to meet the transcript.
const SNAP: f64 = 6.0;

/// `start` and `end` moved to where a line starts and one ends, so no sentence is cut in half.
/// Each stays put when no line begins or ends near it.
pub fn snap(lines: &[Line], start: f64, end: f64) -> (f64, f64) {
    let nearest = |times: &mut dyn Iterator<Item = f64>, to: f64| {
        times.filter(|t| (t - to).abs() <= SNAP).min_by(|a, b| (a - to).abs().total_cmp(&(b - to).abs()))
    };
    // The line being said at `start` counts from its beginning, the one at `end` to its end.
    let from = lines
        .iter()
        .find(|l| l.start <= start && l.end.is_some_and(|e| e > start))
        .map(|l| l.start).filter(|s| start - s <= SNAP).or_else(|| nearest(&mut lines.iter().map(|l| l.start), start));
    let to = lines
        .iter()
        .find(|l| l.start < end && l.end.is_some_and(|e| e > end))
        .and_then(|l| l.end)
        .filter(|e| e - end <= SNAP)
        .or_else(|| nearest(&mut lines.iter().filter_map(|l| l.end), end));
    match (from.unwrap_or(start), to.unwrap_or(end)) {
        (s, e) if e - s >= 1.0 => (s, e),
        _ => (start, end),
    }
}

/// The lines of a transcript's stored segments, empty when they can't be read.
pub fn lines(segments_json: &str) -> Vec<Line> {
    serde_json::from_str(segments_json).unwrap_or_default()
}

/// The words said around `start`, or between `start` and `end`.
pub fn excerpt(lines: &[Line], start: f64, end: Option<f64>) -> Option<String> {
    let (from, to) = match end {
        Some(end) => (start, end),
        None => (start - BEFORE_MARK, start + AFTER_MARK),
    };
    let mut out = String::new();
    let mut length = 0;
    for (i, line) in lines.iter().enumerate() {
        // A line without an end lasts until the next one.
        let line_end = line.end.or(lines.get(i + 1).map(|l| l.start)).unwrap_or(f64::MAX);
        let text = line.text.trim();
        if line_end <= from || line.start >= to || text.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
            length += 1;
        }
        let left = EXCERPT_CHARS.saturating_sub(length);
        if text.chars().count() > left {
            out.extend(text.chars().take(left));
            out.push('…');
            break;
        }
        length += text.chars().count();
        out.push_str(text);
    }
    (!out.is_empty()).then_some(out)
}

/// `1:02:03`, or `2:03` under an hour.
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as i64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The lines said between `start` and `end`, with times counted from `start`. A line's times may
/// lie outside the stretch; every line has an end.
pub fn within(lines: &[Line], start: f64, end: f64) -> Vec<Line> {
    lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| {
            let line_end = line.end.filter(|e| *e > line.start).or(lines.get(i + 1).map(|l| l.start)).unwrap_or(line.start + 5.0);
            let text = one_line(&line.text);
            (line_end > start && line.start < end && !text.is_empty())
                .then(|| Line { start: line.start - start, end: Some(line_end - start), text })
        })
        .collect()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Notes (in list order: each item's together) as a Markdown document.
pub fn markdown(notes: &[ListeningNote]) -> String {
    let mut out = String::from("# Listening notes\n");
    let mut current: Option<(NoteItem, Option<i32>, Option<i32>)> = None;
    for note in notes {
        let key = (note.item, note.episode_id, note.podcast_id);
        if current != Some(key) {
            current = Some(key);
            match &note.episode_title {
                Some(title) => {
                    out.push_str(&format!("\n## {}\n\n{}", one_line(title), one_line(&note.podcast_name)));
                    if let Some(day) = note.pub_date.as_deref().and_then(|d| d.get(..10)) {
                        out.push_str(&format!(", {day}"));
                    }
                    out.push_str("\n\n");
                }
                None => out.push_str(&format!("\n## {}\n\n", one_line(&note.podcast_name))),
            }
        }
        let time = match (note.start, note.end) {
            (Some(start), Some(end)) => Some(format!("**{}–{}**", clock(start), clock(end))),
            (Some(start), None) => Some(format!("**{}**", clock(start))),
            _ => None,
        };
        // Continuation lines are indented so they stay in the list item.
        let time = match note.title.as_ref().filter(|t| note.episode_title.as_ref() != Some(*t)) {
            Some(title) => Some([time.unwrap_or_default(), one_line(title)].join(" ").trim().to_string()),
            None => time,
        };
        let text = note.text.trim().lines().map(str::trim_end).collect::<Vec<_>>().join("\n  ");
        out.push_str("- ");
        out.push_str(&[time.unwrap_or_default(), text].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" "));
        out.push('\n');
        if let Some(words) = &note.transcript {
            out.push_str(&format!("\n  > {}\n\n", one_line(words)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEGMENTS: &str = r#"[{"start":0,"end":10,"text":" One."},{"start":10,"end":20,"text":"Two."},{"start":20,"text":"Three."},{"start":40,"end":50,"text":"Four."}]"#;

    #[test]
    fn excerpts_cover_the_mark_or_the_highlight() {
        let lines = lines(SEGMENTS);
        assert_eq!(excerpt(&lines, 30.0, None).unwrap(), "Two. Three.");
        assert_eq!(excerpt(&lines, 0.0, None).unwrap(), "One.");
        assert_eq!(excerpt(&lines, 10.0, Some(20.0)).unwrap(), "Two.", "lines that only touch the ends stay out");
        assert_eq!(excerpt(&lines, 41.0, Some(42.0)).unwrap(), "Four.");
        assert_eq!(excerpt(&lines, 500.0, None), None);
        assert_eq!(excerpt(&super::lines("not json"), 0.0, None), None);
    }

    #[test]
    fn clips_snap_to_whole_lines() {
        let l = lines(r#"[{"start":0,"end":4,"text":"A"},{"start":4,"end":9,"text":"B"},{"start":9,"end":15,"text":"C"},{"start":60,"end":120,"text":"D"}]"#);
        assert_eq!(snap(&l, 5.0, 12.0), (4.0, 15.0));
        assert_eq!(snap(&l, 4.0, 9.0), (4.0, 9.0), "already on whole lines");
        assert_eq!(snap(&l, 90.0, 100.0), (90.0, 100.0), "a long line leaves the times alone");
        assert_eq!(snap(&l, 30.0, 40.0), (30.0, 40.0));
        assert_eq!(snap(&[], 1.0, 2.0), (1.0, 2.0));
    }

    #[test]
    fn long_excerpts_are_cut() {
        let long = vec![Line { start: 0.0, end: Some(5.0), text: "é".repeat(5000) }];
        let text = excerpt(&long, 1.0, None).unwrap();
        assert_eq!(text.chars().count(), EXCERPT_CHARS + 1);
        assert!(text.ends_with('…'));
    }

    #[test]
    fn clocks() {
        assert_eq!(clock(62.9), "1:02");
        assert_eq!(clock(3723.0), "1:02:03");
    }

    #[test]
    fn markdown_groups_by_item() {
        let note = |start, end, text: &str| ListeningNote {
            note_id: 1,
            client_id: "a".into(),
            item: NoteItem::Episode,
            episode_id: Some(4),
            podcast_id: Some(2),
            start,
            end,
            text: text.into(),
            episode_title: Some("Title\nhere".into()),
            podcast_name: "Show".into(),
            artwork: None,
            pub_date: Some("2026-01-02T03:04:05".into()),
            created_at: 0,
            updated_at: 0,
            available: true,
            transcript: None,
            title: None,
            share: None,
            private_feed: false,
        };
        let mut highlight = note(Some(60.0), Some(90.0), "");
        highlight.transcript = Some("Said words.".into());
        let podcast = ListeningNote { item: NoteItem::Podcast, episode_id: None, episode_title: None, ..note(None, None, "Good show") };
        assert_eq!(
            markdown(&[note(None, None, "Whole\nepisode"), note(Some(5.0), None, "Here"), highlight, podcast]),
            "# Listening notes\n\n## Title here\n\nShow, 2026-01-02\n\n- Whole\n  episode\n- **0:05** Here\n- **1:00–1:30**\n\n  > Said words.\n\n\n## Show\n\n- Good show\n"
        );
    }
}
