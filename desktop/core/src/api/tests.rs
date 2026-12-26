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

#[tokio::test]
async fn sets_and_clears_a_podcast_speed() {
    let (server, api) = api().await;
    Mock::given(method("POST"))
        .and(path("/api/data/podcast/set_playback_speed"))
        .and(body_json(
            json!({"user_id": USER, "podcast_id": 3, "playback_speed": 1.5}),
        ))
        .respond_with(ok(json!({"detail": "ok"})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/data/clear_podcast_playback_speed"))
        .and(body_json(json!({"user_id": USER, "podcast_id": 3})))
        .respond_with(ok(json!({"message": "ok"})))
        .expect(1)
        .mount(&server)
        .await;
    api.set_podcast_speed(3, Some(1.5)).await.unwrap();
    api.set_podcast_speed(3, None).await.unwrap();
}

#[tokio::test]
async fn sets_skip_times() {
    let (server, api) = api().await;
    Mock::given(method("POST"))
        .and(path("/api/data/adjust_skip_times"))
        .and(body_json(
            json!({"user_id": USER, "podcast_id": 3, "start_skip": 30, "end_skip": 0}),
        ))
        .respond_with(ok(json!({"detail": "ok"})))
        .expect(1)
        .mount(&server)
        .await;
    api.set_skip_times(3, 30, -5).await.unwrap();
}

#[tokio::test]
async fn reads_and_sets_auto_download_and_notifications() {
    let (server, api) = api().await;
    Mock::given(method("POST"))
        .and(path("/api/data/get_auto_download_status"))
        .and(body_json(json!({"user_id": USER, "podcast_id": 3})))
        .respond_with(ok(json!({"auto_download": true})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/data/enable_auto_download"))
        .and(body_json(
            json!({"user_id": USER, "podcast_id": 3, "auto_download": false}),
        ))
        .respond_with(ok(json!({"detail": "ok"})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/data/podcast/notification_status"))
        .respond_with(ok(json!({"enabled": false})))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/data/podcast/toggle_notifications"))
        .and(body_json(
            json!({"user_id": USER, "podcast_id": 3, "enabled": true}),
        ))
        .respond_with(ok(json!({"detail": "ok"})))
        .expect(1)
        .mount(&server)
        .await;
    assert!(api.get_auto_download(3).await.unwrap());
    api.set_auto_download(3, false).await.unwrap();
    assert!(!api.get_podcast_notifications(3).await.unwrap());
    api.set_podcast_notifications(3, true).await.unwrap();
}

#[tokio::test]
async fn play_details_say_whether_the_speed_is_the_podcasts_own() {
    let (server, api) = api().await;
    Mock::given(method("POST"))
        .and(path("/api/data/get_play_episode_details"))
        .respond_with(ok(json!({
            "playback_speed": 1.25, "start_skip": 10, "end_skip": 0,
            "playback_speed_customized": true,
        })))
        .mount(&server)
        .await;
    let details = api.get_play_details(3, false).await.unwrap();
    assert!(details.playback_speed_customized);
    assert_eq!(details.start_skip, 10);
}

#[tokio::test]
async fn makes_a_share_link() {
    let (server, api) = api().await;
    Mock::given(method("POST"))
        .and(path("/api/data/share_episode/40"))
        .respond_with(ok(json!({"url_key": "abc123"})))
        .mount(&server)
        .await;
    assert_eq!(api.share_episode(40).await.unwrap(), "abc123");
    assert_eq!(
        api.web_url("/shared_episode/abc123"),
        format!("{}/shared_episode/abc123", server.uri())
    );
}

#[tokio::test]
async fn reads_people_and_a_person() {
    let (server, api) = api().await;
    let host = json!({
        "id": 6, "podpeople_id": null, "name": "Adam", "img": null, "href": null,
        "role": "host", "roles": ["host"], "group": null, "scope": "podcast",
        "episode_count": 705, "sources": ["feed"], "verified": true, "followed": false,
    });
    Mock::given(method("GET"))
        .and(path("/api/data/people/podcast/5"))
        .respond_with(ok(json!({"people": [host.clone()], "guests": []})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/data/people/episode/40"))
        .respond_with(ok(json!([host])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/data/people/6"))
        .respond_with(ok(json!({
            "person": {"id": 6, "name": "Adam", "img": null, "href": "https://x", "followed": false},
            "podcasts": [{"podcastid": 5, "podcastname": "The Changelog", "artworkurl": null,
                          "feedurl": "f", "roles": ["host"], "podcast_level": true, "episode_count": 3}],
            "episodes": [{"episodeid": 40, "episodetitle": "Ep", "completed": false}],
            "external_episodes": [], "refreshing": false,
        })))
        .mount(&server)
        .await;
    let credits = api.get_podcast_people(5).await.unwrap();
    assert_eq!(credits.people[0].role, "host");
    assert_eq!(credits.people[0].episode_count, 705);
    assert_eq!(api.get_episode_people(40).await.unwrap()[0].name, "Adam");
    let profile = api.get_person(6).await.unwrap();
    assert_eq!(profile.podcasts[0].podcastid, Some(5));
    assert_eq!(profile.episodes[0].episode_id, 40);
}

#[tokio::test]
async fn imports_opml_feeds_and_reads_progress() {
    let (server, api) = api().await;
    Mock::given(method("POST"))
        .and(path("/api/data/import_opml"))
        .and(body_json(
            json!({"podcasts": ["https://a/feed"], "user_id": USER}),
        ))
        .respond_with(ok(json!({"success": true})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/api/data/import_progress/{USER}")))
        .respond_with(ok(
            json!({"current": 1, "total": 3, "current_podcast": "A"}),
        ))
        .mount(&server)
        .await;
    api.import_opml(&["https://a/feed".into()]).await.unwrap();
    let progress = api.import_progress().await.unwrap();
    assert_eq!((progress.current, progress.total), (1, 3));
}

#[tokio::test]
async fn manages_users() {
    let (server, api) = api().await;
    Mock::given(method("GET"))
        .and(path("/api/data/get_user_info"))
        .respond_with(ok(json!([
            {"userid": 1, "fullname": "Background Tasks", "username": "background_tasks",
             "email": "inactive", "isadmin": 0},
            {"userid": 2, "fullname": null, "username": "sam", "email": "s@x", "isadmin": 1},
        ])))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/data/user/set_isadmin"))
        .and(body_json(json!({"user_id": 2, "isadmin": false})))
        .respond_with(ok(json!({"detail": "ok"})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/data/add_user"))
        .and(body_json(
            json!({"fullname": "A", "username": "a", "email": "a@x", "hash_pw": "h"}),
        ))
        .respond_with(ok(json!({"detail": "ok"})))
        .expect(1)
        .mount(&server)
        .await;
    let users = api.list_users().await.unwrap();
    assert!(users[0].is_background());
    assert!(users[1].isadmin);
    assert_eq!(users[1].fullname, "");
    api.set_user_admin(2, false).await.unwrap();
    api.add_user("A", "a", "a@x", "h").await.unwrap();
}

#[tokio::test]
async fn saves_queue_position() {
    let (server, api) = api().await;
    Mock::given(method("PUT"))
        .and(path("/api/data/update_queue_add_position"))
        .and(body_json(json!({"user_id": USER, "position": "top"})))
        .respond_with(ok(json!({"user_id": USER, "position": "top"})))
        .expect(1)
        .mount(&server)
        .await;
    api.set_queue_position(QueuePosition::Top).await.unwrap();
}
