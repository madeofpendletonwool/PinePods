// Podcasts other devices can't fetch themselves (local folders, feeds behind credentials, YouTube
// channels, whose videos are covered in `youtube`), or every podcast when the user asks for it
// (`FeedSharing`), are shared with gpodder clients under Pinepods' own per-podcast RSS feed
// (`{SERVER_URL}/rss/{user}?api_key={podcast key}&podcast_id={podcast}`), whose items point at
// Pinepods' stream links. The subscription log is kept in line with the podcasts that should be
// shared (`reconcile`); episode events and published state use the feed's own addresses, and
// actions naming a stream link are matched straight to its episode. External sync targets get a
// podcast's own address instead (`for_targets`): the feed addresses carry a key and only work
// against this server.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use tracing::info;

use super::db;
use crate::database::dialect::dialect_match;
use crate::database::DatabasePool;
use crate::error::AppResult;

static FEED_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"/rss/(\d+)\?(?:[^#]*&)?podcast_id=(\d+)(?:[&#]|$)").unwrap());
static STREAM_URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/api/data/stream/(\d+)\?([^#]*)").unwrap());

pub fn feed_url(base: &str, user_id: i32, key: &str, podcast_id: i32) -> String {
    format!("{base}/rss/{user_id}?api_key={key}&podcast_id={podcast_id}")
}

/// The enclosure URL the RSS feed gives a downloaded episode (see `get_rss_episodes`).
pub fn stream_url(base: &str, episode_id: i32, key: &str, user_id: i32) -> String {
    format!("{base}/api/data/stream/{episode_id}?api_key={key}&user_id={user_id}")
}

/// `(user, podcast)` of a Pinepods per-podcast feed address, on any host.
pub fn parse_feed_url(url: &str) -> Option<(i32, i32)> {
    let c = FEED_URL.captures(url)?;
    Some((c[1].parse().ok()?, c[2].parse().ok()?))
}

pub fn is_feed_url(url: &str) -> bool {
    parse_feed_url(url).is_some()
}

/// The user's own Pinepods feed address.
pub fn is_own_feed_url(user_id: i32, url: &str) -> bool {
    parse_feed_url(url).is_some_and(|(u, _)| u == user_id)
}

/// A Pinepods stream link, of any user or episode.
pub fn is_stream_url(url: &str) -> bool {
    STREAM_URL.is_match(url)
}

/// The enclosure URL the RSS feed gives a YouTube video (see `get_rss_episodes`).
pub fn video_url(base: &str, video_id: i32, key: &str, user_id: i32) -> String {
    format!("{base}/api/data/stream/{video_id}?api_key={key}&type=youtube&user_id={user_id}")
}

/// `(id, user, is a YouTube video)` of a Pinepods stream link.
fn stream_link(url: &str) -> Option<(i32, i32, bool)> {
    let c = STREAM_URL.captures(url)?;
    let (mut user, mut youtube) = (None, false);
    for (k, v) in c[2].split('&').filter_map(|p| p.split_once('=')) {
        match k {
            "user_id" => user = v.parse().ok(),
            "type" => youtube = v == "youtube",
            _ => {}
        }
    }
    Some((c[1].parse().ok()?, user?, youtube))
}

/// `(episode, user)` of a Pinepods stream link for a podcast episode (not a YouTube video).
pub fn parse_stream_url(url: &str) -> Option<(i32, i32)> {
    stream_link(url).filter(|l| !l.2).map(|(e, u, _)| (e, u))
}

/// `(video, user)` of a Pinepods stream link for a YouTube video.
pub fn parse_video_url(url: &str) -> Option<(i32, i32)> {
    stream_link(url).filter(|l| l.2).map(|(v, u, _)| (v, u))
}

/// What an episode event of a podcast shared under its Pinepods feed is logged as:
/// `(feed URL, episode URL)`. None when the podcast isn't shared that way (no usable SERVER_URL,
/// RSS feeds off, or no podcast key yet: `reconcile` creates it before clients can know the feed).
pub fn event_urls(
    user_id: i32,
    podcast_id: i32,
    episode_id: i32,
    key: Option<&str>,
    rss: bool,
    downloaded: bool,
    episode_url: &str,
) -> Option<(String, String)> {
    let base = crate::config::server_url()?;
    let key = key.filter(|k| rss && !k.is_empty())?;
    let episode = if downloaded { stream_url(&base, episode_id, key, user_id) } else { episode_url.to_string() };
    (!episode.is_empty()).then(|| (feed_url(&base, user_id, key, podcast_id), episode))
}

/// A podcast or YouTube channel shared under its Pinepods feed. `original` is its own address
/// when that could be shared as it is (see `FeedSharing`).
#[derive(Debug, Clone)]
pub struct PinepodsFeed {
    pub podcast_id: i32,
    pub url: String,
    pub key: String,
    pub base: String,
    pub youtube: bool,
    pub original: Option<String>,
}

impl PinepodsFeed {
    /// The stream link prefix and suffix around an episode or video id.
    fn stream_parts(&self, user_id: i32) -> (String, String) {
        let kind = if self.youtube { "&type=youtube" } else { "" };
        (format!("{}/api/data/stream/", self.base), format!("?api_key={}{kind}&user_id={user_id}", self.key))
    }
}

/// A subscribed podcast as sharing sees it.
struct Subscribed {
    podcast_id: i32,
    feed_url: String,
    by_feed: bool,
    shareable: bool,
    youtube: bool,
    key: Option<String>,
}

/// Server address and whether the user's RSS feeds are on; None when feeds can't be shared.
async fn feed_base(db: &DatabasePool, user_id: i32) -> AppResult<Option<String>> {
    let Some(base) = crate::config::server_url() else { return Ok(None) };
    Ok(db.get_rss_feed_status(user_id).await?.then_some(base))
}

/// Every podcast of the user that should be shared under its Pinepods feed, and the own address
/// of each subscribed podcast that could be shared as it is. A podcast's RSS key and alias are
/// created on first use only; known as an alias, the address a client syncs back finds the
/// podcast instead of a new feed.
async fn plan(db: &DatabasePool, user_id: i32) -> AppResult<(Vec<PinepodsFeed>, HashMap<i32, String>)> {
    let podcasts = db.sync_subscribed_podcasts(user_id).await?;
    let originals: HashMap<i32, String> =
        podcasts.iter().filter(|p| p.shareable).map(|p| (p.podcast_id, p.feed_url.clone())).collect();
    let Some(base) = feed_base(db, user_id).await? else { return Ok((Vec::new(), originals)) };
    let podcasts: Vec<Subscribed> = podcasts.into_iter().filter(|p| p.by_feed).collect();
    if podcasts.is_empty() {
        return Ok((Vec::new(), originals));
    }
    let aliases = db.sync_pinepods_feed_aliases(user_id).await?;
    let mut out = Vec::new();
    for p in podcasts {
        let key = match p.key {
            Some(key) => key,
            None => db.get_or_create_podcast_rss_key(user_id, p.podcast_id).await?,
        };
        let url = feed_url(&base, user_id, &key, p.podcast_id);
        if !aliases.contains(&url) {
            db.add_feed_alias(user_id, p.podcast_id, &url).await?;
        }
        let original = p.shareable.then_some(p.feed_url);
        out.push(PinepodsFeed { podcast_id: p.podcast_id, url, key, base: base.clone(), youtube: p.youtube, original });
    }
    Ok((out, originals))
}

pub async fn desired(db: &DatabasePool, user_id: i32) -> AppResult<Vec<PinepodsFeed>> {
    Ok(plan(db, user_id).await?.0)
}

/// Bring the subscription log in line with `desired`: an `add` for each feed whose last logged
/// action isn't one, a `remove` for each logged Pinepods feed that is no longer shared. A podcast
/// that moves between its own address and its feed (`FeedSharing`) has the address clients knew
/// it by removed before the new one is added, and an own address a client adds back while it is
/// shared under its feed is removed again. Safe to run concurrently: a doubled row folds away.
/// Returns the desired feeds.
pub async fn reconcile(db: &DatabasePool, user_id: i32) -> AppResult<Vec<PinepodsFeed>> {
    let (feeds, originals) = plan(db, user_id).await?;
    // Own addresses only matter while some podcast moves to its feed; else the feed rows will do.
    let log = if feeds.iter().any(|f| f.original.is_some()) {
        db.sync_subscription_log(user_id).await?
    } else {
        db.sync_pinepods_feed_log(user_id).await?
    };
    let mut last: HashMap<String, bool> = HashMap::new();
    for (url, action) in log {
        last.insert(url, action.eq_ignore_ascii_case("add"));
    }
    let wanted: HashSet<&str> = feeds.iter().map(|f| f.url.as_str()).collect();
    let mut changes: Vec<(String, &str)> = Vec::new();
    for f in &feeds {
        let new = last.get(&f.url) != Some(&true);
        if let Some(original) = &f.original {
            let key = super::feeds::feed_url_key(original);
            let mut drop: Vec<&String> = last
                .iter()
                .filter(|(u, add)| **add && !is_feed_url(u) && super::feeds::feed_url_key(u) == key)
                .map(|(u, _)| u)
                .collect();
            if new && last.get(original).is_none() {
                drop.push(original);
            }
            drop.sort();
            changes.extend(drop.into_iter().map(|u| (u.clone(), "remove")));
        }
        if new {
            changes.push((f.url.clone(), "add"));
        }
    }
    let mut gone: Vec<&String> = last
        .iter()
        .filter(|(u, add)| **add && is_own_feed_url(user_id, u) && !wanted.contains(u.as_str()))
        .map(|(u, _)| u)
        .collect();
    gone.sort();
    for url in gone {
        changes.push((url.clone(), "remove"));
        let back = parse_feed_url(url)
            .and_then(|(_, id)| originals.get(&id).filter(|_| !feeds.iter().any(|f| f.podcast_id == id)));
        if let Some(original) = back.filter(|o| last.get(*o) != Some(&true)) {
            changes.push((original.clone(), "add"));
        }
    }
    if !changes.is_empty() {
        info!("Sharing Pinepods feeds for user {}: {} subscription changes", user_id, changes.len());
        db.sync_log_own_subscriptions(user_id, &changes).await?;
    }
    Ok(feeds)
}

/// Write the listening state of the user's shared Pinepods feeds as Pinepods' own `play`
/// actions, like `gpodder_publish_episode_state` does for shareable feeds. Returns the count.
pub async fn publish_state(db: &DatabasePool, user_id: i32, feeds: &[PinepodsFeed]) -> AppResult<u64> {
    let mut inserted = 0;
    for feed in feeds {
        let (prefix, suffix) = feed.stream_parts(user_id);
        inserted += if feed.youtube {
            db.sync_publish_pinepods_videos(user_id, feed.podcast_id, &feed.url, &prefix, &suffix).await?
        } else {
            db.sync_publish_pinepods_feed(user_id, feed.podcast_id, &feed.url, &prefix, &suffix).await?
        };
    }
    Ok(inserted)
}

/// For each key naming one of the user's episodes by its Pinepods stream link (episode URL or
/// GUID), that episode.
pub async fn stream_episodes(
    db: &DatabasePool,
    user_id: i32,
    keys: &[super::ResolveKey<'_>],
) -> AppResult<Vec<Option<i32>>> {
    let named: Vec<Option<i32>> = keys
        .iter()
        .map(|k| {
            [Some(k.episode_url), k.guid]
                .into_iter()
                .flatten()
                .find_map(parse_stream_url)
                .filter(|(_, u)| *u == user_id)
                .map(|(e, _)| e)
        })
        .collect();
    let ids: Vec<i32> = named.iter().flatten().copied().collect::<HashSet<_>>().into_iter().collect();
    if ids.is_empty() {
        return Ok(named);
    }
    let mine = db.sync_user_episode_ids(user_id, &ids).await?;
    Ok(named.into_iter().map(|id| id.filter(|id| mine.contains(id))).collect())
}

/// The user's own feed address for each key whose podcast URL is one of the user's Pinepods
/// feeds, so the resolver's per-feed rules (GUID, URL base) look in the right podcast.
pub async fn feed_addresses(
    db: &DatabasePool,
    user_id: i32,
    keys: &[super::ResolveKey<'_>],
) -> AppResult<Vec<Option<String>>> {
    let named: Vec<Option<i32>> =
        keys.iter().map(|k| parse_feed_url(k.podcast_url).filter(|(u, _)| *u == user_id).map(|(_, p)| p)).collect();
    let ids: Vec<i32> = named.iter().flatten().copied().collect::<HashSet<_>>().into_iter().collect();
    if ids.is_empty() {
        return Ok(vec![None; keys.len()]);
    }
    let urls = db.sync_podcast_feed_urls(user_id, &ids).await?;
    Ok(named.into_iter().map(|id| id.and_then(|id| urls.get(&id).cloned())).collect())
}

/// What an external target gets of subscription log rows `(url, add)`: the add of a Pinepods feed
/// as the podcast's own address when that can be shared, nothing else of a Pinepods feed, and no
/// remove of a podcast the user still has (it moved to its Pinepods feed).
pub async fn for_targets(db: &DatabasePool, user_id: i32, rows: Vec<(String, bool)>) -> AppResult<Vec<(String, bool)>> {
    let originals: HashMap<i32, String> = db
        .sync_subscribed_podcasts(user_id)
        .await?
        .into_iter()
        .filter(|p| p.shareable)
        .map(|p| (p.podcast_id, p.feed_url))
        .collect();
    let kept: HashSet<String> = originals.values().map(|u| super::feeds::feed_url_key(u)).collect();
    Ok(rows
        .into_iter()
        .filter_map(|(url, add)| {
            if is_feed_url(&url) {
                let (_, id) = parse_feed_url(&url).filter(|(u, _)| add && *u == user_id)?;
                return originals.get(&id).map(|o| (o.clone(), true));
            }
            (add || !kept.contains(&super::feeds::feed_url_key(&url))).then_some((url, add))
        })
        .collect())
}

/// Of a gpodder client's removes, `(the ones to apply as usual, podcasts to remove)`. While every
/// podcast is shared under its Pinepods feed (`FeedSharing::all`), dropping the feed of a podcast
/// that could be shared as it is unsubscribes it, and the podcast's other addresses, which clients
/// were told to drop, are left alone.
pub async fn client_removes(db: &DatabasePool, user_id: i32, urls: Vec<String>) -> AppResult<(Vec<String>, Vec<i32>)> {
    if urls.is_empty() || !super::FeedSharing::of(db, user_id).await.all() {
        return Ok((urls, Vec::new()));
    }
    let subscribed = db.sync_subscribed_podcasts(user_id).await?;
    let keys = db.subscription_url_keys(user_id).await?;
    let mut ids = Vec::new();
    let mut rest = Vec::new();
    for url in urls {
        let id = parse_feed_url(&url).filter(|(u, _)| *u == user_id).map(|(_, id)| id);
        match id {
            Some(id) if subscribed.iter().any(|p| p.podcast_id == id && p.shareable) => ids.push(id),
            Some(_) => rest.push(url),
            None if keys.contains(&super::feeds::feed_url_key(&url)) => {}
            None => rest.push(url),
        }
    }
    ids.sort_unstable();
    ids.dedup();
    Ok((rest, ids))
}

impl DatabasePool {
    /// The user's subscribed podcasts, with the RSS key covering only that podcast if one exists
    /// (see `get_or_create_podcast_rss_key`).
    async fn sync_subscribed_podcasts(&self, user_id: i32) -> AppResult<Vec<Subscribed>> {
        type Row = (i32, Option<String>, Option<String>, Option<String>, Option<bool>, Option<String>);
        let rows: Vec<Row> = dialect_match!(self, {
            pg(pool) => q::query_as(
                r#"SELECT p.podcastid, p.feedurl, p.username, p.password, p.isyoutubechannel,
                          (SELECT k.rsskey FROM "RssKeys" k
                           WHERE k.userid = p.userid
                             AND EXISTS (SELECT 1 FROM "RssKeyMap" m
                                         WHERE m.rsskeyid = k.rsskeyid AND m.podcastid = p.podcastid)
                             AND NOT EXISTS (SELECT 1 FROM "RssKeyMap" m
                                             WHERE m.rsskeyid = k.rsskeyid AND m.podcastid <> p.podcastid)
                           ORDER BY k.rsskeyid LIMIT 1)
                   FROM "Podcasts" p WHERE p.userid = $1 AND p.subscribed = TRUE ORDER BY p.podcastid"#,
            )
            .bind(user_id)
            .fetch_all(pool)
            .await?,
            mysql(pool) => sqlx::query_as(
                "SELECT p.PodcastID, p.FeedURL, p.Username, p.Password, p.IsYouTubeChannel,
                        (SELECT k.RssKey FROM RssKeys k
                         WHERE k.UserID = p.UserID
                           AND EXISTS (SELECT 1 FROM RssKeyMap m
                                       WHERE m.RssKeyID = k.RssKeyID AND m.PodcastID = p.PodcastID)
                           AND NOT EXISTS (SELECT 1 FROM RssKeyMap m
                                           WHERE m.RssKeyID = k.RssKeyID AND m.PodcastID <> p.PodcastID)
                         ORDER BY k.RssKeyID LIMIT 1)
                 FROM Podcasts p WHERE p.UserID = ? AND p.Subscribed = 1 ORDER BY p.PodcastID",
            )
            .bind(user_id)
            .fetch_all(pool)
            .await?,
        });
        let sharing = super::FeedSharing::of(self, user_id).await;
        Ok(rows
            .into_iter()
            .map(|(podcast_id, url, user, pass, yt, key)| {
                let (feed_url, youtube) = (url.unwrap_or_default(), yt.unwrap_or(false));
                let (user, pass) = (user.as_deref(), pass.as_deref());
                Subscribed {
                    podcast_id,
                    by_feed: sharing.by_feed(&feed_url, user, pass, youtube),
                    shareable: super::shareable_feed(&feed_url, user, pass, youtube),
                    feed_url,
                    youtube,
                    key: key.filter(|k| !k.is_empty()),
                }
            })
            .collect())
    }

    /// The user's feed aliases that may be Pinepods feed addresses.
    async fn sync_pinepods_feed_aliases(&self, user_id: i32) -> AppResult<HashSet<String>> {
        let pattern = format!("%/rss/{user_id}?%podcast_id=%");
        let urls: Vec<String> = dialect_match!(self, {
            pg(pool) => q::query_scalar(
                r#"SELECT feedurl FROM "PodcastFeedAliases" WHERE userid = $1 AND feedurl LIKE $2"#,
            )
            .bind(user_id)
            .bind(&pattern)
            .fetch_all(pool)
            .await?,
            mysql(pool) => sqlx::query_scalar(
                "SELECT FeedURL FROM PodcastFeedAliases WHERE UserID = ? AND FeedURL LIKE ?",
            )
            .bind(user_id)
            .bind(&pattern)
            .fetch_all(pool)
            .await?,
        });
        Ok(urls.into_iter().collect())
    }

    /// The user's subscription log, oldest first.
    async fn sync_subscription_log(&self, user_id: i32) -> AppResult<Vec<(String, String)>> {
        Ok(dialect_match!(self, {
            pg(pool) => q::query_as(
                r#"SELECT podcasturl, action FROM "GpodderSyncSubscriptions"
                   WHERE userid = $1 ORDER BY subscriptionid"#,
            )
            .bind(user_id)
            .fetch_all(pool)
            .await?,
            mysql(pool) => sqlx::query_as(
                "SELECT PodcastURL, Action FROM GpodderSyncSubscriptions WHERE UserID = ? ORDER BY SubscriptionID",
            )
            .bind(user_id)
            .fetch_all(pool)
            .await?,
        }))
    }

    /// The user's subscription log rows that may name a Pinepods feed, oldest first.
    async fn sync_pinepods_feed_log(&self, user_id: i32) -> AppResult<Vec<(String, String)>> {
        let pattern = format!("%/rss/{user_id}?%podcast_id=%");
        Ok(dialect_match!(self, {
            pg(pool) => q::query_as(
                r#"SELECT podcasturl, action FROM "GpodderSyncSubscriptions"
                   WHERE userid = $1 AND podcasturl LIKE $2 ORDER BY subscriptionid"#,
            )
            .bind(user_id)
            .bind(&pattern)
            .fetch_all(pool)
            .await?,
            mysql(pool) => sqlx::query_as(
                "SELECT PodcastURL, Action FROM GpodderSyncSubscriptions
                 WHERE UserID = ? AND PodcastURL LIKE ? ORDER BY SubscriptionID",
            )
            .bind(user_id)
            .bind(&pattern)
            .fetch_all(pool)
            .await?,
        }))
    }

    /// Log Pinepods' own subscription changes `(url, action)`, in one transaction.
    async fn sync_log_own_subscriptions(&self, user_id: i32, changes: &[(String, &str)]) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                let mut tx = q::begin(pool).await?;
                for (url, action) in changes {
                    q::pick(db::pg_log_subscription, db::lite_log_subscription)(&mut tx, user_id, url, action).await?;
                }
                tx.commit().await?;
            },
            mysql(pool) => {
                let mut tx = super::events::begin_mysql(pool, user_id, true).await?;
                for (url, action) in changes {
                    db::mysql_log_subscription(&mut tx, user_id, url, action).await?;
                }
                tx.commit().await?;
            },
        });
        Ok(())
    }

    /// Of `episode_ids`, those in one of the user's podcasts.
    async fn sync_user_episode_ids(&self, user_id: i32, episode_ids: &[i32]) -> AppResult<HashSet<i32>> {
        let ids: Vec<i32> = dialect_match!(self, {
            pg(pool) => q::query_scalar(
                r#"SELECT e.episodeid FROM "Episodes" e JOIN "Podcasts" p ON p.feedid = e.feedid
                   WHERE p.userid = $1 AND e.episodeid = ANY($2)"#,
            )
            .bind(user_id)
            .bind(episode_ids)
            .fetch_all(pool)
            .await?,
            mysql(pool) => {
                let sql = format!(
                    "SELECT e.EpisodeID FROM Episodes e JOIN Podcasts p ON p.FeedID = e.FeedID
                     WHERE p.UserID = ? AND e.EpisodeID IN ({})",
                    vec!["?"; episode_ids.len()].join(", ")
                );
                let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(user_id);
                for id in episode_ids {
                    q = q.bind(id);
                }
                q.fetch_all(pool).await?
            },
        });
        Ok(ids.into_iter().collect())
    }

    /// The own feed address of each of `podcast_ids` that is the user's.
    async fn sync_podcast_feed_urls(&self, user_id: i32, podcast_ids: &[i32]) -> AppResult<HashMap<i32, String>> {
        let rows: Vec<(i32, Option<String>)> = dialect_match!(self, {
            pg(pool) => q::query_as(
                r#"SELECT podcastid, feedurl FROM "Podcasts" WHERE userid = $1 AND podcastid = ANY($2)"#,
            )
                .bind(user_id)
                .bind(podcast_ids)
                .fetch_all(pool)
                .await?,
            mysql(pool) => {
                let sql = format!(
                    "SELECT PodcastID, FeedURL FROM Podcasts WHERE UserID = ? AND PodcastID IN ({})",
                    vec!["?"; podcast_ids.len()].join(", ")
                );
                let mut q = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user_id);
                for id in podcast_ids {
                    q = q.bind(id);
                }
                q.fetch_all(pool).await?
            },
        });
        Ok(rows.into_iter().filter_map(|(id, url)| Some((id, url.filter(|u| !u.is_empty())?))).collect())
    }

    /// One podcast's part of publishing: its episodes' state under the Pinepods feed address,
    /// downloaded episodes by their stream link (`prefix` + episode id + `suffix`), both as
    /// episode URL and GUID, as the RSS feed gives them.
    async fn sync_publish_pinepods_feed(
        &self,
        user_id: i32,
        podcast_id: i32,
        feed_url: &str,
        prefix: &str,
        suffix: &str,
    ) -> AppResult<u64> {
        Ok(dialect_match!(self, {
            pg(pool) => {
                let mut tx = q::begin(pool).await?;
                q::pick(db::pg_lock_targets_shared, db::lite_lock_targets_shared)(&mut tx, user_id).await?;
                let device = q::pick(db::pg_pinepods_device, db::lite_pinepods_device)(&mut tx, user_id).await?;
                let n = q::query(
                    r#"INSERT INTO "GpodderSyncEpisodeActions"
                         (userid, deviceid, podcasturl, episodeurl, action, timestamp, serverts, started,
                          position, total, guid, episodeid, origin)
                       SELECT $1, $2, $4, s.url, 'play', s.ts, n.t, 0, s.pos,
                              GREATEST(COALESCE(NULLIF(s.duration, 0), s.pos), s.pos), s.url, s.episodeid, 'pinepods'
                       FROM (
                           SELECT CASE WHEN EXISTS (SELECT 1 FROM "DownloadedEpisodes" de
                                                    WHERE de.episodeid = e.episodeid)
                                       THEN CONCAT(CAST($5 AS TEXT), CAST(e.episodeid AS TEXT), CAST($6 AS TEXT))
                                       ELSE NULLIF(e.episodeurl, '') END AS url,
                                  e.episodeid, e.episodeduration AS duration,
                                  CASE WHEN COALESCE((SELECT ues.completed FROM "UserEpisodeState" ues
                                                      WHERE ues.episodeid = e.episodeid AND ues.userid = p.userid),
                                                     FALSE)
                                            AND COALESCE(e.episodeduration, 0) > 0
                                       THEN e.episodeduration ELSE COALESCE(h.listenduration, 0) END AS pos,
                                  COALESCE(FLOOR(EXTRACT(EPOCH FROM h.listendate))::BIGINT, 0) AS ts
                           FROM "Episodes" e
                           JOIN "Podcasts" p ON p.feedid = e.feedid
                           LEFT JOIN "UserEpisodeHistory" h ON h.episodeid = e.episodeid AND h.userid = $1
                           WHERE p.userid = $1 AND p.podcastid = $3
                       ) s, (SELECT FLOOR(EXTRACT(EPOCH FROM CLOCK_TIMESTAMP()))::BIGINT AS t) n
                       WHERE s.pos > 0 AND s.url IS NOT NULL
                         AND NOT EXISTS (SELECT 1 FROM "GpodderSyncEpisodeActions" a
                                         WHERE a.userid = $1 AND a.episodeid = s.episodeid AND a.podcasturl = $4
                                           AND a.origin = 'pinepods' AND a.timestamp >= s.ts)"#,
                )
                .bind(user_id)
                .bind(device)
                .bind(podcast_id)
                .bind(feed_url)
                .bind(prefix)
                .bind(suffix)
                .execute(&mut *tx)
                .await?
                .rows_affected();
                tx.commit().await?;
                n
            },
            mysql(pool) => {
                let mut tx = pool.begin().await?;
                db::mysql_lock_targets_shared(&mut tx, user_id).await?;
                let device = db::mysql_pinepods_device(&mut tx, user_id).await?;
                let n = sqlx::query(
                    "INSERT INTO GpodderSyncEpisodeActions
                       (UserID, DeviceID, PodcastURL, EpisodeURL, Action, Timestamp, ServerTs, Started, Position, Total,
                        Guid, EpisodeID, Origin)
                     SELECT ?, ?, ?, s.url, 'play', s.ts, UNIX_TIMESTAMP(), 0, s.pos,
                            GREATEST(COALESCE(NULLIF(s.duration, 0), s.pos), s.pos), s.url, s.EpisodeID, 'pinepods'
                     FROM (
                         SELECT CASE WHEN EXISTS (SELECT 1 FROM DownloadedEpisodes de WHERE de.EpisodeID = e.EpisodeID)
                                     THEN CONCAT(CAST(? AS CHAR), CAST(e.EpisodeID AS CHAR), CAST(? AS CHAR))
                                     ELSE NULLIF(e.EpisodeURL, '') END AS url,
                                e.EpisodeID, e.EpisodeDuration AS duration,
                                CASE WHEN COALESCE((SELECT ues.Completed FROM UserEpisodeState ues
                                                    WHERE ues.EpisodeID = e.EpisodeID AND ues.UserID = p.UserID), 0)
                                          AND COALESCE(e.EpisodeDuration, 0) > 0
                                     THEN e.EpisodeDuration ELSE COALESCE(h.ListenDuration, 0) END AS pos,
                                COALESCE(TIMESTAMPDIFF(SECOND, '1970-01-01 00:00:00', h.ListenDate), 0) AS ts
                         FROM Episodes e
                         JOIN Podcasts p ON p.FeedID = e.FeedID
                         LEFT JOIN UserEpisodeHistory h ON h.EpisodeID = e.EpisodeID AND h.UserID = ?
                         WHERE p.UserID = ? AND p.PodcastID = ?
                     ) s
                     WHERE s.pos > 0 AND s.url IS NOT NULL
                       AND NOT EXISTS (SELECT 1 FROM GpodderSyncEpisodeActions a
                                       WHERE a.UserID = ? AND a.EpisodeID = s.EpisodeID AND a.PodcastURL = ?
                                         AND a.Origin = 'pinepods' AND a.Timestamp >= s.ts)",
                )
                .bind(user_id)
                .bind(device)
                .bind(feed_url)
                .bind(prefix)
                .bind(suffix)
                .bind(user_id)
                .bind(user_id)
                .bind(podcast_id)
                .bind(user_id)
                .bind(feed_url)
                .execute(&mut *tx)
                .await?
                .rows_affected();
                tx.commit().await?;
                n
            },
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pinepods_feed_addresses() {
        let url = feed_url("https://pods.example", 7, "k3y", 42);
        assert_eq!(url, "https://pods.example/rss/7?api_key=k3y&podcast_id=42");
        assert_eq!(parse_feed_url(&url), Some((7, 42)));
        assert_eq!(parse_feed_url("http://other/rss/7?podcast_id=42&api_key=x"), Some((7, 42)));
        assert_eq!(parse_feed_url("https://pods.example/rss/7?api_key=k3y"), None);
        assert_eq!(parse_feed_url("https://pods.example/rss/7?api_key=k&podcast_id=42x"), None);
        assert_eq!(parse_feed_url("https://cdn.example/feed.rss"), None);
        assert!(is_own_feed_url(7, &url) && !is_own_feed_url(8, &url));
    }

    #[test]
    fn reads_stream_links() {
        let url = stream_url("https://pods.example", 99, "k3y", 7);
        assert_eq!(url, "https://pods.example/api/data/stream/99?api_key=k3y&user_id=7");
        assert_eq!(parse_stream_url(&url), Some((99, 7)));
        let video = video_url("https://pods.example", 99, "k3y", 7);
        assert_eq!(video, "https://pods.example/api/data/stream/99?api_key=k3y&type=youtube&user_id=7");
        assert_eq!(parse_stream_url(&video), None);
        assert_eq!(parse_video_url(&video), Some((99, 7)));
        assert_eq!(parse_video_url(&url), None);
        assert_eq!(parse_video_url("https://p/api/data/stream/99?type=youtube&api_key=k"), None);
        assert_eq!(parse_stream_url("https://p/api/data/stream/99?api_key=k"), None);
        assert_eq!(parse_stream_url("https://cdn.example/99.mp3"), None);
    }
}
