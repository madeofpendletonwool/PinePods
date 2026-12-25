//! Keeping a podcast's newest episodes on this computer.

use std::collections::BTreeMap;

use super::{Downloads, Status};
use crate::api::{Episode, EpisodeKey, PinepodsApi};

/// What to fetch and what to let go of for one podcast: its newest `keep` unplayed
/// episodes stay, and other episodes downloaded automatically go. Episodes the user
/// downloaded aren't touched.
pub fn plan(
    episodes: &[Episode],
    keep: u32,
    here: impl Fn(EpisodeKey) -> bool,
    automatic: impl Fn(EpisodeKey) -> bool,
) -> (Vec<Episode>, Vec<EpisodeKey>) {
    let mut newest: Vec<&Episode> = episodes.iter().collect();
    newest.sort_by(|a, b| b.episode_pub_date.cmp(&a.episode_pub_date));
    let wanted: Vec<&Episode> = newest
        .into_iter()
        .filter(|e| !e.completed)
        .take(keep as usize)
        .collect();
    let remove = episodes
        .iter()
        .map(Episode::key)
        .filter(|key| automatic(*key) && !wanted.iter().any(|e| e.key() == *key))
        .collect();
    let fetch = wanted
        .into_iter()
        .filter(|e| !here(e.key()))
        .cloned()
        .collect();
    (fetch, remove)
}

impl Downloads {
    /// How many of a podcast's newest episodes to keep here; 0 is none.
    pub fn keep_newest(&self, podcast_id: i64) -> u32 {
        let state = self.inner.lock();
        state.index.keep.get(&podcast_id).copied().unwrap_or(0)
    }

    pub fn set_keep_newest(&self, podcast_id: i64, count: u32) {
        let mut state = self.inner.lock();
        if count == 0 {
            state.index.keep.remove(&podcast_id);
        } else {
            state.index.keep.insert(podcast_id, count);
        }
        self.inner.publish(&mut state, true);
    }

    /// Brings every podcast with a number to keep up to date.
    pub async fn sync_newest(&self, api: &dyn PinepodsApi) {
        let podcasts: BTreeMap<i64, u32> = self.inner.lock().index.keep.clone();
        for (podcast, keep) in podcasts {
            let episodes = match api.get_podcast_episodes(podcast).await {
                Ok(episodes) => episodes,
                Err(e) => {
                    tracing::warn!(podcast, "couldn't look for episodes to download: {e}");
                    continue;
                }
            };
            let (fetch, remove) = {
                let state = self.inner.lock();
                plan(
                    &episodes,
                    keep,
                    |key| {
                        state.index.get(key).is_some()
                            || state.jobs.iter().any(|j| {
                                j.episode.key() == key && !matches!(j.status, Status::Failed(_))
                            })
                    },
                    |key| state.index.automatic.contains(&key),
                )
            };
            for episode in fetch {
                {
                    let automatic = &mut self.inner.lock().index.automatic;
                    if !automatic.contains(&episode.key()) {
                        automatic.push(episode.key());
                    }
                }
                self.download(episode);
            }
            for key in remove {
                self.delete(key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(id: i64, completed: bool) -> Episode {
        Episode {
            episode_id: id,
            episode_pub_date: format!("2026-01-{id:02}T00:00:00"),
            completed,
            ..Default::default()
        }
    }

    #[test]
    fn keeps_the_newest_unplayed() {
        let episodes = [
            episode(1, false),
            episode(5, true),
            episode(4, false),
            episode(3, false),
            episode(2, false),
        ];
        let here = [1, 2, 4, 5];
        // 2 was downloaded by hand.
        let automatic = [1, 4, 5];
        let (fetch, remove) = plan(
            &episodes,
            2,
            |k| here.contains(&k.episode_id),
            |k| automatic.contains(&k.episode_id),
        );
        let ids: Vec<_> = fetch.iter().map(|e| e.episode_id).collect();
        assert_eq!(ids, [3]);
        let mut gone: Vec<_> = remove.iter().map(|k| k.episode_id).collect();
        gone.sort();
        assert_eq!(gone, [1, 5]);
    }
}
