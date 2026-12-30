//! AI features against a stand-in for the `pinepods-ai` sidecar: transcripts, ad detection and
//! per-user review, silence detection, automatic runs on new episodes, and model management.

use crate::harness::files::{assert_gone, mp3_bytes, wav_with_gap};
use crate::harness::mock_ai::{AUDIO_CRASH, AUDIO_ERROR, AUDIO_QUEUED, MODEL_QUEUED, MODEL_WHOLE_EPISODE, SPONSOR_LINE};
use crate::harness::*;

struct Show {
    app: TestApp,
    user: TestUser,
    pod: i32,
    episode: i32,
}

async fn show_with_audio(audio: Vec<u8>) -> Show {
    let app = TestApp::new().await;
    app.connect_ai().await;
    let user = app.user("listener").await;
    let url = app.fixtures().serve("audio/ep1.mp3", Fixture::new("audio/mpeg", audio));
    let feed = Feed::new(&format!("AI Show {}", app.tag)).episode(Episode::new(1).enclosure(&url));
    let pod = app.subscribe(&user, &app.feed("show.xml", &feed), 1).await;
    let episode = app.episode_id(&user, pod, "Episode 1").await;
    Show { app, user, pod, episode }
}

async fn show() -> Show {
    show_with_audio(mp3_bytes()).await
}

/// Sets the LLM the sidecar is told to use; the tag keeps this test's requests identifiable.
async fn use_llm(app: &TestApp, model: &str) {
    let admin = app.admin().await.clone();
    app.post("/api/data/ai_settings")
        .key(&admin)
        .json(&json!({ "transcription_model": format!("whisper-{}", app.tag), "llm_backend": "local", "llm_model": model }))
        .send()
        .await
        .assert_ok();
}

async fn transcript(app: &TestApp, user: &TestUser, episode: i32) -> Value {
    app.get("/api/data/episode_transcript")
        .key(user)
        .query("episode_id", episode)
        .query("user_id", user.id)
        .send()
        .await
        .ok_json()["transcript"]
        .clone()
}

async fn wait_for_transcript(app: &TestApp, user: &TestUser, episode: i32, status: &str) -> Value {
    eventually(&format!("transcript {status}"), || async {
        let t = transcript(app, user, episode).await;
        (t["status"] == status).then_some(t)
    })
    .await
}

async fn start_transcript(app: &TestApp, user: &TestUser, episode: i32, force: bool) {
    app.post("/api/data/transcribe_episode")
        .key(user)
        .json(&json!({ "episode_id": episode, "user_id": user.id, "force": force }))
        .send()
        .await
        .assert_ok();
}

async fn start_detection(app: &TestApp, user: &TestUser, episode: i32) {
    app.post("/api/data/detect_ads")
        .key(user)
        .json(&json!({ "episode_id": episode, "user_id": user.id }))
        .send()
        .await
        .assert_ok();
}

async fn segments(app: &TestApp, user: &TestUser, episode: i32, kind: &str) -> Vec<Value> {
    let body = app.get("/api/data/episode_skip_segments")
        .key(user)
        .query("episode_id", episode)
        .query("user_id", user.id)
        .send()
        .await
        .ok_json();
    body["segments"].as_array().unwrap().iter().filter(|s| s["kind"] == kind).cloned().collect()
}

async fn wait_for_ads(app: &TestApp, user: &TestUser, episode: i32) -> Vec<Value> {
    eventually("ads detected", || async {
        let ads = segments(app, user, episode, "ad").await;
        (!ads.is_empty()).then_some(ads)
    })
    .await
}

async fn set_flag(app: &TestApp, user: &TestUser, pod: i32, path: &str) {
    app.post(path)
        .key(user)
        .json(&json!({ "podcast_id": pod, "user_id": user.id, "enabled": true }))
        .send()
        .await
        .assert_ok();
}

async fn clear_auto_activate(app: &TestApp, user: &TestUser, pod: i32) {
    app.post("/api/data/adjust_ad_skip_auto_activate")
        .key(user)
        .json(&json!({ "podcast_id": pod, "user_id": user.id, "enabled": false }))
        .send()
        .await
        .assert_ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn ai_features_are_off_until_the_sidecar_is_found() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let pod = app.subscribe(&user, &app.feed("show.xml", &Feed::with_episodes("Show", 1)), 1).await;
    let episode = app.episode_id(&user, pod, "Episode 1").await;

    let status = app.get("/api/data/ai_status").key(&user).send().await.ok_json();
    assert_eq!(status["available"], false, "{status}");
    assert_eq!(status["transcription_ready"], false, "{status}");

    for path in ["/api/data/transcribe_episode", "/api/data/detect_ads"] {
        app.post(path)
            .key(&user)
            .json(&json!({ "episode_id": episode, "user_id": user.id }))
            .send()
            .await
            .assert_status(503);
    }
    let admin = app.admin().await.clone();
    app.get("/api/data/ai_models").key(&admin).send().await.assert_status(503);
}

#[tokio::test(flavor = "multi_thread")]
async fn status_reports_what_each_capability_needs() {
    let app = TestApp::new().await;
    app.connect_ai().await;
    let user = app.user("listener").await;

    let status = app.get("/api/data/ai_status").key(&user).send().await.ok_json();
    assert_eq!(status["available"], true, "{status}");
    assert_eq!(status["transcription_ready"], true, "{status}");

    use_llm(&app, "some-model").await;
    let status = app.get("/api/data/ai_status").key(&user).send().await.ok_json();
    assert_eq!(status["ad_removal_ready"], true, "{status}");
}

async fn set_ai_enabled(app: &TestApp, enabled: bool) {
    let admin = app.admin().await.clone();
    app.post("/api/data/ai_enabled").key(&admin).json(&json!({ "enabled": enabled })).send().await.assert_ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_ai_off_hides_and_blocks_it_with_the_sidecar_connected() {
    let s = show().await;
    set_ai_enabled(&s.app, false).await;

    let status = s.app.get("/api/data/ai_status").key(&s.user).send().await.ok_json();
    assert_eq!(status["available"], false, "{status}");
    assert_eq!(status["enabled"], false, "{status}");
    assert_eq!(status["connected"], true, "{status}");
    for path in ["/api/data/transcribe_episode", "/api/data/detect_ads"] {
        s.app.post(path)
            .key(&s.user)
            .json(&json!({ "episode_id": s.episode, "user_id": s.user.id }))
            .send()
            .await
            .assert_status(503);
    }

    set_ai_enabled(&s.app, true).await;
    let status = s.app.get("/api/data/ai_status").key(&s.user).send().await.ok_json();
    assert_eq!(status["available"], true, "{status}");
    start_transcript(&s.app, &s.user, s.episode, false).await;
    wait_for_transcript(&s.app, &s.user, s.episode, "complete").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn opted_in_podcasts_are_not_transcribed_while_ai_is_off() {
    let s = show().await;
    set_flag(&s.app, &s.user, s.pod, "/api/data/adjust_auto_transcribe").await;
    set_ai_enabled(&s.app, false).await;

    let first = s.app.fixtures().url("audio/ep1.mp3");
    let second = s.app.fixtures().serve("audio/ep2.mp3", Fixture::new("audio/mpeg", mp3_bytes()));
    let feed = Feed::new(&format!("AI Show {}", s.app.tag))
        .episode(Episode::new(1).enclosure(&first))
        .episode(Episode::new(2).enclosure(&second));
    s.app.feed("show.xml", &feed);
    s.app.refresh().await;
    let fresh = s.app.episode_id(&s.user, s.pod, "Episode 2").await;

    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(transcript(&s.app, &s.user, fresh).await, Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transcript_is_made_from_the_episode_audio_and_stored() {
    let s = show().await;
    use_llm(&s.app, "unused").await;
    start_transcript(&s.app, &s.user, s.episode, false).await;

    let t = wait_for_transcript(&s.app, &s.user, s.episode, "complete").await;
    assert!(t["full_text"].as_str().unwrap().contains(SPONSOR_LINE), "{t}");
    assert_eq!(t["language"], "en");
    let segments: Value = serde_json::from_str(t["segments"].as_str().unwrap()).unwrap();
    assert_eq!(segments.as_array().unwrap().len(), 3, "{segments}");

    let suffix = format!("/{}.mp3", s.episode);
    let request = s.app.env.ai.requests("/transcribe")
        .into_iter()
        .find(|r| r.body["file_path"].as_str().is_some_and(|p| p.ends_with(&suffix)))
        .expect("the sidecar was asked");
    assert_eq!(request.audio.as_deref(), Some(mp3_bytes().as_slice()), "it could read the episode's audio");
    assert_eq!(request.body["model"], format!("whisper-{}", s.app.tag), "the chosen model is used");
    assert_gone(std::path::Path::new(request.body["file_path"].as_str().unwrap()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_transcript_is_not_made_again_unless_forced() {
    let s = show().await;
    use_llm(&s.app, "unused").await;
    let suffix = format!("/{}.mp3", s.episode);
    let asked = |app: &TestApp| {
        app.env.ai.requests("/transcribe")
            .iter()
            .filter(|r| r.body["file_path"].as_str().is_some_and(|p| p.ends_with(&suffix)))
            .count()
    };

    start_transcript(&s.app, &s.user, s.episode, false).await;
    wait_for_transcript(&s.app, &s.user, s.episode, "complete").await;
    assert_eq!(asked(&s.app), 1);

    start_transcript(&s.app, &s.user, s.episode, false).await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(asked(&s.app), 1);

    start_transcript(&s.app, &s.user, s.episode, true).await;
    eventually("transcribed again", || async { (asked(&s.app) == 2).then_some(()) }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sidecar_failure_marks_the_transcript_failed() {
    let s = show_with_audio(AUDIO_ERROR.to_vec()).await;
    start_transcript(&s.app, &s.user, s.episode, false).await;
    wait_for_transcript(&s.app, &s.user, s.episode, "failed").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sidecar_crash_mid_job_marks_the_transcript_failed() {
    let s = show_with_audio(AUDIO_CRASH.to_vec()).await;
    start_transcript(&s.app, &s.user, s.episode, false).await;
    wait_for_transcript(&s.app, &s.user, s.episode, "failed").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transcript_can_be_retried_after_a_failure() {
    let s = show_with_audio(AUDIO_ERROR.to_vec()).await;
    start_transcript(&s.app, &s.user, s.episode, false).await;
    wait_for_transcript(&s.app, &s.user, s.episode, "failed").await;

    s.app.fixtures().serve("audio/ep1.mp3", Fixture::new("audio/mpeg", mp3_bytes()));
    start_transcript(&s.app, &s.user, s.episode, false).await;
    wait_for_transcript(&s.app, &s.user, s.episode, "complete").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transcript_cut_off_by_a_restart_can_be_started_again() {
    let s = show().await;
    use_llm(&s.app, "unused").await;
    exec(&s.app, &format!(
        r#"INSERT INTO "EpisodeTranscripts" (EpisodeID, Source, Status) VALUES ({}, 'generated', 'running')"#,
        s.episode,
    ))
    .await;
    assert_eq!(transcript(&s.app, &s.user, s.episode).await["status"], "running");

    pinepods_api::services::transcription::fail_interrupted(s.app.db()).await.unwrap();
    assert_eq!(transcript(&s.app, &s.user, s.episode).await["status"], "failed");

    start_transcript(&s.app, &s.user, s.episode, false).await;
    wait_for_transcript(&s.app, &s.user, s.episode, "complete").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn other_users_cannot_process_your_episodes() {
    let s = show().await;
    let other = s.app.user("other").await;
    for (who, target) in [(&other, s.user.id), (&other, other.id)] {
        let resp = s.app.post("/api/data/transcribe_episode")
            .key(who)
            .json(&json!({ "episode_id": s.episode, "user_id": target }))
            .send()
            .await;
        assert!(!resp.is_success(), "got {}", resp.status);
    }
    assert_eq!(transcript(&s.app, &s.user, s.episode).await, Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn detecting_ads_transcribes_first_and_stores_the_ad_times() {
    let s = show().await;
    use_llm(&s.app, &format!("llm-{}", s.app.tag)).await;
    start_detection(&s.app, &s.user, s.episode).await;

    let ads = wait_for_ads(&s.app, &s.user, s.episode).await;
    assert_eq!(ads.len(), 1, "{ads:?}");
    assert_eq!(ads[0]["start_time"], 10.0);
    assert_eq!(ads[0]["end_time"], 20.0);
    assert_eq!(wait_for_transcript(&s.app, &s.user, s.episode, "complete").await["language"], "en");

    let model = format!("llm-{}", s.app.tag);
    let asked = s.app.env.ai.requests("/detect_ads");
    let request = asked.iter().find(|r| r.body["llm"]["model"] == model.as_str()).expect("asked the LLM");
    assert_eq!(request.body["llm"]["backend"], "local");
    assert_eq!(request.body["segments"].as_array().unwrap().len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_episode_list_and_page_show_the_ad_summary() {
    async fn listed(s: &Show) -> Value {
        s.app.get("/api/data/podcast_episodes")
            .key(&s.user)
            .query("user_id", s.user.id)
            .query("podcast_id", s.pod)
            .send().await.ok_json()
    }
    let s = show().await;

    // Not detected yet: no summary.
    let before = listed(&s).await;
    let e = &before["episodes"][0];
    assert_eq!(e["ads_detected"], false, "{e}");
    assert_eq!(e["ad_count"], 0, "{e}");

    use_llm(&s.app, &format!("llm-{}", s.app.tag)).await;
    start_detection(&s.app, &s.user, s.episode).await;
    let ads = wait_for_ads(&s.app, &s.user, s.episode).await;

    let after = listed(&s).await;
    let e = &after["episodes"][0];
    assert_eq!(e["ads_detected"], true, "{e}");
    assert_eq!(e["ads_found"], 1, "{e}");
    assert_eq!(e["ad_count"], 1, "{e}");
    assert_eq!(e["ad_seconds"], 10.0, "{e}");
    assert_eq!(e["audio_duration"], 30.0, "{e}");

    let meta = s.app.post("/api/data/get_episode_metadata")
        .key(&s.user)
        .json(&json!({ "episode_id": s.episode, "user_id": s.user.id }))
        .send().await.ok_json();
    let ep = &meta["episode"];
    assert_eq!(ep["ads_detected"], true, "{ep}");
    assert_eq!(ep["ad_count"], 1, "{ep}");
    assert_eq!(ep["ad_seconds"], 10.0, "{ep}");
    assert_eq!(ep["audio_duration"], 30.0, "{ep}");

    // Waiting for confirmation: not skipped, and counted as such.
    clear_auto_activate(&s.app, &s.user, s.pod).await;
    let waiting = listed(&s).await;
    let e = &waiting["episodes"][0];
    assert_eq!(e["ads_pending"], 1, "{e}");
    assert_eq!(e["ad_count"], 0, "{e}");

    // A rejected ad isn't skipped, so nothing is cut, but it was still found.
    s.app.post("/api/data/adjust_ad_segment_review")
        .key(&s.user)
        .json(&json!({ "segment_id": ads[0]["segment_id"], "user_id": s.user.id, "status": "rejected" }))
        .send()
        .await
        .assert_ok();
    let rejected = listed(&s).await;
    let e = &rejected["episodes"][0];
    assert_eq!(e["ads_found"], 1, "{e}");
    assert_eq!(e["ad_count"], 0, "{e}");
    assert_eq!(e["ad_seconds"], 0.0, "{e}");
    assert_eq!(e["ads_pending"], 0, "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_span_covering_most_of_the_episode_is_ignored() {
    let s = show().await;
    use_llm(&s.app, MODEL_WHOLE_EPISODE).await;
    start_detection(&s.app, &s.user, s.episode).await;

    let scanned = format!(r#"SELECT COUNT(*) FROM "Episodes" WHERE EpisodeID = {} AND AdsDetected = TRUE"#, s.episode);
    eventually("scan finished", || async { (int(&s.app, &scanned).await == Some(1)).then_some(()) }).await;
    assert!(segments(&s.app, &s.user, s.episode, "ad").await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn with_auto_activate_off_ads_wait_for_confirmation_and_each_user_decides() {
    let s = show().await;
    use_llm(&s.app, "llm").await;
    let partner = s.app.user("partner").await;
    let feed_url = s.app.fixtures().url("show.xml");
    let partner_pod = s.app.subscribe(&partner, &feed_url, 1).await;
    clear_auto_activate(&s.app, &s.user, s.pod).await;
    clear_auto_activate(&s.app, &partner, partner_pod).await;

    start_detection(&s.app, &s.user, s.episode).await;
    let ads = wait_for_ads(&s.app, &s.user, s.episode).await;
    assert_eq!(ads[0]["status"], "pending", "{ads:?}");
    let segment = ads[0]["segment_id"].as_i64().unwrap();

    s.app.post("/api/data/adjust_ad_segment_review")
        .key(&s.user)
        .json(&json!({ "segment_id": segment, "user_id": s.user.id, "status": "confirmed" }))
        .send()
        .await
        .assert_ok();

    assert_eq!(segments(&s.app, &s.user, s.episode, "ad").await[0]["status"], "confirmed");
    assert_eq!(segments(&s.app, &partner, s.episode, "ad").await[0]["status"], "pending");
}

#[tokio::test(flavor = "multi_thread")]
async fn ads_are_skipped_by_default_until_a_user_rejects_them() {
    let s = show().await;
    use_llm(&s.app, "llm").await;

    start_detection(&s.app, &s.user, s.episode).await;
    let ads = wait_for_ads(&s.app, &s.user, s.episode).await;
    assert_eq!(ads[0]["status"], "active", "{ads:?}");

    s.app.post("/api/data/adjust_ad_segment_review")
        .key(&s.user)
        .json(&json!({ "segment_id": ads[0]["segment_id"], "user_id": s.user.id, "status": "rejected" }))
        .send()
        .await
        .assert_ok();
    assert_eq!(segments(&s.app, &s.user, s.episode, "ad").await[0]["status"], "rejected");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_needs_a_real_decision() {
    let s = show().await;
    use_llm(&s.app, "llm").await;
    start_detection(&s.app, &s.user, s.episode).await;
    let ads = wait_for_ads(&s.app, &s.user, s.episode).await;

    let resp = s.app.post("/api/data/adjust_ad_segment_review")
        .key(&s.user)
        .json(&json!({ "segment_id": ads[0]["segment_id"], "user_id": s.user.id, "status": "whatever" }))
        .send()
        .await;
    assert!(!resp.is_success(), "got {}", resp.status);
    assert_eq!(segments(&s.app, &s.user, s.episode, "ad").await[0]["status"], "active");
}

#[tokio::test(flavor = "multi_thread")]
async fn new_episodes_are_transcribed_and_scanned_when_the_podcast_opts_in() {
    let s = show().await;
    use_llm(&s.app, "llm").await;
    set_flag(&s.app, &s.user, s.pod, "/api/data/adjust_auto_transcribe").await;
    set_flag(&s.app, &s.user, s.pod, "/api/data/adjust_auto_ad_detect").await;

    let first = s.app.fixtures().url("audio/ep1.mp3");
    let second = s.app.fixtures().serve("audio/ep2.mp3", Fixture::new("audio/mpeg", mp3_bytes()));
    let feed = Feed::new(&format!("AI Show {}", s.app.tag))
        .episode(Episode::new(1).enclosure(&first))
        .episode(Episode::new(2).enclosure(&second));
    s.app.feed("show.xml", &feed);
    s.app.refresh().await;
    let fresh = s.app.episode_id(&s.user, s.pod, "Episode 2").await;

    wait_for_transcript(&s.app, &s.user, fresh, "complete").await;
    wait_for_ads(&s.app, &s.user, fresh).await;
    assert_eq!(transcript(&s.app, &s.user, s.episode).await, Value::Null, "older episodes are left alone");
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_runs_for_podcasts_that_did_not_opt_in() {
    let s = show().await;
    use_llm(&s.app, "llm").await;
    let first = s.app.fixtures().url("audio/ep1.mp3");
    let second = s.app.fixtures().serve("audio/ep2.mp3", Fixture::new("audio/mpeg", mp3_bytes()));
    let feed = Feed::new(&format!("AI Show {}", s.app.tag))
        .episode(Episode::new(1).enclosure(&first))
        .episode(Episode::new(2).enclosure(&second));
    s.app.feed("show.xml", &feed);
    s.app.refresh().await;
    let fresh = s.app.episode_id(&s.user, s.pod, "Episode 2").await;

    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(transcript(&s.app, &s.user, fresh).await, Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_the_api_key_blank_keeps_it_and_clearing_removes_it() {
    let app = TestApp::new().await;
    let admin = app.admin().await.clone();
    let save = |extra: Value| {
        let mut body = json!({ "transcription_model": "base", "llm_backend": "remote", "llm_url": "https://llm.example.invalid" });
        body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        app.post("/api/data/ai_settings").key(&admin).json(&body)
    };
    let has_key = || async {
        app.get("/api/data/ai_settings").key(&admin).send().await.ok_json()["settings"]["has_api_key"].clone()
    };

    save(json!({ "llm_api_key": "first-key" })).send().await.assert_ok();
    assert_eq!(has_key().await, true);
    save(json!({})).send().await.assert_ok();
    assert_eq!(has_key().await, true);
    save(json!({ "clear_api_key": true })).send().await.assert_ok();
    assert_eq!(has_key().await, false);
}

#[tokio::test(flavor = "multi_thread")]
async fn admins_can_list_and_pull_models() {
    let app = TestApp::new().await;
    app.connect_ai().await;
    let admin = app.admin().await.clone();

    let body = app.get("/api/data/ai_models").key(&admin).send().await.ok_json();
    assert_eq!(body["models"]["whisper"], json!(["base"]));
    assert_eq!(body["models"]["disk"]["free"], 60);

    let model = format!("pulled-{}", app.tag);
    let started = app.post("/api/data/ai_pull_model")
        .key(&admin)
        .json(&json!({ "kind": "whisper", "model": model }))
        .send()
        .await
        .ok_json();
    assert!(started["task_id"].is_string(), "{started}");
    let sidecar = app.env.ai.clone();
    eventually("the sidecar was asked to pull", || {
        let sidecar = sidecar.clone();
        let model = model.clone();
        async move { sidecar.requests("/models/pull").iter().any(|r| r.body["model"] == model.as_str()).then_some(()) }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn silence_in_a_download_is_found_and_offered_as_skips() {
    let s = show_with_audio(wav_with_gap(3, 4)).await;
    s.app.post("/api/data/adjust_silence_trim")
        .key(&s.user)
        .json(&json!({ "podcast_id": s.pod, "user_id": s.user.id, "enabled": true, "threshold": 2 }))
        .send()
        .await
        .assert_ok();
    s.app.post("/api/data/download_podcast")
        .key(&s.user)
        .json(&json!({ "episode_id": s.episode, "user_id": s.user.id }))
        .send()
        .await
        .assert_ok();

    let gaps = eventually("silence detected", || async {
        let gaps = segments(&s.app, &s.user, s.episode, "silence").await;
        (!gaps.is_empty()).then_some(gaps)
    })
    .await;
    assert_eq!(gaps.len(), 1, "one gap in this audio: {gaps:?}");
    let start = gaps[0]["start_time"].as_f64().unwrap();
    let end = gaps[0]["end_time"].as_f64().unwrap();
    assert!((2.5..=3.5).contains(&start), "gap starts at 3s: {gaps:?}");
    assert!((6.5..=7.5).contains(&end), "gap ends at 7s: {gaps:?}");
}

/// Runs `start` and follows the task of `task_type` about the show's episode until it finishes:
/// the texts it showed, in order and without repeats, and the details of its last update.
async fn watch_task(s: &Show, task_type: &str, start: impl std::future::Future<Output = ()>) -> (Vec<String>, Value) {
    let mut updates = s.app.state.task_manager.subscribe_to_progress();
    start.await;
    let mut texts: Vec<String> = Vec::new();
    loop {
        let update = tokio::time::timeout(std::time::Duration::from_secs(60), updates.recv())
            .await
            .expect("the task finishes")
            .expect("task updates");
        if update.task_type != task_type || update.item_id != Some(s.episode) {
            continue;
        }
        if let Some(text) = update.details["status_text"].as_str() {
            if texts.last().map(String::as_str) != Some(text) {
                texts.push(text.to_string());
            }
        }
        if update.completed_at.is_some() {
            return (texts, update.details);
        }
    }
}

/// Starts an ad detection on the show's episode and follows its task until it finishes.
async fn watch_detection(s: &Show) -> (Vec<String>, Value) {
    watch_task(s, "detect_ads", start_detection(&s.app, &s.user, s.episode)).await
}

/// Starts a transcription of the show's episode and follows its task until it finishes.
async fn watch_transcription(s: &Show) -> (Vec<String>, Value) {
    watch_task(s, "transcribe_episode", start_transcript(&s.app, &s.user, s.episode, false)).await
}

#[tokio::test(flavor = "multi_thread")]
async fn detecting_ads_without_a_transcript_shows_the_transcription_as_its_first_step() {
    let s = show().await;
    use_llm(&s.app, &format!("llm-{}", s.app.tag)).await;
    let (texts, _) = watch_detection(&s).await;

    let at = |text: &str| texts.iter().position(|t| t == text).unwrap_or_else(|| panic!("no {text:?} in {texts:?}"));
    assert!(at("Step 1 of 2: Transcribing…") < at("Step 2 of 2: Detecting ads…"), "{texts:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn detecting_ads_in_a_transcribed_episode_is_a_single_step() {
    let s = show().await;
    use_llm(&s.app, &format!("llm-{}", s.app.tag)).await;
    start_transcript(&s.app, &s.user, s.episode, false).await;
    wait_for_transcript(&s.app, &s.user, s.episode, "complete").await;

    let (texts, _) = watch_detection(&s).await;
    assert!(texts.iter().any(|t| t == "Detecting ads…"), "{texts:?}");
    assert!(!texts.iter().any(|t| t.starts_with("Step")), "{texts:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transcription_that_waits_for_another_ai_job_says_so() {
    let s = show_with_audio(AUDIO_QUEUED.to_vec()).await;
    let (texts, _) = watch_transcription(&s).await;
    let waiting = texts
        .iter()
        .position(|t| t == "Waiting for another AI job…")
        .unwrap_or_else(|| panic!("no waiting text in {texts:?}"));
    assert!(texts[waiting + 1..].iter().any(|t| t == "Transcribing…"), "{texts:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_detection_that_waits_for_another_ai_job_says_so_on_its_transcription_step() {
    let s = show_with_audio(AUDIO_QUEUED.to_vec()).await;
    use_llm(&s.app, &format!("llm-{}", s.app.tag)).await;
    let (texts, _) = watch_detection(&s).await;
    let at = |text: &str| texts.iter().position(|t| t == text).unwrap_or_else(|| panic!("no {text:?} in {texts:?}"));
    let waiting = at("Step 1 of 2: Waiting for another AI job…");
    assert!(at("Step 1 of 2: Transcribing…") < waiting, "named before the AI container answers: {texts:?}");
    assert!(texts[waiting..].iter().any(|t| t == "Step 1 of 2: Transcribing…"), "{texts:?}");
    assert!(waiting < at("Step 2 of 2: Detecting ads…"), "{texts:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_detection_that_waits_for_another_ai_job_says_so_on_its_detection_step() {
    let s = show().await;
    use_llm(&s.app, MODEL_QUEUED).await;
    start_transcript(&s.app, &s.user, s.episode, false).await;
    wait_for_transcript(&s.app, &s.user, s.episode, "complete").await;
    let (texts, _) = watch_detection(&s).await;
    let waiting = texts
        .iter()
        .position(|t| t == "Waiting for another AI job…")
        .unwrap_or_else(|| panic!("no waiting text in {texts:?}"));
    assert!(texts[waiting..].iter().any(|t| t == "Detecting ads…"), "{texts:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn ai_jobs_name_their_episode_and_podcast_like_downloads() {
    let s = show().await;
    use_llm(&s.app, &format!("llm-{}", s.app.tag)).await;
    let podcast = format!("AI Show {}", s.app.tag);
    let (_, done) = watch_detection(&s).await;
    assert_eq!(done["episode_title"], "Episode 1");
    assert_eq!(done["podcast_name"], podcast.as_str());

    // What a reloaded page reads.
    let tasks = s.app.get(&format!("/api/tasks/user/{}", s.user.id)).key(&s.user).send().await.ok_json();
    let task = tasks
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["task_type"] == "detect_ads" && t["item_id"] == s.episode)
        .expect("the task is listed");
    assert_eq!(task["episode_title"], "Episode 1");
    assert_eq!(task["podcast_name"], podcast.as_str());
}
