//! Smart playlist orders that look at the podcast as well as the episode.

use crate::models::PlaylistPodcastOrder;

/// The pieces an order adds to the playlist query. `columns` follows the SELECT list, `join`
/// the last join; `order` is the whole ORDER BY list.
pub(super) struct Arrangement {
    pub columns: String,
    pub join: String,
    pub order: String,
}

/// SQL for `podcast_order`, with the playlist's own `sort` applied within each podcast or
/// priority. The query has the aliases `e`, `p` and `h`.
///
/// Alternating deals one episode of each podcast per round. The podcast heard longest ago goes
/// first in a round, counting only episodes that `left` the playlist by being played. That way
/// the list keeps its order while it is played: a played episode disappears from the front and
/// the turn passes to the next podcast. `filters` are the conditions that don't depend on
/// playing, `playing` the ones that do.
pub(super) fn arrange(
    podcast_order: PlaylistPodcastOrder,
    sort: &str,
    user_id: i32,
    filters: &[String],
    playing: &[String],
    mysql: bool,
) -> Arrangement {
    let (key, dir) = match sort {
        "date_asc" => ("e.EpisodePubDate", "ASC"),
        "duration_asc" => ("e.EpisodeDuration", "ASC"),
        "duration_desc" => ("e.EpisodeDuration", "DESC"),
        "listen_progress" | "completion" => {
            ("COALESCE(COALESCE(h.ListenDuration, 0) * 1.0 / NULLIF(e.EpisodeDuration, 0), 0)", "DESC")
        }
        _ => ("e.EpisodePubDate", "DESC"),
    };
    match podcast_order {
        PlaylistPodcastOrder::Priority => Arrangement {
            columns: format!(", p.PodcastPriority AS podcast_priority, {key} AS sort_key"),
            join: String::new(),
            order: format!("podcast_priority DESC, sort_key {dir}, e.EpisodeID ASC"),
        },
        PlaylistPodcastOrder::Alternate => {
            let table = |name: &str| if mysql { name.to_string() } else { format!("\"{name}\"") };
            let (history, episodes, podcasts) = (table("UserEpisodeHistory"), table("Episodes"), table("Podcasts"));
            let filters: String = filters.iter().map(|f| format!(" AND {f}")).collect();
            let playing = playing.join(" AND ");
            // MySQL has no NULLS FIRST, and sorts them first anyway.
            let nulls_first = if mysql { "" } else { " NULLS FIRST" };
            Arrangement {
                columns: format!(
                    ", DENSE_RANK() OVER (PARTITION BY p.PodcastID ORDER BY {key} {dir}, e.EpisodeID ASC) AS turn_round
                     , FIRST_VALUE({key}) OVER (PARTITION BY p.PodcastID ORDER BY {key} {dir}, e.EpisodeID ASC) AS turn_first
                     , turns.last_heard AS turn_last"
                ),
                join: format!(
                    " LEFT JOIN (
                        SELECT p.PodcastID AS turn_podcast, MAX(h.ListenDate) AS last_heard
                        FROM {history} h
                        JOIN {episodes} e ON e.EpisodeID = h.EpisodeID
                        JOIN {podcasts} p ON p.FeedID = e.FeedID AND p.UserID = h.UserID
                        WHERE h.UserID = {user_id}{filters} AND ({playing}) IS NOT TRUE
                        GROUP BY p.PodcastID
                    ) turns ON turns.turn_podcast = p.PodcastID"
                ),
                order: format!(
                    "turn_round ASC, turn_last ASC{nulls_first}, turn_first {dir}, p.PodcastID ASC, e.EpisodeID ASC"
                ),
            }
        }
    }
}
