//! Listening notes: marks, highlights and notes on episodes, videos and podcasts.

use crate::harness::fixtures::Fixture;
use crate::harness::http::TestResponse;
use crate::harness::*;

async fn try_add(app: &TestApp, user: &TestUser, body: Value) -> TestResponse {
    app.post("/api/data/notes").key(user).json(&body).send().await
}

async fn add(app: &TestApp, user: &TestUser, body: Value) -> Value {
    try_add(app, user, body).await.ok_json()
}

async fn list(app: &TestApp, user: &TestUser, query: &[(&str, &str)]) -> Value {
    let mut req = app.get("/api/data/notes").key(user);
    for (k, v) in query {
        req = req.query(k, v);
    }
    req.send().await.ok_json()
}

fn texts(list: &Value) -> Vec<&str> {
    list["notes"].as_array().unwrap().iter().map(|n| n["text"].as_str().unwrap()).collect()
}

fn note_id(note: &Value) -> i64 {
    note["note_id"].as_i64().unwrap()
}

async fn unsubscribe(app: &TestApp, user: &TestUser, pod: i32) {
    app.post("/api/data/remove_podcast_id").key(user).json(&json!({ "podcast_id": pod, "user_id": user.id })).send().await.assert_ok();
}

/// Segments as SQL; the MariaDB helper drops double quotes, so the JSON is built there.
fn segments_sql(app: &TestApp) -> String {
    let lines = [(0.0, 60.0, "Intro words."), (60.0, 70.0, "The point."), (70.0, 90.0, "More on it."), (90.0, 200.0, "Outro.")];
    if app.backend() == Backend::MariaDb {
        let rows: Vec<String> = lines.iter().map(|(s, e, t)| format!("JSON_OBJECT('start', {s}, 'end', {e}, 'text', '{t}')")).collect();
        format!("JSON_ARRAY({})", rows.join(", "))
    } else {
        let rows: Vec<Value> = lines.iter().map(|(s, e, t)| json!({ "start": s, "end": e, "text": t })).collect();
        format!("'{}'", Value::from(rows))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn marks_highlights_and_notes_are_kept_edited_and_searched() {
    let app = TestApp::new().await;
    let user = app.user("noter").await;
    let url = app.feed("notes.xml", &Feed::with_episodes("Note Show", 2));
    let pod = app.subscribe(&user, &url, 2).await;
    let (ep1, ep2) = (app.episode_id(&user, pod, "Episode 1").await, app.episode_id(&user, pod, "Episode 2").await);

    let later = add(&app, &user, json!({ "episode_id": ep1, "start": 90.5, "text": "later", "created_at": 1_700_000_000 })).await;
    assert_eq!(later["created_at"], 1_700_000_000);
    assert_eq!((later["item"].as_str(), later["start"].as_f64(), later["end"].is_null()), (Some("episode"), Some(90.5), true));
    assert_eq!((later["podcast_name"].as_str(), later["episode_title"].as_str()), (Some("Note Show"), Some("Episode 1")));
    assert_eq!(later["available"], true);
    add(&app, &user, json!({ "episode_id": ep1, "start": 10, "end": 20, "text": "stretch", "created_at": 1_700_000_001 })).await;
    add(&app, &user, json!({ "episode_id": ep1, "text": "whole", "created_at": 1_700_000_002 })).await;
    add(&app, &user, json!({ "episode_id": ep2, "start": 5, "text": "50% off" })).await;
    let on_podcast = add(&app, &user, json!({ "podcast_id": pod, "text": "about the show", "created_at": 1_600_000_000 })).await;
    assert_eq!((on_podcast["item"].as_str(), on_podcast["episode_id"].is_null()), (Some("podcast"), true));

    // The item with the newest note first; within one, whole-episode notes and then by time.
    let all = list(&app, &user, &[]).await;
    assert_eq!(texts(&all), ["50% off", "whole", "stretch", "later", "about the show"]);
    assert_eq!(all["total"], 5);
    let page = list(&app, &user, &[("limit", "2"), ("offset", "1")]).await;
    assert_eq!((texts(&page), page["total"].as_i64()), (vec!["whole", "stretch"], Some(5)));
    assert_eq!(texts(&list(&app, &user, &[("episode_id", &ep1.to_string())]).await), ["whole", "stretch", "later"]);
    assert_eq!(texts(&list(&app, &user, &[("podcast_id", &pod.to_string()), ("podcasts_only", "true")]).await), ["about the show"]);
    assert_eq!(texts(&list(&app, &user, &[("search", "STRETCH")]).await), ["stretch"]);
    assert_eq!(texts(&list(&app, &user, &[("search", "episode 2")]).await), ["50% off"]);
    assert_eq!(texts(&list(&app, &user, &[("search", "50%")]).await), ["50% off"], "% is just a character");
    assert!(texts(&list(&app, &user, &[("search", "w_ole")]).await).is_empty());

    // Editing replaces the times and text.
    let path = format!("/api/data/notes/{}", note_id(&later));
    let edited = app.put(&path).key(&user).json(&json!({ "start": 91, "end": 95, "text": "edited" })).send().await.ok_json();
    assert_eq!((edited["start"].as_f64(), edited["end"].as_f64(), edited["text"].as_str()), (Some(91.0), Some(95.0), Some("edited")));
    assert_eq!(edited["created_at"], 1_700_000_000);
    app.put(&path).key(&user).json(&json!({ "start": 91, "end": 90 })).send().await.assert_status(400);
    app.delete(&path).key(&user).send().await.assert_ok();
    app.delete(&path).key(&user).send().await.assert_status(404);
    app.put(&path).key(&user).json(&json!({ "start": 1 })).send().await.assert_status(404);

    // Refused.
    try_add(&app, &user, json!({ "episode_id": ep1 })).await.assert_status(400);
    try_add(&app, &user, json!({ "text": "on nothing" })).await.assert_status(400);
    try_add(&app, &user, json!({ "podcast_id": pod, "start": 4, "text": "x" })).await.assert_status(400);
    try_add(&app, &user, json!({ "episode_id": ep1, "start": 1, "client_id": "no spaces" })).await.assert_status(400);
    try_add(&app, &user, json!({ "episode_id": 999_999_999, "start": 1 })).await.assert_status(404);
}

#[tokio::test(flavor = "multi_thread")]
async fn sending_a_note_again_adds_it_once() {
    let app = TestApp::new().await;
    let user = app.user("retry").await;
    let other = app.user("other").await;
    let url = app.feed("retry.xml", &Feed::with_episodes("Retry Show", 1));
    let pod = app.subscribe(&user, &url, 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;
    app.subscribe(&other, &url, 1).await;

    let body = json!({ "client_id": "phone-1", "episode_id": ep, "start": 12, "text": "once" });
    let first = add(&app, &user, body.clone()).await;
    let (a, b) = tokio::join!(add(&app, &user, body.clone()), add(&app, &user, body.clone()));
    assert_eq!((note_id(&a), note_id(&b)), (note_id(&first), note_id(&first)));
    assert_eq!(list(&app, &user, &[]).await["total"], 1);
    // Client ids are per user.
    assert_ne!(note_id(&add(&app, &other, body).await), note_id(&first));
}

#[tokio::test(flavor = "multi_thread")]
async fn notes_are_private_and_go_with_the_account() {
    let app = TestApp::new().await;
    let admin = app.admin().await.clone();
    let user = app.user("owner").await;
    let nosy = app.user("nosy").await;
    let url = app.feed("private.xml", &Feed::with_episodes("Private Notes", 1));
    let pod = app.subscribe(&user, &url, 1).await;
    app.subscribe(&nosy, &url, 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;
    let note = add(&app, &user, json!({ "episode_id": ep, "start": 1, "end": 5, "text": "secret" })).await;
    let path = format!("/api/data/notes/{}", note_id(&note));

    // Not even an admin, on an episode they share.
    for stranger in [&nosy, &admin] {
        assert_eq!(list(&app, stranger, &[("episode_id", &ep.to_string())]).await["total"], 0);
        app.put(&path).key(stranger).json(&json!({ "text": "mine", "start": 1 })).send().await.assert_status(404);
        app.delete(&path).key(stranger).send().await.assert_status(404);
        app.get(&format!("/api/data/notes/audio/{}", note_id(&note))).key(stranger).send().await.assert_status(404);
        let export = app.get("/api/data/notes/export").key(stranger).send().await;
        assert!(!export.text().contains("secret"));
    }
    assert_eq!(texts(&list(&app, &user, &[]).await), ["secret"]);

    app.delete(&format!("/api/data/user/delete/{}", user.id)).key(&admin).send().await.assert_ok();
    assert_eq!(int(&app, r#"SELECT COUNT(*) FROM "ListeningNotes""#).await, Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn notes_outlive_the_subscription_and_find_the_episode_again() {
    let app = TestApp::new().await;
    let user = app.user("leaver").await;
    let url = app.feed("leave.xml", &Feed::with_episodes("Leave Show", 1));
    let pod = app.subscribe(&user, &url, 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;
    let note = add(&app, &user, json!({ "episode_id": ep, "start": 7, "end": 9, "text": "kept" })).await;
    add(&app, &user, json!({ "podcast_id": pod, "text": "show note" })).await;

    unsubscribe(&app, &user, pod).await;
    let gone = list(&app, &user, &[("transcript", "true")]).await;
    assert_eq!(gone["total"], 2);
    for n in gone["notes"].as_array().unwrap() {
        assert_eq!((n["available"].as_bool(), n["podcast_name"].as_str()), (Some(false), Some("Leave Show")));
    }
    let id = note_id(&note);
    let kept = gone["notes"].as_array().unwrap().iter().find(|n| note_id(n) == id).unwrap();
    assert_eq!(kept["episode_title"], "Episode 1");
    assert_eq!(kept["artwork"], note["artwork"]);
    // Still editable, but there's nothing to cut audio from.
    app.put(&format!("/api/data/notes/{id}")).key(&user).json(&json!({ "start": 7, "end": 9, "text": "edited" })).send().await.assert_ok();
    app.get(&format!("/api/data/notes/audio/{id}")).key(&user).send().await.assert_status(404);

    let pod2 = app.subscribe(&user, &url, 1).await;
    let ep2 = app.episode_id(&user, pod2, "Episode 1").await;
    assert_ne!((pod, ep), (pod2, ep2));
    let back = list(&app, &user, &[("episode_id", &ep2.to_string())]).await;
    assert_eq!((texts(&back), back["notes"][0]["available"].as_bool()), (vec!["edited"], Some(true)));
    assert_eq!(texts(&list(&app, &user, &[("podcast_id", &pod2.to_string()), ("podcasts_only", "true")]).await), ["show note"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn videos_have_notes_and_stay_while_they_do() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("noted").video(1, 3).video(2, 2);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let video = int(&app, &format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE YouTubeVideoID = '{}'"#, channel.video_id(1))).await.unwrap();

    let note = add(&app, &user, json!({ "episode_id": video, "is_youtube": true, "start": 3, "text": "on a video" })).await;
    assert_eq!((note["item"].as_str(), note["episode_title"].as_str()), (Some("video"), Some("Video 1")));
    assert_eq!(texts(&list(&app, &user, &[("episode_id", &video.to_string()), ("is_youtube", "true")]).await), ["on a video"]);
    assert_eq!(list(&app, &user, &[("episode_id", &video.to_string())]).await["total"], 0, "an episode with the video's number");

    exec(&app, &format!(r#"UPDATE "YouTubeVideos" SET PublishedAt = '2020-01-01 00:00:00' WHERE PodcastID = {pod}"#)).await;
    app.db().remove_old_youtube_videos(pod, chrono::Utc::now() - chrono::Duration::days(30)).await.unwrap();
    assert_eq!(app.video_ids(pod).await, [channel.video_id(1)]);

    unsubscribe(&app, &user, pod).await;
    let left = list(&app, &user, &[]).await;
    assert_eq!((left["notes"][0]["available"].as_bool(), left["notes"][0]["episode_title"].as_str()), (Some(false), Some("Video 1")));
}

#[tokio::test(flavor = "multi_thread")]
async fn transcript_words_and_exports() {
    let app = TestApp::new().await;
    let user = app.user("exporter").await;
    let url = app.feed("words.xml", &Feed::with_episodes("Word Show", 1));
    let pod = app.subscribe(&user, &url, 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;
    exec(&app, &format!(
        r#"INSERT INTO "EpisodeTranscripts" (EpisodeID, Source, Status, TranscriptText, Segments) VALUES ({ep}, 'feed', 'complete', 'x', {})"#,
        segments_sql(&app)
    ))
    .await;
    add(&app, &user, json!({ "episode_id": ep, "start": 80, "text": "a mark" })).await;
    add(&app, &user, json!({ "episode_id": ep, "start": 60, "end": 90 })).await;

    let plain = list(&app, &user, &[]).await;
    assert!(plain["notes"][0]["transcript"].is_null());
    let with = list(&app, &user, &[("transcript", "true")]).await;
    assert_eq!(with["notes"][0]["transcript"], "The point. More on it.");
    assert_eq!(with["notes"][1]["transcript"], "The point. More on it.");

    let md = app.get("/api/data/notes/export").key(&user).send().await;
    md.assert_ok();
    assert_eq!(md.headers["content-type"], "text/markdown; charset=utf-8");
    assert!(md.headers["content-disposition"].to_str().unwrap().contains("listening-notes.md"));
    let text = md.text();
    assert!(text.contains("## Episode 1\n\nWord Show"), "{text}");
    assert!(text.contains("- **1:00–1:30**\n\n  > The point. More on it.\n"), "{text}");
    assert!(text.contains("- **1:20** a mark\n"), "{text}");

    let exported = app.get("/api/data/notes/export").query("format", "json").key(&user).send().await.ok_json();
    assert_eq!(exported["notes"].as_array().unwrap().len(), 2);
    assert_eq!(exported["notes"][1]["text"], "a mark");
    app.get("/api/data/notes/export").query("format", "docx").key(&user).send().await.assert_status(400);
}

fn leftovers() -> usize {
    std::fs::read_dir(files::data_dir().join("downloads/.highlight-tmp")).map_or(0, |d| d.count())
}

#[tokio::test(flavor = "multi_thread")]
async fn highlights_are_cut_from_the_server_copy_or_the_feed() {
    let app = TestApp::new().await;
    let user = app.user("cutter").await;
    let wav = files::wav_with_gap(4, 4);
    let audio = app.fixtures().serve("cut/ep1.wav", Fixture::new("audio/wav", wav));
    let broken = app.fixtures().serve("cut/ep2.mp3", Fixture::new("audio/mpeg", "not audio"));
    let page = app.fixtures().serve("cut/ep5.mp3", Fixture::new("text/html", "a page"));
    let missing = app.fixtures().url("cut/ep3.mp3");
    let feed = Feed::new("Cut Show")
        .episode(Episode::new(1).enclosure(&audio))
        .episode(Episode::new(2).enclosure(&broken))
        .episode(Episode::new(3).enclosure(&missing))
        .episode(Episode::new(4).enclosure("http://169.254.169.254/latest/meta-data"))
        .episode(Episode::new(5).enclosure(&page));
    let url = app.feed("cut.xml", &feed);
    let pod = app.subscribe(&user, &url, 5).await;
    let ep = |n: i32| {
        let (app, user) = (&app, &user);
        async move { app.episode_id(user, pod, &format!("Episode {n}")).await }
    };
    let cut = |note: Value| {
        let (app, user) = (&app, &user);
        async move { app.get(&format!("/api/data/notes/audio/{}", note_id(&note))).key(user).send().await }
    };
    let ep1 = ep(1).await;
    let highlight = add(&app, &user, json!({ "episode_id": ep1, "start": 1, "end": 4 })).await;

    // From the feed.
    let clip = cut(highlight.clone()).await;
    clip.assert_ok();
    assert_eq!(clip.headers["content-type"], "audio/mpeg");
    assert!(clip.headers["content-disposition"].to_str().unwrap().contains("Episode_1_0-01.mp3"));
    // 3 seconds at 128 kbit/s.
    assert!((40_000..60_000).contains(&clip.body.len()), "{} bytes", clip.body.len());
    let fetched = app.fixtures().hits("cut/ep1.wav").len();

    // From the server's copy once there is one, without fetching it again.
    let copy = files::data_dir().join(format!("{}-cut.wav", app.tag));
    std::fs::write(&copy, files::wav_with_gap(4, 4)).unwrap();
    exec(&app, &format!(
        r#"INSERT INTO "DownloadedEpisodes" (UserID, EpisodeID, DownloadedSize, DownloadedLocation) VALUES ({}, {ep1}, 1, '{}')"#,
        user.id,
        copy.display()
    ))
    .await;
    cut(highlight).await.assert_ok();
    assert_eq!(app.fixtures().hits("cut/ep1.wav").len(), fetched);

    cut(add(&app, &user, json!({ "episode_id": ep1, "start": 2 })).await).await.assert_status(400);
    cut(add(&app, &user, json!({ "episode_id": ep1, "start": 0, "end": 601 })).await).await.assert_status(400);
    cut(add(&app, &user, json!({ "episode_id": ep1, "start": 500, "end": 510 })).await).await.assert_status(400);
    cut(add(&app, &user, json!({ "episode_id": ep(2).await, "start": 0, "end": 5 })).await).await.assert_status(500);
    cut(add(&app, &user, json!({ "episode_id": ep(3).await, "start": 0, "end": 5 })).await).await.assert_status(503);
    cut(add(&app, &user, json!({ "episode_id": ep(4).await, "start": 0, "end": 5 })).await).await.assert_status(503);
    cut(add(&app, &user, json!({ "episode_id": ep(5).await, "start": 0, "end": 5 })).await).await.assert_status(400);
    assert_eq!(leftovers(), 0, "temp files are removed whatever happens");
    let _ = std::fs::remove_file(copy);
}
