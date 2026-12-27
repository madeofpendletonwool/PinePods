//! Searching transcripts by meaning: the index, who can find what through it, and that questions
//! work the same without it. The stub embedder knows a few subjects (see `mock_ai`).

use crate::ask::{add_transcript, set_enabled, setup, Setup};
use crate::harness::mock_ai::EMBED_ERROR;
use crate::harness::sql::{exec, int, text};
use crate::harness::*;
use crate::transcript_upload::upload;

pub(crate) async fn status(app: &TestApp) -> Value {
    let admin = app.admin().await.clone();
    app.get("/api/data/semantic_search").key(&admin).send().await.ok_json()
}

pub(crate) async fn switch(app: &TestApp, on: bool, delete_index: bool) -> Value {
    let admin = app.admin().await.clone();
    app.post("/api/data/semantic_search").key(&admin).json(&json!({ "enabled": on, "delete_index": delete_index })).send().await.ok_json()
}

/// Run the job until everything is indexed; turning the switch on starts one of its own.
pub(crate) async fn index(app: &TestApp) {
    eventually("the index", || async {
        pinepods_api::services::semantic::update_index(&app.state).await.unwrap();
        (status(app).await["state"] == "ready").then_some(())
    })
    .await
}

pub(crate) async fn rows(app: &TestApp) -> i64 {
    int(app, r#"SELECT COUNT(*) FROM "TranscriptVectors""#).await.unwrap()
}

/// [`setup`] with search by meaning on and both transcripts indexed.
pub(crate) async fn indexed() -> Setup {
    let s = setup().await;
    s.app.connect_ai().await;
    switch(&s.app, true, false).await;
    index(&s.app).await;
    s
}

/// The excerpts the model was given to answer `question` with; None when there were none.
pub(crate) async fn excerpts(s: &Setup, user: &TestUser, question: &str, scope: Value) -> Option<String> {
    s.prompts.lock().unwrap().clear();
    let mut body = json!({ "question": question });
    body.as_object_mut().unwrap().extend(scope.as_object().unwrap().clone());
    let started = s.app.post("/api/data/ask").key(user).json(&body).send().await.ok_json();
    let path = format!("/api/data/ask/{}", started["ask_id"]);
    eventually("the question to be answered", || async {
        (s.app.get(&path).key(user).send().await.ok_json()["status"] != "running").then_some(())
    })
    .await;
    s.prompts.lock().unwrap().iter().find(|p| p.contains("answer a listener's question")).cloned()
}

/// Says "engines and wheels" in the transcript, without any word of the question.
pub(crate) const MOTORING: &str = "What's new in motoring?";

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_indexed_until_an_admin_turns_it_on() {
    let s = setup().await;
    let app = &s.app;
    let before = status(app).await;
    assert_eq!((&before["enabled"], &before["supported"], &before["state"]), (&json!(false), &json!(false), &json!("off")));
    // Not without something to do it with.
    let admin = app.admin().await.clone();
    app.post("/api/data/semantic_search").key(&admin).json(&json!({ "enabled": true })).send().await.assert_status(400);

    app.connect_ai().await;
    pinepods_api::services::semantic::update_index(&app.state).await.unwrap();
    assert_eq!(rows(app).await, 0);
    assert_eq!(excerpts(&s, &s.user, MOTORING, json!({})).await, None, "no word matches");
    assert_eq!(status(app).await["supported"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn questions_find_what_was_said_in_other_words() {
    let s = indexed().await;
    let done = status(&s.app).await;
    assert_eq!((&done["indexed"], &done["transcripts"], &done["problem"]), (&json!(2), &json!(2), &json!(null)), "{done}");
    assert_eq!(done["passages"].as_i64().unwrap() * 4, done["bytes"].as_i64().unwrap());

    for scope in [json!({}), json!({ "podcast_id": s.pod })] {
        let found = excerpts(&s, &s.user, MOTORING, scope).await.expect("something about motoring");
        assert!(found.contains("engines and wheels"), "{found}");
    }
    // Words are still searched, and first.
    let found = excerpts(&s, &s.user, "Who is Clint?", json!({})).await.unwrap();
    let excerpt = found.split("## ").nth(1).unwrap();
    assert!(excerpt.contains("sourdough starter is called Clint"), "{found}");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_model_words_are_searched_as_before() {
    let s = indexed().await;
    let app = &s.app;
    switch(app, false, false).await;
    assert_eq!(excerpts(&s, &s.user, MOTORING, json!({})).await, None);
    assert_eq!(status(app).await["state"], "off");
    assert_eq!(rows(app).await, 2, "kept for when it's turned on again");
    switch(app, true, false).await;
    assert!(excerpts(&s, &s.user, MOTORING, json!({})).await.is_some());

    // One the model can't take, and a container that's gone.
    let asked = format!("{MOTORING} {EMBED_ERROR}");
    assert_eq!(excerpts(&s, &s.user, &asked, json!({})).await, None);
    assert!(excerpts(&s, &s.user, "Who is Clint?", json!({})).await.unwrap().contains("Clint"));
    app.state.ai_available.sidecar_lost();
    assert_eq!(status(app).await["state"], "waiting");
    assert!(excerpts(&s, &s.user, "Who is Clint?", json!({})).await.unwrap().contains("Clint"));

    // Nothing of it with AI off.
    app.connect_ai().await;
    set_enabled(app, false).await;
    assert_eq!(status(app).await["state"], "waiting");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_index_follows_the_transcripts() {
    let s = indexed().await;
    let app = &s.app;
    // A new one, and one for an episode whose feed had one: only the better one is searched.
    add_transcript(app, s.episodes[2], "generated", &["rye", "grain"]).await;
    assert_eq!(status(app).await["state"], "indexing");
    index(app).await;
    assert_eq!(rows(app).await, 3);
    let feeds = int(app, &format!(r#"SELECT transcriptid FROM "EpisodeTranscripts" WHERE episodeid = {}"#, s.episodes[1])).await.unwrap();
    crate::transcript_search::insert_generated(app, s.episodes[1], "all about rye", "[]").await;
    index(app).await;
    assert_eq!(rows(app).await, 3);
    assert_eq!(int(app, &format!(r#"SELECT COUNT(*) FROM "TranscriptVectors" WHERE transcriptid = {feeds}"#)).await, Some(0));

    // Removed with the transcript.
    exec(app, &format!(r#"DELETE FROM "EpisodeTranscripts" WHERE episodeid = {}"#, s.episodes[2])).await;
    assert_eq!(rows(app).await, 2);
    // Made with another model: not used, and made again.
    exec(app, r#"UPDATE "TranscriptVectors" SET model = 'another'"#).await;
    assert_eq!(excerpts(&s, &s.user, "any vehicles?", json!({})).await, None);
    index(app).await;
    assert_eq!(rows(app).await, 2);
    assert!(text(app, r#"SELECT MIN(model) FROM "TranscriptVectors""#).await.unwrap().contains("stub-embedder"));

    // Nobody follows the show anymore.
    exec(app, &format!(r#"UPDATE "Podcasts" SET subscribed = FALSE WHERE podcastid = {}"#, s.pod)).await;
    pinepods_api::services::semantic::update_index(&app.state).await.unwrap();
    assert_eq!(rows(app).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_it_off_can_delete_the_index() {
    let s = indexed().await;
    let app = &s.app;
    let after = switch(app, false, true).await;
    assert_eq!((&after["enabled"], &after["indexed"], &after["bytes"]), (&json!(false), &json!(0), &json!(0)));
    pinepods_api::services::semantic::update_index(&app.state).await.unwrap();
    assert_eq!(rows(app).await, 0);

    // Also later on.
    switch(app, true, false).await;
    index(app).await;
    switch(app, false, false).await;
    let admin = app.admin().await.clone();
    assert_eq!(app.delete("/api/data/semantic_search").key(&admin).send().await.ok_json()["indexed"], 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transcript_that_cant_be_indexed_doesnt_stop_the_others() {
    let s = setup().await;
    let app = &s.app;
    add_transcript(app, s.episodes[2], "generated", &[EMBED_ERROR]).await;
    app.connect_ai().await;
    switch(app, true, false).await;
    index(app).await;
    let after = status(app).await;
    assert_eq!((&after["indexed"], &after["transcripts"], &after["state"]), (&json!(2), &json!(3), &json!("ready")), "{after}");
}

#[tokio::test(flavor = "multi_thread")]
async fn uploaded_transcripts_are_found_only_by_their_owner() {
    let s = indexed().await;
    let app = &s.app;
    let bob = app.user("bob").await;
    let bobs = app.subscribe(&bob, &app.feed("show.xml", &Feed::with_episodes("Bread Show", 3)), 3).await;
    let srt = b"1\n00:00:01,000 --> 00:00:04,000\nmy secret loaf\n";
    upload(app, &s.user, s.user.id, s.episodes[2], "talk.srt", srt).await.assert_ok();
    index(app).await;
    assert_eq!(rows(app).await, 3);

    let question = "Any starter tips?";
    let mine = excerpts(&s, &s.user, question, json!({})).await.unwrap();
    assert!(mine.contains("my secret loaf"), "{mine}");
    for scope in [json!({}), json!({ "podcast_id": bobs }), json!({ "episode_id": s.episodes[2] })] {
        let his = excerpts(&s, &bob, question, scope).await.unwrap_or_default();
        assert!(!his.contains("secret"), "{his}");
    }

    // Replaced: what was said before can't be found anymore, and the new one can.
    upload(app, &s.user, s.user.id, s.episodes[2], "talk.srt", b"1\n00:00:01,000 --> 00:00:04,000\nnothing to see\n").await.assert_ok();
    assert_eq!(rows(app).await, 2);
    index(app).await;
    assert_eq!(rows(app).await, 3);
    app.delete("/api/data/uploaded_transcript")
        .key(&s.user)
        .query("episode_id", s.episodes[2])
        .query("user_id", s.user.id)
        .send()
        .await
        .assert_ok();
    assert_eq!(rows(app).await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn podcasts_of_others_are_not_searched() {
    let s = indexed().await;
    let bob = s.app.user("bob").await;
    let pod = s.app.subscribe(&bob, &s.app.feed("own.xml", &Feed::with_episodes("Own Show", 1)), 1).await;
    let own = s.app.episode_id(&bob, pod, "Episode 1").await;
    add_transcript(&s.app, own, "generated", &["just talk"]).await;
    index(&s.app).await;
    let found = excerpts(&s, &bob, MOTORING, json!({})).await.unwrap_or_default();
    assert!(!found.contains("engines"), "{found}");
}
