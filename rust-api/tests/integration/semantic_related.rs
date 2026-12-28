//! Moments related to a search, and episodes like another: whose they are, and that there are none
//! without searching by meaning.

use crate::ask::{add_transcript, set_enabled, Setup};
use crate::harness::sql::{exec, int};
use crate::harness::*;
use crate::semantic_search::{index, indexed, switch};
use crate::transcript_upload::upload;

async fn moments(app: &TestApp, user: &TestUser, query: &str) -> Vec<Value> {
    app.get("/api/data/transcripts/related").key(user).query("q", query).send().await.ok_json()["moments"].as_array().unwrap().clone()
}

async fn similar(app: &TestApp, user: &TestUser, episode: i32) -> Vec<i64> {
    let found = app.get("/api/data/transcripts/similar_episodes").key(user).query("episode_id", episode).send().await.ok_json();
    found["episodes"].as_array().unwrap().iter().map(|e| e["episode_id"].as_i64().unwrap()).collect()
}

/// [`indexed`], and another show of the same user about vehicles, rye and levain.
async fn two_shows() -> (Setup, i32, [i32; 3]) {
    let s = indexed().await;
    let app = &s.app;
    let pod = app.subscribe(&s.user, &app.feed("other.xml", &Feed::with_episodes("Other Show", 3)), 3).await;
    let mut episodes = [0; 3];
    for (i, about) in ["vehicles", "rye", "levain"].into_iter().enumerate() {
        episodes[i] = app.episode_id(&s.user, pod, &format!("Episode {}", i + 1)).await;
        add_transcript(app, episodes[i], "generated", &[about]).await;
    }
    index(app).await;
    (s, pod, episodes)
}

#[tokio::test(flavor = "multi_thread")]
async fn searches_come_with_moments_that_dont_have_the_words() {
    let (s, pod, other) = two_shows().await;
    let app = &s.app;
    let found = moments(app, &s.user, "motoring").await;
    let about: Vec<&str> = found.iter().take(2).map(|m| m["text"].as_str().unwrap()).collect();
    assert!(about.iter().any(|t| t.contains("engines and wheels")) && about.iter().any(|t| t.contains("vehicles")), "{found:?}");
    assert!(found[0]["start"].is_number() && found[0]["episode"]["audio_url"].is_string(), "{found:?}");
    // What the words find is in the search itself.
    let found = moments(app, &s.user, "vehicles").await;
    assert!(found[0]["text"].as_str().unwrap().contains("engines"), "{found:?}");
    assert!(found.iter().all(|m| m["episode"]["episode_id"] != other[0]), "{found:?}");
    let without = moments(app, &s.user, "motoring -vehicles").await;
    assert!(without.iter().all(|m| m["episode"]["episode_id"] != other[0]), "{without:?}");
    assert!(moments(app, &s.user, "-vehicles").await.is_empty() && moments(app, &s.user, " ").await.is_empty());

    // Not of podcasts that aren't followed anymore, and nobody else's.
    exec(app, &format!(r#"UPDATE "Podcasts" SET subscribed = FALSE WHERE podcastid = {pod}"#)).await;
    assert!(moments(app, &s.user, "motoring").await.iter().all(|m| m["episode"]["podcast_id"] == s.pod));
    let bob = app.user("bob").await;
    assert!(moments(app, &bob, "motoring").await.is_empty());

    // Neither without the model, nor with the search or AI off.
    app.state.ai_available.sidecar_lost();
    assert!(moments(app, &s.user, "motoring").await.is_empty());
    app.connect_ai().await;
    assert!(!moments(app, &s.user, "motoring").await.is_empty());
    set_enabled(app, false).await;
    assert!(moments(app, &s.user, "motoring").await.is_empty());
    set_enabled(app, true).await;
    switch(app, false, false).await;
    assert!(moments(app, &s.user, "motoring").await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn episodes_come_with_others_about_the_same() {
    let (s, pod, other) = two_shows().await;
    let app = &s.app;
    let (motoring, vehicles) = (s.episodes[1], other[0]);
    assert_eq!(similar(app, &s.user, motoring).await, [i64::from(vehicles)]);
    assert_eq!(similar(app, &s.user, vehicles).await, [i64::from(motoring)]);
    // Only the index is needed.
    app.state.ai_available.sidecar_lost();
    assert_eq!(similar(app, &s.user, motoring).await, [i64::from(vehicles)]);
    app.connect_ai().await;

    // Indexed before there were centres: worked out from what's there.
    exec(app, r#"UPDATE "TranscriptVectors" SET centre = NULL"#).await;
    assert!(similar(app, &s.user, motoring).await.is_empty());
    pinepods_api::services::semantic::update_index(&app.state).await.unwrap();
    assert_eq!(int(app, r#"SELECT COUNT(*) FROM "TranscriptVectors" WHERE centre IS NULL"#).await, Some(0));
    assert_eq!(similar(app, &s.user, motoring).await, [i64::from(vehicles)]);

    // Someone who only has one of the shows.
    let bob = app.user("bob").await;
    app.subscribe(&bob, &app.feed("show.xml", &Feed::with_episodes("Bread Show", 3)), 3).await;
    assert!(similar(app, &bob, motoring).await.is_empty());
    assert!(similar(app, &bob, vehicles).await.is_empty(), "not an episode of theirs");

    exec(app, &format!(r#"UPDATE "Podcasts" SET subscribed = FALSE WHERE podcastid = {pod}"#)).await;
    assert!(similar(app, &s.user, motoring).await.is_empty(), "not followed anymore");
    assert_eq!(similar(app, &s.user, vehicles).await, [i64::from(motoring)], "but it can still be looked at");
    exec(app, &format!(r#"UPDATE "Podcasts" SET subscribed = TRUE WHERE podcastid = {pod}"#)).await;
    let hide = json!({ "episodes": [{ "episode_id": vehicles, "is_youtube": false }] });
    app.post("/api/data/episodes/hide").key(&s.user).json(&hide).send().await.assert_ok();
    assert!(similar(app, &s.user, motoring).await.is_empty(), "hidden");
    exec(app, r#"UPDATE "UserEpisodeState" SET hidden = FALSE"#).await;
    switch(app, false, false).await;
    assert!(similar(app, &s.user, motoring).await.is_empty(), "off");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_uploaded_transcript_relates_only_to_its_owners_episodes() {
    let (s, _, other) = two_shows().await;
    let app = &s.app;
    let bob = app.user("bob").await;
    app.subscribe(&bob, &app.feed("show.xml", &Feed::with_episodes("Bread Show", 3)), 3).await;
    app.subscribe(&bob, &app.feed("other.xml", &Feed::with_episodes("Other Show", 3)), 3).await;
    let srt = b"1\n00:00:01,000 --> 00:00:04,000\nmy secret grain\n";
    upload(app, &s.user, s.user.id, s.episodes[2], "talk.srt", srt).await.assert_ok();
    index(app).await;

    assert_eq!(similar(app, &s.user, other[1]).await, [i64::from(s.episodes[2])]);
    assert!(similar(app, &bob, other[1]).await.is_empty());
    assert!(similar(app, &bob, s.episodes[2]).await.is_empty());
    let secret = |found: Vec<Value>| found.iter().any(|m| m["text"].as_str().unwrap().contains("secret"));
    assert!(secret(moments(app, &s.user, "rye").await));
    assert!(!secret(moments(app, &bob, "rye").await));
}
