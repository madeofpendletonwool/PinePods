// Remote → local: the one path that applies gpodder episode actions and subscription
// changes, whether they came from a client of the Pinepods server or an external target.
// State changes go through the same DB functions as the UI, passing the origin, so they aren't
// logged as Pinepods' own changes and never echo back.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use tracing::{debug, info, warn};

use super::model::{ActionKind, EpisodeAction};
use super::resolver::{resolve, ResolveKey};
use super::{sync_enabled, youtube, SyncOrigin};
use crate::database::DatabasePool;
use crate::error::AppResult;
use crate::services::tasks::TaskSpawner;

/// Completion threshold when the user's auto-complete setting is off (0).
const DEFAULT_COMPLETE_WITHIN: i32 = 60;

/// Feed adds fetched at once by queued subscription adds (a first sync can bring hundreds).
const ADD_CONCURRENCY: usize = 3;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ApplySummary {
    pub received: usize,
    pub matched: usize,
    /// Episodes whose local state was changed.
    pub applied: usize,
    /// Episodes whose newest action was older than the local state (last-write-wins).
    pub older: usize,
}

/// Apply episode actions for `user_id`. Actions are resolved in one batch; for an external
/// target they're also written to the log as `target:<id>` (matched or not), which is how the
/// internal server's clients see them and how rematch finds them later. Clients of the internal
/// server have already logged theirs.
pub async fn apply_episode_actions(db: &DatabasePool, user_id: i32, actions: &[EpisodeAction], origin: SyncOrigin) -> AppResult<ApplySummary> {
    let keys: Vec<ResolveKey> = actions.iter().map(ResolveKey::of).collect();
    let resolved = resolve(db, user_id, &keys).await?;
    if let (SyncOrigin::Target(_), Some(value)) = (origin, origin.log_value()) {
        db.sync_log_remote_actions(user_id, actions, &resolved, &value).await?;
    }
    apply_resolved(db, user_id, actions, &resolved, origin).await
}

/// Apply already-resolved actions (`resolved[i]` is `actions[i]`'s EpisodeID). For callers that
/// log the actions themselves (the gpodder server, rematch). An unresolved action naming one of
/// the user's YouTube videos by its stream link (see `youtube`) is applied to that video.
///
/// - Only `play` and `new` change state; `download`/`delete` are ignored.
/// - Per episode only the newest action (by action time) counts; on a tie the later one wins.
/// - Last-write-wins: it's applied only if newer than the local `ListenDate` (progress or
///   completion time). Positions can go backwards. The time a losing play covers still counts. An action dated in the future counts as
///   happening now.
/// - `play` at or past `total - AutoCompleteSeconds` (60s when that's off) completes the
///   episode; `total` is the action's, else the local duration. A local duration of 0 is
///   replaced by the action's total.
/// - `new` uncompletes and resets the position.
pub async fn apply_resolved(
    db: &DatabasePool,
    user_id: i32,
    actions: &[EpisodeAction],
    resolved: &[Option<i32>],
    origin: SyncOrigin,
) -> AppResult<ApplySummary> {
    let unresolved: Vec<usize> = (0..actions.len()).filter(|&i| resolved[i].is_none()).collect();
    let keys: Vec<ResolveKey> = unresolved.iter().map(|&i| ResolveKey::of(&actions[i])).collect();
    let mut items: Vec<Option<(i32, bool)>> = resolved.iter().map(|id| id.map(|id| (id, false))).collect();
    for (i, video) in unresolved.into_iter().zip(youtube::stream_videos(db, user_id, &keys).await?) {
        items[i] = video.map(|id| (id, true));
    }
    let matched = items.iter().flatten().count();
    let mut summary = ApplySummary { received: actions.len(), matched, ..Default::default() };

    // Keyed by (EpisodeID or VideoID, is a video).
    let mut newest: HashMap<(i32, bool), &EpisodeAction> = HashMap::new();
    // Seconds played per episode across all its play actions.
    let credits = listening_credits(db, user_id, actions).await?;
    let mut played: HashMap<(i32, bool), i32> = HashMap::new();
    for ((action, item), credit) in actions.iter().zip(items).zip(credits) {
        let Some(item) = item else { continue };
        if !matches!(action.action, ActionKind::Play | ActionKind::New) {
            continue;
        }
        if action.action == ActionKind::Play {
            *played.entry(item).or_insert(0) += credit;
        }
        let keep = newest.get(&item).is_none_or(|current| action.timestamp >= current.timestamp);
        if keep {
            newest.insert(item, action);
        }
    }
    if newest.is_empty() {
        return Ok(summary);
    }

    let ids: Vec<i32> = newest.keys().filter(|k| !k.1).map(|k| k.0).collect();
    let video_ids: Vec<i32> = newest.keys().filter(|k| k.1).map(|k| k.0).collect();
    let states = db.sync_local_states(user_id, &ids).await?;
    let video_states = db.sync_local_video_states(user_id, &video_ids).await?;
    let complete_within = match db.get_user_auto_complete_seconds(user_id).await {
        Ok(secs) if secs > 0 => secs,
        _ => DEFAULT_COMPLETE_WITHIN,
    };

    let received = chrono::Utc::now();
    for ((episode_id, yt), action) in newest {
        // Not one of the user's episodes (can't happen through the resolver, but cheap to check).
        let Some(state) = (if yt { &video_states } else { &states }).get(&episode_id) else { continue };
        // A remote clock that runs ahead can't put a change in the future, where it would beat
        // every local write until the time came.
        let at = action.timestamp.min(received);
        let listened = played.get(&(episode_id, yt)).copied().unwrap_or(0).min(86_400);
        if state.listen_date.is_some_and(|local| at <= local) {
            // The position loses to the newer local change; the time played still counts.
            if listened > 0 {
                use crate::database::{ListenClient, Observed, ProgressWrite, WriteRule};
                let write = ProgressWrite {
                    observed: Observed::At(at.naive_utc()),
                    client: ListenClient::Sync,
                    listened,
                    ..ProgressWrite::now(episode_id, yt, action.position.unwrap_or(0), WriteRule::ListenOnly)
                };
                db.write_progress(user_id, write, origin).await?;
                db.add_listen_seconds(user_id, listened).await?;
            }
            summary.older += 1;
            continue;
        }
        match action.action {
            ActionKind::Play => {
                let Some(position) = action.position.filter(|p| *p >= 0) else { continue };
                let local_duration = state.duration.filter(|d| *d > 0);
                let action_total = action.total.filter(|t| *t > 0);
                if let (None, Some(total), false) = (local_duration, action_total, yt) {
                    db.set_episode_duration_if_missing(episode_id, total).await?;
                }
                let total = action_total.or(local_duration);
                let finished = total.is_some_and(|t| position >= t - complete_within);
                if !finished || listened > 0 {
                    use crate::database::{ListenClient, Observed, ProgressWrite, WriteRule};
                    let write = ProgressWrite {
                        observed: Observed::At(at.naive_utc()),
                        client: ListenClient::Sync,
                        listened,
                        ..ProgressWrite::now(episode_id, yt, position, WriteRule::Newest)
                    };
                    db.write_progress(user_id, write, origin).await?;
                    db.add_listen_seconds(user_id, listened).await?;
                }
                if finished {
                    db.mark_episode_completed(episode_id, user_id, yt, origin).await?;
                }
            }
            ActionKind::New => db.mark_episode_uncompleted(episode_id, user_id, yt, origin).await?,
            ActionKind::Download | ActionKind::Delete => continue,
        }
        // The change is as of the action's time, not ours, for the next comparison.
        if yt {
            db.sync_set_video_listen_date(user_id, episode_id, at).await?;
        } else {
            db.sync_set_listen_date(user_id, episode_id, at).await?;
        }
        summary.applied += 1;
    }
    debug!(
        "Applied episode actions for user {}: {} received, {} matched, {} applied, {} older than local state",
        user_id, summary.received, summary.matched, summary.applied, summary.older
    );
    Ok(summary)
}

/// Reports of one listen are never further apart than this.
const SAME_LISTEN_SECS: i64 = 86_400;

/// The seconds each action adds to the user's listening time. AntennaPod reports a listen from
/// where it began at every pause (0-166, 0-170, 0-514), so a play that carries on the report
/// before it adds only what's new.
async fn listening_credits(db: &DatabasePool, user_id: i32, actions: &[EpisodeAction]) -> AppResult<Vec<i32>> {
    let mut urls: Vec<&str> = actions.iter().filter(|a| play_seconds(a) > 0).map(|a| a.episode_url.as_str()).collect();
    urls.sort_unstable();
    urls.dedup();
    let mut earlier: HashMap<String, Vec<EpisodeAction>> = HashMap::new();
    for play in db.sync_logged_plays(user_id, &urls).await? {
        earlier.entry(play.episode_url.clone()).or_default().push(play);
    }
    // Callers log the actions before applying them, so each is in there once itself.
    for action in actions {
        if let Some(plays) = earlier.get_mut(&action.episode_url) {
            if let Some(i) = plays.iter().rposition(|p| same_report(p, action)) {
                plays.remove(i);
            }
        }
    }
    let mut order: Vec<usize> = (0..actions.len()).collect();
    order.sort_by_key(|&i| actions[i].timestamp);
    let mut credits = vec![0; actions.len()];
    for i in order {
        let action = &actions[i];
        if play_seconds(action) == 0 {
            continue;
        }
        let plays = earlier.entry(action.episode_url.clone()).or_default();
        let before = plays.iter().filter(|p| p.timestamp <= action.timestamp).max_by_key(|p| p.timestamp);
        credits[i] = match before {
            Some(before) if continues(before, action) => action.position.unwrap_or(0) - before.position.unwrap_or(0),
            _ => play_seconds(action),
        };
        plays.push(action.clone());
    }
    Ok(credits)
}

fn same_report(a: &EpisodeAction, b: &EpisodeAction) -> bool {
    a.timestamp.timestamp() == b.timestamp.timestamp() && a.started == b.started && a.position == b.position
}

/// Whether `action` reports the same listen as `before`, further along.
fn continues(before: &EpisodeAction, action: &EpisodeAction) -> bool {
    if before.started != action.started || action.position < before.position {
        return false;
    }
    let elapsed = (action.timestamp - before.timestamp).num_seconds();
    // Played to the end, then long enough later to the end again: a second listen.
    let ended = action.total.zip(before.position).is_some_and(|(total, position)| total > 0 && position >= total - 5);
    elapsed <= SAME_LISTEN_SECS && !(ended && elapsed >= i64::from(play_seconds(action)) / 4)
}

/// Seconds a play action covers: from `started` to `position`, at most a day.
fn play_seconds(action: &EpisodeAction) -> i32 {
    match (action.started, action.position) {
        (Some(started), Some(position)) if started >= 0 => (position - started).clamp(0, 86_400),
        _ => 0,
    }
}

/// After new episodes were inserted for `podcast_id`, match the log's unmatched actions for that
/// feed and apply the newest per episode. Covers actions that arrived before the episode was
/// ingested (a client syncs a play right after subscribing; the feed is fetched later).
pub async fn rematch(db: &DatabasePool, podcast_id: i32) -> AppResult<usize> {
    let Some((user_id, feed_url)) = db.sync_podcast_owner(podcast_id).await? else { return Ok(0) };
    if feed_url.is_empty() || !sync_enabled(db, user_id).await {
        return Ok(0);
    }
    let logged = db.sync_unmatched_actions(user_id, &feed_url).await?;
    if logged.is_empty() {
        return Ok(0);
    }
    let actions: Vec<EpisodeAction> = logged.iter().map(|l| l.action.clone()).collect();
    let keys: Vec<ResolveKey> = actions.iter().map(ResolveKey::of).collect();
    let resolved = resolve(db, user_id, &keys).await?;
    let matches: Vec<(i64, i32)> = logged.iter().zip(&resolved).filter_map(|(l, id)| id.map(|id| (l.action_id, id))).collect();
    if matches.is_empty() {
        return Ok(0);
    }
    db.sync_set_action_episodes(&matches).await?;
    // Only the newly matched: the rest were applied when they arrived (videos among them).
    let (actions, resolved): (Vec<EpisodeAction>, Vec<Option<i32>>) =
        actions.into_iter().zip(resolved).filter(|(_, id)| id.is_some()).unzip();
    // These actions are already in the log, so the writes are unlogged.
    let summary = apply_resolved(db, user_id, &actions, &resolved, SyncOrigin::Unlogged).await?;
    debug!("Rematched {} logged actions for podcast {} (user {}), applied {}", matches.len(), podcast_id, user_id, summary.applied);
    Ok(matches.len())
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SubscriptionSummary {
    /// Adds queued for import (already-subscribed and in-flight ones are skipped).
    pub queued: usize,
    pub removed: usize,
    /// URLs in both lists or not http(s); ignored.
    pub rejected: usize,
}

// Subscription adds in flight, so the same feed isn't imported twice for a user when two
// devices (or two sync runs) report it before the first import finishes.
static IN_FLIGHT_ADDS: LazyLock<Mutex<HashSet<(i32, String)>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
static ADD_PERMITS: LazyLock<Arc<tokio::sync::Semaphore>> = LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(ADD_CONCURRENCY)));

/// Releases an in-flight add when the import task ends, however it ends.
pub struct InFlightAdd(i32, String);

impl Drop for InFlightAdd {
    fn drop(&mut self) {
        IN_FLIGHT_ADDS.lock().unwrap().remove(&(self.0, std::mem::take(&mut self.1)));
    }
}

fn claim_add(user_id: i32, url: &str) -> Option<InFlightAdd> {
    IN_FLIGHT_ADDS
        .lock()
        .unwrap()
        .insert((user_id, url.to_string()))
        .then(|| InFlightAdd(user_id, url.to_string()))
}

/// Feeds queued for import for `user_id` that haven't finished yet.
pub fn in_flight_adds(user_id: i32) -> Vec<String> {
    IN_FLIGHT_ADDS.lock().unwrap().iter().filter(|(u, _)| *u == user_id).map(|(_, url)| url.clone()).collect()
}

/// Limits concurrent sync imports; held by the import task while it fetches.
pub async fn add_permit() -> tokio::sync::OwnedSemaphorePermit {
    ADD_PERMITS.clone().acquire_owned().await.expect("sync add semaphore is never closed")
}

/// Queue the import of one feed for `user_id` unless it's already in flight (a retry of a failed
/// import). False when it was.
pub async fn queue_import(tasks: &TaskSpawner, user_id: i32, url: &str, origin: SyncOrigin) -> bool {
    let Some(claim) = claim_add(user_id, url) else { return false };
    match tasks.spawn_sync_add_podcast(user_id, url.to_string(), origin, claim).await {
        Ok(_) => true,
        Err(e) => {
            warn!("Queueing the import of {} for user {} failed: {}", url, user_id, e);
            false
        }
    }
}

/// Apply subscription changes for `user_id`. Adds are queued as background imports (never
/// fetched inline), deduplicated per (user, url) and skipped when already subscribed.
/// Removes go through the shared unsubscribe cascade. For an external target the changes are
/// also logged as `target:<id>`.
pub async fn apply_subscription_changes(
    db: &DatabasePool,
    tasks: &TaskSpawner,
    user_id: i32,
    add: &[String],
    remove: &[String],
    origin: SyncOrigin,
) -> AppResult<SubscriptionSummary> {
    let mut summary = SubscriptionSummary::default();
    let clean = |urls: &[String]| -> Vec<String> {
        let mut seen = HashSet::new();
        urls.iter().map(|u| u.trim().to_string()).filter(|u| !u.is_empty() && seen.insert(u.clone())).collect()
    };
    let (add, remove) = (clean(add), clean(remove));
    let (remove, dropped) = match origin {
        SyncOrigin::Client => super::pinepods_feed::client_removes(db, user_id, remove).await?,
        _ => (remove, Vec::new()),
    };
    // The user's own Pinepods feeds: never imported as a new podcast, and a device dropping one
    // doesn't delete the podcast behind it (Pinepods decides what it shares, see `client_removes`).
    let own = |urls: Vec<String>, what: &str| -> Vec<String> {
        let (own, rest): (Vec<String>, Vec<String>) =
            urls.into_iter().partition(|u| super::pinepods_feed::is_own_feed_url(user_id, u));
        if !own.is_empty() {
            info!("Ignoring {} {} of user {}'s own Pinepods feeds", own.len(), what, user_id);
        }
        rest
    };
    let (add, remove) = (own(add, "adds"), own(remove, "removes"));
    let both: HashSet<&String> = add.iter().filter(|u| remove.contains(u)).collect();
    if !both.is_empty() {
        warn!("Ignoring {} subscription changes for user {} that both add and remove the same feed", both.len(), user_id);
    }
    let is_http = |u: &str| {
        let l = u.to_ascii_lowercase();
        l.starts_with("http://") || l.starts_with("https://")
    };
    let (add, not_http): (Vec<String>, Vec<String>) = add.iter().filter(|u| !both.contains(u)).cloned().partition(|u| is_http(u));
    let remove: Vec<String> = remove.iter().filter(|u| !both.contains(u)).cloned().collect();
    summary.rejected = both.len() + not_http.len();

    if let (SyncOrigin::Target(_), Some(value)) = (origin, origin.log_value()) {
        db.sync_log_remote_subscriptions(user_id, &add, "add", &value).await?;
        db.sync_log_remote_subscriptions(user_id, &remove, "remove", &value).await?;
    }

    for url in &remove {
        db.remove_podcast_by_url(user_id, url, origin).await?;
        summary.removed += 1;
    }
    // Logged as Pinepods' own: the client named the Pinepods feed, other devices and targets
    // know the podcast by its own address.
    for podcast_id in dropped {
        db.remove_podcast_id(podcast_id, user_id, SyncOrigin::Pinepods).await?;
        summary.removed += 1;
    }
    // Known under this or an equivalent address (or as an alias): nothing to add.
    let subscribed = if add.is_empty() { HashSet::new() } else { db.subscription_url_keys(user_id).await? };
    let claims: Vec<(String, InFlightAdd)> = add
        .into_iter()
        .filter(|url| !subscribed.contains(&super::feeds::feed_url_key(url)))
        .filter_map(|url| claim_add(user_id, &url).map(|claim| (url, claim)))
        .collect();
    summary.queued = claims.len();
    if !claims.is_empty() {
        // Claimed adds already count as in flight; registering the import tasks (a Valkey write
        // each) happens off the caller's request.
        let tasks = tasks.clone();
        tokio::spawn(async move {
            for (url, claim) in claims {
                if let Err(e) = tasks.spawn_sync_add_podcast(user_id, url.clone(), origin, claim).await {
                    warn!("Queueing the import of {} for user {} failed: {}", url, user_id, e);
                }
            }
        });
    }
    Ok(summary)
}
