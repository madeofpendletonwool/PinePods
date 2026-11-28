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
