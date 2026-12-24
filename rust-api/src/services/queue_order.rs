//! Orders for the play queue. Pure functions: the handler reads the queue, picks an order
//! here and writes it back, so every client gets the same result.

use crate::models::{QueueOrder, QueuedEpisode};
use rand::seq::SliceRandom;
use std::collections::HashMap;

/// Podcast id to priority, for podcasts that have one other than normal (0).
pub type Priorities = HashMap<i32, i32>;

/// Where an auto-queued episode of `podcast_id` goes in `queue`: after episodes with the same or
/// a higher priority and before those with a lower one. A queue the user arranged by hand may
/// have no such place; then it's the one with the fewest episodes on the wrong side, the lower
/// one of equals. Nothing already queued changes order, and nothing goes above the playing
/// episode. Without a known `playing`, a started episode at the front counts as it.
pub fn auto_queue_index(
    queue: &[QueuedEpisode],
    podcast_id: i32,
    priorities: &Priorities,
    playing: Option<(i32, bool)>,
) -> usize {
    let first = match playing.and_then(|(id, yt)| queue.iter().position(|e| e.episodeid == id && e.is_youtube == yt)) {
        Some(at) => at + 1,
        None => usize::from(queue.first().is_some_and(|e| e.listenduration.unwrap_or(0) > 0)),
    };
    let priority_of = |id: i32| priorities.get(&id).copied().unwrap_or(0);
    let own = priority_of(podcast_id);
    let lower: Vec<bool> = queue[first..].iter().map(|e| priority_of(e.podcastid) < own).collect();

    let mut misplaced = lower.iter().filter(|&&l| !l).count();
    let (mut best, mut fewest) = (0, misplaced);
    for (i, &is_lower) in lower.iter().enumerate() {
        if is_lower {
            misplaced += 1;
        } else {
            misplaced -= 1;
        }
        if misplaced <= fewest {
            (best, fewest) = (i + 1, misplaced);
        }
    }
    first + best
}

/// `queue` in the requested order. The `playing` episode (id, is_youtube) keeps its place
/// and the rest are arranged around it.
pub fn arrange(
    mut queue: Vec<QueuedEpisode>,
    order: QueueOrder,
    group_by_podcast: bool,
    playing: Option<(i32, bool)>,
    priorities: &Priorities,
) -> Vec<QueuedEpisode> {
    let held = playing
        .and_then(|(id, yt)| queue.iter().position(|e| e.episodeid == id && e.is_youtube == yt))
        .map(|at| (at, queue.remove(at)));

    // The dates are ISO 8601, so they sort as text. Sorts are stable: ties keep queue order.
    match order {
        QueueOrder::Current => {}
        QueueOrder::Shuffle => queue.shuffle(&mut rand::rng()),
        QueueOrder::SmartShuffle => queue = smart_shuffle(queue),
        QueueOrder::DateAsc => queue.sort_by(|a, b| a.episodepubdate.cmp(&b.episodepubdate)),
        QueueOrder::DateDesc => queue.sort_by(|a, b| b.episodepubdate.cmp(&a.episodepubdate)),
        // An unknown length (0) goes last either way.
        QueueOrder::DurationAsc => queue.sort_by_key(|e| (e.episodeduration <= 0, e.episodeduration)),
        QueueOrder::DurationDesc => queue.sort_by_key(|e| std::cmp::Reverse(e.episodeduration)),
        QueueOrder::Priority => {
            queue.sort_by_key(|e| std::cmp::Reverse(priorities.get(&e.podcastid).copied().unwrap_or(0)))
        }
    }
    // Smart shuffle spreads podcasts out, which grouping would undo.
    if group_by_podcast && order != QueueOrder::SmartShuffle {
        queue = by_podcast(queue).into_iter().flatten().collect();
    }

    if let Some((at, episode)) = held {
        queue.insert(at, episode);
    }
    queue
}

/// One list per podcast, in the order the podcasts first appear.
fn by_podcast(queue: Vec<QueuedEpisode>) -> Vec<Vec<QueuedEpisode>> {
    let mut seen = HashMap::new();
    let mut groups: Vec<Vec<QueuedEpisode>> = Vec::new();
    for episode in queue {
        let at = *seen.entry(episode.podcastid).or_insert(groups.len());
        if at == groups.len() {
            groups.push(Vec::new());
        }
        groups[at].push(episode);
    }
    groups
}

/// Spread each podcast's episodes evenly over the queue, as AntennaPod's smart shuffle does:
/// the podcast with the most episodes takes evenly spaced slots, then the next one spreads
/// over the slots left, and so on. Each podcast plays oldest first. Podcasts with the same
/// number of episodes take turns, starting with the one whose oldest episode is oldest.
fn smart_shuffle(mut queue: Vec<QueuedEpisode>) -> Vec<QueuedEpisode> {
    queue.sort_by(|a, b| a.episodepubdate.cmp(&b.episodepubdate));
    let total = queue.len();
    // First-seen order after the date sort is oldest podcast first; the size sort is stable.
    let mut podcasts = by_podcast(queue);
    podcasts.sort_by_key(|p| std::cmp::Reverse(p.len()));

    let mut slots: Vec<Option<QueuedEpisode>> = (0..total).map(|_| None).collect();
    let mut podcasts = podcasts.into_iter().peekable();
    while let Some(first) = podcasts.next() {
        let size = first.len();
        let mut tied = vec![first.into_iter()];
        while let Some(next) = podcasts.next_if(|p| p.len() == size) {
            tied.push(next.into_iter());
        }
        let batch: Vec<QueuedEpisode> =
            (0..size).flat_map(|_| tied.iter_mut().filter_map(Iterator::next).collect::<Vec<_>>()).collect();

        let free: Vec<usize> = (0..total).filter(|&i| slots[i].is_none()).collect();
        let count = batch.len();
        for (i, episode) in batch.into_iter().enumerate() {
            // The middle of the i-th of `count` equal stretches of the free slots.
            slots[free[(2 * i + 1) * free.len() / (2 * count)]] = Some(episode);
        }
    }
    slots.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arrange(q: Vec<QueuedEpisode>, order: QueueOrder, group: bool, playing: Option<(i32, bool)>) -> Vec<QueuedEpisode> {
        super::arrange(q, order, group, playing, &Priorities::new())
    }

    /// Episodes from "podcast letter + day", e.g. "E3" is podcast E, published on day 3.
    fn queue(spec: &[(char, u32)]) -> Vec<QueuedEpisode> {
        spec.iter()
            .enumerate()
            .map(|(i, &(podcast, day))| QueuedEpisode {
                episodetitle: format!("{podcast}{day}"),
                podcastname: podcast.to_string(),
                podcastid: podcast as i32,
                episodepubdate: format!("2026-01-{day:02}T00:00:00"),
                episodedescription: String::new(),
                episodeartwork: String::new(),
                episodeurl: String::new(),
                queueposition: Some(i as i32 + 1),
                episodeduration: day as i32 * 60,
                queuedate: String::new(),
                listenduration: None,
                episodeid: i as i32 + 1,
                completed: false,
                saved: false,
                queued: true,
                downloaded: false,
                is_youtube: false,
                is_video: false,
            })
            .collect()
    }

    fn titles(queue: &[QueuedEpisode]) -> Vec<&str> {
        queue.iter().map(|e| e.episodetitle.as_str()).collect()
    }

    fn podcasts(queue: &[QueuedEpisode]) -> String {
        queue.iter().map(|e| e.podcastname.as_str()).collect()
    }

    #[test]
    fn smart_shuffle_spreads_each_podcast_out() {
        // The example in AntennaPod's documentation: 1 each of A, B, C, 2 of D, 10 of E.
        let mut spec = vec![('A', 9), ('B', 2), ('C', 5), ('D', 4), ('D', 3)];
        spec.extend((1..=10).rev().map(|day| ('E', day)));
        let result = arrange(queue(&spec), QueueOrder::SmartShuffle, false, None);
        let order = podcasts(&result);
        assert_eq!(order.len(), 15);
        assert!(!order.contains("EEE"), "{order}");
        assert!(!order.contains("DD"), "{order}");
        // The older single plays first: B (day 2), C (day 5), A (day 9).
        let at = |c| order.find(c).unwrap();
        assert!(at('B') < at('C') && at('C') < at('A'), "{order}");
        // Within a podcast, oldest first.
        let e: Vec<i32> = result.iter().filter(|e| e.podcastname == "E").map(|e| e.episodeduration).collect();
        assert!(e.is_sorted(), "{e:?}");
    }

    #[test]
    fn smart_shuffle_alternates_podcasts_of_the_same_size() {
        let spec = [('A', 4), ('A', 5), ('A', 6), ('B', 1), ('B', 2), ('B', 3)];
        let result = arrange(queue(&spec), QueueOrder::SmartShuffle, true, None);
        assert_eq!(titles(&result), ["B1", "A4", "B2", "A5", "B3", "A6"]);
    }

    #[test]
    fn small_queues_survive_every_order() {
        use QueueOrder::*;
        for order in [Current, Shuffle, SmartShuffle, DateAsc, DateDesc, DurationAsc, DurationDesc, Priority] {
            for n in 0..4 {
                let spec: Vec<(char, u32)> = (1..=n).map(|d| ('A', d)).collect();
                for playing in [None, Some((1, false)), Some((99, false))] {
                    assert_eq!(arrange(queue(&spec), order, true, playing).len(), n as usize);
                }
            }
        }
    }

    #[test]
    fn the_playing_episode_keeps_its_place() {
        let spec: Vec<(char, u32)> = (1..=20).map(|d| (if d % 3 == 0 { 'A' } else { 'B' }, 21 - d)).collect();
        for order in [QueueOrder::Shuffle, QueueOrder::SmartShuffle, QueueOrder::DateAsc] {
            for index in [0, 7] {
                let q = queue(&spec);
                let id = q[index].episodeid;
                let result = arrange(q, order, false, Some((id, false)));
                assert_eq!(result[index].episodeid, id);
                let mut ids: Vec<i32> = result.iter().map(|e| e.episodeid).collect();
                ids.sort();
                assert_eq!(ids, (1..=20).collect::<Vec<_>>(), "nothing lost or repeated");
            }
        }
    }

    #[test]
    fn a_video_with_the_playing_episodes_id_still_moves() {
        let mut q = queue(&[('A', 3), ('B', 1), ('A', 2)]);
        q[0].is_youtube = true;
        q[0].episodeid = 3;
        let result = arrange(q, QueueOrder::DateAsc, false, Some((3, false)));
        assert_eq!(titles(&result), ["B1", "A3", "A2"]);
    }

    #[test]
    fn sorting_then_grouping_keeps_the_sort_inside_each_podcast() {
        let spec = [('A', 5), ('B', 1), ('A', 2), ('B', 4)];
        assert_eq!(titles(&arrange(queue(&spec), QueueOrder::DateDesc, false, None)), ["A5", "B4", "A2", "B1"]);
        assert_eq!(titles(&arrange(queue(&spec), QueueOrder::DateDesc, true, None)), ["A5", "A2", "B4", "B1"]);
        assert_eq!(titles(&arrange(queue(&spec), QueueOrder::Current, true, None)), ["A5", "A2", "B1", "B4"]);
    }

    #[test]
    fn priority_keeps_the_order_within_a_level() {
        let spec = [('N', 9), ('L', 1), ('H', 8), ('N', 2), ('H', 3)];
        let result = super::arrange(queue(&spec), QueueOrder::Priority, false, Some((1, false)), &levels());
        assert_eq!(titles(&result), ["N9", "H8", "H3", "N2", "L1"], "the playing N9 stays first");
    }

    fn levels() -> Priorities {
        HashMap::from([('H' as i32, 1), ('L' as i32, -1)])
    }

    /// The queue after auto-queuing `new`, as podcast letters with the new one in brackets.
    fn auto_queued(order: &str, new: char, playing: Option<i32>, started: bool) -> String {
        let spec: Vec<(char, u32)> = order.chars().map(|c| (c, 1)).collect();
        let mut q = queue(&spec);
        if started {
            q[0].listenduration = Some(60);
        }
        let at = auto_queue_index(&q, new as i32, &levels(), playing.map(|id| (id, false)));
        format!("{}[{new}]{}", &order[..at], &order[at..])
    }

    #[test]
    fn auto_queued_episodes_go_by_priority() {
        assert_eq!(auto_queued("", 'H', None, false), "[H]");
        assert_eq!(auto_queued("HNNL", 'H', None, false), "H[H]NNL");
        assert_eq!(auto_queued("HNNL", 'N', None, false), "HNN[N]L");
        assert_eq!(auto_queued("HNNL", 'L', None, false), "HNNL[L]");
        assert_eq!(auto_queued("NNN", 'N', None, false), "NNN[N]");
        assert_eq!(auto_queued("NNN", 'H', None, false), "[H]NNN");
    }

    #[test]
    fn auto_queued_episodes_stay_under_the_playing_one() {
        assert_eq!(auto_queued("LNN", 'H', Some(1), false), "L[H]NN");
        assert_eq!(auto_queued("NLNN", 'H', Some(2), false), "NL[H]NN");
        assert_eq!(auto_queued("LNN", 'H', None, true), "L[H]NN", "started, and no device says what plays");
        assert_eq!(auto_queued("LNN", 'H', Some(99), false), "[H]LNN", "something outside the queue plays");
    }

    #[test]
    fn auto_queuing_copes_with_a_queue_arranged_by_hand() {
        // A low episode put on top doesn't pull normal ones above the rest.
        assert_eq!(auto_queued("LNNN", 'N', None, false), "LNNN[N]");
        // A high one put last doesn't send every later one there.
        assert_eq!(auto_queued("NNNH", 'H', None, false), "[H]NNNH");
        // As good either way: the later place moves less.
        assert_eq!(auto_queued("NH", 'H', None, false), "NH[H]");
    }

    #[test]
    fn unknown_lengths_sort_last() {
        let mut q = queue(&[('A', 5), ('A', 1), ('A', 3)]);
        q[1].episodeduration = 0;
        assert_eq!(titles(&arrange(q, QueueOrder::DurationAsc, false, None)), ["A3", "A5", "A1"]);
        let mut q = queue(&[('A', 5), ('A', 1), ('A', 3)]);
        q[0].episodeduration = 0;
        assert_eq!(titles(&arrange(q, QueueOrder::DurationDesc, false, None)), ["A3", "A1", "A5"]);
    }
}
