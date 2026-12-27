//! "Keep the latest N downloads": a user default and podcast overrides that limit automatic
//! downloads only, and never remove what the user is using or fetched themselves.

use crate::harness::files::{assert_gone, data_dir, mp3_bytes};
use crate::harness::*;

async fn keep_latest(app: &TestApp, user: &TestUser, podcast_id: Option<i32>) -> Value {
    app.post("/api/data/get_keep_latest_downloads")
        .key(user)
        .json(&json!({ "user_id": user.id, "podcast_id": podcast_id }))
        .send()
        .await
        .ok_json()
}

async fn set_default(app: &TestApp, user: &TestUser, count: i32) {
    app.post("/api/data/user/set_keep_latest_downloads")
        .key(user)
        .json(&json!({ "user_id": user.id, "count": count }))
        .send()
        .await
        .assert_ok();
}

async fn set_podcast(app: &TestApp, user: &TestUser, pod: i32, count: Option<i32>) {
    app.post("/api/data/podcast/set_keep_latest_downloads")
        .key(user)
        .json(&json!({ "user_id": user.id, "podcast_id": pod, "count": count }))
        .send()
        .await
        .assert_ok();
}

struct Library {
    app: TestApp,
    user: TestUser,
    pod: i32,
    /// Episode ids, oldest first.
    episodes: Vec<i32>,
}

async fn library(n: u32) -> Library {
    let app = TestApp::new().await;
    let user = app.user("saver").await;
    let pod = app.subscribe(&user, &app.feed("show.xml", &Feed::with_episodes("Show", n)), n as usize).await;
    let mut episodes = Vec::new();
    for i in 1..=n {
        episodes.push(app.episode_id(&user, pod, &format!("Episode {i}")).await);
    }
    Library { app, user, pod, episodes }
}

/// A finished download of `episode`, with a real file.
async fn add_download(app: &TestApp, user: &TestUser, episode: i32, auto: bool) -> std::path::PathBuf {
    let dir = data_dir().join("downloads").join(&app.tag);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{}_{episode}.mp3", user.id));
    std::fs::write(&path, b"audio").unwrap();
    exec(app, &format!(
        r#"INSERT INTO "DownloadedEpisodes" (UserID, EpisodeID, DownloadedDate, DownloadedSize, DownloadedLocation, AutoDownloaded)
           VALUES ({}, {episode}, '2026-01-01 10:00:00', 5, '{}', {})"#,
        user.id,
        path.display(),
        if auto { "TRUE" } else { "FALSE" },
    ))
    .await;
    path
}

/// The episodes (1-based numbers) still downloaded.
async fn kept(l: &Library, user: &TestUser) -> Vec<usize> {
    let mut kept = Vec::new();
    for (i, episode) in l.episodes.iter().enumerate() {
        let sql = format!(r#"SELECT COUNT(*) FROM "DownloadedEpisodes" WHERE UserID = {} AND EpisodeID = {episode}"#, user.id);
        if int(&l.app, &sql).await != Some(0) {
            kept.push(i + 1);
        }
    }
    kept
}

#[tokio::test(flavor = "multi_thread")]
async fn the_limit_has_a_default_and_podcast_overrides() {
    let l = library(1).await;
    let (app, user) = (&l.app, &l.user);
    assert_eq!(keep_latest(app, user, None).await, json!({ "count": 0, "customized": false }));

    set_default(app, user, 5).await;
    assert_eq!(keep_latest(app, user, None).await["count"], 5);
    assert_eq!(keep_latest(app, user, Some(l.pod)).await, json!({ "count": 5, "customized": false }));

    set_podcast(app, user, l.pod, Some(0)).await;
    assert_eq!(keep_latest(app, user, Some(l.pod)).await, json!({ "count": 0, "customized": true }), "a podcast can keep all");
    set_podcast(app, user, l.pod, None).await;
    assert_eq!(keep_latest(app, user, Some(l.pod)).await, json!({ "count": 5, "customized": false }));

    app.post("/api/data/user/set_keep_latest_downloads")
        .key(user)
        .json(&json!({ "user_id": user.id, "count": -1 }))
        .send()
        .await
        .assert_status(400);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_limit_is_private() {
    let l = library(1).await;
    let snoop = l.app.user("snoop").await;
    for (path, body) in [
        ("/api/data/get_keep_latest_downloads", json!({ "user_id": l.user.id })),
        ("/api/data/user/set_keep_latest_downloads", json!({ "user_id": l.user.id, "count": 1 })),
        ("/api/data/podcast/set_keep_latest_downloads", json!({ "user_id": l.user.id, "podcast_id": l.pod, "count": 1 })),
    ] {
        l.app.post(path).key(&snoop).json(&body).send().await.assert_status(403);
    }
    // Naming someone else's podcast as your own changes nothing.
    set_podcast(&l.app, &snoop, l.pod, Some(1)).await;
    assert_eq!(keep_latest(&l.app, &l.user, Some(l.pod)).await, json!({ "count": 0, "customized": false }));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_automatic_downloads_beyond_the_newest_are_removed() {
    let l = library(6).await;
    let other = l.app.user("other").await;
    l.app.subscribe(&other, &l.app.fixtures().url("show.xml"), 6).await;
    let mut paths = Vec::new();
    for (i, &episode) in l.episodes.iter().enumerate() {
        // Episode 1 was downloaded by hand.
        paths.push(add_download(&l.app, &l.user, episode, i != 0).await);
        add_download(&l.app, &other, episode, true).await;
    }

    assert_eq!(l.app.db().prune_auto_downloads(None).await.unwrap(), 0, "off by default");
    set_default(&l.app, &l.user, 2).await;
    assert_eq!(l.app.db().prune_auto_downloads(None).await.unwrap(), 3);
    assert_eq!(kept(&l, &l.user).await, vec![1, 5, 6]);
    assert_eq!(kept(&l, &other).await, vec![1, 2, 3, 4, 5, 6], "it's each user's own setting");
    for (i, path) in paths.iter().enumerate() {
        assert_eq!(path.exists(), [0, 4, 5].contains(&i), "{}", path.display());
    }
    assert_eq!(l.app.db().prune_auto_downloads(None).await.unwrap(), 0, "settled");

    // A podcast's own number wins over the default.
    set_podcast(&l.app, &l.user, l.pod, Some(1)).await;
    l.app.db().prune_auto_downloads(None).await.unwrap();
    assert_eq!(kept(&l, &l.user).await, vec![1, 6]);
}

#[tokio::test(flavor = "multi_thread")]
async fn episodes_in_use_stay() {
    let l = library(9).await;
    let u = l.user.id;
    for &episode in &l.episodes {
        add_download(&l.app, &l.user, episode, true).await;
    }
    let ep = |n: usize| l.episodes[n - 1];
    exec(&l.app, &format!(r#"INSERT INTO "SavedEpisodes" (UserID, EpisodeID) VALUES ({u}, {})"#, ep(1))).await;
    exec(&l.app, &format!(r#"INSERT INTO "EpisodeQueue" (UserID, EpisodeID, QueuePosition, is_youtube) VALUES ({u}, {}, 1, FALSE)"#, ep(2))).await;
    // Partly played long ago.
    exec(&l.app, &format!(r#"INSERT INTO "UserEpisodeHistory" (UserID, EpisodeID, ListenDate, ListenDuration) VALUES ({u}, {}, '2026-01-02 00:00:00', 300)"#, ep(3))).await;
    // Finished long ago: goes.
    exec(&l.app, &format!(r#"INSERT INTO "UserEpisodeHistory" (UserID, EpisodeID, ListenDate, ListenDuration) VALUES ({u}, {}, '2026-01-02 00:00:00', 300)"#, ep(4))).await;
    // Finished, but being played right now.
    exec(&l.app, &format!(r#"INSERT INTO "UserEpisodeHistory" (UserID, EpisodeID, ListenDate, ListenDuration) VALUES ({u}, {}, CURRENT_TIMESTAMP, 0)"#, ep(5))).await;
    for n in [4, 5] {
        l.app.db().mark_episode_completed(ep(n), u, false, pinepods_api::services::sync::SyncOrigin::Unlogged).await.unwrap();
    }
    exec(&l.app, &format!(r#"UPDATE "UserEpisodeHistory" SET ListenDate = '2026-01-02 00:00:00' WHERE EpisodeID = {}"#, ep(4))).await;
    // The same number in the queue as a video is not this episode.
    exec(&l.app, &format!(r#"INSERT INTO "EpisodeQueue" (UserID, EpisodeID, QueuePosition, is_youtube) VALUES ({u}, {}, 2, TRUE)"#, ep(6))).await;

    set_default(&l.app, &l.user, 1).await;
    l.app.db().prune_auto_downloads(None).await.unwrap();
    assert_eq!(kept(&l, &l.user).await, vec![1, 2, 3, 5, 9]);
}

#[tokio::test(flavor = "multi_thread")]
async fn local_podcasts_are_never_touched() {
    let l = library(3).await;
    let mut paths = Vec::new();
    for &episode in &l.episodes {
        paths.push(add_download(&l.app, &l.user, episode, true).await);
    }
    exec(&l.app, &format!(r#"UPDATE "Podcasts" SET FeedURL = 'local://mine/1' WHERE PodcastID = {}"#, l.pod)).await;
    set_default(&l.app, &l.user, 1).await;
    assert_eq!(l.app.db().prune_auto_downloads(None).await.unwrap(), 0);
    assert!(paths.iter().all(|p| p.exists()));

    // Even a wrongly labelled row can't take a file out of the local media folder.
    let media = crate::harness::files::local_media_folder(&l.app.tag).join("mine.mp3");
    std::fs::write(&media, b"mine").unwrap();
    exec(&l.app, &format!(r#"UPDATE "Podcasts" SET FeedURL = 'https://example.invalid/x.xml' WHERE PodcastID = {}"#, l.pod)).await;
    exec(&l.app, &format!(
        r#"UPDATE "DownloadedEpisodes" SET DownloadedLocation = '{}' WHERE EpisodeID = {}"#,
        media.display(),
        l.episodes[0],
    ))
    .await;
    l.app.db().prune_auto_downloads(None).await.unwrap();
    assert_eq!(kept(&l, &l.user).await, vec![3]);
    assert!(media.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_download_fetches_only_what_it_will_keep_and_makes_room() {
    let app = TestApp::new().await;
    let user = app.user("saver").await;
    let audio = |n: u32| {
        let path = format!("audio/{n}.mp3");
        let url = app.fixtures().serve(&path, Fixture::new("audio/mpeg", mp3_bytes()));
        Episode::new(n).enclosure(&url)
    };
    let title = format!("Daily News {}", app.tag);
    let mut feed = Feed::new(&title).episode(audio(1));
    let pod = app.subscribe(&user, &app.feed("show.xml", &feed), 1).await;
    set_default(&app, &user, 2).await;
    app.post("/api/data/enable_auto_download")
        .key(&user)
        .json(&json!({ "podcast_id": pod, "auto_download": true, "user_id": user.id }))
        .send()
        .await
        .assert_ok();
    // One the user wanted themselves, older than everything to come.
    let first = app.episode_id(&user, pod, "Episode 1").await;
    let download = |episode: i32| app
        .post("/api/data/download_podcast")
        .key(&user)
        .json(&json!({ "episode_id": episode, "user_id": user.id }))
        .send();
    download(first).await.assert_ok();

    // Five at once: only the newest two are worth fetching.
    for n in 2..=6 {
        feed = feed.episode(audio(n));
    }
    app.feed("show.xml", &feed);
    app.refresh().await;
    let downloaded = || async {
        let mut numbers = Vec::new();
        for n in 1..=8 {
            let sql = format!(
                r#"SELECT COUNT(*) FROM "DownloadedEpisodes" d JOIN "Episodes" e ON e.EpisodeID = d.EpisodeID
                   WHERE d.UserID = {} AND e.EpisodeTitle = 'Episode {n}'"#,
                user.id
            );
            if int(&app, &sql).await == Some(1) {
                numbers.push(n);
            }
        }
        numbers
    };
    let expect = |want: &'static [i32]| {
        let downloaded = &downloaded;
        async move { eventually(&format!("downloads {want:?}"), || async { (downloaded().await == want).then_some(()) }).await }
    };
    expect(&[1, 5, 6]).await;
    for n in 2..=4 {
        assert!(app.fixtures().hits(&format!("audio/{n}.mp3")).is_empty(), "episode {n} would have been removed at once");
    }

    // Asking for one auto-download fetched makes it the user's own.
    let fifth = app.episode_id(&user, pod, "Episode 5").await;
    download(fifth).await.assert_ok();
    let sixth = app.episode_id(&user, pod, "Episode 6").await;
    let path = text(&app, &format!(r#"SELECT DownloadedLocation FROM "DownloadedEpisodes" WHERE EpisodeID = {sixth}"#)).await.unwrap();

    // Newer episodes push the older automatic one out as soon as they're here.
    app.feed("show.xml", &feed.episode(audio(7)).episode(audio(8)));
    app.refresh().await;
    expect(&[1, 5, 7, 8]).await;
    eventually("the file is gone", || async { (!std::path::Path::new(&path).exists()).then_some(()) }).await;
    assert_gone(std::path::Path::new(&path));
}
