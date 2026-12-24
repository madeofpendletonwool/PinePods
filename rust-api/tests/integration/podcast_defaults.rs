//! Default options for new podcasts: each one applies to podcasts subscribed to from then on;
//! existing podcasts change only when asked to, and nothing already published is downloaded.

use pinepods_api::handlers::refresh::refresh_due_podcasts;

use crate::harness::files::mp3_bytes;
use crate::harness::*;

/// (API name, column in Podcasts)
const OPTIONS: [(&str, &str); 5] = [
    ("auto_download", "AutoDownload"),
    ("auto_queue", "AutoQueue"),
    ("notifications", "NotificationsEnabled"),
    ("auto_play_next", "AutoPlayNext"),
    ("trim_silence", "TrimSilence"),
];

async fn defaults(app: &TestApp, user: &TestUser) -> Value {
    app.get(&format!("/api/data/new_podcast_defaults/{}", user.id)).key(user).send().await.ok_json()
}

async fn set_default(app: &TestApp, user: &TestUser, option: &str, enabled: bool) {
    let body = app
        .put("/api/data/new_podcast_defaults")
        .key(user)
        .json(&json!({ "user_id": user.id, "option": option, "enabled": enabled }))
        .send()
        .await
        .ok_json();
    assert_eq!(body[option], enabled, "{body}");
}

async fn apply(app: &TestApp, user: &TestUser, option: &str, enabled: bool) -> i64 {
    app.post("/api/data/apply_option_to_podcasts")
        .key(user)
        .json(&json!({ "user_id": user.id, "option": option, "enabled": enabled }))
        .send()
        .await
        .ok_json()["updated"]
        .as_i64()
        .unwrap()
}

async fn has(app: &TestApp, pod: i32, column: &str) -> bool {
    int(app, &format!(r#"SELECT CASE WHEN {column} THEN 1 ELSE 0 END FROM "Podcasts" WHERE PodcastID = {pod}"#)).await == Some(1)
}

async fn downloads(app: &TestApp, user: &TestUser) -> i64 {
    int(app, &format!(r#"SELECT COUNT(*) FROM "DownloadedEpisodes" WHERE UserID = {}"#, user.id)).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn each_default_applies_to_new_subscriptions_only() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let earlier = app.subscribe(&user, &app.feed("earlier.xml", &Feed::with_episodes("Earlier", 1)), 1).await;
    assert!(defaults(&app, &user).await.as_object().unwrap().values().all(|v| v == false), "all off");

    for (i, (option, _)) in OPTIONS.iter().enumerate() {
        set_default(&app, &user, option, true).await;
        let pod = app.subscribe(&user, &app.feed(&format!("{i}.xml"), &Feed::with_episodes("New", 1)), 1).await;
        for (other, column) in OPTIONS {
            assert_eq!(has(&app, pod, column).await, other == *option, "{option}: {column}");
        }
        set_default(&app, &user, option, false).await;
    }
    for (_, column) in OPTIONS {
        assert!(!has(&app, earlier, column).await, "{column} of a podcast the user already had");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_download_by_default_fetches_only_episodes_that_arrive_later() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    set_default(&app, &user, "auto_download", true).await;
    let audio = |n: u32| {
        let url = app.fixtures().serve(&format!("audio/{n}.mp3"), Fixture::new("audio/mpeg", mp3_bytes()));
        Episode::new(n).enclosure(&url)
    };
    let feed = Feed::new(&format!("Show {}", app.tag)).episode(audio(1)).episode(audio(2));
    let pod = app.subscribe(&user, &app.feed("show.xml", &feed), 2).await;
    app.feed("show.xml", &feed.episode(audio(3)));
    set_next_refresh(&app, pod, "2000-01-01 00:00:00").await;
    assert_eq!(refresh_due_podcasts(&app.state).await.unwrap(), 1);

    eventually("the new episode downloaded", || async { (downloads(&app, &user).await == 1).then_some(()) }).await;
    assert!(app.fixtures().hits("audio/1.mp3").is_empty() && app.fixtures().hits("audio/2.mp3").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_first_import_done_by_the_refresh_is_not_new_episodes() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let audio = |n: u32| {
        let url = app.fixtures().serve(&format!("audio/{n}.mp3"), Fixture::new("audio/mpeg", mp3_bytes()));
        Episode::new(n).enclosure(&url)
    };
    let feed = Feed::new(&format!("Cut Short {}", app.tag)).episode(audio(1)).episode(audio(2));
    let url = app.feed("show.xml", &feed);
    // The subscription is there, its import never ran.
    exec(&app, &format!(
        r#"INSERT INTO "Podcasts" (PodcastName, FeedURL, UserID, AutoDownload, AutoQueue) VALUES ('P', '{url}', {}, TRUE, TRUE)"#,
        user.id
    ))
    .await;
    let pod = int(&app, r#"SELECT MAX(PodcastID) FROM "Podcasts""#).await.unwrap() as i32;
    app.db().link_feed(pod).await.unwrap();
    app.refresh().await;
    assert_eq!(app.episodes(&user, pod).await.len(), 2);

    // The next episode is the first new one.
    app.feed("show.xml", &feed.episode(audio(3)));
    app.refresh().await;
    eventually("the new episode downloaded", || async { (downloads(&app, &user).await == 1).then_some(()) }).await;
    assert!(app.fixtures().hits("audio/1.mp3").is_empty() && app.fixtures().hits("audio/2.mp3").is_empty());
    assert_eq!(int(&app, &format!(r#"SELECT COUNT(*) FROM "EpisodeQueue" WHERE UserID = {}"#, user.id)).await, Some(1));
}

#[tokio::test(flavor = "multi_thread")]
async fn existing_podcasts_change_only_when_asked_and_download_nothing_old() {
    let app = TestApp::new().await;
    let (user, other) = (app.user("listener").await, app.user("other").await);
    let url = app.feed("a.xml", &Feed::with_episodes("A", 2));
    let a = app.subscribe(&user, &url, 2).await;
    let b = app.subscribe(&user, &app.feed("b.xml", &Feed::with_episodes("B", 2)), 2).await;
    let theirs = app.subscribe(&other, &url, 2).await;
    let local = app.subscribe(&user, &app.feed("c.xml", &Feed::with_episodes("C", 1)), 1).await;
    exec(&app, &format!(r#"UPDATE "Podcasts" SET FeedURL = 'local://c/1' WHERE PodcastID = {local}"#)).await;

    set_default(&app, &user, "auto_download", true).await;
    assert!(!has(&app, a, "AutoDownload").await, "changing the default leaves existing podcasts alone");
    assert_eq!(apply(&app, &user, "auto_download", true).await, 2);
    assert!(has(&app, a, "AutoDownload").await && has(&app, b, "AutoDownload").await);
    assert!(!has(&app, theirs, "AutoDownload").await && !has(&app, local, "AutoDownload").await);
    assert_eq!(apply(&app, &user, "auto_download", true).await, 0, "nothing left to change");

    app.refresh().await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let tasks = app.get(&format!("/api/tasks/user/{}", user.id)).key(&user).send().await.ok_json();
    assert!(!tasks.to_string().contains("download_episode"), "{tasks}");

    assert_eq!(apply(&app, &user, "auto_download", false).await, 2);
    assert!(!has(&app, a, "AutoDownload").await);
}

#[tokio::test(flavor = "multi_thread")]
async fn defaults_are_private() {
    let app = TestApp::new().await;
    let (user, snoop) = (app.user("owner").await, app.user("snoop").await);
    app.get(&format!("/api/data/new_podcast_defaults/{}", user.id)).key(&snoop).send().await.assert_status(403);
    let body = json!({ "user_id": user.id, "option": "auto_download", "enabled": true });
    app.put("/api/data/new_podcast_defaults").key(&snoop).json(&body).send().await.assert_status(403);
    app.post("/api/data/apply_option_to_podcasts").key(&snoop).json(&body).send().await.assert_status(403);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_migrations_run_again_without_changing_anything() {
    let app = TestApp::new().await;
    if app.backend() == Backend::Sqlite {
        return;
    }
    let user = app.user("listener").await;
    set_default(&app, &user, "notifications", true).await;
    app.db().set_keep_latest_downloads_user(user.id, 4).await.unwrap();
    rerun_migrations(&app, &["132", "133"]).await;
    assert_eq!(defaults(&app, &user).await["notifications"], true);
    assert_eq!(app.db().get_keep_latest_downloads(user.id, None).await.unwrap(), (4, false));
}

#[tokio::test(flavor = "multi_thread")]
async fn podcasts_added_at_the_same_time_all_arrive() {
    let app = TestApp::new().await;
    let user = app.user("busy").await;
    set_default(&app, &user, "auto_queue", true).await;
    let urls: Vec<String> = (0..12).map(|i| app.feed(&format!("same{i}.xml"), &Feed::with_episodes(&format!("Same {i}"), 1))).collect();
    let pods = futures::future::join_all(urls.iter().map(|url| app.subscribe(&user, url, 1))).await;
    for pod in pods {
        assert!(has(&app, pod, "AutoQueue").await);
    }
    assert_eq!(int(&app, &format!(r#"SELECT PodcastsAdded FROM "UserStats" WHERE UserID = {}"#, user.id)).await, Some(12));
}
