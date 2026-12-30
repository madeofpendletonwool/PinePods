//! Playing through a plugin: what it's told about an episode, the links its players fetch from,
//! and the progress it reports.

use axum::http::Method;
use pinepods_api::services::cast::source;
use pinepods_api::services::plugins::{self, Scope};

use crate::harness::files::{data_dir, local_media_folder, mp3_bytes};
use crate::harness::http::TestResponse;
use crate::harness::*;

async fn ask(app: &TestApp, plugin: &TestPlugin, episode: i32, is_youtube: bool) -> TestResponse {
    app.post("/api/plugin/v1/playback").bearer(&plugin.token).json(&json!({ "episode_id": episode, "is_youtube": is_youtube })).send().await
}

/// The path of a new link to the episode.
async fn link(app: &TestApp, plugin: &TestPlugin, episode: i32) -> String {
    let r = ask(app, plugin, episode, false).await.ok_json();
    assert!(r["url"].is_null(), "{r}");
    r["path"].as_str().unwrap_or_else(|| panic!("no path in {r}")).to_string()
}

async fn refused(app: &TestApp, plugin: &TestPlugin, episode: i32, is_youtube: bool, status: u16, code: &str) -> Value {
    let r = ask(app, plugin, episode, is_youtube).await;
    r.assert_status(status);
    assert_eq!(r.json()["error"], code, "{}", r.text());
    r.json()
}

/// Every link that doesn't open gives this same answer.
async fn dead(app: &TestApp, path: &str) {
    for method in [Method::GET, Method::HEAD] {
        app.request(method, path).send().await.assert_status(404);
    }
    let body = app.get(path).send().await.json();
    assert_eq!(body, app.get("/api/plugin/v1/media/1-1.mp3").send().await.json());
}

/// A podcast of half-hour episodes with audio on the feed's server.
async fn show(app: &TestApp, user: &TestUser, n: u32) -> (i32, Vec<i32>) {
    let mut feed = Feed::new("Show");
    for i in 1..=n {
        let audio = app.fixtures().serve(&format!("audio-{i}.mp3"), Fixture::new("audio/mpeg", mp3_bytes()));
        feed = feed.episode(Episode::new(i).enclosure(&audio).duration(Some(1800)));
    }
    let pod = app.subscribe(user, &app.feed("show.xml", &feed), n as usize).await;
    let mut ids = Vec::new();
    for i in 1..=n {
        ids.push(app.episode_id(user, pod, &format!("Episode {i}")).await);
    }
    (pod, ids)
}

async fn scene() -> (TestApp, TestUser, TestPlugin, i32, Vec<i32>) {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let plugin = app.plugin(&user, &Scope::ALL).await;
    let (pod, eps) = show(&app, &user, 2).await;
    (app, user, plugin, pod, eps)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_public_episode_is_played_from_its_own_address() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let plugin = app.plugin(&user, &[Scope::Playback]).await;
    // An address literal, so nothing is looked up or fetched.
    let feed = Feed::new("Public").episode(Episode::new(1).enclosure("https://93.184.215.14/1.mp3"));
    let pod = app.subscribe(&user, &app.feed("public.xml", &feed), 1).await;
    exec(&app, &format!(r#"UPDATE "Podcasts" SET FeedURL = 'https://feeds.example/public.xml' WHERE PodcastID = {pod}"#)).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;
    let r = ask(&app, &plugin, ep, false).await.ok_json();
    assert_eq!(r["url"], "https://93.184.215.14/1.mp3", "{r}");
    assert!(r["path"].is_null() && r["expires_at"].is_null(), "{r}");
    assert_eq!((&r["content_type"], &r["title"], &r["podcast"]), (&json!("audio/mpeg"), &json!("Episode 1"), &json!("Public")));

    // A speaker without internet access gets it through the server.
    let via_server = |ep: i32| app.post("/api/plugin/v1/playback").bearer(&plugin.token).json(&json!({ "episode_id": ep, "via_server": true })).send();
    let r = via_server(ep).await.ok_json();
    assert!(r["url"].is_null() && r["expires_at"].is_i64(), "{r}");
    let path = r["path"].as_str().unwrap().to_string();
    let audio = app.fixtures().serve("one.mp3", Fixture::new("audio/mpeg", mp3_bytes()));
    exec(&app, &format!(r#"UPDATE "Episodes" SET EpisodeURL = '{audio}' WHERE EpisodeID = {ep}"#)).await;
    assert_eq!(app.get(&path).send().await.assert_ok().body, mp3_bytes());

    // A live stream only has its own address.
    exec(&app, &format!(r#"UPDATE "Episodes" SET EpisodeURL = 'https://93.184.215.14/live.m3u8' WHERE EpisodeID = {ep}"#)).await;
    assert_eq!(ask(&app, &plugin, ep, false).await.ok_json()["url"], "https://93.184.215.14/live.m3u8");
    let refusal = via_server(ep).await;
    refusal.assert_status(422);
    assert_eq!(refusal.json()["error"], "unplayable");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_private_feeds_login_and_addresses_stay_on_the_server() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let plugin = app.plugin(&user, &[Scope::Playback]).await;
    let audio = app.fixtures().serve("private.mp3", Fixture::new("audio/mpeg", mp3_bytes()).no_head());
    let feed_url = app.feed("private.xml", &Feed::new("Private").episode(Episode::new(1).enclosure(&audio)));
    let pod = app.subscribe(&user, &feed_url, 1).await;
    exec(&app, &format!(r#"UPDATE "Podcasts" SET Username = 'listener7', Password = 'hunter2', ArtworkURL = 'https://art.example/secret.jpg' WHERE PodcastID = {pod}"#)).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;

    let r = ask(&app, &plugin, ep, false).await;
    r.assert_ok();
    let path = r.json()["path"].as_str().unwrap().to_string();
    let media = app.get(&path).send().await;
    media.assert_ok();
    assert_eq!(media.body, mp3_bytes());
    let login = app.fixtures().hits("private.mp3").last().and_then(|r| r.headers.get("authorization").cloned());
    assert_eq!(login.as_deref(), Some(app::basic("listener7", "hunter2").as_str()), "the server logs in for the player");
    let told = format!("{} {:?}", r.text(), media.headers);
    for secret in ["hunter2", "listener7", "secret.jpg", audio.as_str(), feed_url.as_str(), &user.api_key, &plugin.token] {
        assert!(!told.contains(secret), "{secret} in {told}");
    }

    app.get(&path).header("Range", "bytes=5-99").send().await.assert_ok();
    let asked = app.fixtures().hits("private.mp3").last().and_then(|r| r.headers.get("range").cloned());
    assert_eq!(asked.as_deref(), Some("bytes=5-99"), "seeking fetches a part");
    let head = app.request(Method::HEAD, &path).send().await;
    head.assert_ok();
    assert!(head.body.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_is_played_from_the_server_in_parts() {
    let (app, user, plugin, _, eps) = scene().await;
    app.post("/api/data/download_podcast").key(&user).json(&json!({ "episode_id": eps[0], "user_id": user.id })).send().await.assert_ok();
    let file = eventually("episode downloaded", || async {
        text(&app, &format!(r#"SELECT DownloadedLocation FROM "DownloadedEpisodes" WHERE EpisodeID = {}"#, eps[0])).await
    })
    .await;
    let before = app.fixtures().hits("audio-1.mp3").len();
    let r = ask(&app, &plugin, eps[0], false).await;
    assert!(!r.text().contains(&file), "no file paths: {}", r.text());
    let path = r.ok_json()["path"].as_str().unwrap().to_string();
    let part = app.get(&path).header("Range", "bytes=10-19").send().await;
    part.assert_status(206);
    let whole = std::fs::read(&file).unwrap();
    assert_eq!(part.body, whole[10..20]);
    let head = app.request(Method::HEAD, &path).send().await;
    head.assert_ok();
    assert!(head.body.is_empty());
    let header = |name: &str| head.headers.get(name).map(|v| v.to_str().unwrap().to_string());
    assert_eq!(header("content-length"), Some(whole.len().to_string()));
    assert_eq!((header("content-type").as_deref(), header("accept-ranges").as_deref()), (Some("audio/mpeg"), Some("bytes")));
    assert_eq!(app.fixtures().hits("audio-1.mp3").len(), before, "not fetched again");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_file_is_played_without_naming_it() {
    let app = TestApp::new().await;
    let user = app.user("curator").await;
    let plugin = app.plugin(&user, &[Scope::Playback]).await;
    let name = format!("plugin-{}", app.tag);
    let file = local_media_folder(&name).join("one.mp3");
    std::fs::write(&file, mp3_bytes()).unwrap();
    let added = app.post("/api/data/add_local_podcast")
        .key(&user)
        .json(&json!({ "user_id": user.id, "directory_path": name, "podcast_name": "Folder" }))
        .send()
        .await
        .ok_json();
    let pod = added["data"]["podcastid"].as_i64().unwrap() as i32;
    let ep = app.episodes(&user, pod).await[0]["Episodeid"].as_i64().unwrap() as i32;
    let r = ask(&app, &plugin, ep, false).await;
    assert!(!r.text().contains("one.mp3") && !r.text().contains("local://"), "{}", r.text());
    let media = app.get(r.ok_json()["path"].as_str().unwrap()).send().await;
    media.assert_ok();
    assert_eq!(media.body, mp3_bytes());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_youtube_video_has_to_be_downloaded() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let plugin = app.plugin(&user, &[Scope::Playback]).await;
    let channel = app.youtube_channel("plugin").video(1, 2);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let video = int(&app, &format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE PodcastID = {pod}"#)).await.unwrap() as i32;
    refused(&app, &plugin, video, true, 409, "not_downloaded").await;

    let folder = data_dir().join("downloads/youtube");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(format!("{}.mp3", channel.video_id(1))), mp3_bytes()).unwrap();
    let r = ask(&app, &plugin, video, true).await.ok_json();
    let media = app.get(r["path"].as_str().unwrap()).send().await;
    media.assert_ok();
    assert_eq!(media.body, mp3_bytes());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_cannot_be_played_is_refused_with_a_code() {
    let (app, _user, plugin, _, eps) = scene().await;
    let other = app.user("other").await;
    let theirs = app.subscribe(&other, &app.feed("theirs.xml", &Feed::with_episodes("Theirs", 1)), 1).await;
    let foreign = app.episode_id(&other, theirs, "Episode 1").await;
    let a = refused(&app, &plugin, foreign, false, 404, "not_found").await;
    let b = refused(&app, &plugin, 987_654_321, false, 404, "not_found").await;
    assert_eq!(a, b, "someone else's episode looks like none");
    refused(&app, &plugin, -1, false, 404, "not_found").await;
    refused(&app, &plugin, eps[0], true, 404, "not_found").await;
    exec(&app, &format!(r#"UPDATE "Episodes" SET EpisodeURL = '' WHERE EpisodeID = {}"#, eps[0])).await;
    refused(&app, &plugin, eps[0], false, 422, "unplayable").await;
    // The parts of a stream can't go through one link.
    exec(&app, &format!(r#"UPDATE "Episodes" SET EpisodeURL = 'http://127.0.0.1:9/live.m3u8' WHERE EpisodeID = {}"#, eps[1])).await;
    refused(&app, &plugin, eps[1], false, 422, "unplayable").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn each_route_wants_its_own_scope_and_no_api_key() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let (_, eps) = show(&app, &user, 1).await;
    let player = app.plugin(&user, &[Scope::Playback]).await;
    let reporter = app.plugin(&user, &[Scope::Progress, Scope::Queue, Scope::Devices]).await;
    let playback = json!({ "episode_id": eps[0] });
    let progress = json!({ "updates": [{ "episode_id": eps[0], "position": 10 }] });
    for (path, body, right, wrong) in [
        ("/api/plugin/v1/playback", &playback, &player, &reporter),
        ("/api/plugin/v1/progress", &progress, &reporter, &player),
    ] {
        app.post(path).bearer(&right.token).json(body).send().await.assert_ok();
        app.post(path).bearer(&wrong.token).json(body).send().await.assert_status(403);
        app.post(path).json(body).send().await.assert_status(401);
        app.post(path).key(&user).json(body).send().await.assert_status(401);
        app.post(path).bearer(&user.api_key).json(body).send().await.assert_status(401);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_opens_its_own_episode_and_nothing_else() {
    let (app, _user, plugin, _, eps) = scene().await;
    app.fixtures().serve("audio-2.mp3", Fixture::new("audio/mpeg", vec![2u8; 500]));
    let (first, second) = (link(&app, &plugin, eps[0]).await, link(&app, &plugin, eps[1]).await);
    assert_eq!(app.get(&first).send().await.body, mp3_bytes());
    assert_eq!(app.get(&second).send().await.body, vec![2u8; 500]);

    let (path, key) = first.split_once("?token=").unwrap();
    let (other_path, _) = second.split_once('?').unwrap();
    assert_eq!(key.len(), 64);
    dead(&app, &format!("{other_path}?token={key}")).await;
    dead(&app, path).await;
    dead(&app, &format!("{path}?token={}", "0".repeat(64))).await;
    dead(&app, &format!("{path}?token={}", plugin.token)).await;
    // Nor does it open anything else, and a plugin's token doesn't open a link.
    app.get(path).bearer(&plugin.token).send().await.assert_status(404);
    app.get("/api/plugin/v1/me").bearer(key).send().await.assert_status(401);
    app.get("/api/data/verify_key").api_key(key).send().await.assert_status(401);

    let name = path.rsplit('/').next().unwrap().trim_end_matches(".mp3").replace('-', ":");
    let stored: String = app.state.redis_client.get(&format!("plugin_link:{name}")).await.unwrap().expect("the link");
    assert!(!stored.contains(key), "only a hash is kept");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_says_when_it_ends_and_then_does() {
    let (app, _user, plugin, _, eps) = scene().await;
    let r = ask(&app, &plugin, eps[0], false).await.ok_json();
    let left = r["expires_at"].as_i64().unwrap() - chrono::Utc::now().timestamp();
    assert!((12 * 3600 - 60..=12 * 3600).contains(&left), "{left}");
    let path = r["path"].as_str().unwrap();
    app.get(path).send().await.assert_ok();
    let name = path.rsplit('/').next().unwrap().split('.').next().unwrap().replace('-', ":");
    assert!(app.state.redis_client.expire(&format!("plugin_link:{name}"), 1).await.unwrap());
    tokio::time::sleep(std::time::Duration::from_millis(1300)).await;
    dead(&app, path).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn links_die_with_the_plugin_the_switch_and_the_subscription() {
    let (app, user, plugin, pod, eps) = scene().await;
    let kept = app.plugin(&user, &[Scope::Playback]).await;
    let (path, other) = (link(&app, &plugin, eps[0]).await, link(&app, &kept, eps[0]).await);
    app.get(&path).send().await.assert_ok();

    assert!(plugins::revoke(&app.state, plugin.id, None).await.unwrap());
    app.get(&path).send().await.assert_status(404);
    app.get(&other).send().await.assert_ok();

    plugins::set_enabled(&app.state, false).await.unwrap();
    app.get(&other).send().await.assert_status(404);
    plugins::set_enabled(&app.state, true).await.unwrap();
    app.get(&other).send().await.assert_ok();

    app.post("/api/data/remove_podcast_id").key(&user).json(&json!({ "podcast_id": pod, "user_id": user.id })).send().await.assert_ok();
    dead(&app, &other).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn links_die_with_the_user() {
    let (app, user, plugin, _, eps) = scene().await;
    // Someone else still has the episode, so only the user is missing.
    let other = app.user("other").await;
    app.subscribe(&other, &app.fixtures().url("show.xml"), 2).await;
    let path = link(&app, &plugin, eps[0]).await;
    app.get(&path).send().await.assert_ok();
    app.db().delete_user(user.id).await.unwrap();
    dead(&app, &path).await;
    ask(&app, &plugin, eps[0], false).await.assert_status(401);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_has_only_so_many_links() {
    let (app, user, plugin, _, eps) = scene().await;
    let neighbour = app.plugin(&user, &[Scope::Playback]).await;
    let theirs = link(&app, &neighbour, eps[0]).await;
    let first = link(&app, &plugin, eps[0]).await;
    let second = link(&app, &plugin, eps[0]).await;
    for _ in 0..48 {
        link(&app, &plugin, eps[0]).await;
    }
    app.get(&first).send().await.assert_ok();
    let newest = link(&app, &plugin, eps[0]).await;
    dead(&app, &first).await;
    for path in [&second, &newest, &theirs] {
        app.get(path).send().await.assert_ok();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn it_starts_and_skips_as_casting_does() {
    let (app, user, plugin, pod, eps) = scene().await;
    let ep = eps[0];
    let post = async |path: &str, body: Value| app.post(&format!("/api/data/{path}")).key(&user).json(&body).send().await.assert_ok().status;
    post("podcast/set_playback_speed", json!({ "podcast_id": pod, "playback_speed": 1.5, "user_id": user.id })).await;
    post("adjust_skip_times", json!({ "podcast_id": pod, "start_skip": 20, "end_skip": 60, "user_id": user.id })).await;
    post("adjust_silence_trim", json!({ "podcast_id": pod, "user_id": user.id, "enabled": true, "threshold": 2 })).await;
    for (kind, start, end) in [("silence", 100, 130), ("ad", 300, 360)] {
        exec(
            &app,
            &format!(r#"INSERT INTO "EpisodeSkipSegments" (EpisodeID, Kind, StartTime, EndTime, Source) VALUES ({ep}, '{kind}', {start}, {end}, 'ffmpeg')"#),
        )
        .await;
    }
    exec(
        &app,
        &format!(
            r#"INSERT INTO "EpisodeTranscripts" (EpisodeID, Source, Status, AudioDuration, CreatedAt) VALUES ({ep}, 'generated', 'complete', 1795.5, '2026-01-01 00:00:00')"#
        ),
    )
    .await;

    let r = ask(&app, &plugin, ep, false).await.ok_json();
    assert_eq!((&r["duration"], &r["resume"], &r["start_skip"], &r["end_skip"], &r["speed"]), (&json!(1800.0), &json!(20.0), &json!(20.0), &json!(60.0), &json!(1.5)), "{r}");
    assert_eq!(r["skips"], json!([{ "start": 100.0, "end": 130.0, "ad": false }, { "start": 300.0, "end": 360.0, "ad": true }]));
    assert_eq!(r["ads_from_length"], 1795.5, "the ads were timed on another copy");

    app.post("/api/data/progress").key(&user).json(&json!({ "updates": [{ "episode_id": ep, "position": 700 }] })).send().await.assert_ok();
    let r = ask(&app, &plugin, ep, false).await.ok_json();
    let item = source::resolve(&app.state, user.id, ep, false, false).await.unwrap().unwrap();
    assert_eq!((r["resume"].as_f64(), item.resume), (Some(700.0), 700.0));
    assert_eq!((r["skips"].clone(), r["ads_from_length"].as_f64()), (serde_json::to_value(&item.skips).unwrap(), item.ads_from_length));
    assert_eq!((r["speed"].as_f64(), r["end_skip"].as_f64()), (Some(item.speed), Some(item.end_skip)));
}

async fn report(app: &TestApp, plugin: &TestPlugin, body: Value) -> TestResponse {
    app.post("/api/plugin/v1/progress").bearer(&plugin.token).json(&body).send().await
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_reaches_the_users_apps() {
    let (app, user, plugin, pod, eps) = scene().await;
    let other = app.user("other").await;
    app.subscribe(&other, &app.fixtures().url("show.xml"), 2).await;
    let r = report(&app, &plugin, json!({ "user_id": other.id, "client": "music_assistant", "updates": [{ "episode_id": eps[0], "user_id": other.id, "position": 600.4, "listened": 45 }] })).await.ok_json();
    let one = &r["results"][0];
    assert_eq!((&one["found"], &one["applied"], &one["position"]), (&json!(true), &json!(true), &json!(600)), "{r}");
    let listed = app.episodes(&user, pod).await.into_iter().find(|e| e["Episodeid"] == eps[0]).unwrap();
    assert_eq!(listed["Listenduration"], 600);
    assert_eq!(ask(&app, &plugin, eps[0], false).await.ok_json()["resume"], 600.0);
    let count = async |sql: String| int(&app, &sql).await;
    assert_eq!(count(format!(r#"SELECT COUNT(*) FROM "UserEpisodeHistory" WHERE UserID = {}"#, other.id)).await, Some(0), "only its own user");
    assert_eq!(count(format!(r#"SELECT ListenedSeconds FROM "UserEpisodeHistory" WHERE UserID = {} AND EpisodeID = {}"#, user.id, eps[0])).await, Some(45));
    let client = text(&app, &format!(r#"SELECT MAX(Client) FROM "ListeningLog" WHERE UserID = {}"#, user.id)).await;
    assert_eq!(client.as_deref(), Some("music_assistant"));

    // Older news from the plugin doesn't undo what an app did since.
    app.post("/api/data/progress").key(&user).json(&json!({ "updates": [{ "episode_id": eps[0], "position": 900 }] })).send().await.assert_ok();
    let late = report(&app, &plugin, json!({ "sent_at": 10_000_000, "updates": [{ "episode_id": eps[0], "position": 650, "at": 6_400_000 }] })).await.ok_json();
    assert_eq!((&late["results"][0]["applied"], &late["results"][0]["position"]), (&json!(false), &json!(900)), "{late}");

    let done = report(&app, &plugin, json!({ "updates": [{ "episode_id": eps[0], "position": 1800, "finished": true }] })).await.ok_json();
    assert_eq!(done["results"][0]["completed"], true, "{done}");
    let listed = app.episodes(&user, pod).await.into_iter().find(|e| e["Episodeid"] == eps[0]).unwrap();
    assert_eq!(listed["Completed"], true, "{listed}");
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_is_only_for_the_users_episodes_and_bounded() {
    let (app, _user, plugin, _, eps) = scene().await;
    let other = app.user("other").await;
    let theirs = app.subscribe(&other, &app.feed("theirs.xml", &Feed::with_episodes("Theirs", 1)), 1).await;
    let foreign = app.episode_id(&other, theirs, "Episode 1").await;
    let update = |ep: i32| json!({ "episode_id": ep, "position": 10 });
    let a = report(&app, &plugin, json!({ "updates": [update(foreign)] })).await;
    let b = report(&app, &plugin, json!({ "updates": [update(987_654_321)] })).await;
    a.assert_status(404);
    assert_eq!((a.status, a.json()), (b.status, b.json()));
    let mixed = report(&app, &plugin, json!({ "updates": [update(foreign), update(eps[0])] })).await.ok_json();
    let found: Vec<_> = mixed["results"].as_array().unwrap().iter().map(|r| r["found"].clone()).collect();
    assert_eq!(found, [json!(false), json!(true)]);
    report(&app, &plugin, json!({ "updates": [] })).await.assert_status(400);
    report(&app, &plugin, json!({ "updates": vec![update(eps[0]); 101] })).await.assert_status(400);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_downloaded_video_is_only_sound_without_a_screen() {
    let app = TestApp::new().await;
    let user = app.user("viewer").await;
    let plugin = app.plugin(&user, &[Scope::Playback]).await;
    let bytes = crate::audio_only::video_bytes(&app.tag, "aac");
    let video = app.fixtures().serve("ep.mp4", Fixture::new("video/mp4", bytes.clone()));
    let pod = app.subscribe(&user, &app.feed("video.xml", &Feed::new("Video").episode(Episode::new(1).enclosure(&video).video())), 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;
    let file = data_dir().join(format!("plugin-{}.mp4", app.tag));
    std::fs::write(&file, &bytes).unwrap();
    exec(
        &app,
        &format!(
            r#"INSERT INTO "DownloadedEpisodes" (UserID, EpisodeID, DownloadedDate, DownloadedSize, DownloadedLocation) VALUES ({}, {ep}, '2026-01-01 10:00:00', 10, '{}')"#,
            user.id,
            file.display()
        ),
    )
    .await;
    for (screen, kind) in [(true, "video/mp4"), (false, "audio/mp4")] {
        let r = app.post("/api/plugin/v1/playback").bearer(&plugin.token).json(&json!({ "episode_id": ep, "video": screen })).send().await.ok_json();
        assert_eq!(r["content_type"], kind, "{r}");
        let media = app.get(r["path"].as_str().unwrap()).send().await;
        media.assert_ok();
        assert_eq!(media.headers["content-type"], kind);
        assert_eq!(media.body == bytes, screen, "{} of {} bytes", media.body.len(), bytes.len());
    }
}

async fn queue(app: &TestApp, user: &TestUser, eps: &[i32]) {
    for ep in eps {
        app.post("/api/data/queue_pod").key(user).json(&json!({ "episode_id": ep, "user_id": user.id, "is_youtube": false })).send().await.assert_ok();
    }
}

async fn queued(app: &TestApp, user: &TestUser) -> Vec<i32> {
    let mut queue = app.db().get_queued_episodes(user.id).await.unwrap();
    queue.sort_by_key(|e| e.queueposition);
    queue.iter().map(|e| e.episodeid).collect()
}

async fn plays(app: &TestApp, user: &TestUser) -> i64 {
    int(app, &format!(r#"SELECT PodcastsPlayed FROM "UserStats" WHERE UserID = {}"#, user.id)).await.unwrap_or(0)
}

/// Report the start of an episode, with more fields in `extra`.
async fn start(app: &TestApp, plugin: &TestPlugin, ep: i32, extra: Value) -> TestResponse {
    let mut update = json!({ "episode_id": ep, "position": 0, "started": true });
    update.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    report(app, plugin, json!({ "updates": [update] })).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_does_to_the_queue_and_the_count_what_casting_does() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let plugin = app.plugin(&user, &Scope::ALL).await;
    let (pod, eps) = show(&app, &user, 3).await;
    queue(&app, &user, &eps[..2]).await;
    // Asking what to play, again and again, does nothing.
    for _ in 0..3 {
        link(&app, &plugin, eps[2]).await;
    }
    assert_eq!((queued(&app, &user).await, plays(&app, &user).await), (vec![eps[0], eps[1]], 0));

    start(&app, &plugin, eps[1], json!({})).await.assert_ok();
    assert_eq!((queued(&app, &user).await, plays(&app, &user).await), (vec![eps[1], eps[0]], 1));
    start(&app, &plugin, eps[2], json!({})).await.assert_ok();
    assert_eq!((queued(&app, &user).await, plays(&app, &user).await), (vec![eps[2], eps[1], eps[0]], 2), "one that wasn't queued");

    // The same start again, after a lost answer or a new connection.
    for _ in 0..2 {
        start(&app, &plugin, eps[2], json!({ "position": 30 })).await.assert_ok();
    }
    assert_eq!((queued(&app, &user).await, plays(&app, &user).await), (vec![eps[2], eps[1], eps[0]], 2));

    // What came next leaves the queue as it is, and still counts.
    start(&app, &plugin, eps[0], json!({ "from_next": true })).await.assert_ok();
    assert_eq!((queued(&app, &user).await, plays(&app, &user).await), (vec![eps[2], eps[1], eps[0]], 3));

    // A podcast that plays on by itself doesn't need the queue.
    exec(&app, &format!(r#"UPDATE "Podcasts" SET AutoPlayNext = TRUE WHERE PodcastID = {pod}"#)).await;
    start(&app, &plugin, eps[1], json!({})).await.assert_ok();
    assert_eq!(queued(&app, &user).await, vec![eps[2], eps[1], eps[0]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_from_a_playlist_leaves_the_queue_alone() {
    let (app, user, plugin, _, eps) = scene().await;
    let other = app.user("other").await;
    queue(&app, &user, &eps[..1]).await;
    let mut lists = Vec::new();
    for u in [&user, &other] {
        exec(&app, &format!(r#"INSERT INTO "Playlists" (UserID, Name) VALUES ({}, 'Mine')"#, u.id)).await;
        lists.push(int(&app, &format!(r#"SELECT MAX(PlaylistID) FROM "Playlists" WHERE UserID = {}"#, u.id)).await.unwrap());
    }
    // A deleted one, someone else's and the user's own all look the same.
    let mut answers = Vec::new();
    for (i, list) in [987_654_321, lists[1], lists[0]].into_iter().enumerate() {
        let updates = json!({ "sent_at": 1000, "updates": [
            { "episode_id": eps[1], "position": 30 + i, "started": true, "playlist_id": list },
            { "episode_id": eps[0], "position": 60 + i }
        ] });
        let mut answer = report(&app, &plugin, updates).await.ok_json();
        for (result, position) in answer["results"].as_array_mut().unwrap().iter_mut().zip([30 + i, 60 + i]) {
            assert_eq!((&result["found"], &result["position"]), (&json!(true), &json!(position)), "{result}");
            (result["position"], result["updated_at"]) = (json!(0), json!(0));
        }
        answers.push(answer);
        assert_eq!((queued(&app, &user).await, plays(&app, &user).await), (vec![eps[0]], 1));
    }
    assert!(answers.windows(2).all(|a| a[0] == a[1]), "{answers:?}");
    start(&app, &plugin, 987_654_321, json!({})).await.assert_status(404);
}

#[tokio::test(flavor = "multi_thread")]
async fn starts_kept_while_offline_are_counted_but_come_too_late_for_the_queue() {
    let (app, user, plugin, _, eps) = scene().await;
    queue(&app, &user, &eps[..1]).await;
    let old = json!({ "sent_at": 90_000_000, "updates": [{ "episode_id": eps[1], "position": 0, "at": 80_000_000, "started": true }] });
    report(&app, &plugin, old).await.assert_ok();
    assert_eq!((queued(&app, &user).await, plays(&app, &user).await), (vec![eps[0]], 1));
    // Started and finished in one request: it isn't left in the queue.
    let short = json!({ "updates": [{ "episode_id": eps[1], "position": 1800, "started": true, "finished": true }] });
    report(&app, &plugin, short).await.assert_ok();
    assert_eq!(queued(&app, &user).await, vec![eps[0]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_is_dead_once_the_plugin_is_someone_elses() {
    let (app, user, plugin, _, eps) = scene().await;
    let other = app.user("other").await;
    let path = link(&app, &plugin, eps[0]).await;
    app.get(&path).send().await.assert_ok();
    // As after restoring a backup in which this id was another user's plugin.
    let give = async |to: i32| exec(&app, &format!(r#"UPDATE "Plugins" SET UserID = {to} WHERE PluginID = {}"#, plugin.id)).await;
    give(other.id).await;
    assert!(plugins::is_active(&app.state, plugin.id).await.unwrap());
    dead(&app, &path).await;
    give(user.id).await;
    app.get(&path).send().await.assert_ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn revoking_a_plugin_cuts_off_what_is_being_sent() {
    let (app, _user, plugin, _, eps) = scene().await;
    // More than fits in the buffers on the way.
    let size = 48 << 20;
    app.fixtures().serve("audio-1.mp3", Fixture::new("audio/mpeg", vec![7u8; size]));
    let port = app.listen().await;
    let path = link(&app, &plugin, eps[0]).await;
    let mut response = reqwest::get(format!("http://127.0.0.1:{port}{path}")).await.unwrap();
    assert_eq!(response.status(), 200);
    let mut got = response.chunk().await.unwrap().expect("the first part").len();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(plugins::revoke(&app.state, plugin.id, None).await.unwrap());
    let end = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            match response.chunk().await {
                Ok(Some(part)) => got += part.len(),
                other => break other,
            }
        }
    })
    .await
    .expect("the stream ends");
    assert!(end.is_err() && got < size, "{got} of {size} bytes, then {end:?}");
}

/// The server's own way of stopping, with a speaker that's paused and so doesn't read, one that's
/// at the end of its episode, and a socket.
#[tokio::test(flavor = "multi_thread")]
async fn stopping_the_server_does_not_wait_for_plugins() {
    let app = TestApp::new().await;
    let user = app.user("owner").await;
    let plugin = app.plugin(&user, &[Scope::Playback, Scope::Devices]).await;
    let pod = app.subscribe(&user, &app.feed("stop.xml", &Feed::with_episodes("Stop", 2)), 2).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = pinepods_api::server::serve(listener, app.router.clone(), pinepods_api::server::shutdown(app.state.clone(), async move { drop(stopped.await) }));
    let server = tokio::spawn(server);

    let mut playing = Vec::new();
    for (n, size) in [(1, 48 << 20), (2, 3 << 20)] {
        let audio = app.fixtures().serve(&format!("stop-{n}.mp3"), Fixture::new("audio/mpeg", vec![7u8; size]));
        let ep = app.episode_id(&user, pod, &format!("Episode {n}")).await;
        exec(&app, &format!(r#"UPDATE "Episodes" SET EpisodeURL = '{audio}' WHERE EpisodeID = {ep}"#)).await;
        let path = ask(&app, &plugin, ep, false).await.ok_json()["path"].as_str().unwrap().to_string();
        let mut response = reqwest::get(format!("http://127.0.0.1:{port}{path}")).await.unwrap();
        assert_eq!(response.status(), 200);
        response.chunk().await.unwrap().expect("the first part");
        playing.push(response);
    }
    let mut socket = crate::plugin_devices::Plugin::connect(port, &plugin.token).await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    stop.send(()).unwrap();
    assert_eq!(socket.closed().await, 1001);
    tokio::time::timeout(std::time::Duration::from_secs(8), server).await.expect("the server stops").unwrap().unwrap();
    drop(playing);
}
