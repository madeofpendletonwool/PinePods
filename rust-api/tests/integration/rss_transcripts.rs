//! Pinepods RSS feeds point podcast apps at generated transcripts with `<podcast:transcript>`.

use crate::harness::*;

async fn rss_key(app: &TestApp, u: &TestUser) -> String {
    let body = app.get("/api/data/get_rss_key").key(u).query("user_id", u.id).send().await.ok_json();
    body["rss_key"].as_str().expect("rss_key").to_string()
}

async fn enable_rss(app: &TestApp, u: &TestUser) {
    let body = app.post("/api/data/toggle_rss_feeds").key(u).send().await.ok_json();
    assert_eq!(body["enabled"], true, "{body}");
}

async fn seed_transcript(app: &TestApp, ep: i32, status: &str) {
    // The MariaDB helper drops double quotes, so build the JSON there instead of quoting it.
    let segments = if app.backend() == Backend::MariaDb {
        "JSON_ARRAY(JSON_OBJECT('start', 0.0, 'end', 1.5, 'text', 'Hello there.'))".to_string()
    } else {
        r#"'[{"start": 0.0, "end": 1.5, "text": "Hello there."}]'"#.to_string()
    };
    exec(app, &format!(
        r#"INSERT INTO "EpisodeTranscripts" (EpisodeID, Source, Status, TranscriptText, Segments)
           VALUES ({ep}, 'generated', '{status}', 'Hello there.', {segments})"#,
    ))
    .await;
}

/// The `<podcast:transcript>` URLs in `xml`, as request paths with their query string.
fn transcript_paths(xml: &str) -> Vec<String> {
    xml.split("<podcast:transcript url=\"")
        .skip(1)
        .map(|rest| {
            let url = rest.split('"').next().unwrap().replace("&amp;", "&");
            url[url.find("/api/").expect("api path")..].to_string()
        })
        .collect()
}

/// The `<podcast:chapters>` URLs in `xml` (unescaped).
fn chapters_urls(xml: &str) -> Vec<String> {
    xml.split("<podcast:chapters url=\"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap().replace("&amp;", "&"))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn feeds_link_finished_transcripts_that_the_feed_key_can_fetch() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let url = app.feed("talk.xml", &Feed::with_episodes("Talk Show", 3));
    let pod = app.subscribe(&user, &url, 3).await;
    let done = app.episode_id(&user, pod, "Episode 1").await;
    let running = app.episode_id(&user, pod, "Episode 2").await;
    enable_rss(&app, &user).await;
    let key = rss_key(&app, &user).await;
    let feed = |source: &str| app.get(&format!("/api/feed/{}", user.id)).query("api_key", &key).query("source", source);

    let before = feed("subscriptions").send().await.text();
    assert!(before.contains(r#"xmlns:podcast="https://podcastindex.org/namespace/1.0""#), "{before}");
    assert!(transcript_paths(&before).is_empty(), "no transcripts yet:\n{before}");

    seed_transcript(&app, done, "complete").await;
    seed_transcript(&app, running, "running").await;
    // A YouTube video sharing the transcribed episode's id is a different item and gets no link.
    exec(&app, &format!(
        r#"INSERT INTO "YouTubeVideos" (VideoID, PodcastID, VideoTitle, VideoDescription, VideoURL, PublishedAt,
           Duration, YouTubeVideoID) VALUES ({done}, {pod}, 'Clashing video', '', 'https://example.com/v',
           '2026-01-01 00:00:00', 60, 'clash')"#,
    ))
    .await;

    let xml = feed("subscriptions").send().await.text();
    assert!(xml.contains("Clashing video"), "{xml}");
    let paths = transcript_paths(&xml);
    assert_eq!(
        paths,
        [format!("/api/data/stream_transcript/{done}?api_key={key}&user_id={}", user.id)],
        "only the finished transcript is linked:\n{xml}"
    );
    assert!(xml.contains(r#"type="application/srt""#), "{xml}");

    let srt = app.get(&paths[0]).send().await;
    srt.assert_ok();
    assert_eq!(srt.text(), "1\n00:00:00,000 --> 00:00:01,500\nHello there.\n\n");

    app.post("/api/data/save_episode")
        .key(&user)
        .json(&json!({ "episode_id": done, "user_id": user.id, "is_youtube": false }))
        .send()
        .await
        .assert_ok();
    assert_eq!(transcript_paths(&feed("saved").send().await.text()), paths, "collection feeds link it too");

    let unfinished = format!("/api/data/stream_transcript/{running}?api_key={key}&user_id={}", user.id);
    app.get(&unfinished).send().await.assert_status(404);
}

#[tokio::test(flavor = "multi_thread")]
async fn transcript_links_only_open_for_the_keys_owner() {
    let app = TestApp::new().await;
    let owner = app.user("owner").await;
    let other = app.user("other").await;
    let url = app.feed("private.xml", &Feed::with_episodes("Private Show", 1));
    let pod = app.subscribe(&owner, &url, 1).await;
    let ep = app.episode_id(&owner, pod, "Episode 1").await;
    seed_transcript(&app, ep, "complete").await;
    let owner_key = rss_key(&app, &owner).await;
    let other_key = rss_key(&app, &other).await;
    let fetch = |key: &str, user_id: i32| {
        app.get(&format!("/api/data/stream_transcript/{ep}")).query("api_key", key).query("user_id", user_id)
    };

    fetch(&owner_key, owner.id).send().await.assert_ok();
    fetch("not-a-key", owner.id).send().await.assert_status(401);
    fetch(&other_key, owner.id).send().await.assert_status(403);
    // Their own user id with their own key: the episode simply isn't theirs.
    fetch(&other_key, other.id).send().await.assert_status(404);
}

#[tokio::test(flavor = "multi_thread")]
async fn feeds_link_stored_and_feed_chapters_that_the_feed_key_can_fetch() {
    let app = TestApp::new().await;
    let owner = app.user("owner").await;
    let other = app.user("other").await;
    let url = app.feed("chapters.xml", &Feed::with_episodes("Chapter Show", 3));
    let pod = app.subscribe(&owner, &url, 3).await;
    let with_stored = app.episode_id(&owner, pod, "Episode 1").await;
    let with_feed = app.episode_id(&owner, pod, "Episode 2").await;
    let without = app.episode_id(&owner, pod, "Episode 3").await;

    let chapters_json = if app.backend() == Backend::MariaDb {
        "JSON_ARRAY(JSON_OBJECT('startTime', 0, 'title', 'Intro'), JSON_OBJECT('startTime', 90, 'title', 'Deep Dive'))"
            .to_string()
    } else {
        r#"'[{"startTime": 0, "title": "Intro"}, {"startTime": 90, "title": "Deep Dive"}]'"#.to_string()
    };
    exec(&app, &format!(
        r#"INSERT INTO "EpisodeChapters" (EpisodeID, Source, Chapters) VALUES ({with_stored}, 'ai', {chapters_json})"#
    ))
    .await;
    exec(&app, &format!(
        r#"UPDATE "Episodes" SET ChaptersURL = 'https://cdn.example.com/ep2-chapters.json' WHERE EpisodeID = {with_feed}"#
    ))
    .await;

    enable_rss(&app, &owner).await;
    let key = rss_key(&app, &owner).await;
    let xml = app.get(&format!("/api/feed/{}", owner.id))
        .query("api_key", &key)
        .query("source", "subscriptions")
        .send()
        .await
        .text();

    let urls = chapters_urls(&xml);
    let stored_suffix = format!("/api/data/stream_chapters/{with_stored}?api_key={key}&user_id={}", owner.id);
    assert_eq!(urls.len(), 2, "expected feed + stored chapters:\n{xml}");
    assert!(urls.iter().any(|u| u.ends_with(&stored_suffix)), "{urls:?}");
    assert!(urls.iter().any(|u| u == "https://cdn.example.com/ep2-chapters.json"), "{urls:?}");
    assert!(xml.contains(r#"type="application/json+chapters""#), "{xml}");

    let resp = app.get(&stored_suffix).send().await;
    resp.assert_ok();
    let json = resp.json();
    assert_eq!(json["version"], "1.2.0", "{json}");
    assert_eq!(json["chapters"].as_array().unwrap().len(), 2, "{json}");
    assert_eq!(json["chapters"][0]["title"], "Intro");
    assert_eq!(json["chapters"][1]["startTime"], 90);

    // Auth & missing-chapters checks.
    app.get(&format!("/api/data/stream_chapters/{without}"))
        .query("api_key", &key)
        .query("user_id", owner.id)
        .send()
        .await
        .assert_status(404);
    app.get(&format!("/api/data/stream_chapters/{with_stored}"))
        .query("api_key", "not-a-key")
        .query("user_id", owner.id)
        .send()
        .await
        .assert_status(401);
    let other_key = rss_key(&app, &other).await;
    app.get(&format!("/api/data/stream_chapters/{with_stored}"))
        .query("api_key", &other_key)
        .query("user_id", owner.id)
        .send()
        .await
        .assert_status(403);
}
