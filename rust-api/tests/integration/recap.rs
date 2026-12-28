//! "Where was I?": when a recap is offered, that nothing from after the break reaches the model,
//! and whose recap it is.

use crate::ask::{add_transcript, set_enabled, setup, use_local, Setup};
use crate::harness::mock_ai::MODEL_CHAT;
use crate::harness::sql::{exec, int};
use crate::harness::*;
use crate::transcript_upload::upload;

/// A line every 100 seconds, each ending a second before the next.
const TALK: [&str; 9] = ["one", "two", "three", "four", "five", "six", "SPOILER seven", "SPOILER eight", "SPOILER nine"];
const DAY: i64 = 24 * 3600;
const CLOCK: i64 = 1_800_000_000_000;

/// The third episode, an hour long, with [`TALK`] as its transcript.
async fn with_talk() -> (Setup, i32) {
    let s = setup().await;
    let episode = s.episodes[2];
    add_transcript(&s.app, episode, "generated", &TALK).await;
    exec(&s.app, &format!(r#"UPDATE "Episodes" SET EpisodeDuration = 3600 WHERE EpisodeID = {episode}"#)).await;
    (s, episode)
}

/// Report that `user` was at `position` this long ago, as a device that was offline would.
async fn left_at(app: &TestApp, user: &TestUser, episode: i32, position: i32, seconds_ago: i64) {
    let update = json!({ "sent_at": CLOCK, "updates": [{ "episode_id": episode, "position": position, "at": CLOCK - seconds_ago * 1000 }] });
    app.post("/api/data/progress").key(user).json(&update).send().await.assert_ok();
}

async fn offer(app: &TestApp, user: &TestUser, episode: i32, position: i32) -> Value {
    app.get("/api/data/ask/recap_offer").key(user).query("episode_id", episode).query("position", position).send().await.ok_json()
}

async fn set(app: &TestApp, user: &TestUser, change: Value) -> Value {
    app.post("/api/data/ask/recap_settings").key(user).json(&change).send().await.ok_json()
}

async fn view(app: &TestApp, user: &TestUser, episode: i32, position: i32) -> Value {
    app.get("/api/data/ask/recap").key(user).query("episode_id", episode).query("position", position).send().await.ok_json()
}

async fn make(app: &TestApp, user: &TestUser, episode: i32, position: i32) -> Value {
    app.post("/api/data/ask/recap").key(user).json(&json!({ "episode_id": episode, "position": position })).send().await.assert_ok();
    eventually("the recap", || async {
        let v = view(app, user, episode, position).await;
        (v["status"] != "running").then_some(v)
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_after_the_break_reaches_the_model() {
    let (s, episode) = with_talk().await;
    let made = make(&s.app, &s.user, episode, 650).await;
    assert_eq!(made["status"], "ready", "{made:#}");
    {
        let prompts = s.prompts.lock().unwrap();
        assert_eq!(prompts.len(), 1);
        assert!(prompts[0].contains("six") && !prompts[0].contains("SPOILER"), "{}", prompts[0]);
    }
    assert!(made["recent"].as_str().unwrap().starts_with("Last: six"), "{made:#}");
    assert_eq!(made["earlier"], "It began.");
    let moments = made["moments"].as_array().unwrap();
    assert_eq!((moments.len(), moments[0]["start"].as_f64()), (1, Some(500.0)), "made up lines are dropped");

    // Kept for this place; another place is another recap.
    make(&s.app, &s.user, episode, 650).await;
    assert_eq!(s.prompts.lock().unwrap().len(), 1);
    let later = make(&s.app, &s.user, episode, 899).await;
    assert_eq!(later["status"], "ready");
    assert_eq!(view(&s.app, &s.user, episode, 650).await["status"], "none");

    let short = make(&s.app, &s.user, episode, 310).await;
    assert_eq!(short["earlier"], json!(null), "all of it was just before the break");

    let too_early = json!({ "episode_id": episode, "position": 50 });
    s.app.post("/api/data/ask/recap").key(&s.user).json(&too_early).send().await.assert_status(400);
    // This server's own model reads the same.
    use_local(&s.app, MODEL_CHAT).await;
    let local = make(&s.app, &s.user, episode, 690).await;
    assert!(local["recent"].as_str().unwrap().starts_with("Last: six"), "{local:#}");
    // A new transcript makes it out of date.
    exec(&s.app, &format!(r#"DELETE FROM "EpisodeTranscripts" WHERE EpisodeID = {episode}"#)).await;
    add_transcript(&s.app, episode, "generated", &TALK[..3]).await;
    assert_eq!(view(&s.app, &s.user, episode, 690).await["status"], "none");
}

#[tokio::test(flavor = "multi_thread")]
async fn offered_only_after_a_break_and_until_playing_goes_on() {
    let (s, episode) = with_talk().await;
    let (app, user) = (&s.app, &s.user);
    assert_eq!(offer(app, user, episode, 650).await["offer"], false, "never played");

    left_at(app, user, episode, 650, 4 * DAY).await;
    let o = offer(app, user, episode, 650).await;
    assert_eq!((&o["offer"], &o["mode"], &o["days"]), (&json!(true), &json!("ask"), &json!(4)), "{o}");
    assert!(s.prompts.lock().unwrap().is_empty(), "offering sends nothing to the model");
    assert_eq!(offer(app, user, episode, 299).await["offer"], false, "hardly started");
    assert_eq!(offer(app, user, episode, 3500).await["offer"], false, "nearly over");

    // Progress saved offline an hour ago arrives late: it wasn't a break after all.
    left_at(app, user, episode, 650, 3600).await;
    assert_eq!(offer(app, user, episode, 650).await["offer"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn going_on_playing_ends_the_break() {
    let (s, episode) = with_talk().await;
    let (app, user) = (&s.app, &s.user);
    left_at(app, user, episode, 650, 10 * DAY).await;
    assert_eq!(offer(app, user, episode, 650).await["offer"], true);
    left_at(app, user, episode, 665, 0).await;
    assert_eq!(offer(app, user, episode, 665).await["offer"], false);
    // One asked for before that still arrives.
    assert_eq!(make(app, user, episode, 650).await["status"], "ready");
}

#[tokio::test(flavor = "multi_thread")]
async fn finished_episodes_and_ones_without_a_transcript_get_no_offer() {
    let (s, episode) = with_talk().await;
    let (app, user) = (&s.app, &s.user);
    left_at(app, user, episode, 650, 10 * DAY).await;
    exec(app, &format!(r#"UPDATE "EpisodeTranscripts" SET Segments = '[]' WHERE EpisodeID = {episode}"#)).await;
    assert_eq!(offer(app, user, episode, 650).await["offer"], false, "a transcript without times can't be cut off");
    exec(app, &format!(r#"DELETE FROM "EpisodeTranscripts" WHERE EpisodeID = {episode}"#)).await;
    assert_eq!(offer(app, user, episode, 650).await["offer"], false);
    let request = json!({ "episode_id": episode, "position": 650 });
    app.post("/api/data/ask/recap").key(user).json(&request).send().await.assert_status(400);

    add_transcript(app, episode, "generated", &TALK).await;
    assert_eq!(offer(app, user, episode, 650).await["offer"], true);
    app.post("/api/data/mark_episode_completed").key(user).json(&json!({ "episode_id": episode, "user_id": user.id, "is_youtube": false })).send().await.assert_ok();
    exec(app, &format!(r#"UPDATE "UserEpisodeHistory" SET ListenDate = '2020-01-01 00:00:00' WHERE EpisodeID = {episode}"#)).await;
    assert_eq!(offer(app, user, episode, 650).await["offer"], false, "played to the end");
}

#[tokio::test(flavor = "multi_thread")]
async fn each_user_chooses_when() {
    let (s, episode) = with_talk().await;
    let (app, user) = (&s.app, &s.user);
    left_at(app, user, episode, 650, 4 * DAY).await;
    let other = app.user("other").await;
    let settings = |u: &TestUser| app.get("/api/data/ask/recap_settings").key(u).send();
    assert_eq!(settings(user).await.ok_json(), json!({ "mode": "ask", "after_days": 3 }));

    assert_eq!(set(app, user, json!({ "after_days": 7 })).await, json!({ "mode": "ask", "after_days": 7 }));
    assert_eq!(offer(app, user, episode, 650).await["offer"], false);
    assert_eq!(set(app, user, json!({ "mode": "auto", "after_days": 1 })).await, json!({ "mode": "auto", "after_days": 1 }));
    let o = offer(app, user, episode, 650).await;
    assert_eq!((&o["offer"], &o["mode"]), (&json!(true), &json!("auto")));
    assert_eq!(set(app, user, json!({ "mode": "off" })).await, json!({ "mode": "off", "after_days": 1 }));
    assert_eq!(offer(app, user, episode, 650).await["offer"], false);
    app.post("/api/data/ask/recap_settings").key(user).json(&json!({ "after_days": 2 })).send().await.assert_status(400);
    assert_eq!(settings(&other).await.ok_json()["mode"], "ask", "theirs alone");

    // They can be read and set while AI is off, but nothing is offered.
    set_enabled(app, false).await;
    assert_eq!(set(app, user, json!({ "mode": "ask" })).await["mode"], "ask");
    app.get("/api/data/ask/recap_offer").key(user).query("episode_id", episode).query("position", 650).send().await.assert_status(503);
}

#[tokio::test(flavor = "multi_thread")]
async fn recaps_are_only_for_who_asked() {
    let s = setup().await;
    let (app, alice, episode) = (&s.app, &s.user, s.episodes[2]);
    let bob = app.user("bob").await;
    let request = |id: i32| json!({ "episode_id": id, "position": 400 });
    app.post("/api/data/ask/recap").key(&bob).json(&request(episode)).send().await.assert_status(404);
    app.subscribe(&bob, &app.feed("show.xml", &Feed::with_episodes("Bread Show", 3)), 3).await;

    let srt = "1\n00:00:00,000 --> 00:00:09,000\nAlice's own words\n\n2\n00:09:00,000 --> 00:09:09,000\nSPOILER\n";
    upload(app, alice, alice.id, episode, "a.srt", srt.as_bytes()).await.assert_ok();
    let hers = make(app, alice, episode, 400).await;
    assert!(hers["recent"].as_str().unwrap().contains("own words"), "{hers:#}");
    assert_eq!(view(app, &bob, episode, 400).await["status"], "no_transcript");
    app.post("/api/data/ask/recap").key(&bob).json(&request(episode)).send().await.assert_status(400);
    add_transcript(app, episode, "feed", &["said to everyone", "and more"]).await;
    let his = make(app, &bob, episode, 400).await;
    assert!(!his.to_string().contains("own words"), "{his:#}");
    assert!(!s.prompts.lock().unwrap().iter().any(|p| p.contains("SPOILER")));
    assert_eq!(int(app, r#"SELECT COUNT(*) FROM "EpisodeSummaries""#).await, Some(0), "nothing is stored");
}
