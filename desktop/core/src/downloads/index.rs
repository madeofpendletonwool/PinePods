//! The list of episodes saved on this computer, kept as `index.json` next to the files
//! so the list (titles, covers, positions) works without the server.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::api::{Episode, EpisodeKey};

pub const INDEX_FILE: &str = "index.json";
/// Covers of downloaded episodes, named like the art cache names them.
pub const ART_DIR: &str = "art";
/// Unfinished downloads end in this until they're complete.
pub const PART_SUFFIX: &str = ".part";

/// A finished download.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownloadEntry {
    pub episode: Episode,
    /// The audio file's name in the account's downloads folder.
    pub file: String,
    pub bytes: u64,
    /// Unix seconds.
    pub downloaded_at: i64,
    /// The cover's file name under [`ART_DIR`], if it was saved.
    #[serde(default)]
    pub artwork: Option<String>,
}

impl DownloadEntry {
    pub fn key(&self) -> EpisodeKey {
        self.episode.key()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Index {
    /// Newest first.
    pub done: Vec<DownloadEntry>,
    /// Asked for but not finished; picked up again at the next start.
    pub pending: Vec<Episode>,
    /// How many of a podcast's newest episodes to keep here, by podcast.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub keep: BTreeMap<i64, u32>,
    /// Downloads (finished or not) made because of `keep`, which may delete them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub automatic: Vec<EpisodeKey>,
    /// The account's queue when the server last said, to carry on without it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue: Option<QueueMemory>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QueueMemory {
    pub order: Vec<EpisodeKey>,
    /// The account's setting to play the next one by itself.
    pub carry_on: bool,
}

impl Index {
    /// Reads the index in `dir`. A missing file is an empty index; a corrupt one is
    /// set aside (not deleted) so the files it listed can still be found by hand.
    pub fn load(dir: &Path) -> Index {
        let path = dir.join(INDEX_FILE);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Index::default(),
            Err(e) => {
                tracing::warn!("couldn't read the downloads index: {e}");
                return Index::default();
            }
        };
        match serde_json::from_slice(&bytes) {
            Ok(index) => index,
            Err(e) => {
                tracing::warn!("the downloads index is corrupt, starting a new one: {e}");
                let _ = fs::rename(&path, dir.join("index.corrupt.json"));
                Index::default()
            }
        }
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        crate::paths::write_private(&dir.join(INDEX_FILE), &json)
    }

    pub fn get(&self, key: EpisodeKey) -> Option<&DownloadEntry> {
        self.done.iter().find(|e| e.key() == key)
    }

    pub fn get_mut(&mut self, key: EpisodeKey) -> Option<&mut DownloadEntry> {
        self.done.iter_mut().find(|e| e.key() == key)
    }

    /// Adds a finished download at the top, replacing an older copy of the episode,
    /// and takes it off the pending list.
    pub fn insert(&mut self, entry: DownloadEntry) {
        let key = entry.key();
        self.done.retain(|e| e.key() != key);
        self.pending.retain(|e| e.key() != key);
        self.done.insert(0, entry);
    }

    pub fn remove(&mut self, key: EpisodeKey) -> Option<DownloadEntry> {
        self.automatic.retain(|k| *k != key);
        let at = self.done.iter().position(|e| e.key() == key)?;
        Some(self.done.remove(at))
    }

    pub fn add_pending(&mut self, episode: Episode) {
        let key = episode.key();
        if !self.pending.iter().any(|e| e.key() == key) {
            self.pending.push(episode);
        }
    }

    pub fn remove_pending(&mut self, key: EpisodeKey) -> bool {
        self.automatic.retain(|k| *k != key);
        let before = self.pending.len();
        self.pending.retain(|e| e.key() != key);
        self.pending.len() != before
    }

    pub fn total_bytes(&self) -> u64 {
        self.done.iter().map(|e| e.bytes).sum()
    }

    /// Whether another download still uses the cover file `name`.
    pub fn artwork_in_use(&self, name: &str) -> bool {
        self.done.iter().any(|e| e.artwork.as_deref() == Some(name))
    }

    /// Drops entries whose audio file was deleted outside the app. Returns whether
    /// anything changed.
    pub fn prune_missing(&mut self, dir: &Path) -> bool {
        let before = self.done.len();
        self.done.retain(|e| dir.join(&e.file).is_file());
        self.done.len() != before
    }
}

/// The start of an episode's file names: `ep-123` or `yt-123`. Unique per account.
pub fn file_stem(key: EpisodeKey) -> String {
    let kind = if key.is_youtube { "yt" } else { "ep" };
    format!("{kind}-{}", key.episode_id)
}

/// A readable file name: `ep-123 Episode title.mp3`. The title is cut short and
/// stripped of characters any of the desktop platforms refuse in file names.
pub fn audio_file_name(episode: &Episode, extension: &str) -> String {
    let title: String = episode
        .episode_title
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let title: String = title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(80)
        .scan(0, |bytes, c| {
            // Most systems count a name's bytes, and stop at 255.
            *bytes += c.len_utf8();
            (*bytes <= 200).then_some(c)
        })
        .collect();
    // Windows ignores trailing dots and spaces, which would break the name we saved.
    let title = title.trim_end_matches(['.', ' ']);
    let stem = file_stem(episode.key());
    if title.is_empty() {
        format!("{stem}.{extension}")
    } else {
        format!("{stem} {title}.{extension}")
    }
}

/// An audio file extension, from the response's content type or else the URL.
pub fn extension_for(mime_type: Option<&str>, url: &str) -> String {
    let from_mime = mime_type
        .map(|m| {
            m.split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
        })
        .and_then(|m| {
            Some(match m.as_str() {
                "audio/mpeg" | "audio/mp3" | "audio/mpeg3" => "mp3",
                "audio/mp4" | "audio/x-m4a" | "audio/m4a" | "audio/aac" | "video/mp4" => "m4a",
                "audio/ogg" | "application/ogg" | "audio/vorbis" => "ogg",
                "audio/opus" => "opus",
                "audio/flac" | "audio/x-flac" => "flac",
                "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
                "audio/webm" | "video/webm" => "webm",
                _ => return None,
            })
        });
    if let Some(ext) = from_mime {
        return ext.to_string();
    }
    let path = url.split(['?', '#']).next().unwrap_or_default();
    path.rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .filter(|ext| {
            (2..=4).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric())
        })
        .unwrap_or_else(|| "mp3".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(id: i64, title: &str) -> Episode {
        Episode {
            episode_id: id,
            episode_title: title.into(),
            ..Episode::default()
        }
    }

    fn entry(id: i64, bytes: u64, art: Option<&str>) -> DownloadEntry {
        DownloadEntry {
            episode: episode(id, "Title"),
            file: format!("ep-{id}.mp3"),
            bytes,
            downloaded_at: 1,
            artwork: art.map(str::to_string),
        }
    }

    #[test]
    fn round_trips_through_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::default();
        index.insert(entry(1, 100, Some("a.jpg")));
        index.add_pending(episode(2, "Later"));
        index.save(dir.path()).unwrap();
        assert_eq!(Index::load(dir.path()), index);
    }

    #[test]
    fn missing_or_corrupt_files_load_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Index::load(dir.path()), Index::default());
        fs::write(dir.path().join(INDEX_FILE), b"{not json").unwrap();
        assert_eq!(Index::load(dir.path()), Index::default());
        assert!(dir.path().join("index.corrupt.json").exists());
    }

    #[test]
    fn insert_replaces_and_clears_pending() {
        let mut index = Index::default();
        index.add_pending(episode(1, "One"));
        index.add_pending(episode(1, "One again"));
        assert_eq!(index.pending.len(), 1);
        index.insert(entry(2, 10, None));
        index.insert(entry(1, 10, None));
        index.insert(entry(1, 30, None));
        assert!(index.pending.is_empty());
        assert_eq!(index.done.len(), 2);
        assert_eq!(index.done[0].key().episode_id, 1);
        assert_eq!(index.total_bytes(), 40);
    }

    #[test]
    fn podcast_and_youtube_ids_stay_apart() {
        let mut index = Index::default();
        index.insert(entry(5, 1, None));
        let key = EpisodeKey {
            episode_id: 5,
            is_youtube: true,
        };
        assert!(index.get(key).is_none());
        assert!(index.remove(key).is_none());
        assert_eq!(file_stem(key), "yt-5");
    }

    #[test]
    fn pruning_drops_entries_whose_file_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("ep-1.mp3"), b"x").unwrap();
        let mut index = Index::default();
        index.insert(entry(1, 1, None));
        index.insert(entry(2, 1, None));
        assert!(index.prune_missing(dir.path()));
        assert_eq!(index.done.len(), 1);
        assert!(!index.prune_missing(dir.path()));
    }

    #[test]
    fn shared_covers_are_tracked() {
        let mut index = Index::default();
        index.insert(entry(1, 1, Some("c.jpg")));
        index.insert(entry(2, 1, Some("c.jpg")));
        index.remove(EpisodeKey {
            episode_id: 1,
            is_youtube: false,
        });
        assert!(index.artwork_in_use("c.jpg"));
    }

    #[test]
    fn file_names_are_safe_and_readable() {
        assert_eq!(
            audio_file_name(&episode(7, "Q&A: what/why? <live>"), "mp3"),
            "ep-7 Q&A what why live.mp3"
        );
        assert_eq!(audio_file_name(&episode(8, "  ...  "), "m4a"), "ep-8.m4a");
        let long = "x".repeat(300);
        assert!(audio_file_name(&episode(9, &long), "mp3").len() < 100);
    }

    #[test]
    fn extensions_come_from_the_type_then_the_url() {
        assert_eq!(extension_for(Some("audio/mpeg; charset=binary"), ""), "mp3");
        assert_eq!(extension_for(Some("audio/x-m4a"), "https://a/b.mp3"), "m4a");
        assert_eq!(
            extension_for(Some("application/octet-stream"), "https://a/ep.M4A?x=1"),
            "m4a"
        );
        assert_eq!(extension_for(None, "https://a/api/data/stream/5"), "mp3");
        assert_eq!(extension_for(None, "https://a/v1.2/file"), "mp3");
    }
}
