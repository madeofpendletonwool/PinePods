//! Requests [`HttpApi`] sends, checked against a fake server.

use serde_json::json;
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::http::build_client;
use super::*;

const USER: i64 = 7;

async fn api() -> (MockServer, HttpApi) {
    let server = MockServer::start().await;
    let api = HttpApi::new(build_client().unwrap(), &server.uri(), "key".into(), USER);
    (server, api)
}

fn ok(body: serde_json::Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

#[tokio::test]
async fn creates_a_collection() {
    let (server, api) = api().await;
    Mock::given(method("POST"))
        .and(path("/api/data/collections/create"))
        .and(header("Api-Key", "key"))
        .and(body_json(json!({
            "user_id": USER,
            "name": "Road trip",
            "description": null,
            "icon": "ph-bookmark-simple",
        })))
        .respond_with(ok(json!({"detail": "ok", "collection_id": 12})))
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(api.create_collection("Road trip", None).await.unwrap(), 12);
}

#[tokio::test]
async fn renames_and_deletes_a_collection() {
    let (server, api) = api().await;
    Mock::given(method("PATCH"))
        .and(path("/api/data/collections/12"))
        .and(body_json(json!({"name": "Later", "description": ""})))
        .respond_with(ok(json!({"detail": "ok"})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/data/collections/12"))
        .respond_with(ok(json!({"detail": "ok"})))
        .expect(1)
        .mount(&server)
        .await;
    api.update_collection(12, "Later", None).await.unwrap();
    api.delete_collection(12).await.unwrap();
}

#[tokio::test]
async fn a_taken_collection_name_is_a_conflict() {
    let (server, api) = api().await;
    Mock::given(method("POST"))
        .and(path("/api/data/collections/create"))
        .respond_with(
            ResponseTemplate::new(409)
                .set_body_json(json!({"detail": "A collection with that name already exists"})),
        )
        .mount(&server)
        .await;
    let err = api.create_collection("Saved", None).await.unwrap_err();
    assert!(matches!(err, ApiError::Status { status: 409, .. }), "{err}");
}

#[tokio::test]
async fn reads_episode_collections() {
    let (server, api) = api().await;
    Mock::given(method("GET"))
        .and(path("/api/data/episode_collections/7/40"))
        .and(query_param("is_youtube", "false"))
        .respond_with(ok(json!({"collection_ids": [1, 3]})))
        .mount(&server)
        .await;
    let key = EpisodeKey {
        episode_id: 40,
        is_youtube: false,
    };
    assert_eq!(api.get_episode_collections(key).await.unwrap(), vec![1, 3]);
}

#[tokio::test]
async fn reads_ai_status_and_asks_for_a_transcript() {
    let (server, api) = api().await;
    Mock::given(method("GET"))
        .and(path("/api/data/ai_status"))
        .respond_with(ok(json!({
            "available": true, "enabled": true, "connected": true,
            "transcription_ready": true, "ad_removal_ready": false, "downloads_enabled": true,
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/data/transcribe_episode"))
        .and(body_json(
            json!({"episode_id": 40, "user_id": USER, "force": false}),
        ))
        .respond_with(ok(
            json!({"task_id": "t1", "detail": "Transcription started."}),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let status = api.get_ai_status().await.unwrap();
    assert!(status.available && status.transcription_ready);
    api.transcribe_episode(40, false).await.unwrap();
}

#[tokio::test]
async fn a_failed_transcript_fetch_is_an_error() {
    let (server, api) = api().await;
    Mock::given(method("POST"))
        .and(path("/api/data/fetch_transcript"))
        .and(body_json(json!({"url": "https://x/t.vtt"})))
        .respond_with(ok(json!({"success": false, "error": "404 from host"})))
        .mount(&server)
        .await;
    let err = api.fetch_transcript("https://x/t.vtt").await.unwrap_err();
    assert!(err.to_string().contains("404 from host"), "{err}");
}

#[tokio::test]
async fn reads_a_generated_transcript() {
    let (server, api) = api().await;
    Mock::given(method("GET"))
        .and(path("/api/data/episode_transcript"))
        .and(query_param("episode_id", "40"))
        .respond_with(ok(json!({"transcript": {
            "source": "generated", "status": "complete", "full_text": "Hi.",
            "segments": "[{\"start\":0,\"end\":1,\"text\":\"Hi.\"}]",
        }})))
        .mount(&server)
        .await;
    let stored = api.get_generated_transcript(40).await.unwrap().unwrap();
    assert!(stored.is_complete());
    let cues = crate::transcript::from_segments(stored.segments.as_deref().unwrap());
    assert_eq!(cues[0].text, "Hi.");
}

#[tokio::test]
async fn marks_many_episodes_played() {
    let (server, api) = api().await;
    Mock::given(method("POST"))
        .and(path("/api/data/bulk_mark_episodes_completed"))
        .and(body_json(
            json!({"episode_ids": [1, 2, 3], "user_id": USER, "is_youtube": false}),
        ))
        .respond_with(ok(json!({"message": "ok", "processed_count": 3})))
        .expect(1)
        .mount(&server)
        .await;
    api.mark_all_completed(&[1, 2, 3], false).await.unwrap();
    // Nothing to send for nothing.
    api.mark_all_completed(&[], false).await.unwrap();
}

#[tokio::test]
async fn history_rows_carry_when_they_were_played() {
    let (server, api) = api().await;
    Mock::given(method("GET"))
        .and(path("/api/data/user_history/7"))
        .respond_with(ok(json!({"data": [{
            "episodeid": 5, "episodetitle": "A", "listendate": "2026-11-28T03:25:40",
            "completed": false, "is_youtube": false,
        }]})))
        .mount(&server)
        .await;
    let history = api.get_history().await.unwrap();
    assert_eq!(
        history[0].listen_date.as_deref(),
        Some("2026-11-28T03:25:40")
    );
}
