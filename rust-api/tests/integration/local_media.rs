//! Podcasts made from folders of audio on the server.

use std::path::Path;

use id3::TagLike;

use crate::harness::files::{local_media_folder, mp3_bytes, wav_with_gap};
use crate::harness::*;
use crate::transcript_upload;

fn add_track(dir: &Path, file: &str, title: &str) {
    let path = dir.join(file);
    std::fs::write(&path, mp3_bytes()).unwrap();
    let mut tag = id3::Tag::new();
    tag.set_title(title);
    tag.write_to_path(&path, id3::Version::Id3v24).unwrap();
}

async fn add_podcast(app: &TestApp, user: &TestUser, dir: &str) -> i32 {
    let body = app.post("/api/data/add_local_podcast")
        .key(user)
        .json(&json!({ "user_id": user.id, "directory_path": dir, "podcast_name": format!("Local {dir}") }))
        .send()
        .await
        .ok_json();
    body["data"]["podcastid"].as_i64().unwrap_or_else(|| panic!("no podcast id in {body}")) as i32
}

#[tokio::test(flavor = "multi_thread")]
async fn folders_can_be_browsed_with_their_audio_counts() {
    let app = TestApp::new().await;
    let user = app.user("curator").await;
    let name = format!("browse-{}", app.tag);
    let dir = local_media_folder(&name);
    add_track(&dir, "a.mp3", "A");
    add_track(&dir, "b.mp3", "B");
    std::fs::write(dir.join("notes.txt"), "not audio").unwrap();

    let root = app.get("/api/data/list_local_directories").key(&user).send().await.ok_json();
    let entry = root["directories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == name.as_str())
        .unwrap_or_else(|| panic!("{name} not listed: {root}"))
        .clone();
    assert_eq!(entry["audio_count"], 2);
    assert_eq!(entry["path"], name.as_str());
    assert!(root["directories"].as_array().unwrap().iter().all(|d| d["name"] != "_artwork"));
}

#[tokio::test(flavor = "multi_thread")]
async fn paths_outside_the_media_folder_are_refused() {
    let app = TestApp::new().await;
    let user = app.user("curator").await;
    local_media_folder(&format!("safe-{}", app.tag));

    for path in ["..", "../..", "/etc"] {
        let listed = app.get("/api/data/list_local_directories").key(&user).query("path", path).send().await;
        listed.assert_status(400);
        let added = app.post("/api/data/add_local_podcast")
            .key(&user)
            .json(&json!({ "user_id": user.id, "directory_path": path, "podcast_name": "Escape" }))
            .send()
            .await;
        added.assert_status(400);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_becomes_a_podcast_with_playable_episodes() {
    let app = TestApp::new().await;
    let user = app.user("curator").await;
    let name = format!("show-{}", app.tag);
    let dir = local_media_folder(&name);
    add_track(&dir, "one.mp3", "Track One");
    add_track(&dir, "two.mp3", "Track Two");

    let pod = add_podcast(&app, &user, &name).await;
    assert_eq!(app.episodes(&user, pod).await.len(), 2);
    let episode = app.episode_id(&user, pod, "Track One").await;

    let played = app.get(&format!("/api/data/stream/{episode}"))
        .query("api_key", &user.api_key)
        .query("user_id", user.id)
        .send()
        .await;
    played.assert_ok();
    assert_eq!(played.body, std::fs::read(dir.join("one.mp3")).unwrap());
}

/// Lengths come from each file's headers, MP3 or not (#1127: reading whole files to time them
/// stalled the server on large folders).
#[tokio::test(flavor = "multi_thread")]
async fn local_episodes_are_timed_from_their_headers() {
    let app = TestApp::new().await;
    let user = app.user("timer").await;
    let name = format!("timed-{}", app.tag);
    let dir = local_media_folder(&name);
    // 2,000 frames of 1152 samples at 44.1 kHz: 52.2s.
    let mut mp3 = Vec::new();
    for _ in 0..50 {
        mp3.extend(mp3_bytes());
    }
    std::fs::write(dir.join("long.mp3"), mp3).unwrap();
    std::fs::write(dir.join("gap.wav"), wav_with_gap(2, 3)).unwrap();

    let pod = add_podcast(&app, &user, &name).await;
    let durations: std::collections::HashMap<String, i64> = app
        .episodes(&user, pod)
        .await
        .iter()
        .map(|e| (e["Episodetitle"].as_str().unwrap().to_string(), e["Episodeduration"].as_i64().unwrap()))
        .collect();
    assert_eq!(durations.get("long"), Some(&52), "{durations:?}");
    assert_eq!(durations.get("gap"), Some(&7), "{durations:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_owner_can_play_a_local_episode() {
    let app = TestApp::new().await;
    let owner = app.user("curator").await;
    let other = app.user("other").await;
    let name = format!("private-{}", app.tag);
    add_track(&local_media_folder(&name), "one.mp3", "Track One");
    let pod = add_podcast(&app, &owner, &name).await;
    let episode = app.episode_id(&owner, pod, "Track One").await;

    let resp = app.get(&format!("/api/data/stream/{episode}"))
        .query("api_key", &other.api_key)
        .query("user_id", other.id)
        .send()
        .await;
    assert!(!resp.is_success(), "got {}", resp.status);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_cannot_be_added_twice_or_without_audio() {
    let app = TestApp::new().await;
    let user = app.user("curator").await;
    let name = format!("once-{}", app.tag);
    add_track(&local_media_folder(&name), "one.mp3", "Track One");
    add_podcast(&app, &user, &name).await;

    let again = app.post("/api/data/add_local_podcast")
        .key(&user)
        .json(&json!({ "user_id": user.id, "directory_path": name, "podcast_name": "Again" }))
        .send()
        .await;
    again.assert_status(400);

    let empty = format!("empty-{}", app.tag);
    local_media_folder(&empty);
    let resp = app.post("/api/data/add_local_podcast")
        .key(&user)
        .json(&json!({ "user_id": user.id, "directory_path": empty, "podcast_name": "Empty" }))
        .send()
        .await;
    resp.assert_status(400);
}

#[tokio::test(flavor = "multi_thread")]
async fn refreshing_picks_up_new_files() {
    let app = TestApp::new().await;
    let user = app.user("curator").await;
    let name = format!("growing-{}", app.tag);
    let dir = local_media_folder(&name);
    add_track(&dir, "one.mp3", "Track One");
    let pod = add_podcast(&app, &user, &name).await;

    add_track(&dir, "two.mp3", "Track Two");
    app.post("/api/data/refresh_local_podcast")
        .key(&user)
        .json(&json!({ "user_id": user.id, "podcast_id": pod }))
        .send()
        .await
        .assert_ok();

    assert_eq!(app.episodes(&user, pod).await.len(), 2);
    app.episode_id(&user, pod, "Track Two").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cover_in_the_folder_becomes_the_artwork() {
    let app = TestApp::new().await;
    let user = app.user("curator").await;
    let name = format!("covered-{}", app.tag);
    let dir = local_media_folder(&name);
    add_track(&dir, "one.mp3", "Track One");
    std::fs::write(dir.join("cover.jpg"), [0xFF, 0xD8, 0xFF, 0xD9]).unwrap();

    let pod = add_podcast(&app, &user, &name).await;
    let podcasts = app.podcasts(&user).await;
    let artwork = podcasts
        .iter()
        .find(|p| p["podcastid"] == pod)
        .and_then(|p| p["artworkurl"].as_str())
        .unwrap_or_else(|| panic!("no artwork in {podcasts:#?}"))
        .to_string();
    assert!(artwork.starts_with("/api/local-media/_artwork/"), "{artwork}");

    let served = app.get(&artwork).send().await;
    served.assert_ok();
    assert_eq!(served.body, [0xFF, 0xD8, 0xFF, 0xD9]);
}

async fn details(app: &TestApp, user: &TestUser, episode: i32) -> Value {
    app.get(&format!("/api/data/episode/{episode}/details")).key(user).send().await.ok_json()
}

async fn edit(app: &TestApp, user: &TestUser, episode: i32, body: Value) -> http::TestResponse {
    app.put(&format!("/api/data/episode/{episode}/details")).key(user).json(&body).send().await
}

#[tokio::test(flavor = "multi_thread")]
async fn edited_details_survive_a_rescan_until_reset() {
    let app = TestApp::new().await;
    let user = app.user("curator").await;
    let name = format!("edited-{}", app.tag);
    let dir = local_media_folder(&name);
    add_track(&dir, "one.mp3", "Track One");
    let pod = add_podcast(&app, &user, &name).await;
    let ep = app.episode_id(&user, pod, "Track One").await;
    let before = details(&app, &user, ep).await;
    assert_eq!(before["title"], "Track One");
    assert_eq!(before["edited"], json!([]));

    let after = edit(&app, &user, ep, json!({
        "title": " The Fall of the City ",
        "description": "<p>A play about <b>zeppelins</b></p>",
        "pub_date": "1937-04-11T19:00:00Z",
        "artwork_url": "https://example.invalid/cover.jpg",
    })).await.ok_json();
    assert_eq!(after["title"], "The Fall of the City");
    assert_eq!(after["edited"], json!(["title", "description", "pub_date", "artwork_url"]));

    transcript_upload::upload(&app, &user, user.id, ep, "one.srt", transcript_upload::SRT).await.assert_ok();
    let transcript = transcript_upload::stored(&app, &user, ep).await;
    let searched = format!(r#"SELECT DescriptionText FROM "Episodes" WHERE EpisodeID = {ep}"#);
    assert_eq!(text(&app, &searched).await.as_deref(), Some("A play about zeppelins"));

    add_track(&dir, "two.mp3", "Track Two");
    app.post("/api/data/refresh_local_podcast")
        .key(&user)
        .json(&json!({ "user_id": user.id, "podcast_id": pod }))
        .send()
        .await
        .assert_ok();
    assert_eq!(app.episodes(&user, pod).await.len(), 2, "the edited file isn't added again");
    assert_eq!(app.episode_id(&user, pod, "The Fall of the City").await, ep);
    let kept = details(&app, &user, ep).await;
    assert_eq!(kept, after);
    assert_eq!(kept["pub_date"], "1937-04-11T19:00:00");
    assert_eq!(text(&app, &searched).await.as_deref(), Some("A play about zeppelins"));
    assert_eq!(transcript_upload::stored(&app, &user, ep).await, transcript);
    let artwork = format!(r#"SELECT EpisodeArtwork FROM "Episodes" WHERE EpisodeID = {ep}"#);
    assert_eq!(text(&app, &artwork).await.as_deref(), Some("https://example.invalid/cover.jpg"));

    let reset = app.post(&format!("/api/data/episode/{ep}/details/reset")).key(&user).send().await.ok_json();
    assert_eq!(reset, before);
    assert_eq!(details(&app, &user, ep).await, before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reset_only_touches_what_was_edited() {
    let app = TestApp::new().await;
    let user = app.user("curator").await;
    let name = format!("partial-{}", app.tag);
    let dir = local_media_folder(&name);
    add_track(&dir, "one.mp3", "Track One");
    let pod = add_podcast(&app, &user, &name).await;
    let ep = app.episode_id(&user, pod, "Track One").await;

    // Sending a value it already has isn't an edit.
    let same = edit(&app, &user, ep, json!({ "title": "Track One", "description": "Mine" })).await.ok_json();
    assert_eq!(same["edited"], json!(["description"]));

    // Without the file there's nothing to go back to, and the edit stays.
    std::fs::rename(dir.join("one.mp3"), dir.join("away")).unwrap();
    app.post(&format!("/api/data/episode/{ep}/details/reset")).key(&user).send().await.assert_status(404);
    assert_eq!(details(&app, &user, ep).await["description"], "Mine");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_owner_can_edit_and_only_local_episodes() {
    let app = TestApp::new().await;
    let user = app.user("curator").await;
    let other = app.user("other").await;
    let name = format!("owned-{}", app.tag);
    let dir = local_media_folder(&name);
    add_track(&dir, "one.mp3", "Track One");
    let mine = add_podcast(&app, &user, &name).await;
    let theirs = add_podcast(&app, &other, &name).await;
    let ep = app.episode_id(&user, mine, "Track One").await;

    edit(&app, &other, ep, json!({ "title": "Hijacked" })).await.assert_status(404);
    app.get(&format!("/api/data/episode/{ep}/details")).key(&other).send().await.assert_status(404);
    app.post(&format!("/api/data/episode/{ep}/details/reset")).key(&other).send().await.assert_status(404);

    // Someone else with the same folder keeps their own details.
    edit(&app, &user, ep, json!({ "title": "Mine" })).await.assert_ok();
    app.episode_id(&other, theirs, "Track One").await;

    for bad in [
        json!({ "title": "  " }),
        json!({ "pub_date": "soon" }),
        json!({ "artwork_url": "javascript:alert(1)" }),
        json!({ "artwork_url": "/api/local-media/../../etc/passwd" }),
    ] {
        edit(&app, &user, ep, bad).await.assert_status(400);
    }

    let url = app.feed("shared.xml", &Feed::with_episodes("Shared", 1));
    let feed = app.subscribe(&user, &url, 1).await;
    let feed_ep = app.episode_id(&user, feed, "Episode 1").await;
    edit(&app, &user, feed_ep, json!({ "title": "Changed" })).await.assert_status(400);
    app.episode_id(&user, feed, "Episode 1").await;
}
