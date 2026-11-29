//! The outbox's contents and the rules for folding changes together. No I/O, so the
//! rules can be tested directly.

use serde::{Deserialize, Serialize};

use crate::api::{EpisodeKey, ProgressUpdate};

/// The most progress updates sent in one request (the server takes 500).
pub const MAX_BATCH: usize = 200;

/// Something the server hasn't been told yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Change {
    Progress(Progress),
    Played {
        episode: EpisodeKey,
        played: bool,
    },
    Saved {
        episode: EpisodeKey,
        saved: bool,
    },
    Queued {
        episode: EpisodeKey,
        queued: bool,
    },
    /// Moved to the front of the queue.
    QueueTop {
        episode: EpisodeKey,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub episode: EpisodeKey,
    /// Seconds into the episode.
    pub position: f64,
    /// Seconds played since the previous report.
    #[serde(default)]
    pub listened: f64,
    #[serde(default)]
    pub duration: Option<f64>,
    /// Played to the end.
    #[serde(default)]
    pub finished: bool,
    /// Played from a file on this computer.
    #[serde(default)]
    pub downloaded: bool,
}

impl Change {
    pub fn episode(&self) -> EpisodeKey {
        match self {
            Change::Progress(p) => p.episode,
            Change::Played { episode, .. }
            | Change::Saved { episode, .. }
            | Change::Queued { episode, .. }
            | Change::QueueTop { episode } => *episode,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Stays the same while later progress is folded in.
    pub id: u64,
    /// Changes whenever the entry does, so a send can tell whether it's still current.
    pub rev: u64,
    /// When the change was made, in unix milliseconds.
    pub at: i64,
    pub change: Change,
}

impl Entry {
    pub fn progress_update(&self) -> Option<ProgressUpdate> {
        let Change::Progress(p) = &self.change else {
            return None;
        };
        Some(ProgressUpdate {
            episode_id: p.episode.episode_id,
            is_youtube: p.episode.is_youtube,
            position: p.position,
            at: self.at,
            listened: p.listened,
            duration: p.duration,
            finished: p.finished,
            downloaded: p.downloaded,
        })
    }
}

/// Unsent changes, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Store {
    next: u64,
    pub entries: Vec<Entry>,
}

impl Store {
    fn bump(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Adds `change`, made at `at`, and returns its entry's id.
    ///
    /// Progress for an episode that already has some waiting is folded into it: the
    /// newer position wins and played time adds up. A finished report is never folded
    /// into, so the episode still counts as played if it was started again. A flag
    /// (played, saved, queued) replaces the episode's earlier change of the same flag:
    /// only the last thing done is sent. Either way the entry moves to the end, so
    /// changes go out in the order they were last made.
    pub fn push(&mut self, change: Change, at: i64) -> u64 {
        let rev = self.bump();
        if let Change::Progress(new) = &change
            && let Some(i) = self.entries.iter().position(|e| {
                matches!(&e.change, Change::Progress(p) if p.episode == new.episode && !p.finished)
            })
        {
            let mut entry = self.entries.remove(i);
            let Change::Progress(old) = &mut entry.change else {
                unreachable!()
            };
            old.listened += new.listened;
            if at >= entry.at {
                old.position = new.position;
                old.finished = new.finished;
                old.duration = new.duration.or(old.duration);
                old.downloaded = new.downloaded;
                entry.at = at;
            }
            entry.rev = rev;
            let id = entry.id;
            self.entries.push(entry);
            return id;
        }
        let episode = change.episode();
        self.entries
            .retain(|e| e.change.episode() != episode || !supersedes(&change, &e.change));
        self.entries.push(Entry {
            id: rev,
            rev,
            at,
            change,
        });
        rev
    }

    /// What to send next: the leading run of progress updates as one request, or
    /// the first other change on its own.
    pub fn next_batch(&self) -> Vec<Entry> {
        let Some(first) = self.entries.first() else {
            return Vec::new();
        };
        if !matches!(first.change, Change::Progress(_)) {
            return vec![first.clone()];
        }
        self.entries
            .iter()
            .take_while(|e| matches!(e.change, Change::Progress(_)))
            .take(MAX_BATCH)
            .cloned()
            .collect()
    }

    /// The server has `sent`. Entries unchanged since go; progress that moved on while
    /// the request was out stays, less the played time already delivered.
    pub fn settle(&mut self, sent: &[Entry]) {
        for s in sent {
            let Some(i) = self.entries.iter().position(|e| e.id == s.id) else {
                continue;
            };
            if self.entries[i].rev == s.rev {
                self.entries.remove(i);
            } else if let (Change::Progress(now), Change::Progress(was)) =
                (&mut self.entries[i].change, &s.change)
            {
                now.listened = (now.listened - was.listened).max(0.0);
            }
        }
    }

    /// Drops entries the server refused for good.
    pub fn drop_ids(&mut self, ids: &[u64]) {
        self.entries.retain(|e| !ids.contains(&e.id));
    }

    pub fn contains(&self, id: u64) -> bool {
        self.entries.iter().any(|e| e.id == id)
    }
}

/// Whether `new` makes the earlier `old` (same episode) pointless to send.
fn supersedes(new: &Change, old: &Change) -> bool {
    match (new, old) {
        (Change::Played { .. }, Change::Played { .. })
        | (Change::Saved { .. }, Change::Saved { .. })
        | (Change::Queued { .. }, Change::Queued { .. })
        | (Change::QueueTop { .. }, Change::QueueTop { .. }) => true,
        // Taking it out of the queue undoes moving it up.
        (Change::Queued { queued: false, .. }, Change::QueueTop { .. }) => true,
        _ => false,
    }
}
