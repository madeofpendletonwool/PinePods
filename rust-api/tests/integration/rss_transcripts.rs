//! Pinepods RSS feeds point podcast apps at generated transcripts with `<podcast:transcript>`.

use pinepods_api::services::media::MediaRef;

use crate::harness::*;

pub(crate) async fn rss_key(app: &TestApp, u: &TestUser) -> String {
    let body = app.get("/api/data/get_rss_key").key(u).query("user_id", u.id).send().await.ok_json();
    body["rss_key"].as_str().expect("rss_key").to_string()
}

pub(crate) async fn enable_rss(app: &TestApp, u: &TestUser) {
    let body = app.post("/api/data/toggle_rss_feeds").key(u).send().await.ok_json();
    assert_eq!(body["enabled"], true, "{body}");
}

pub(crate) async fn seed_transcript(app: &TestApp, media: MediaRef, status: &str) {
    // The MariaDB helper drops double quotes, so build the JSON there instead of quoting it.
    let segments = if app.backend() == Backend::MariaDb {
        "JSON_ARRAY(JSON_OBJECT('start', 0.0, 'end', 1.5, 'text', 'Hello there.'))".to_string()
    } else {
        r#"'[{"start": 0.0, "end": 1.5, "text": "Hello there."}]'"#.to_string()
    };
    let column = if media.is_video() { "VideoID" } else { "EpisodeID" };
    exec(app, &format!(
        r#"INSERT INTO "EpisodeTranscripts" ({column}, Source, Status, TranscriptText, Segments)
           VALUES ({}, 'generated', '{status}', 'Hello there.', {segments})"#,
        media.id()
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

    seed_transcript(&app, MediaRef::Episode(done), "complete").await;
    seed_transcript(&app, MediaRef::Episode(running), "running").await;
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
    seed_transcript(&app, MediaRef::Episode(ep), "complete").await;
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
async fn feeds_link_a_videos_transcript_for_its_subscribers() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let other = app.user("other").await;
    let channel = app.youtube_channel("captions").video(1, 1);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let video = int(&app, &format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE PodcastID = {pod}"#))
        .await
        .expect("video stored");
    seed_transcript(&app, MediaRef::Video(video as i32), "complete").await;
    enable_rss(&app, &user).await;
    let key = rss_key(&app, &user).await;

    let xml = app.get(&format!("/api/feed/{}", user.id))
        .query("api_key", &key)
        .query("source", "subscriptions")
        .send()
        .await
        .text();
    let paths = transcript_paths(&xml);
    let link = format!("/api/data/stream_transcript/{video}?api_key={key}&user_id={}", user.id);
    assert_eq!(paths, [format!("{link}&type=youtube")], "{xml}");
    let srt = app.get(&paths[0]).send().await;
    srt.assert_ok();
    assert_eq!(srt.text(), "1\n00:00:00,000 --> 00:00:01,500\nHello there.\n\n");

    app.get(&link).send().await.assert_status(404);
    let other_key = rss_key(&app, &other).await;
    app.get(&format!("/api/data/stream_transcript/{video}"))
        .query("api_key", &other_key)
        .query("user_id", other.id)
        .query("type", "youtube")
        .send()
        .await
        .assert_status(404);
}
