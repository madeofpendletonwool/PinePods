//! Narrowing and ordering an episode list: by played state, by words in the title,
//! and by date or length. Also how a history row says when it was played.

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, Utc};
use pinepods_core::api::Episode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Unplayed,
    InProgress,
    /// Episodes the user hid, on a podcast's page; kept in a list of their own.
    Hidden,
}

impl Filter {
    pub const ALL: [Filter; 3] = [Filter::All, Filter::Unplayed, Filter::InProgress];

    pub fn label_key(self) -> &'static str {
        match self {
            Filter::All => "filters.all",
            Filter::Unplayed => "filters.unplayed",
            Filter::InProgress => "filters.in_progress",
            Filter::Hidden => "filters.hidden",
        }
    }

    fn keeps(self, episode: &Episode) -> bool {
        let started = episode.listen_duration.unwrap_or(0) > 0;
        match self {
            Filter::All | Filter::Hidden => true,
            Filter::Unplayed => !episode.completed,
            Filter::InProgress => started && !episode.completed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Newest,
    Oldest,
    Shortest,
    Longest,
}

impl Sort {
    pub const ALL: [Sort; 4] = [Sort::Newest, Sort::Oldest, Sort::Shortest, Sort::Longest];

    pub fn label_key(self) -> &'static str {
        match self {
            Sort::Newest => "filters.newest",
            Sort::Oldest => "filters.oldest",
            Sort::Shortest => "filters.shortest",
            Sort::Longest => "filters.longest",
        }
    }
}

/// Which episodes to show, in order, as indexes into `episodes`. Without a sort the
/// list keeps its own order (the queue's, the history's).
pub fn visible(
    episodes: &[Episode],
    filter: Filter,
    sort: Option<Sort>,
    query: &str,
) -> Vec<usize> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut shown: Vec<usize> = episodes
        .iter()
        .enumerate()
        .filter(|(_, e)| filter.keeps(e))
        .filter(|(_, e)| {
            if words.is_empty() {
                return true;
            }
            let title = e.episode_title.to_lowercase();
            words.iter().all(|w| title.contains(w.as_str()))
        })
        .map(|(i, _)| i)
        .collect();
    if let Some(sort) = sort {
        // ISO dates sort as text. Stable, so ties keep the server's order.
        match sort {
            Sort::Newest => shown.sort_by(|a, b| {
                episodes[*b]
                    .episode_pub_date
                    .cmp(&episodes[*a].episode_pub_date)
            }),
            Sort::Oldest => shown.sort_by(|a, b| {
                episodes[*a]
                    .episode_pub_date
                    .cmp(&episodes[*b].episode_pub_date)
            }),
            Sort::Shortest => shown.sort_by_key(|i| episodes[*i].episode_duration),
            Sort::Longest => {
                shown.sort_by_key(|i| std::cmp::Reverse(episodes[*i].episode_duration))
            }
        }
    }
    shown
}

/// The day an episode was played, relative to `today`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayedOn {
    Today,
    Yesterday,
    Day(NaiveDate),
}

/// Reads a history row's `listendate`, which the server keeps in UTC.
pub fn played_on(raw: &str, today: NaiveDate) -> Option<PlayedOn> {
    let raw = raw.trim();
    let utc = DateTime::parse_from_rfc3339(raw)
        .map(|d| d.with_timezone(&Utc))
        .or_else(|_| {
            NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f").map(|d| d.and_utc())
        })
        .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S").map(|d| d.and_utc()))
        .ok()?;
    let day = utc.with_timezone(&Local).date_naive();
    Some(if day == today {
        PlayedOn::Today
    } else if today.pred_opt() == Some(day) {
        PlayedOn::Yesterday
    } else {
        PlayedOn::Day(day)
    })
}

#[cfg(test)]
mod tests {
    use super::{Filter, PlayedOn, Sort, played_on, visible};
    use chrono::NaiveDate;
    use pinepods_core::api::Episode;

    fn episode(title: &str, date: &str, length: i64, listened: i64, completed: bool) -> Episode {
        Episode {
            episode_title: title.into(),
            episode_pub_date: date.into(),
            episode_duration: length,
            listen_duration: Some(listened),
            completed,
            ..Default::default()
        }
    }

    fn list() -> Vec<Episode> {
        vec![
            episode(
                "Pirates and prize law",
                "2026-11-01T08:00:00",
                1800,
                0,
                false,
            ),
            episode(
                "The pirate economy",
                "2026-10-01T08:00:00",
                3600,
                600,
                false,
            ),
            episode("Tariffs again", "2026-11-20T08:00:00", 900, 900, true),
        ]
    }

    #[test]
    fn filters_by_played_state() {
        let episodes = list();
        assert_eq!(visible(&episodes, Filter::All, None, ""), vec![0, 1, 2]);
        assert_eq!(visible(&episodes, Filter::Unplayed, None, ""), vec![0, 1]);
        assert_eq!(visible(&episodes, Filter::InProgress, None, ""), vec![1]);
    }

    #[test]
    fn searches_titles_for_every_word() {
        let episodes = list();
        assert_eq!(visible(&episodes, Filter::All, None, "PIRATE"), vec![0, 1]);
        assert_eq!(visible(&episodes, Filter::All, None, "pirate law"), vec![0]);
        assert!(visible(&episodes, Filter::All, None, "nothing").is_empty());
    }

    #[test]
    fn sorts_by_date_and_length() {
        let episodes = list();
        let sorted = |sort| visible(&episodes, Filter::All, Some(sort), "");
        assert_eq!(sorted(Sort::Newest), vec![2, 0, 1]);
        assert_eq!(sorted(Sort::Oldest), vec![1, 0, 2]);
        assert_eq!(sorted(Sort::Shortest), vec![2, 0, 1]);
        assert_eq!(sorted(Sort::Longest), vec![1, 0, 2]);
    }

    #[test]
    fn says_which_day_it_was_played() {
        // Midday UTC lands on the same date in nearly every time zone.
        let today = chrono::Local::now().date_naive();
        let at = |d: NaiveDate| format!("{}T12:00:00", d.format("%Y-%m-%d"));
        let yesterday = today.pred_opt().unwrap();
        let long_ago = NaiveDate::from_ymd_opt(2020, 3, 4).unwrap();
        assert_eq!(
            played_on(&at(long_ago), today),
            Some(PlayedOn::Day(long_ago))
        );
        assert!(matches!(
            played_on(&at(yesterday), today),
            Some(PlayedOn::Yesterday | PlayedOn::Today | PlayedOn::Day(_))
        ));
        assert_eq!(played_on("garbage", today), None);
    }
}
