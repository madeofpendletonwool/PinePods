//! What goes on while the app runs, whichever page is open: fetching the episodes to
//! keep on this computer, and telling about new episodes and finished downloads.

use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::*;
use pinepods_core::api::{Episode, EpisodeKey};

use crate::i18n::{t, tn};
use crate::runtime;
use crate::session::Session;
use crate::settings::Settings;
use crate::ui::shell::Route;

/// The first look waits for the app to settle.
const FIRST: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(15 * 60);
/// Episodes named in a notification.
const NAMED: usize = 3;

const NEW_EPISODES: &str = "new-episodes";
const DOWNLOADED: &str = "downloaded";

/// Runs for as long as someone is signed in.
pub struct Background {
    _rounds: Task<()>,
    _downloads: Option<Subscription>,
}

impl Global for Background {}

pub fn start(cx: &mut App) {
    let _rounds = cx.spawn(async move |cx| {
        // Nothing is new on the first round: it only learns where things stand.
        let mut seen: Option<HashSet<EpisodeKey>> = None;
        let mut wait = FIRST;
        loop {
            cx.background_executor().timer(wait).await;
            wait = EVERY;
            round(&mut seen, cx).await;
        }
    });
    let _downloads = crate::downloads::get(cx).map(|downloads| {
        let mut done: HashSet<EpisodeKey> = keys(downloads.read(cx).snapshot());
        cx.observe(&downloads, move |downloads, cx| {
            let snapshot = downloads.read(cx).snapshot().clone();
            let fresh: Vec<Episode> = snapshot
                .done
                .iter()
                .filter(|e| !done.contains(&e.key()))
                .map(|e| e.episode.clone())
                .collect();
            done = keys(&snapshot);
            if cx.global::<Settings>().notify_downloads {
                for episode in fresh {
                    cx.show_system_notification(SystemNotification {
                        tag: format!("{DOWNLOADED}-{}", episode.episode_id).into(),
                        title: t(cx, "desktop.downloaded"),
                        body: episode.episode_title.into(),
                        actions: Vec::new(),
                    });
                }
            }
        })
    });
    cx.set_global(Background {
        _rounds,
        _downloads,
    });
}

pub fn stop(cx: &mut App) {
    if cx.has_global::<Background>() {
        cx.remove_global::<Background>();
    }
}

fn keys(snapshot: &pinepods_core::downloads::Snapshot) -> HashSet<EpisodeKey> {
    snapshot.done.iter().map(|e| e.key()).collect()
}

async fn round(seen: &mut Option<HashSet<EpisodeKey>>, cx: &mut AsyncApp) {
    let Some((api, downloads, notify)) = cx.update(|cx| {
        if crate::offline::is_offline(cx) {
            return None;
        }
        let session = cx.try_global::<Session>()?;
        Some((
            session.api(),
            session.services.downloads.clone(),
            cx.global::<Settings>().notify_new_episodes,
        ))
    }) else {
        return;
    };
    let request = runtime::spawn(async move {
        downloads.sync_newest(api.as_ref()).await;
        if notify {
            api.get_recent_episodes().await.ok()
        } else {
            None
        }
    });
    let Ok(Some(recent)) = request.await else {
        // Turned off, or out of reach: start afresh later rather than tell old news.
        if !notify {
            *seen = None;
        }
        return;
    };
    let fresh = fresh(seen, &recent);
    if !fresh.is_empty() {
        cx.update(|cx| {
            cx.show_system_notification(SystemNotification {
                tag: NEW_EPISODES.into(),
                title: tn(cx, "desktop.new_episodes", fresh.len() as i64),
                body: body(&fresh, cx).into(),
                actions: Vec::new(),
            })
        });
    }
}

/// The recent episodes not seen before; everything counts as seen the first time.
fn fresh(seen: &mut Option<HashSet<EpisodeKey>>, recent: &[Episode]) -> Vec<Episode> {
    let Some(before) = seen else {
        *seen = Some(recent.iter().map(Episode::key).collect());
        return Vec::new();
    };
    recent
        .iter()
        .filter(|e| before.insert(e.key()) && !e.completed)
        .cloned()
        .collect()
}

fn body(episodes: &[Episode], cx: &App) -> String {
    let mut lines: Vec<String> = episodes
        .iter()
        .take(NAMED)
        .map(|e| match &e.podcast_name {
            Some(podcast) if !podcast.is_empty() => format!("{podcast}: {}", e.episode_title),
            _ => e.episode_title.clone(),
        })
        .collect();
    if episodes.len() > NAMED {
        let more = (episodes.len() - NAMED) as i64;
        lines.push(tn(cx, "desktop.and_more", more).to_string());
    }
    lines.join("\n")
}

/// Clicking a notification opens what it's about.
pub fn listen(cx: &mut App) {
    cx.on_system_notification_response(|response, cx| {
        let route = if response.tag.starts_with(DOWNLOADED) {
            Route::Downloads
        } else {
            Route::Feed
        };
        super::open(route, cx);
    });
}

#[cfg(test)]
mod tests {
    use super::{Episode, fresh};

    #[test]
    fn tells_only_what_came_since() {
        let episode = |id, completed| Episode {
            episode_id: id,
            completed,
            ..Default::default()
        };
        let mut seen = None;
        assert!(fresh(&mut seen, &[episode(1, false), episode(2, false)]).is_empty());
        let news = fresh(
            &mut seen,
            &[episode(4, true), episode(3, false), episode(2, false)],
        );
        assert_eq!(news.iter().map(|e| e.episode_id).collect::<Vec<_>>(), [3]);
        assert!(fresh(&mut seen, &[episode(4, false), episode(3, false)]).is_empty());
    }
}
