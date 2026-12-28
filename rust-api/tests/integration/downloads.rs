//! Server downloads: fetching an episode to disk, playing it back, sharing one copy between
//! users, deleting it, and the files written next to it.

use crate::harness::files::{assert_gone, mp3_bytes};
use crate::harness::*;

struct Show {
    app: TestApp,
    user: TestUser,
    pod: i32,
    episode: i32,
    audio_path: &'static str,
}

/// A user following a show whose one episode has real audio behind it.
async fn show() -> Show {
    let app = TestApp::new().await;
    let user = app.user("saver").await;
    let audio_path = "audio/ep1.mp3";
    let audio = app.fixtures().serve(audio_path, Fixture::new("audio/mpeg", mp3_bytes()));
    let feed = Feed::new(&format!("Download Show {}", app.tag)).episode(Episode::new(1).enclosure(&audio));
    let pod = app.subscribe(&user, &app.feed("show.xml", &feed), 1).await;
    let episode = app.episode_id(&user, pod, "Episode 1").await;
    Show { app, user, pod, episode, audio_path }
}

async fn start_download(app: &TestApp, user: &TestUser, episode: i32) {
    app.post("/api/data/download_podcast")
        .key(user)
        .json(&json!({ "episode_id": episode, "user_id": user.id }))
        .send()
        .await
        .assert_ok();
}

async fn location(app: &TestApp, user: &TestUser, episode: i32) -> Option<String> {
    text(app, &format!(
        r#"SELECT DownloadedLocation FROM "DownloadedEpisodes" WHERE UserID = {} AND EpisodeID = {episode}"#,
        user.id
    ))
    .await
}

async fn downloaded(app: &TestApp, user: &TestUser, episode: i32) -> std::path::PathBuf {
    start_download(app, user, episode).await;
    wait_for_download(app, user, episode).await
}

async fn wait_for_download(app: &TestApp, user: &TestUser, episode: i32) -> std::path::PathBuf {
    let path = eventually("episode downloaded", || async { location(app, user, episode).await }).await;
    std::path::PathBuf::from(path)
}

fn stream_uri(_user: &TestUser, episode: i32) -> String {
    format!("/api/data/stream/{episode}")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_is_saved_listed_and_playable() {
    let s = show().await;
    let path = downloaded(&s.app, &s.user, s.episode).await;

    let on_disk = std::fs::read(&path).expect("downloaded file");
    let frames = mp3_bytes();
    assert!(on_disk.windows(frames.len()).any(|w| w == frames), "the file holds the episode's audio");
    assert!(path.starts_with(crate::harness::files::data_dir().join("downloads")), "{}", path.display());

    let list = s.app
        .get("/api/data/download_episode_list")
        .key(&s.user)
        .query("user_id", s.user.id)
        .send()
        .await
        .ok_json();
    let listed = list["downloaded_episodes"].as_array().unwrap();
    assert_eq!(listed.len(), 1, "{list}");
    assert_eq!(listed[0]["episodeid"], s.episode, "{list}");

    let played = s.app
        .get(&stream_uri(&s.user, s.episode))
        .query("api_key", &s.user.api_key)
        .query("user_id", s.user.id)
        .send()
        .await;
    played.assert_ok();
    assert_eq!(played.body, on_disk);
}

#[tokio::test(flavor = "multi_thread")]
async fn players_can_seek_in_a_download() {
    let s = show().await;
    let path = downloaded(&s.app, &s.user, s.episode).await;
    let on_disk = std::fs::read(&path).unwrap();

    let part = s.app
        .get(&stream_uri(&s.user, s.episode))
        .query("api_key", &s.user.api_key)
        .query("user_id", s.user.id)
        .header("Range", "bytes=10-19")
        .send()
        .await;
    part.assert_status(206);
    assert_eq!(part.body, on_disk[10..20]);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_owner_can_play_a_download() {
    let s = show().await;
    downloaded(&s.app, &s.user, s.episode).await;
    let other = s.app.user("other").await;

    let resp = s.app
        .get(&stream_uri(&s.user, s.episode))
        .query("api_key", &other.api_key)
        .query("user_id", s.user.id)
        .send()
        .await;
    resp.assert_status(403);
}

async fn play(app: &TestApp, user: &TestUser, episode: i32, range: Option<&str>) -> http::TestResponse {
    let mut request = app.get(&stream_uri(user, episode)).query("api_key", &user.api_key).query("user_id", user.id);
    if let Some(range) = range {
        request = request.header("range", range);
    }
    request.send().await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_whose_file_is_gone_plays_from_its_host() {
    let s = show().await;
    let path = downloaded(&s.app, &s.user, s.episode).await;
    std::fs::remove_file(&path).unwrap();
    let fetched = s.app.fixtures().hits(s.audio_path).len();

    let whole = play(&s.app, &s.user, s.episode, None).await;
    whole.assert_ok();
    assert_eq!(whole.body, mp3_bytes());
    assert!(whole.headers["content-type"].to_str().unwrap().starts_with("audio/"));
    assert!(s.app.fixtures().hits(s.audio_path).len() > fetched);
    assert!(location(&s.app, &s.user, s.episode).await.is_some(), "the download stays: its folder may only be unmounted");

    s.app.fixtures().serve(s.audio_path, Fixture::new("text/html", "<html>moved</html>"));
    let gone = play(&s.app, &s.user, s.episode, None).await;
    assert!(gone.status.is_server_error() || gone.status.is_client_error(), "{}", gone.status);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_episode_that_is_not_downloaded_plays_from_its_host_for_its_user_only() {
    let s = show().await;
    let resp = play(&s.app, &s.user, s.episode, None).await;
    resp.assert_ok();
    assert_eq!(resp.body, mp3_bytes());

    let stranger = s.app.user("stranger").await;
    play(&s.app, &stranger, s.episode, None).await.assert_status(404);
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_again_does_not_fetch_the_episode_again() {
    let s = show().await;
    downloaded(&s.app, &s.user, s.episode).await;
    let fetched = s.app.fixtures().hits(s.audio_path).len();

    let again = s.app
        .post("/api/data/download_podcast")
        .key(&s.user)
        .json(&json!({ "episode_id": s.episode, "user_id": s.user.id }))
        .send()
        .await
        .ok_json();
    assert_eq!(again["detail"], "Content already downloaded.");
    assert_eq!(s.app.fixtures().hits(s.audio_path).len(), fetched);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_download_removes_the_file() {
    let s = show().await;
    let path = downloaded(&s.app, &s.user, s.episode).await;

    s.app.post("/api/data/delete_episode")
        .key(&s.user)
        .json(&json!({ "episode_id": s.episode, "user_id": s.user.id }))
        .send()
        .await
        .assert_ok();

    assert_gone(&path);
    assert_eq!(location(&s.app, &s.user, s.episode).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn bulk_deleting_downloads_removes_the_files() {
    let s = show().await;
    let path = downloaded(&s.app, &s.user, s.episode).await;

    let body = s.app
        .post("/api/data/bulk_delete_downloaded_episodes")
        .key(&s.user)
        .json(&json!({ "episode_ids": [s.episode], "user_id": s.user.id }))
        .send()
        .await
        .ok_json();
    assert_eq!(body["processed_count"], 1, "{body}");
    assert_gone(&path);
}

#[tokio::test(flavor = "multi_thread")]
async fn unsubscribing_removes_downloaded_files() {
    let s = show().await;
    let path = downloaded(&s.app, &s.user, s.episode).await;

    s.app.post("/api/data/remove_podcast_id")
        .key(&s.user)
        .json(&json!({ "podcast_id": s.pod, "user_id": s.user.id }))
        .send()
        .await
        .assert_ok();

    eventually("download removed", || async { (!path.exists()).then_some(()) }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_users_share_one_fetch_and_keep_their_own_copy_when_the_other_deletes() {
    let s = show().await;
    let first = downloaded(&s.app, &s.user, s.episode).await;

    let second_user = s.app.user("partner").await;
    let feed_url = s.app.fixtures().url("show.xml");
    s.app.subscribe(&second_user, &feed_url, 1).await;
    let second = downloaded(&s.app, &second_user, s.episode).await;

    assert_eq!(s.app.fixtures().hits(s.audio_path).len(), 1, "the second user reuses the first copy");
    assert_ne!(first, second, "each user has their own file");
    assert_eq!(std::fs::read(&first).unwrap(), std::fs::read(&second).unwrap());

    s.app.post("/api/data/delete_episode")
        .key(&s.user)
        .json(&json!({ "episode_id": s.episode, "user_id": s.user.id }))
        .send()
        .await
        .assert_ok();
    assert_gone(&first);
    let played = s.app
        .get(&stream_uri(&second_user, s.episode))
        .query("api_key", &second_user.api_key)
        .query("user_id", second_user.id)
        .send()
        .await;
    played.assert_ok();
}

/// A second hard link to a file means the audio is on disk once.
fn links(path: &std::path::Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).map(|m| m.nlink()).unwrap_or(0)
}

async fn delete(app: &TestApp, user: &TestUser, episode: i32) {
    app.post("/api/data/delete_episode")
        .key(user)
        .json(&json!({ "episode_id": episode, "user_id": user.id }))
        .send()
        .await
        .assert_ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn users_downloading_at_the_same_time_share_one_fetch_and_the_last_one_out_frees_it() {
    let app = TestApp::new().await;
    let audio = Fixture::new("audio/mpeg", mp3_bytes()).delay(std::time::Duration::from_millis(500));
    let url = app.fixtures().serve("audio/ep1.mp3", audio);
    let feed = app.feed("show.xml", &Feed::new(&format!("Busy Show {}", app.tag)).episode(Episode::new(1).enclosure(&url)));
    let mut users = Vec::new();
    for i in 0..5 {
        let user = app.user(&format!("user{i}")).await;
        app.subscribe(&user, &feed, 1).await;
        users.push(user);
    }
    let pod = app.podcasts(&users[0]).await[0]["podcastid"].as_i64().unwrap() as i32;
    let episode = app.episode_id(&users[0], pod, "Episode 1").await;

    // Everyone at once, one of them twice.
    futures::future::join_all(users.iter().chain(users.first()).map(|u| start_download(&app, u, episode))).await;
    let mut paths = Vec::new();
    for user in &users {
        paths.push(wait_for_download(&app, user, episode).await);
    }
    assert_eq!(app.fixtures().hits("audio/ep1.mp3").len(), 1, "fetched once for everyone");
    assert_eq!(links(&paths[0]), 5, "stored once");
    let rows = format!(r#"SELECT COUNT(*) FROM "DownloadedEpisodes" WHERE EpisodeID = {episode}"#);
    assert_eq!(int(&app, &rows).await, Some(5), "one row each");

    // Everyone but the last deletes at once.
    let keep = std::fs::File::open(&paths[4]).unwrap();
    futures::future::join_all(users[..4].iter().map(|u| delete(&app, u, episode))).await;
    for path in &paths[..4] {
        assert_gone(path);
    }
    assert_eq!(links(&paths[4]), 1);
    app.get(&stream_uri(&users[4], episode))
        .query("api_key", &users[4].api_key)
        .query("user_id", users[4].id)
        .send()
        .await
        .assert_ok();

    delete(&app, &users[4], episode).await;
    assert_gone(&paths[4]);
    use std::os::unix::fs::MetadataExt;
    assert_eq!(keep.metadata().unwrap().nlink(), 0, "nothing holds the audio on disk any more");
}

#[tokio::test(flavor = "multi_thread")]
async fn unsubscribing_or_deleting_an_account_leaves_other_users_downloads() {
    let s = show().await;
    let feed_url = s.app.fixtures().url("show.xml");
    let (leaver, stayer) = (s.app.user("leaver").await, s.app.user("stayer").await);
    for user in [&leaver, &stayer] {
        s.app.subscribe(user, &feed_url, 1).await;
    }
    let first = downloaded(&s.app, &s.user, s.episode).await;
    let second = downloaded(&s.app, &leaver, s.episode).await;
    let third = downloaded(&s.app, &stayer, s.episode).await;
    assert_eq!(links(&third), 3);

    s.app.db().remove_podcast_id(s.pod, s.user.id, pinepods_api::services::sync::SyncOrigin::Unlogged).await.unwrap();
    s.app.db().delete_user(leaver.id).await.unwrap();
    assert_gone(&first);
    assert_gone(&second);
    assert_eq!(links(&third), 1);
    assert_eq!(location(&s.app, &stayer, s.episode).await.as_deref(), third.to_str());
}

#[tokio::test(flavor = "multi_thread")]
async fn each_automatic_cleanup_leaves_other_users_and_local_files_alone() {
    for rule in ["age", "finished", "keep latest"] {
        let app = TestApp::new().await;
        let mut feed = Feed::new(&format!("Shared {}", app.tag));
        for n in 1..=2 {
            let url = app.fixtures().serve(&format!("audio/{n}.mp3"), Fixture::new("audio/mpeg", mp3_bytes()));
            feed = feed.episode(Episode::new(n).enclosure(&url));
        }
        let url = app.feed("show.xml", &feed);
        let (cleaner, keeper) = (app.user("cleaner").await, app.user("keeper").await);
        let pod = app.subscribe(&cleaner, &url, 2).await;
        app.subscribe(&keeper, &url, 2).await;
        let (old, new) = (app.episode_id(&cleaner, pod, "Episode 1").await, app.episode_id(&cleaner, pod, "Episode 2").await);
        let mine = downloaded(&app, &cleaner, old).await;
        let theirs = downloaded(&app, &keeper, old).await;
        downloaded(&app, &cleaner, new).await;
        assert_eq!(links(&theirs), 2, "{rule}");
        let (u, setting) = (cleaner.id, match rule {
            "age" => "AutoDownloadDeleteDays = 3",
            "finished" => "AutoDeleteOnComplete = TRUE",
            _ => "KeepLatestDownloads = 1",
        });
        exec(&app, &format!(r#"UPDATE "Users" SET {setting} WHERE UserID = {u}"#)).await;
        exec(&app, &format!(r#"UPDATE "DownloadedEpisodes" SET AutoDownloaded = TRUE WHERE UserID = {u}"#)).await;
        exec(&app, &format!(r#"UPDATE "DownloadedEpisodes" SET DownloadedDate = '2026-01-01 00:00:00' WHERE EpisodeID = {old}"#)).await;
        if rule == "finished" {
            app.db().mark_episode_completed(old, u, false, pinepods_api::services::sync::SyncOrigin::Unlogged).await.unwrap();
            exec(&app, &format!(r#"UPDATE "UserEpisodeState" SET CompletedAt = '2026-01-02 00:00:00' WHERE EpisodeID = {old}"#)).await;
        }
        let run = || async {
            app.db().auto_delete_old_downloads().await.unwrap();
            app.db().auto_delete_finished_downloads().await.unwrap();
            app.db().prune_auto_downloads(None).await.unwrap();
        };

        // The same podcast as a local one: its files stay.
        exec(&app, &format!(r#"UPDATE "Podcasts" SET FeedURL = 'local://x/1' WHERE PodcastID = {pod}"#)).await;
        run().await;
        assert!(mine.exists(), "{rule}: local file");

        exec(&app, &format!(r#"UPDATE "Podcasts" SET FeedURL = '{url}' WHERE PodcastID = {pod}"#)).await;
        run().await;
        assert_gone(&mine);
        assert_eq!(links(&theirs), 1, "{rule}");
        assert!(location(&app, &keeper, old).await.is_some(), "{rule}");
        assert!(location(&app, &cleaner, new).await.is_some(), "{rule}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn downloading_again_never_writes_into_someone_elses_copy() {
    let s = show().await;
    let mine = downloaded(&s.app, &s.user, s.episode).await;
    // Someone else's file linked to the same audio, unknown to the database.
    let theirs = mine.with_file_name("theirs.mp3");
    std::fs::hard_link(&mine, &theirs).unwrap();
    let before = std::fs::read(&theirs).unwrap();
    exec(&s.app, &format!(r#"DELETE FROM "DownloadedEpisodes" WHERE UserID = {}"#, s.user.id)).await;
    let mut other_ad = mp3_bytes();
    other_ad.extend(mp3_bytes());
    s.app.fixtures().serve(s.audio_path, Fixture::new("audio/mpeg", other_ad));

    assert_eq!(downloaded(&s.app, &s.user, s.episode).await, mine);
    assert_ne!(std::fs::read(&mine).unwrap(), before);
    assert_eq!(std::fs::read(&theirs).unwrap(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_another_download_points_at_stays() {
    let s = show().await;
    let other = s.app.user("other").await;
    s.app.subscribe(&other, &s.app.fixtures().url("show.xml"), 1).await;
    let path = downloaded(&s.app, &s.user, s.episode).await;
    exec(&s.app, &format!(
        r#"INSERT INTO "DownloadedEpisodes" (UserID, EpisodeID, DownloadedSize, DownloadedLocation) VALUES ({}, {}, 1, '{}')"#,
        other.id, s.episode, path.display()
    ))
    .await;
    delete(&s.app, &s.user, s.episode).await;
    assert!(path.exists());
    delete(&s.app, &other, s.episode).await;
    assert_gone(&path);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_private_feeds_download_is_only_shared_with_the_same_credentials() {
    let app = TestApp::new().await;
    let audio = app.fixtures().serve("audio/ep1.mp3", Fixture::new("audio/mpeg", mp3_bytes()));
    let url = app.feed("private.xml", &Feed::new(&format!("Private {}", app.tag)).episode(Episode::new(1).enclosure(&audio)));
    let mut subscriptions = Vec::new();
    for (name, password) in [("alice", Some("secret")), ("bob", Some("secret")), ("carol", Some("other")), ("dave", None)] {
        let user = app.user(name).await;
        let credentials = password.map_or("NULL, NULL".to_string(), |p| format!("'member', '{p}'"));
        exec(&app, &format!(
            r#"INSERT INTO "Podcasts" (PodcastName, FeedURL, UserID, Username, Password) VALUES ('Private', '{url}', {}, {credentials})"#,
            user.id
        ))
        .await;
        let pod = int(&app, r#"SELECT MAX(PodcastID) FROM "Podcasts""#).await.unwrap() as i32;
        app.db().link_feed(pod).await.unwrap();
        subscriptions.push((user, pod));
    }
    app.refresh().await;

    let mut episodes = Vec::new();
    for (user, pod) in &subscriptions {
        episodes.push(app.episode_id(user, *pod, "Episode 1").await);
    }
    assert_eq!(episodes[0], episodes[1]);
    for ((user, _), hits) in subscriptions.iter().zip([1, 1, 2, 3]) {
        let episode = episodes[subscriptions.iter().position(|(u, _)| u.id == user.id).unwrap()];
        downloaded(&app, user, episode).await;
        assert_eq!(app.fixtures().hits("audio/ep1.mp3").len(), hits, "{}", user.username);
    }
    // Knowing the episode's number isn't enough either.
    app.post("/api/data/download_podcast")
        .key(&subscriptions[3].0)
        .json(&json!({ "episode_id": episodes[0], "user_id": subscriptions[3].0.id }))
        .send()
        .await
        .assert_status(404);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_web_page_is_not_saved_as_an_episode() {
    let app = TestApp::new().await;
    let user = app.user("saver").await;
    let page = app.fixtures().serve("gone.mp3", Fixture::new("text/html", "<html>moved</html>"));
    let feed = Feed::new(&format!("Page Show {}", app.tag)).episode(Episode::new(1).enclosure(&page));
    let pod = app.subscribe(&user, &app.feed("show.xml", &feed), 1).await;
    let episode = app.episode_id(&user, pod, "Episode 1").await;

    start_download(&app, &user, episode).await;
    eventually("the page was fetched", || async { (!app.fixtures().hits("gone.mp3").is_empty()).then_some(()) }).await;
    eventually("the download task finished", || async {
        let tasks = app.get(&format!("/api/tasks/user/{}", user.id)).key(&user).send().await.ok_json();
        let finished = tasks.as_array().is_some_and(|all| {
            all.iter().any(|t| t["status"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("failed")))
        });
        finished.then_some(())
    })
    .await;
    assert_eq!(location(&app, &user, episode).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_admin_can_turn_server_downloads_off() {
    let s = show().await;
    let admin = s.app.admin().await.clone();
    s.app.post("/api/data/enable_disable_downloads").key(&admin).send().await.assert_ok();

    let resp = s.app
        .post("/api/data/download_podcast")
        .key(&s.user)
        .json(&json!({ "episode_id": s.episode, "user_id": s.user.id }))
        .send()
        .await;
    resp.assert_status(403);
    assert!(s.app.fixtures().hits(s.audio_path).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn download_all_fetches_every_episode() {
    let app = TestApp::new().await;
    let user = app.user("saver").await;
    let mut feed = Feed::new(&format!("Bulk Show {}", app.tag));
    for n in 1..=3 {
        let audio = app.fixtures().serve(&format!("audio/{n}.mp3"), Fixture::new("audio/mpeg", mp3_bytes()));
        feed = feed.episode(Episode::new(n).enclosure(&audio));
    }
    let pod = app.subscribe(&user, &app.feed("show.xml", &feed), 3).await;

    app.post("/api/data/download_all_podcast")
        .key(&user)
        .json(&json!({ "podcast_id": pod, "user_id": user.id }))
        .send()
        .await
        .assert_ok();

    let count = format!(r#"SELECT COUNT(*) FROM "DownloadedEpisodes" WHERE UserID = {}"#, user.id);
    eventually("all three downloaded", || async { (int(&app, &count).await == Some(3)).then_some(()) }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_download_fetches_new_episodes_on_refresh() {
    let s = show().await;
    s.app.post("/api/data/enable_auto_download")
        .key(&s.user)
        .json(&json!({ "podcast_id": s.pod, "auto_download": true, "user_id": s.user.id }))
        .send()
        .await
        .assert_ok();

    let audio = s.app.fixtures().serve("audio/ep2.mp3", Fixture::new("audio/mpeg", mp3_bytes()));
    let first = s.app.fixtures().url(s.audio_path);
    let feed = Feed::new(&format!("Download Show {}", s.app.tag))
        .episode(Episode::new(1).enclosure(&first))
        .episode(Episode::new(2).enclosure(&audio));
    s.app.feed("show.xml", &feed);
    s.app.refresh().await;

    let episode = s.app.episode_id(&s.user, s.pod, "Episode 2").await;
    wait_for_download(&s.app, &s.user, episode).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_are_tagged_for_other_players() {
    let s = show().await;
    let path = downloaded(&s.app, &s.user, s.episode).await;

    let tag = eventually("tags written", || {
        let path = path.clone();
        async move { id3::Tag::read_from_path(&path).ok() }
    })
    .await;
    use id3::TagLike;
    assert_eq!(tag.title(), Some("Episode 1"));
    assert_eq!(tag.album().map(str::to_string), Some(format!("Download Show {}", s.app.tag)));
}

#[tokio::test(flavor = "multi_thread")]
async fn cover_and_metadata_files_are_written_when_turned_on() {
    let app = TestApp::new().await;
    let admin = app.admin().await.clone();
    let user = app.user("saver").await;
    app.post("/api/data/download_metadata_settings")
        .key(&admin)
        .json(&json!({
            "folder_cover": true,
            "episode_cover": false,
            "metadata_sidecar": true,
            "metadata_format": "json",
            "metadata_subfolder": false,
        }))
        .send()
        .await
        .assert_ok();

    let audio = app.fixtures().serve("audio/ep1.mp3", Fixture::new("audio/mpeg", mp3_bytes()));
    let art = app.fixtures().serve("cover.jpg", Fixture::new("image/jpeg", vec![0xFF, 0xD8, 0xFF, 0xD9]));
    let mut feed = Feed::new(&format!("Sidecar Show {}", app.tag)).episode(Episode::new(1).enclosure(&audio));
    feed.image = art;
    let pod = app.subscribe(&user, &app.feed("show.xml", &feed), 1).await;
    let episode = app.episode_id(&user, pod, "Episode 1").await;

    let path = downloaded(&app, &user, episode).await;
    let folder = path.parent().unwrap().to_path_buf();
    let sidecar = path.with_extension("json");

    eventually("folder.jpg written", || {
        let cover = folder.join("folder.jpg");
        async move { cover.exists().then_some(()) }
    })
    .await;
    let metadata = eventually("metadata written", || {
        let sidecar = sidecar.clone();
        async move { std::fs::read_to_string(&sidecar).ok() }
    })
    .await;
    let metadata: Value = serde_json::from_str(&metadata).expect("json sidecar");
    assert_eq!(metadata["title"], "Episode 1", "{metadata}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_episode_file_endpoint_sends_the_episode() {
    let s = show().await;
    let resp = s.app.get(&format!("/api/episodes/{}/download", s.episode)).key(&s.user).send().await;
    resp.assert_ok();
    let frames = mp3_bytes();
    assert!(resp.body.windows(frames.len()).any(|w| w == frames), "response holds the audio");
    let disposition = resp.headers.get("content-disposition").and_then(|v| v.to_str().ok()).unwrap_or_default();
    assert!(disposition.contains("attachment"), "{disposition}");
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_page_across_podcasts_with_search_sort_and_filters() {
    let app = TestApp::new().await;
    let user = app.user("saver").await;
    let titles = ["We now have Kerr's Law", "Rust in production", "Law and order"];
    let mut feed = Feed::new(&format!("Paged Show {}", app.tag));
    for (i, title) in titles.iter().enumerate() {
        let n = i as u32 + 1;
        let audio = app.fixtures().serve(&format!("audio/{n}.mp3"), Fixture::new("audio/mpeg", mp3_bytes()));
        feed = feed.episode(Episode::new(n).title(title).enclosure(&audio));
    }
    let pod = app.subscribe(&user, &app.feed("show.xml", &feed), 3).await;
    app.post("/api/data/download_all_podcast")
        .key(&user)
        .json(&json!({ "podcast_id": pod, "user_id": user.id }))
        .send()
        .await
        .assert_ok();
    let count = format!(r#"SELECT COUNT(*) FROM "DownloadedEpisodes" WHERE UserID = {}"#, user.id);
    eventually("all three downloaded", || async { (int(&app, &count).await == Some(3)).then_some(()) }).await;

    let page = |params: &'static [(&'static str, &'static str)]| {
        let app = &app;
        let user = &user;
        async move {
            let mut req = app.get(&format!("/api/data/podcast_downloads_paged/{}/0", user.id)).key(user);
            for (k, v) in params {
                req = req.query(k, v);
            }
            let body = req.send().await.ok_json();
            let names: Vec<String> = body["episodes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["episodetitle"].as_str().unwrap().to_string())
                .collect();
            (names, body["total"].as_i64().unwrap())
        }
    };

    let (all, total) = page(&[]).await;
    assert_eq!(total, 3, "podcast 0 lists every podcast");
    assert_eq!(all[0], "Law and order", "newest first by default: {all:?}");

    let (hits, _) = page(&[("search", "law kerr")]).await;
    assert_eq!(hits, vec!["We now have Kerr's Law"], "every word must match");

    let (hits, total) = page(&[("search", "law")]).await;
    assert_eq!(total, 2, "{hits:?}");

    let (sorted, _) = page(&[("sort_by", "title"), ("sort_order", "asc")]).await;
    assert_eq!(sorted, vec!["Law and order", "Rust in production", "We now have Kerr's Law"]);

    let done = app.episode_id(&user, pod, "Rust in production").await;
    app.post("/api/data/mark_episode_completed")
        .key(&user)
        .json(&json!({ "episode_id": done, "user_id": user.id, "is_youtube": false }))
        .send()
        .await
        .assert_ok();
    let (unplayed, _) = page(&[("filter", "unplayed")]).await;
    assert_eq!(unplayed.len(), 2, "{unplayed:?}");
    assert!(!unplayed.iter().any(|t| t == "Rust in production"));
    let (completed, _) = page(&[("filter", "completed")]).await;
    assert_eq!(completed, vec!["Rust in production"]);

    let summary = app
        .get(&format!("/api/data/podcast_download_summary/{}", user.id))
        .key(&user)
        .query("search", "law")
        .query("filter", "unplayed")
        .send()
        .await
        .ok_json();
    let podcasts = summary["podcasts"].as_array().unwrap();
    assert_eq!(podcasts.len(), 1, "{summary}");
    assert_eq!(podcasts[0]["episode_count"], 2, "{summary}");
    assert!(podcasts[0]["total_size"].as_i64().is_some(), "{summary}");
}
