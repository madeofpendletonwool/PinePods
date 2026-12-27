//! Which episode follows another, in the order every app uses: the playlist it was started from,
//! the next episode of a podcast that plays on, the queue. Nothing here changes anything; what
//! starting the answer does to the queue is up to whoever plays it.

use crate::database::DatabasePool;
use crate::error::AppResult;

/// How many episodes that can't be played are passed over before giving up.
pub const PASS_OVER: usize = 5;

/// An episode's id and whether it's a video; the two are numbered separately.
pub type Id = (i32, bool);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Playlist,
    Podcast,
    Queue,
}

/// Where a listener is.
#[derive(Clone, Debug)]
pub struct Place {
    pub user_id: i32,
    pub episode: Id,
    pub podcast_id: i32,
    pub playlist_id: Option<i32>,
    /// Someone asked for the next one: it goes on from the episode's place in the queue, and
    /// what was passed goes to the end.
    pub skip: bool,
    /// The queue starts after this one and goes round to it, for a player that leaves the queue
    /// as it is when it skips. Without it, at the top.
    pub anchor: Option<Id>,
    /// None of these comes again.
    pub passed: Vec<Id>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Next {
    pub episode: Id,
    pub playlist_id: Option<i32>,
    pub source: Source,
    /// The anchor from here on.
    pub anchor: Option<Id>,
    /// The queue after skipping to it.
    pub order: Vec<Id>,
}

impl Place {
    /// After `episode`, which itself doesn't come again.
    pub fn after(user_id: i32, episode: Id, podcast_id: i32, playlist_id: Option<i32>, skip: bool) -> Self {
        Place { user_id, episode, podcast_id, playlist_id, skip, anchor: None, passed: vec![episode] }
    }

    pub async fn next(&self, db: &DatabasePool) -> AppResult<Option<Next>> {
        let (id, is_youtube) = self.episode;
        let found = |episode, playlist_id, source| Next { episode, playlist_id, source, anchor: self.anchor, order: Vec::new() };
        if let Some(playlist) = self.playlist_id {
            let next = db.get_next_playlist_episode(id, playlist, self.user_id).await?.map(|e| (e.episodeid, e.is_youtube));
            if let Some(e) = next.filter(|e| !self.passed.contains(e)) {
                return Ok(Some(found(e, Some(playlist), Source::Playlist)));
            }
        }
        if !is_youtube && db.get_auto_play_next_status(self.podcast_id, self.user_id).await? == Some(true) {
            let next = db.get_next_podcast_episode(id, self.user_id).await?.map(|e| (e.episodeid, e.is_youtube));
            if let Some(e) = next.filter(|e| !self.passed.contains(e)) {
                return Ok(Some(found(e, None, Source::Podcast)));
            }
        }
        if !self.skip && !db.get_auto_play_queue(self.user_id).await? {
            return Ok(None);
        }
        let mut queue = db.get_queued_episodes(self.user_id).await?;
        queue.sort_by_key(|e| e.queueposition.unwrap_or(i32::MAX));
        let queue: Vec<(Id, bool)> = queue.iter().map(|e| ((e.episodeid, e.is_youtube), e.completed)).collect();
        Ok(self.in_queue(&queue))
    }

    /// `queue` in order, each with whether it's completed.
    fn in_queue(&self, queue: &[(Id, bool)]) -> Option<Next> {
        let after = |id: Id| queue.iter().position(|(e, _)| *e == id).map(|at| at + 1);
        let from = self.skip.then(|| after(self.episode)).flatten().or_else(|| self.anchor.and_then(after)).unwrap_or(0);
        let at = (0..queue.len()).map(|i| (from + i) % queue.len()).find(|i| !self.passed.contains(&queue[*i].0) && !queue[*i].1)?;
        let mut order: Vec<Id> = if self.skip { queue.iter().map(|(e, _)| *e).collect() } else { Vec::new() };
        if self.skip {
            order.rotate_left(at);
        }
        let anchor = if self.skip { at.checked_sub(1).map(|i| queue[i].0) } else { self.anchor };
        Some(Next { episode: queue[at].0, playlist_id: None, source: Source::Queue, anchor, order })
    }

    /// `next` can't be played: go on from there.
    pub async fn pass_over(&mut self, db: &DatabasePool, next: &Next) {
        let (id, is_youtube) = next.episode;
        self.passed.push(next.episode);
        (self.episode, self.playlist_id) = (next.episode, next.playlist_id);
        self.podcast_id = db.get_podcast_id_from_episode(id, self.user_id, is_youtube).await.ok().flatten().unwrap_or(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Id = (1, false);
    const B: Id = (2, false);
    const C: Id = (3, false);
    const D: Id = (4, false);

    fn queue(ids: &[Id]) -> Vec<(Id, bool)> {
        ids.iter().map(|id| (*id, false)).collect()
    }

    fn after(episode: Id, skip: bool, anchor: Option<Id>, passed: &[Id]) -> Place {
        let mut place = Place::after(1, episode, 1, None, skip);
        place.anchor = anchor;
        place.passed.extend(passed);
        place
    }

    fn found(place: Place, q: &[(Id, bool)]) -> Option<(Id, Option<Id>)> {
        place.in_queue(q).map(|n| (n.episode, n.anchor))
    }

    #[test]
    fn a_finished_episode_goes_on_at_the_top() {
        assert_eq!(found(after(A, false, None, &[]), &queue(&[A, B, C])), Some((B, None)));
        assert_eq!(found(after(C, false, None, &[]), &queue(&[A, B, C])), Some((A, None)));
        assert_eq!(found(after(D, false, None, &[]), &queue(&[A, B])), Some((A, None)));
        assert_eq!(found(after(A, false, None, &[]), &queue(&[A])), None);
        assert_eq!(found(after(A, false, None, &[]), &[]), None);
    }

    #[test]
    fn a_skip_goes_on_from_its_place_and_around() {
        assert_eq!(found(after(A, true, None, &[]), &queue(&[A, B, C])), Some((B, Some(A))));
        assert_eq!(found(after(B, true, None, &[]), &queue(&[A, B, C])), Some((C, Some(B))));
        assert_eq!(found(after(C, true, None, &[]), &queue(&[A, B, C])), Some((A, None)));
        assert_eq!(after(A, true, None, &[]).in_queue(&queue(&[D, A, B, C])).unwrap().order, [B, C, D, A]);
        assert!(after(A, false, None, &[]).in_queue(&queue(&[A, B])).unwrap().order.is_empty());
    }

    #[test]
    fn passed_and_completed_ones_do_not_come_again() {
        assert_eq!(found(after(B, false, None, &[A]), &queue(&[A, B, C])), Some((C, None)));
        assert_eq!(found(after(B, true, None, &[A, C]), &queue(&[A, B, C])), None);
        assert_eq!(found(after(A, false, None, &[]), &[(A, false), (B, true), (C, false)]), Some((C, None)));
    }

    #[test]
    fn a_video_with_the_same_number_is_another_one() {
        assert_eq!(found(after(A, false, None, &[]), &queue(&[A, (1, true)])), Some(((1, true), None)));
        assert_eq!(found(after((1, true), true, None, &[]), &queue(&[A, B, (1, true), C])), Some((C, Some((1, true)))));
    }

    #[test]
    fn the_anchor_keeps_the_place_after_a_skip() {
        // Skipped from A to B, which finished and left the queue.
        assert_eq!(found(after(B, false, Some(A), &[]), &queue(&[A, C, D])), Some((C, Some(A))));
        // One queued to play next while B was playing comes first.
        assert_eq!(found(after(B, false, Some(A), &[]), &queue(&[A, D, C])), Some((D, Some(A))));
        assert_eq!(found(after(D, false, Some(A), &[]), &queue(&[A])), Some((A, Some(A))));
        assert_eq!(found(after(D, true, Some(A), &[]), &queue(&[A, B])), Some((B, Some(A))), "skipped one isn't queued");
        assert_eq!(found(after(B, false, Some(A), &[]), &queue(&[C, D])), Some((C, Some(A))), "the anchor left the queue");
    }

    /// A player that leaves the queue alone and sends the anchor hears what one that moves the
    /// queue hears.
    #[test]
    fn the_anchor_does_what_moving_the_queue_does() {
        let start: Vec<Id> = (1..=5).map(|i| (i, false)).collect();
        for steps in 0..1u32 << 9 {
            let (mut moved, mut left) = (start.clone(), start.clone());
            let (mut current, mut anchor) = (start[0], None);
            for i in 0..9 {
                let skip = steps & (1 << i) != 0;
                if !skip {
                    moved.retain(|e| *e != current);
                    left.retain(|e| *e != current);
                }
                let one = after(current, skip, None, &[]).in_queue(&queue(&moved));
                let other = after(current, skip, anchor, &[]).in_queue(&queue(&left));
                assert_eq!(one.as_ref().map(|n| n.episode), other.as_ref().map(|n| n.episode), "{steps:b} at {i}");
                let (Some(one), Some(other)) = (one, other) else { break };
                if skip {
                    moved = one.order;
                }
                (current, anchor) = (other.episode, other.anchor);
            }
        }
    }
}
