//! When episodes are transcribed and scanned for ads without being asked: as they arrive, or once
//! they are in the queue of a user who only wants those (`AutoQueuedOnly`).

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use tracing::{debug, warn};

use crate::database::DatabasePool;
use crate::error::AppResult;
use crate::services::media::MediaRef;
use crate::services::people::sql::{fetch_all, fetch_optional};
use crate::services::tasks::TaskSpawner;
use crate::services::{ad_detection, ai_client, ai_settings, transcription};

/// Which settings count.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum When {
    /// The episode just arrived: settings for every new episode.
    Arrived,
    /// This user queued it: their settings for queued episodes.
    QueuedBy(i32),
    /// Any setting that covers the episode as things are now.
    Now,
}

/// What the settings ask for.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Wanted {
    pub transcribe: bool,
    pub detect_ads: bool,
    /// A podcast that wants it transcribed also downloads new episodes to the server.
    pub auto_download: bool,
}

/// One subscription to the episode's feed.
struct Subscription {
    user_id: i32,
    transcribe: bool,
    detect_ads: bool,
    queued_only: bool,
    auto_download: bool,
    queued: bool,
}

fn decide(subscriptions: &[Subscription], all: &ai_settings::AutoDefaults, when: When) -> Wanted {
    let mut wanted = Wanted::default();
    for s in subscriptions {
        let applies = |queued_only: bool| match when {
            When::Arrived => !queued_only,
            When::QueuedBy(user) => queued_only && user == s.user_id,
            When::Now => !queued_only || s.queued,
        };
        let (own, everywhere) = (applies(s.queued_only), applies(all.auto_queued_only));
        let transcribe = (s.transcribe && own) || (all.auto_transcribe_all && everywhere);
        wanted.transcribe |= transcribe;
        wanted.detect_ads |= (s.detect_ads && own) || (all.auto_detect_ads_all && everywhere);
        wanted.auto_download |= transcribe && s.auto_download;
    }
    wanted
}

/// What the podcast and server-wide settings ask for on this episode or video.
pub async fn wanted(db: &DatabasePool, media: MediaRef, when: When) -> AppResult<Wanted> {
    let (id, subscribed, is_youtube) = match media {
        MediaRef::Episode(_) => ("m.episodeid", r#""Episodes" m JOIN "Podcasts" p ON p.feedid = m.feedid"#, "FALSE"),
        MediaRef::Video(_) => ("m.videoid", r#""YouTubeVideos" m JOIN "Podcasts" p ON p.podcastid = m.podcastid"#, "TRUE"),
    };
    let subscriptions = fetch_all!(
        db,
        format!(r#"SELECT p.userid AS userid, p.autotranscribe AS transcribe, p.autoaddetect AS ads,
                  p.autoqueuedonly AS queuedonly, p.autodownload AS download,
                  EXISTS (SELECT 1 FROM "EpisodeQueue" eq
                          WHERE eq.episodeid = {id} AND eq.userid = p.userid AND eq.is_youtube = {is_youtube}) AS queued
           FROM {subscribed} WHERE {id} = $1"#),
        [media.id()],
        |r| Subscription {
            user_id: r.int("userid")? as i32,
            transcribe: r.flag("transcribe")?,
            detect_ads: r.flag("ads")?,
            queued_only: r.flag("queuedonly")?,
            auto_download: r.flag("download")?,
            queued: r.flag("queued")?,
        }
    );
    Ok(decide(&subscriptions, &ai_settings::auto_defaults(db).await, when))
}

/// (episode, user) pairs being downloaded because they were queued.
fn queued_downloads() -> &'static Mutex<HashSet<(i32, i32)>> {
    static S: OnceLock<Mutex<HashSet<(i32, i32)>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Whether this download was started for a queued episode (and forget it).
pub fn take_queued_download(episode_id: i32, user_id: i32) -> bool {
    queued_downloads().lock().map(|mut set| set.remove(&(episode_id, user_id))).unwrap_or(false)
}

/// Hook run when episodes enter a user's queue. Returns at once; what the settings ask for runs
/// in the background. `auto_downloading`: those a server download is being started for anyway.
pub fn episodes_queued(spawner: &TaskSpawner, queued: Vec<MediaRef>, user_id: i32, auto_downloading: Vec<i32>) {
    if queued.is_empty() || spawner.is_demo() {
        return;
    }
    let spawner = spawner.clone();
    tokio::spawn(async move {
        if let Err(e) = process_queued(&spawner, &queued, user_id, &auto_downloading).await {
            warn!("Automatic processing of queued episodes failed: {}", e);
        }
    });
}

async fn process_queued(spawner: &TaskSpawner, queued: &[MediaRef], user_id: i32, auto_downloading: &[i32]) -> AppResult<()> {
    let db = spawner.db_pool();
    if !ai_client::transcription_active(db).await {
        return Ok(());
    }
    let ads_active = ai_client::ad_detection_active(db).await;
    let (mut transcribe, mut detect) = (Vec::new(), Vec::new());
    for &media in queued {
        let wanted = wanted(db, media, When::QueuedBy(user_id)).await?;
        if !wanted.transcribe {
            continue;
        }
        let ads = wanted.detect_ads && ads_active;
        if transcription::has_complete_transcript(db, media).await {
            // One still being made is scanned when it finishes.
            if ads && !ad_detection::has_ad_segments(db, media).await {
                detect.push(media);
            }
        } else if media.episode_id().is_some_and(|id| auto_downloading.contains(&id)) {
            // Transcribed once downloaded, from that copy.
        } else if ads && download_first(spawner, media, user_id).await? {
            debug!("Downloading queued {} before finding its ads", media);
        } else {
            transcribe.push(media);
        }
    }
    if !transcribe.is_empty() {
        spawner.spawn_bulk_transcribe(transcribe, user_id, false).await?;
    }
    for media in detect {
        let job = || ad_detection::detect_episode_ads(db, media, false, None, |_, _| {});
        if let Err(e) = ai_client::retry_if_interrupted(job).await {
            warn!("Ad detection failed for queued {}: {}", media, e);
        }
    }
    Ok(())
}

/// Ads move between copies of an episode, so they are looked for in a server download the user
/// will play. False when there is nothing to download, or downloads are off. Every copy of a video
/// is the same, so its own is as good.
async fn download_first(spawner: &TaskSpawner, media: MediaRef, user_id: i32) -> AppResult<bool> {
    let MediaRef::Episode(episode_id) = media else { return Ok(false) };
    let db = spawner.db_pool();
    if !db.download_status().await? || db.check_downloaded(user_id, episode_id, false).await? {
        return Ok(false);
    }
    let url = fetch_optional!(
        db,
        r#"SELECT episodeurl AS url FROM "Episodes" WHERE episodeid = $1"#,
        [episode_id],
        |r| r.str("url")?
    );
    if !url.is_some_and(|u| u.starts_with("http")) {
        return Ok(false);
    }
    let first = queued_downloads().lock().map(|mut set| set.insert((episode_id, user_id))).unwrap_or(false);
    if first {
        if let Err(e) = spawner.spawn_download_podcast_episode(episode_id, user_id).await {
            take_queued_download(episode_id, user_id);
            return Err(e);
        }
    }
    Ok(true)
}

/// A download started by [`episodes_queued`] finished: transcribe that copy in its turn. Ads are
/// looked for when the transcript is done.
pub async fn after_queued_download(spawner: &TaskSpawner, episode_id: i32, user_id: i32) {
    if let Some(force) = transcription::plan_after_download(spawner.db_pool(), MediaRef::Episode(episode_id)).await {
        if let Err(e) = spawner.spawn_bulk_transcribe(vec![MediaRef::Episode(episode_id)], user_id, force).await {
            warn!("Could not queue the transcription of episode {}: {}", episode_id, e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::ai_settings::AutoDefaults;

    fn subscription(user_id: i32, on: bool, queued_only: bool, queued: bool) -> Subscription {
        Subscription { user_id, transcribe: on, detect_ads: on, queued_only, auto_download: false, queued }
    }

    fn server(on: bool, queued_only: bool) -> AutoDefaults {
        AutoDefaults { auto_transcribe_all: on, auto_detect_ads_all: on, auto_queued_only: queued_only, ..Default::default() }
    }

    fn transcribes(subs: &[Subscription], all: AutoDefaults, when: When) -> bool {
        let w = decide(subs, &all, when);
        assert_eq!(w.transcribe, w.detect_ads);
        w.transcribe
    }

    #[test]
    fn settings_for_new_and_queued_episodes() {
        let off = || server(false, false);
        let every_new = [subscription(1, true, false, false)];
        assert!(transcribes(&every_new, off(), When::Arrived));
        assert!(!transcribes(&every_new, off(), When::QueuedBy(1)), "queueing an old episode changes nothing");
        assert!(transcribes(&every_new, off(), When::Now));

        let queued_only = [subscription(1, true, true, false)];
        assert!(!transcribes(&queued_only, off(), When::Arrived));
        assert!(!transcribes(&queued_only, off(), When::Now));
        assert!(transcribes(&queued_only, off(), When::QueuedBy(1)));
        assert!(transcribes(&[subscription(1, true, true, true)], off(), When::Now));

        // Another user's queue counts for their own settings only.
        let two = [subscription(1, true, true, false), subscription(2, false, false, true)];
        assert!(!transcribes(&two, off(), When::QueuedBy(2)));
        assert!(!transcribes(&two, off(), When::Now));
    }

    #[test]
    fn a_podcast_can_take_every_new_episode_when_the_server_takes_queued_ones() {
        let all = || server(true, true);
        let plain = [subscription(1, false, false, false)];
        assert!(!transcribes(&plain, all(), When::Arrived));
        assert!(transcribes(&plain, all(), When::QueuedBy(1)));
        assert!(transcribes(&[subscription(1, true, false, false)], all(), When::Arrived));
        assert!(transcribes(&plain, server(true, false), When::Arrived));
        assert!(!transcribes(&[], server(true, false), When::Arrived), "nobody subscribes");
    }

    #[test]
    fn auto_download_counts_only_for_podcasts_that_transcribe() {
        let mut s = subscription(1, false, false, false);
        s.auto_download = true;
        let subs = [s, subscription(2, true, false, false)];
        assert!(!decide(&subs, &server(false, false), When::Arrived).auto_download);
        assert!(decide(&subs, &server(true, false), When::Arrived).auto_download);
    }
}
