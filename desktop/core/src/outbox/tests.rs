use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::*;
use crate::api::{EpisodeKey, HttpApi};

fn key(id: i64) -> EpisodeKey {
    EpisodeKey {
        episode_id: id,
        is_youtube: false,
    }
}

fn progress(id: i64, position: f64, listened: f64) -> Change {
    Change::Progress(Progress {
        episode: key(id),
        position,
        listened,
        duration: Some(3600.0),
        finished: false,
        downloaded: false,
    })
}

fn finished(id: i64, position: f64) -> Change {
    Change::Progress(Progress {
        episode: key(id),
        position,
        listened: 0.0,
        duration: Some(3600.0),
        finished: true,
        downloaded: false,
    })
}

#[derive(Debug, Clone, PartialEq)]
enum Sent {
    Progress(Vec<ProgressUpdate>),
    Change(Change),
}

/// Records what it's sent; answers from `script` first, then succeeds.
#[derive(Default)]
struct Fake {
    sent: Mutex<Vec<Sent>>,
    script: Mutex<VecDeque<ApiResult<()>>>,
}

impl Fake {
    fn answering(script: Vec<ApiResult<()>>) -> Arc<Self> {
        Arc::new(Self {
            sent: Mutex::default(),
            script: Mutex::new(script.into()),
        })
    }

    fn sent(&self) -> Vec<Sent> {
        self.sent.lock().unwrap().clone()
    }

    fn answer(&self) -> ApiResult<()> {
        self.script.lock().unwrap().pop_front().unwrap_or(Ok(()))
    }
}

#[async_trait]
impl Sink for Fake {
    async fn progress(&self, _sent_at: i64, updates: &[ProgressUpdate]) -> ApiResult<()> {
        self.sent
            .lock()
            .unwrap()
            .push(Sent::Progress(updates.to_vec()));
        self.answer()
    }

    async fn change(&self, change: &Change) -> ApiResult<()> {
        self.sent.lock().unwrap().push(Sent::Change(change.clone()));
        self.answer()
    }
}

fn server_error() -> ApiError {
    ApiError::Status {
        endpoint: "/x".into(),
        status: 503,
        message: "down".into(),
    }
}

fn bad_request() -> ApiError {
    ApiError::Status {
        endpoint: "/x".into(),
        status: 400,
        message: "no such episode".into(),
    }
}

fn positions(sent: &Sent) -> Vec<(i64, f64)> {
    match sent {
        Sent::Progress(updates) => updates.iter().map(|u| (u.episode_id, u.position)).collect(),
        Sent::Change(_) => panic!("expected progress, got {sent:?}"),
    }
}

// The store's rules

#[test]
fn repeated_progress_for_one_episode_is_one_entry() {
    let mut store = Store::default();
    store.push(progress(1, 10.0, 10.0), 1_000);
    store.push(progress(1, 25.0, 15.0), 2_000);
    store.push(progress(1, 40.0, 15.0), 3_000);
    assert_eq!(store.len(), 1);
    let update = store.entries[0].progress_update().unwrap();
    assert_eq!(update.position, 40.0);
    assert_eq!(update.at, 3_000);
    assert_eq!(update.listened, 40.0);
}

#[test]
fn an_older_observation_adds_played_time_but_keeps_the_newer_position() {
    let mut store = Store::default();
    store.push(progress(1, 40.0, 5.0), 3_000);
    store.push(progress(1, 10.0, 5.0), 1_000);
    let update = store.entries[0].progress_update().unwrap();
    assert_eq!(
        (update.position, update.at, update.listened),
        (40.0, 3_000, 10.0)
    );
}

#[test]
fn a_finished_report_is_not_folded_into() {
    let mut store = Store::default();
    store.push(finished(1, 3600.0), 1_000);
    store.push(progress(1, 30.0, 30.0), 2_000);
    assert_eq!(store.len(), 2);
    let batch = store.next_batch();
    assert!(batch[0].progress_update().unwrap().finished);
    assert_eq!(batch[1].progress_update().unwrap().position, 30.0);
}

#[test]
fn the_last_flag_change_wins() {
    let mut store = Store::default();
    store.push(
        Change::Saved {
            episode: key(1),
            saved: true,
        },
        1,
    );
    store.push(
        Change::Played {
            episode: key(1),
            played: true,
        },
        2,
    );
    store.push(
        Change::Saved {
            episode: key(1),
            saved: false,
        },
        3,
    );
    store.push(
        Change::Saved {
            episode: key(2),
            saved: true,
        },
        4,
    );
    let kinds: Vec<_> = store.entries.iter().map(|e| e.change.clone()).collect();
    assert_eq!(
        kinds,
        vec![
            Change::Played {
                episode: key(1),
                played: true
            },
            Change::Saved {
                episode: key(1),
                saved: false
            },
            Change::Saved {
                episode: key(2),
                saved: true
            },
        ]
    );
}

#[test]
fn unqueueing_drops_a_waiting_move_to_the_top() {
    let mut store = Store::default();
    store.push(Change::QueueTop { episode: key(1) }, 1);
    store.push(
        Change::Queued {
            episode: key(1),
            queued: false,
        },
        2,
    );
    assert_eq!(
        store.entries.iter().map(|e| &e.change).collect::<Vec<_>>(),
        vec![&Change::Queued {
            episode: key(1),
            queued: false
        }]
    );
}

#[test]
fn batches_take_leading_progress_together_and_other_changes_alone() {
    let mut store = Store::default();
    store.push(progress(1, 1.0, 0.0), 1);
    store.push(progress(2, 2.0, 0.0), 2);
    store.push(
        Change::Saved {
            episode: key(3),
            saved: true,
        },
        3,
    );
    store.push(progress(4, 4.0, 0.0), 4);
    assert_eq!(store.next_batch().len(), 2);
    let first_two = store.next_batch();
    store.settle(&first_two);
    let next = store.next_batch();
    assert_eq!(next.len(), 1);
    assert!(matches!(next[0].change, Change::Saved { .. }));
}

#[test]
fn progress_that_moved_on_during_a_send_stays_less_what_was_delivered() {
    let mut store = Store::default();
    store.push(progress(1, 10.0, 10.0), 1_000);
    let sent = store.next_batch();
    // Played on while the request was out.
    store.push(progress(1, 25.0, 15.0), 2_000);
    store.settle(&sent);
    assert_eq!(store.len(), 1);
    let left = store.entries[0].progress_update().unwrap();
    assert_eq!((left.position, left.listened), (25.0, 15.0));
}

#[test]
fn the_store_survives_a_round_trip_through_json() {
    let mut store = Store::default();
    store.push(progress(1, 10.0, 3.0), 1);
    store.push(Change::QueueTop { episode: key(2) }, 2);
    let json = serde_json::to_string(&store).unwrap();
    let back: Store = serde_json::from_str(&json).unwrap();
    assert_eq!(back, store);
}

// Sending

#[tokio::test]
async fn flushes_in_the_order_changes_were_made() {
    let fake = Fake::answering(vec![]);
    let outbox = Outbox::open(fake.clone(), None);
    outbox.push_at(progress(1, 10.0, 0.0), 1);
    outbox.push_at(
        Change::Played {
            episode: key(2),
            played: true,
        },
        2,
    );
    outbox.push_at(progress(3, 30.0, 0.0), 3);
    assert_eq!(outbox.flush().await, Flushed::Done);
    let sent = fake.sent();
    assert_eq!(sent.len(), 3);
    assert_eq!(positions(&sent[0]), vec![(1, 10.0)]);
    assert_eq!(
        sent[1],
        Sent::Change(Change::Played {
            episode: key(2),
            played: true
        })
    );
    assert_eq!(positions(&sent[2]), vec![(3, 30.0)]);
    assert!(outbox.is_empty());
}

#[tokio::test]
async fn an_unreachable_server_keeps_everything_for_a_retry() {
    let fake = Fake::answering(vec![Err(server_error())]);
    let outbox = Outbox::open(fake.clone(), None);
    let id = outbox.push_at(progress(1, 10.0, 0.0), 1);
    outbox.push_at(
        Change::Saved {
            episode: key(2),
            saved: true,
        },
        2,
    );
    assert!(matches!(outbox.flush().await, Flushed::Stopped(_)));
    assert_eq!(outbox.len(), 2);
    assert_eq!(outbox.outcome(id), Outcome::Waiting);
    // Nothing after the failure was tried.
    assert_eq!(fake.sent().len(), 1);

    assert_eq!(outbox.flush().await, Flushed::Done);
    assert!(outbox.is_empty());
    assert_eq!(outbox.outcome(id), Outcome::Delivered);
    assert_eq!(fake.sent().len(), 3);
}

#[tokio::test]
async fn a_refused_change_is_dropped_and_the_rest_go_on() {
    let fake = Fake::answering(vec![Err(bad_request())]);
    let outbox = Outbox::open(fake.clone(), None);
    let refused = outbox.push_at(
        Change::Saved {
            episode: key(1),
            saved: true,
        },
        1,
    );
    let next = outbox.push_at(
        Change::Saved {
            episode: key(2),
            saved: true,
        },
        2,
    );
    assert_eq!(outbox.flush().await, Flushed::Done);
    assert!(matches!(outbox.outcome(refused), Outcome::Refused(_)));
    assert_eq!(outbox.outcome(next), Outcome::Delivered);
}

#[tokio::test]
async fn a_rejected_key_stops_without_dropping() {
    let fake = Fake::answering(vec![Err(ApiError::Unauthorized)]);
    let outbox = Outbox::open(fake.clone(), None);
    outbox.push_at(
        Change::Saved {
            episode: key(1),
            saved: true,
        },
        1,
    );
    assert!(matches!(outbox.flush().await, Flushed::Stopped(_)));
    assert_eq!(outbox.len(), 1);
}

#[tokio::test]
async fn repeated_progress_sends_once_with_the_latest_position() {
    let fake = Fake::answering(vec![]);
    let outbox = Outbox::open(fake.clone(), None);
    for (i, pos) in [15.0, 30.0, 45.0, 60.0].into_iter().enumerate() {
        outbox.push_at(progress(7, pos, 15.0), i as i64 * 15_000);
    }
    outbox.flush().await;
    let sent = fake.sent();
    assert_eq!(sent.len(), 1);
    let Sent::Progress(updates) = &sent[0] else {
        panic!()
    };
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].position, 60.0);
    assert_eq!(updates[0].at, 45_000);
    assert_eq!(updates[0].listened, 60.0);
}

#[tokio::test]
async fn changes_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE);
    {
        let offline = Outbox::open(
            Fake::answering(vec![Err(server_error())]),
            Some(path.clone()),
        );
        offline.push_at(progress(1, 120.0, 60.0), 5);
        offline.push_at(
            Change::Queued {
                episode: key(2),
                queued: true,
            },
            6,
        );
        offline.flush().await;
        assert_eq!(offline.len(), 2);
    }
    let fake = Fake::answering(vec![]);
    let reopened = Outbox::open(fake.clone(), Some(path.clone()));
    assert_eq!(reopened.len(), 2);
    // New ids don't collide with the reloaded ones.
    let id = reopened.push_at(
        Change::Saved {
            episode: key(3),
            saved: true,
        },
        7,
    );
    assert_eq!(reopened.len(), 3);
    assert_eq!(reopened.flush().await, Flushed::Done);
    assert_eq!(reopened.outcome(id), Outcome::Delivered);
    let sent = fake.sent();
    assert_eq!(positions(&sent[0]), vec![(1, 120.0)]);
    assert!(matches!(&sent[0], Sent::Progress(u) if u[0].at == 5));
    assert_eq!(sent.len(), 3);
    // Delivered, so nothing is left on disk either.
    assert!(Outbox::open(Fake::answering(vec![]), Some(path)).is_empty());
}

#[tokio::test]
async fn an_unreadable_file_is_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE);
    std::fs::write(&path, b"{not json").unwrap();
    let outbox = Outbox::open(Fake::answering(vec![]), Some(path.clone()));
    assert!(outbox.is_empty());
    assert!(path.with_extension("bad").exists());
}

#[tokio::test(start_paused = true)]
async fn the_background_sender_retries_until_the_server_answers() {
    let fake = Fake::answering(vec![Err(server_error()), Err(server_error())]);
    let outbox = Outbox::start(fake.clone(), None);
    let id = outbox.push(progress(1, 10.0, 0.0));
    for _ in 0..50 {
        if outbox.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    assert_eq!(outbox.outcome(id), Outcome::Delivered);
    assert_eq!(fake.sent().len(), 3);
}

#[tokio::test]
async fn the_waiting_count_follows_changes() {
    let outbox = Outbox::open(Fake::answering(vec![]), None);
    let count = outbox.subscribe();
    outbox.push(progress(1, 1.0, 0.0));
    outbox.push(Change::Saved {
        episode: key(1),
        saved: true,
    });
    assert_eq!(*count.borrow(), 2);
    outbox.flush().await;
    assert_eq!(*count.borrow(), 0);
}

// The real API

#[tokio::test]
async fn progress_posts_with_timestamps_and_falls_back_on_old_servers() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/data/progress"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"results": []})))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/data/progress"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/data/record_listen_duration"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/data/increment_listen_time/5"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .expect(2)
        .mount(&server)
        .await;

    let api = Arc::new(HttpApi::new(
        crate::api::http::build_media_client().unwrap(),
        &server.uri(),
        "k".into(),
        5,
    ));
    let outbox = Outbox::open(Arc::new(ApiSink::new(api)), None);
    outbox.push_at(progress(1, 42.0, 7.0), 1_000);
    assert_eq!(outbox.flush().await, Flushed::Done);

    let requests = server.received_requests().await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert_eq!(body["client"], "desktop");
    assert_eq!(body["updates"][0]["episode_id"], 1);
    assert_eq!(body["updates"][0]["position"], 42.0);
    assert_eq!(body["updates"][0]["at"], 1_000);
    assert!(body["sent_at"].as_i64().unwrap() > 1_000);

    // The next server answers 404: positions and whole minutes go the old way.
    outbox.push_at(progress(2, 90.0, 130.0), 2_000);
    assert_eq!(outbox.flush().await, Flushed::Done);
    let requests = server.received_requests().await.unwrap();
    let old: serde_json::Value = serde_json::from_slice(
        &requests
            .iter()
            .find(|r| r.url.path() == "/api/data/record_listen_duration")
            .unwrap()
            .body,
    )
    .unwrap();
    assert_eq!(old["episode_id"], 2);
    assert_eq!(old["listen_duration"], 90.0);
}

/// Answers a progress report by which episodes are in it.
struct Judge(fn(&[i64]) -> wiremock::ResponseTemplate);

impl wiremock::Respond for Judge {
    fn respond(&self, request: &wiremock::Request) -> wiremock::ResponseTemplate {
        (self.0)(&episodes_in(request))
    }
}

fn episodes_in(request: &wiremock::Request) -> Vec<i64> {
    let body: serde_json::Value = request.body_json().unwrap();
    let updates = body["updates"].as_array().unwrap();
    updates
        .iter()
        .map(|u| u["episode_id"].as_i64().unwrap())
        .collect()
}

async fn judged(judge: fn(&[i64]) -> wiremock::ResponseTemplate) -> (wiremock::MockServer, Outbox) {
    use wiremock::matchers::path;
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(path("/api/data/progress"))
        .respond_with(Judge(judge))
        .mount(&server)
        .await;
    let api = Arc::new(HttpApi::new(
        crate::api::http::build_media_client().unwrap(),
        &server.uri(),
        "k".into(),
        5,
    ));
    (server, Outbox::open(Arc::new(ApiSink::new(api)), None))
}

fn ok() -> wiremock::ResponseTemplate {
    wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({"results": []}))
}

#[tokio::test]
async fn one_refused_report_does_not_take_the_others_with_it() {
    let (server, outbox) = judged(|episodes| {
        if episodes.contains(&2) {
            wiremock::ResponseTemplate::new(422)
        } else {
            ok()
        }
    })
    .await;
    let ids: Vec<u64> = (1..=5)
        .map(|n| outbox.push_at(progress(n, 10.0, 1.0), n))
        .collect();
    assert_eq!(outbox.flush().await, Flushed::Done);

    let outcomes: Vec<bool> = ids
        .iter()
        .map(|id| outbox.outcome(*id) == Outcome::Delivered)
        .collect();
    assert_eq!(outcomes, [true, false, true, true, true]);
    let mut taken: Vec<i64> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(episodes_in)
        .filter(|episodes| !episodes.contains(&2))
        .flatten()
        .collect();
    taken.sort();
    assert_eq!(taken, [1, 3, 4, 5]);
}

#[tokio::test]
async fn only_a_real_refusal_drops_a_change() {
    let answers: [fn(&[i64]) -> wiremock::ResponseTemplate; 7] = [
        |_| wiremock::ResponseTemplate::new(401),
        |_| wiremock::ResponseTemplate::new(403),
        |_| wiremock::ResponseTemplate::new(408),
        |_| wiremock::ResponseTemplate::new(429),
        |_| wiremock::ResponseTemplate::new(500),
        |_| wiremock::ResponseTemplate::new(503),
        // An access proxy's sign-in page, or a hotel's.
        |_| wiremock::ResponseTemplate::new(200).set_body_raw("<html>Sign in</html>", "text/html"),
    ];
    for (n, answer) in answers.into_iter().enumerate() {
        let (_server, outbox) = judged(answer).await;
        let id = outbox.push_at(progress(1, 10.0, 1.0), 1);
        assert!(
            matches!(outbox.flush().await, Flushed::Stopped(_)),
            "answer {n}"
        );
        assert_eq!(outbox.outcome(id), Outcome::Waiting, "answer {n}");
    }
}

#[test]
fn waiting_queue_changes_apply_to_the_queue_as_last_seen() {
    let api = HttpApi::new(
        crate::api::http::build_media_client().unwrap(),
        "http://127.0.0.1:1",
        "k".into(),
        5,
    );
    let outbox = Outbox::open(Arc::new(ApiSink::new(Arc::new(api))), None);
    for (episode, queued) in [(key(2), false), (key(4), true)] {
        outbox.push(Change::Queued { episode, queued });
    }
    outbox.push(Change::QueueTop { episode: key(3) });
    let mut order = vec![key(1), key(2), key(3)];
    outbox.apply_to_queue(&mut order);
    assert_eq!(order, [key(3), key(1), key(4)]);
}
