//! Chapters of episodes whose feed has none: read from the audio file, or made from the transcript
//! (`services::ask`). A feed's own always come first, then the file's.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::process::Command;
use tracing::{debug, warn};

use crate::database::ask::AskScope;
use crate::database::DatabasePool;
use crate::error::AppResult;
use crate::services::people::store::episode_extras;
use crate::services::{ad_detection, ffmpeg};
use crate::AppState;

pub const FEED: &str = "feed";
/// In the audio file.
pub const EMBEDDED: &str = "embedded";
/// Made from a transcript.
pub const GENERATED: &str = "generated";

/// Some files mark every few seconds.
const MAX_EMBEDDED: usize = 300;

/// As in Podcasting 2.0's JSON chapters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Chapter {
    /// Seconds into the episode.
    #[serde(rename = "startTime")]
    pub start: i64,
    pub title: String,
}

fn parse(json: &str) -> Option<Vec<Chapter>> {
    serde_json::from_str::<Vec<Chapter>>(json).ok().filter(|c| !c.is_empty())
}

/// The chapters made from this version of the transcript.
pub async fn generated(db: &DatabasePool, user_id: i32, episode_id: i32, version: &str) -> AppResult<Option<Vec<Chapter>>> {
    let stored = db.stored_chapters(user_id, episode_id).await?;
    Ok(stored.iter().find(|(source, v, _)| source == GENERATED && v == version).and_then(|(_, _, json)| parse(json)))
}

/// Whether the feed or the audio file has chapters, as far as that's known without fetching them.
pub async fn has_own(db: &DatabasePool, user_id: i32, episode_id: i32) -> AppResult<bool> {
    let feed = episode_extras(db, episode_id).await?;
    Ok(feed.chapters_url.is_some_and(|u| !u.is_empty())
        || !feed.inline_chapters.is_empty()
        || db.stored_chapters(user_id, episode_id).await?.iter().any(|(source, _, _)| source == EMBEDDED))
}

/// The chapters this server has for an episode, and where they are from. Generated ones only while
/// AI is on.
pub async fn stored(state: &AppState, user_id: i32, episode_id: i32) -> AppResult<Option<(&'static str, Vec<Chapter>)>> {
    let stored = state.db_pool.stored_chapters(user_id, episode_id).await?;
    if stored.is_empty() {
        return Ok(None);
    }
    if let Some(chapters) = stored.iter().find(|(source, _, _)| source == EMBEDDED).and_then(|(_, _, json)| parse(json)) {
        return Ok(Some((EMBEDDED, chapters)));
    }
    if !state.ai_available.is_enabled() {
        return Ok(None);
    }
    let Some(t) = state.db_pool.readable_transcripts(user_id, AskScope::Episode(episode_id)).await?.into_iter().next() else {
        return Ok(None);
    };
    let made = stored.iter().find(|(source, v, _)| source == GENERATED && *v == t.version).and_then(|(_, _, json)| parse(json));
    Ok(made.map(|chapters| (GENERATED, chapters)))
}

/// Podcasting 2.0 data of an episode, with this server's chapters when the feed has none.
/// `chapters_source` says where they are from; `chapters_approximate` that they were made from
/// another copy of the audio than the user's download, whose ads may differ in length.
pub async fn podcasting_2_data(state: &AppState, user_id: i32, episode_id: i32) -> AppResult<Value> {
    let mut data = state.db_pool.fetch_podcasting_2_data(episode_id, user_id).await?;
    let (mut source, mut approximate) = (None, false);
    if data["chapters"].as_array().is_some_and(|c| !c.is_empty()) {
        source = Some(FEED);
    } else if let Some((from, chapters)) = stored(state, user_id, episode_id).await? {
        data["chapters"] = serde_json::to_value(chapters)?;
        source = Some(from);
        approximate = from == GENERATED && ad_detection::ad_audio_match(&state.db_pool, user_id, episode_id).await.download == "mismatch";
    }
    data["chapters_source"] = source.into();
    data["chapters_approximate"] = approximate.into();
    Ok(data)
}

/// Keep the chapters in an episode's audio file, in place of those of a file before it.
pub async fn read_from_file(db: &DatabasePool, episode_id: i32, path: &str) {
    let chapters = match embedded(Path::new(path)).await {
        Ok(chapters) => chapters,
        Err(e) => {
            debug!("Couldn't look for chapters in the audio of episode {}: {}", episode_id, e);
            return;
        }
    };
    let stored = async {
        if chapters.len() < 2 {
            return db.delete_chapters(episode_id, None, EMBEDDED).await;
        }
        db.store_chapters(episode_id, None, EMBEDDED, "", &serde_json::to_string(&chapters)?).await
    };
    if let Err(e) = stored.await {
        warn!("Storing the chapters in the audio of episode {} failed: {}", episode_id, e);
    }
}

async fn embedded(path: &Path) -> Result<Vec<Chapter>, String> {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-print_format", "json", "-show_chapters"])
        .args(ffmpeg::EPISODE_FILE)
        .arg("-i")
        .arg(ffmpeg::input(path))
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(std::time::Duration::from_secs(60), output)
        .await
        .map_err(|_| "ffprobe took too long".to_string())?
        .map_err(|e| format!("ffprobe didn't start: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(read_ffprobe(&String::from_utf8_lossy(&output.stdout)))
}

fn read_ffprobe(json: &str) -> Vec<Chapter> {
    let value: Value = serde_json::from_str(json).unwrap_or_default();
    let mut chapters: Vec<Chapter> = Vec::new();
    for c in value["chapters"].as_array().into_iter().flatten() {
        let Some(start) = c["start_time"].as_str().and_then(|s| s.parse::<f64>().ok()).filter(|s| s.is_finite()) else { continue };
        // Without a title there's nothing to show.
        let title: String = c["tags"]["title"].as_str().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
        if !title.is_empty() {
            chapters.push(Chapter { start: start.max(0.0) as i64, title: title.chars().take(300).collect() });
        }
    }
    chapters.sort_by_key(|c| c.start);
    chapters.truncate(MAX_EMBEDDED);
    chapters
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn chapters_are_read_from_audio_files() {
        let dir = std::env::temp_dir().join(format!("pinepods-chapters-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let meta = dir.join("meta.txt");
        std::fs::write(&meta, ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1000\ntitle=Hello  there\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=1000\nEND=2000\ntitle=Bread\n").unwrap();
        for name in ["with.mp3", "with.m4a", "without.mp3"] {
            let file = dir.join(name);
            let mut make = std::process::Command::new("ffmpeg");
            make.args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=duration=2"]);
            if name.starts_with("with.") {
                make.arg("-i").arg(&meta).args(["-map", "0:a", "-map_chapters", "1"]);
            }
            assert!(make.arg(&file).status().unwrap().success());
            let titles: Vec<(i64, String)> = embedded(&file).await.unwrap().into_iter().map(|c| (c.start, c.title)).collect();
            let expected: &[(i64, &str)] = if name.starts_with("with.") { &[(0, "Hello there"), (1, "Bread")] } else { &[] };
            assert_eq!(titles, expected.iter().map(|(s, t)| (*s, t.to_string())).collect::<Vec<_>>(), "{name}");
        }
        std::fs::write(dir.join("not.mp3"), "text").unwrap();
        assert!(embedded(&dir.join("not.mp3")).await.is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unusable_chapters_are_left_out() {
        let json = r#"{"chapters":[{"start_time":"5.5","tags":{"title":"B"}},{"start_time":"0.0","tags":{"title":"A"}},{"start_time":"9.0"},{"tags":{"title":"C"}}]}"#;
        assert_eq!(read_ffprobe(json), [Chapter { start: 0, title: "A".into() }, Chapter { start: 5, title: "B".into() }]);
        assert!(read_ffprobe("").is_empty());
    }
}
