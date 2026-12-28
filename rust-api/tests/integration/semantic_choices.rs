//! Searching by meaning with choices: only podcasts somebody chose, and embeddings from an
//! OpenAI-compatible server instead of the AI container.

use std::sync::{Arc, Mutex};

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
    routing::post,
    Json, Router,
};

use crate::ask::{set_enabled, setup};
use crate::harness::http::TestResponse;
use crate::harness::mock_ai::stub_vector;
use crate::harness::sql::{exec, int, text};
use crate::harness::*;
use crate::semantic_search::{excerpts, index, indexed, rows, status, switch, MOTORING};
use crate::transcript_upload::upload;

/// What an embeddings server was sent, and how it behaves.
#[derive(Clone, Default)]
struct Embeddings {
    requests: Arc<Mutex<Vec<(Option<String>, Value)>>>,
    /// Answer everything with this status.
    broken: Arc<Mutex<Option<u16>>>,
    url: String,
}

impl Embeddings {
    fn texts(&self) -> Vec<String> {
        let all = self.requests.lock().unwrap();
        all.iter().flat_map(|(_, b)| b["input"].as_array().unwrap().clone()).map(|t| t.as_str().unwrap().to_string()).collect()
    }
}

/// The stub embedder behind the OpenAI API: with the key `right`, vectors as long as asked for (4
/// if not), in reverse order. A model called `moved` is somewhere else.
async fn embeddings() -> Embeddings {
    async fn embed(State(s): State<Embeddings>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
        let key = headers.get("authorization").map(|v| v.to_str().unwrap().to_string());
        s.requests.lock().unwrap().push((key.clone(), body.clone()));
        if let Some(status) = *s.broken.lock().unwrap() {
            return (StatusCode::from_u16(status).unwrap(), "no").into_response();
        }
        if body["model"] == "moved" {
            return Redirect::temporary("/elsewhere/embeddings").into_response();
        }
        if key.as_deref() != Some("Bearer right") {
            return (StatusCode::UNAUTHORIZED, "no").into_response();
        }
        let length = body["dimensions"].as_u64().unwrap_or(4) as usize;
        let vector = |t: &Value| {
            let mut v = stub_vector(t.as_str().unwrap());
            v.resize(length, 0.0);
            v
        };
        let input = body["input"].as_array().unwrap();
        let data: Vec<Value> = input.iter().enumerate().map(|(i, t)| json!({ "index": i, "embedding": vector(t) })).rev().collect();
        Json(json!({ "data": data })).into_response()
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = Embeddings { url: format!("http://{}/v1", listener.local_addr().unwrap()), ..Default::default() };
    let app = Router::new().route("/v1/embeddings", post(embed)).route("/elsewhere/embeddings", post(embed)).with_state(server.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    server
}

async fn set_model(app: &TestApp, body: Value) -> TestResponse {
    let admin = app.admin().await.clone();
    app.post("/api/data/semantic_search/model").key(&admin).json(&body).send().await
}

fn remote(server: &Embeddings) -> Value {
    json!({ "remote": true, "url": server.url, "model": "stub", "api_key": "right" })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_server_can_make_the_vectors() {
    let s = setup().await;
    let app = &s.app;
    let server = embeddings().await;
    // No AI container is needed.
    let after = set_model(app, remote(&server)).await.ok_json();
    assert_eq!(after["supported"], true);
    let model = &after["model"];
    assert_eq!((&model["remote"], &model["model"], &model["dimensions"], &model["has_api_key"]), (&json!(true), &json!("stub"), &json!(4), &json!(true)));
    assert!(!after.to_string().contains("right"));
    assert_ne!(text(app, r#"SELECT embeddingapikey FROM "AISettings""#).await.unwrap(), "right", "stored encrypted");
    assert!(server.texts().iter().all(|t| !t.contains("engines")), "nothing is sent before it's turned on");

    switch(app, true, false).await;
    index(app).await;
    assert_eq!(rows(app).await, 2);
    assert!(excerpts(&s, &s.user, MOTORING, json!({})).await.unwrap().contains("engines and wheels"));
    assert!(server.texts().iter().any(|t| t == MOTORING));

    // Off with everything else of AI.
    let sent = server.texts().len();
    set_enabled(app, false).await;
    assert_eq!(status(app).await["state"], "waiting");
    pinepods_api::services::semantic::update_index(&app.state).await.unwrap();
    assert_eq!(server.texts().len(), sent);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_doesnt_work_isnt_saved() {
    let s = setup().await;
    let app = &s.app;
    let server = embeddings().await;
    let with = |change: Value| {
        let mut body = remote(&server);
        body.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        body
    };
    for (change, reason) in [
        (json!({ "api_key": "wrong" }), "refuses the API key"),
        (json!({ "url": "" }), "address is missing"),
        (json!({ "model": " " }), "name of the model is missing"),
        (json!({ "url": server.url.replace("/v1", "/v2") }), "no embeddings at this address"),
        // Private addresses only when they're trusted, and the text isn't sent on to other places.
        (json!({ "url": "http://192.168.77.1/v1" }), "trusted networks"),
        (json!({ "model": "moved" }), "status 307"),
    ] {
        let refused = set_model(app, with(change.clone())).await;
        refused.assert_status(400);
        assert!(refused.text().contains(reason), "{change}: {}", refused.text());
    }
    assert_eq!(server.requests.lock().unwrap().iter().filter(|(_, b)| b["model"] == "moved").count(), 1);
    assert_eq!(status(app).await["model"]["remote"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_model_needs_a_new_index() {
    let s = indexed().await;
    let app = &s.app;
    let server = embeddings().await;
    set_model(app, remote(&server)).await.assert_status(409);
    assert_eq!(status(app).await["model"]["remote"], false);
    let mut change = remote(&server);
    change["rebuild"] = json!(true);
    set_model(app, change).await.assert_ok();
    index(app).await;
    assert_eq!(rows(app).await, 2);
    assert_eq!(int(app, r#"SELECT COUNT(*) FROM "TranscriptVectors" WHERE model LIKE 'remote:stub:4:%'"#).await, Some(2));

    // The same one again, with the key that's stored: nothing to confirm.
    set_model(app, json!({ "remote": true, "url": format!("{}/embeddings/", server.url), "model": "stub" })).await.assert_ok();
    assert_eq!(rows(app).await, 2);
    // Vectors of another length are another model.
    let mut shorter = json!({ "remote": true, "url": server.url, "model": "stub", "dimensions": 6 });
    set_model(app, shorter.clone()).await.assert_status(409);
    shorter["rebuild"] = json!(true);
    assert_eq!(set_model(app, shorter).await.ok_json()["model"]["dimensions"], 6);
    index(app).await;
    assert_eq!(int(app, r#"SELECT MIN(dimensions) FROM "TranscriptVectors""#).await, Some(6));
    assert!(excerpts(&s, &s.user, MOTORING, json!({})).await.is_some());

    // And back to the container.
    set_model(app, json!({ "remote": false })).await.assert_status(409);
    set_model(app, json!({ "remote": false, "rebuild": true })).await.assert_ok();
    index(app).await;
    assert_eq!(int(app, r#"SELECT COUNT(*) FROM "TranscriptVectors" WHERE model LIKE 'container:%'"#).await, Some(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_goes_away_leaves_questions_to_words() {
    let s = setup().await;
    let app = &s.app;
    let server = embeddings().await;
    set_model(app, remote(&server)).await.assert_ok();
    switch(app, true, false).await;
    index(app).await;

    *server.broken.lock().unwrap() = Some(503);
    assert!(excerpts(&s, &s.user, "Who is Clint?", json!({})).await.unwrap().contains("Clint"));
    let asked = server.texts().len();
    assert_eq!(excerpts(&s, &s.user, MOTORING, json!({})).await, None);
    assert_eq!(server.texts().len(), asked, "left alone for a while");

    for (code, problem) in [(503, "unreachable"), (401, "refused")] {
        *server.broken.lock().unwrap() = Some(code);
        exec(app, r#"DELETE FROM "TranscriptVectors""#).await;
        pinepods_api::services::semantic::update_index(&app.state).await.unwrap();
        let now = status(app).await;
        assert_eq!((&now["state"], &now["problem"]), (&json!("indexing"), &json!(problem)), "{now}");
    }
    *server.broken.lock().unwrap() = None;
    index(app).await;
    assert_eq!(status(app).await["problem"], json!(null));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_chosen_podcasts_are_indexed() {
    let s = indexed().await;
    let app = &s.app;
    let admin = app.admin().await.clone();
    let bob = app.user("bob").await;
    let bobs = app.subscribe(&bob, &app.feed("show.xml", &Feed::with_episodes("Bread Show", 3)), 3).await;
    let choice = |user: &TestUser, pod: i32| app.get("/api/data/podcast_semantic_search").key(user).query("podcast_id", pod).send();
    let choose = |user: &TestUser, pod: i32, on: bool| {
        app.post("/api/data/podcast_semantic_search").key(user).json(&json!({ "podcast_id": pod, "enabled": on })).send()
    };
    assert_eq!(choice(&s.user, s.pod).await.ok_json(), json!({ "available": false, "enabled": false }), "all are indexed");

    let limited = app.post("/api/data/semantic_search").key(&admin).json(&json!({ "enabled": true, "chosen_only": true })).send().await.ok_json();
    assert_eq!((&limited["chosen_only"], &limited["chosen_podcasts"]), (&json!(true), &json!(0)));
    index(app).await;
    assert_eq!(rows(app).await, 0);
    assert_eq!(excerpts(&s, &s.user, MOTORING, json!({})).await, None);

    // Chosen by one who follows it, for all who do. An upload is only up to who uploaded it.
    let srt = b"1\n00:00:01,000 --> 00:00:04,000\nmy secret loaf\n";
    upload(app, &s.user, s.user.id, s.episodes[2], "talk.srt", srt).await.assert_ok();
    choose(&bob, s.pod, true).await.assert_status(404);
    choose(&bob, bobs, true).await.assert_ok();
    assert_eq!(choice(&bob, bobs).await.ok_json(), json!({ "available": true, "enabled": true }));
    assert_eq!(choice(&s.user, s.pod).await.ok_json(), json!({ "available": true, "enabled": false }));
    choice(&bob, s.pod).await.assert_status(404);
    index(app).await;
    assert_eq!(rows(app).await, 2);
    assert_eq!(status(app).await["chosen_podcasts"], 1);
    choose(&s.user, s.pod, true).await.assert_ok();
    index(app).await;
    assert_eq!(rows(app).await, 3);
    assert!(excerpts(&s, &s.user, MOTORING, json!({})).await.is_some());

    // Turning search off and on again keeps the choice; back to all of them needs none.
    switch(app, false, false).await;
    assert_eq!(switch(app, true, false).await["chosen_only"], true);
    choose(&bob, bobs, false).await.assert_ok();
    choose(&s.user, s.pod, false).await.assert_ok();
    pinepods_api::services::semantic::update_index(&app.state).await.unwrap();
    assert_eq!(rows(app).await, 0);
    app.post("/api/data/semantic_search").key(&admin).json(&json!({ "enabled": true, "chosen_only": false })).send().await.assert_ok();
    index(app).await;
    assert_eq!(rows(app).await, 3);
}
