//! Chapters for episodes whose feed has none: made from transcripts or read from audio files, who
//! sees them, and how podcast apps get at them.

use crate::ask::{add_transcript, set_enabled, setup, use_local, Setup};
use crate::harness::mock_ai::MODEL_CHAT;
use crate::harness::sql::{exec, int};
use crate::harness::*;
use crate::rss_transcripts::{enable_rss, rss_key};
use crate::transcript_upload::upload;

const TALK: [&str; 5] = ["chapter Hello", "filler", "chapter Bread", "chapter Cars", "filler"];

async fn view(app: &TestApp, user: &TestUser, episode: i32) -> Value {
    app.get("/api/data/ask/chapters").key(user).query("episode_id", episode).send().await.ok_json()
}

async fn make(app: &TestApp, user: &TestUser, episode: i32, again: bool) -> Value {
    app.post("/api/data/ask/chapters").key(user).json(&json!({ "episode_id": episode, "again": again })).send().await.assert_ok();
    eventually("the chapters", || async {
        let v = view(app, user, episode).await;
        (v["status"] != "running").then_some(v)
    })
    .await
}

/// What players get.
async fn shown(app: &TestApp, user: &TestUser, episode: i32) -> Value {
    app.get("/api/data/fetch_podcasting_2_data").key(user).query("episode_id", episode).query("user_id", user.id).send().await.ok_json()
}

fn titles(v: &Value) -> Vec<(i64, &str)> {
    v["chapters"].as_array().unwrap().iter().map(|c| (c["startTime"].as_i64().unwrap(), c["title"].as_str().unwrap())).collect()
}

async fn with_talk() -> Setup {
    let s = setup().await;
    add_transcript(&s.app, s.episodes[2], "generated", &TALK).await;
    s
}

async fn bob(s: &Setup) -> TestUser {
    let bob = s.app.user("bob").await;
    s.app.subscribe(&bob, &s.app.feed("show.xml", &Feed::with_episodes("Bread Show", 3)), 3).await;
    bob
}

#[tokio::test(flavor = "multi_thread")]
async fn chapters_are_made_once_and_shown_to_players() {
    let s = with_talk().await;
    let (app, episode) = (&s.app, s.episodes[2]);
    let bob = bob(&s).await;
    let before = view(app, &s.user, episode).await;
    assert_eq!((&before["status"], &before["has_own"]), (&json!("none"), &json!(false)));
    assert_eq!(shown(app, &s.user, episode).await["chapters_source"], json!(null));

    let made = make(app, &s.user, episode, false).await;
    assert_eq!(made["status"], "ready", "{made:#}");
    let expected = [(0, "Hello"), (200, "Bread"), (300, "Cars")];
    assert_eq!(titles(&made), expected, "times are the transcript's, and made up lines are dropped");
    for user in [&s.user, &bob] {
        let data = shown(app, user, episode).await;
        assert_eq!((&data["chapters_source"], &data["chapters_approximate"]), (&json!("generated"), &json!(false)));
        assert_eq!(titles(&data), expected);
    }

    // Asking again costs nothing, unless they are to be made anew.
    make(app, &bob, episode, false).await;
    assert_eq!(s.prompts.lock().unwrap().len(), 1);
    make(app, &bob, episode, true).await;
    assert_eq!(s.prompts.lock().unwrap().len(), 2);
    assert_eq!(int(app, r#"SELECT COUNT(*) FROM "EpisodeChapters""#).await, Some(1));

    // Turned off, AI leaves nothing behind.
    set_enabled(app, false).await;
    assert_eq!(shown(app, &bob, episode).await["chapters"], json!([]));
    set_enabled(app, true).await;

    // A new transcript makes them out of date.
    exec(app, &format!(r#"DELETE FROM "EpisodeTranscripts" WHERE EpisodeID = {episode}"#)).await;
    add_transcript(app, episode, "generated", &["take two"]).await;
    assert_eq!(view(app, &bob, episode).await["status"], "none");
    assert_eq!(shown(app, &bob, episode).await["chapters"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn long_episodes_are_divided_in_parts() {
    let s = setup().await;
    use_local(&s.app, MODEL_CHAT).await;
    let lines: Vec<String> = (0..80).map(|i| if i % 4 == 0 { format!("chapter Part{i}") } else { "filler".into() }).collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    add_transcript(&s.app, s.episodes[2], "generated", &lines).await;
    let made = make(&s.app, &s.user, s.episodes[2], false).await;
    let all = titles(&made);
    assert_eq!(all.len(), 20, "one per 400 s: {made:#}");
    assert_eq!((all[0], all[19]), ((0, "Part0"), (7600, "Part76")), "to the very end");

    // More than an episode this long should have: the ones left are spread out.
    let lines: Vec<String> = (0..80).map(|i| if i % 2 == 0 { format!("chapter Part{i}") } else { "filler".into() }).collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    exec(&s.app, &format!(r#"DELETE FROM "EpisodeTranscripts" WHERE EpisodeID = {}"#, s.episodes[2])).await;
    add_transcript(&s.app, s.episodes[2], "generated", &lines).await;
    let made = make(&s.app, &s.user, s.episodes[2], false).await;
    assert_eq!(titles(&made), all, "{made:#}");
}

#[tokio::test(flavor = "multi_thread")]
async fn chapters_of_an_uploaded_transcript_stay_with_its_owner() {
    let s = setup().await;
    let (app, alice, episode) = (&s.app, &s.user, s.episodes[2]);
    let bob = bob(&s).await;
    upload(app, alice, alice.id, episode, "a.txt", b"chapter Secret words without times").await.assert_ok();
    app.post("/api/data/ask/chapters").key(alice).json(&json!({ "episode_id": episode })).send().await.assert_status(400);

    let srt = "1\n00:00:00,000 --> 00:00:09,000\nchapter Secret\n\n2\n00:05:00,000 --> 00:05:09,000\nchapter Private\n\n3\n00:06:00,000 --> 00:06:09,000\nBye\n";
    upload(app, alice, alice.id, episode, "a.srt", srt.as_bytes()).await.assert_ok();
    assert_eq!(titles(&make(app, alice, episode, false).await), [(0, "Secret"), (300, "Private")]);
    assert_eq!(titles(&shown(app, alice, episode).await).len(), 2);
    assert_eq!(view(app, &bob, episode).await["status"], "no_transcript");
    assert_eq!(shown(app, &bob, episode).await["chapters"], json!([]));

    app.delete("/api/data/uploaded_transcript").key(alice).query("episode_id", episode).query("user_id", alice.id).send().await.assert_ok();
    assert_eq!(int(app, r#"SELECT COUNT(*) FROM "EpisodeChapters""#).await, Some(0));
}

/// A second of sound with two chapters.
fn mp3_with_chapters() -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("pinepods-chapter-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (meta, mp3) = (dir.join("meta.txt"), dir.join("sound.mp3"));
    std::fs::write(&meta, ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1000\ntitle=In the file\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=1000\nEND=2000\ntitle=Also there\n").unwrap();
    let made = std::process::Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=duration=2", "-i"])
        .arg(&meta)
        .args(["-map", "0:a", "-map_chapters", "1"])
        .arg(&mp3)
        .status()
        .unwrap();
    assert!(made.success());
    let bytes = std::fs::read(&mp3).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    bytes
}

#[tokio::test(flavor = "multi_thread")]
async fn the_feeds_chapters_come_first_then_the_files() {
    let s = with_talk().await;
    let (app, episode) = (&s.app, s.episodes[2]);
    make(app, &s.user, episode, false).await;
    let file = std::env::temp_dir().join(format!("pinepods-chapters-{}-{episode}.mp3", std::process::id()));
    std::fs::write(&file, mp3_with_chapters()).unwrap();
    let path = file.to_string_lossy().to_string();
    pinepods_api::services::chapters::read_from_file(&app.state.db_pool, episode, &path).await;
    let data = shown(app, &s.user, episode).await;
    assert_eq!((data["chapters_source"].as_str(), titles(&data)), (Some("embedded"), vec![(0, "In the file"), (1, "Also there")]));
    let start = || app.post("/api/data/ask/chapters").key(&s.user).json(&json!({ "episode_id": episode, "again": true }));
    start().send().await.assert_status(400);
    assert_eq!(view(app, &s.user, episode).await["has_own"], true);
    // Those need no AI.
    set_enabled(app, false).await;
    assert_eq!(shown(app, &s.user, episode).await["chapters_source"], "embedded");
    set_enabled(app, true).await;

    // A file that can't be read says nothing; one without chapters does.
    std::fs::write(&file, "not audio").unwrap();
    pinepods_api::services::chapters::read_from_file(&app.state.db_pool, episode, &path).await;
    assert_eq!(shown(app, &s.user, episode).await["chapters_source"], "embedded");
    std::fs::remove_file(&file).unwrap();

    let inline = if app.backend() == Backend::MariaDb {
        "JSON_ARRAY(JSON_OBJECT('startTime', 0, 'title', 'From the feed'))"
    } else {
        r#"'[{"startTime": 0, "title": "From the feed"}]'"#
    };
    exec(app, &format!(r#"UPDATE "Episodes" SET InlineChapters = {inline} WHERE EpisodeID = {episode}"#)).await;
    let data = shown(app, &s.user, episode).await;
    assert_eq!((data["chapters_source"].as_str(), titles(&data)), (Some("feed"), vec![(0, "From the feed")]));
}

#[tokio::test(flavor = "multi_thread")]
async fn chapters_are_made_unasked_only_when_that_is_on() {
    let s = with_talk().await;
    let app = &s.app;
    let due = || async { pinepods_api::services::ask::make_due_chapters(&app.state).await.unwrap() };
    due().await;
    assert!(s.prompts.lock().unwrap().is_empty(), "off to begin with");

    let set = |user: &TestUser| app.post("/api/data/ai_auto_defaults").key(user).json(&json!({ "auto_chapters": true }));
    set(&s.user).send().await.assert_status(403);
    let admin = app.admin().await.clone();
    let now = set(&admin).send().await.ok_json();
    assert_eq!((&now["auto_chapters"], &now["auto_transcribe_all"]), (&json!(true), &json!(false)), "{now}");
    assert_eq!(app.get("/api/data/ai_status").key(&s.user).send().await.ok_json()["auto_chapters"], true);
    // This one has its own, and the second one's transcript is the feed's.
    exec(app, &format!(r#"UPDATE "Episodes" SET ChaptersURL = 'https://example.invalid/c.json' WHERE EpisodeID = {}"#, s.episodes[0])).await;
    due().await;
    assert_eq!(titles(&view(app, &s.user, s.episodes[2]).await).len(), 3);
    assert_eq!(s.prompts.lock().unwrap().len(), 1);

    // One that can't be divided is tried once.
    exec(app, r#"DELETE FROM "EpisodeTranscripts""#).await;
    add_transcript(app, s.episodes[2], "generated", &["nothing", "to see"]).await;
    due().await;
    due().await;
    assert_eq!(s.prompts.lock().unwrap().len(), 2);
    assert_eq!(view(app, &s.user, s.episodes[2]).await["status"], "failed");
}

#[tokio::test(flavor = "multi_thread")]
async fn feeds_link_chapters_that_the_feed_key_can_fetch() {
    let s = with_talk().await;
    let app = &s.app;
    let other = app.user("other").await;
    make(app, &s.user, s.episodes[2], false).await;
    exec(app, &format!(r#"UPDATE "Episodes" SET ChaptersURL = 'https://cdn.example.com/c.json' WHERE EpisodeID = {}"#, s.episodes[0])).await;
    enable_rss(app, &s.user).await;
    enable_rss(app, &other).await;
    let key = rss_key(app, &s.user).await;
    let links = || async {
        let xml = app.get(&format!("/api/feed/{}", s.user.id)).query("api_key", &key).query("source", "subscriptions").send().await.text();
        let mut urls: Vec<String> =
            xml.split("<podcast:chapters url=\"").skip(1).map(|r| r.split('"').next().unwrap().replace("&amp;", "&")).collect();
        urls.sort();
        urls
    };
    let path = format!("/api/data/stream_chapters/{}?api_key={key}&user_id={}", s.episodes[2], s.user.id);
    let urls = links().await;
    assert_eq!(urls.len(), 2, "{urls:?}");
    assert!(urls.contains(&"https://cdn.example.com/c.json".to_string()) && urls.iter().any(|u| u.ends_with(&path)), "{urls:?}");

    let json = app.get(&path).send().await.ok_json();
    assert_eq!((json["version"].as_str(), titles(&json).len()), (Some("1.2.0"), 3));
    let fetch = |episode: i32, key: &str, user: i32| {
        app.get(&format!("/api/data/stream_chapters/{episode}")).query("api_key", key).query("user_id", user).send()
    };
    fetch(s.episodes[1], &key, s.user.id).await.assert_status(404);
    fetch(s.episodes[2], "nope", s.user.id).await.assert_status(401);
    fetch(s.episodes[2], &rss_key(app, &other).await, s.user.id).await.assert_status(403);

    set_enabled(app, false).await;
    assert_eq!(links().await, ["https://cdn.example.com/c.json"]);
}
