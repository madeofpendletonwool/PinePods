//! The player against a pretend server and a silent sound device.

use std::time::Duration;

use serde_json::json;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::*;
use crate::api::HttpApi;
use crate::api::http::{build_client, build_media_client};
use crate::audio::engine::test_device;
use crate::outbox::ApiSink;

const RATE: u32 = 8_000;

fn wav(seconds: u32) -> Vec<u8> {
    let data = seconds * RATE * 2;
    let mut out = Vec::with_capacity(data as usize + 44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(b"\x02\0\x10\0data");
    out.extend_from_slice(&data.to_le_bytes());
    out.resize(data as usize + 44, 0);
    out
}

/// Serves `body`, honoring `Range: bytes=N-`; nothing past `breaks_at` arrives.
struct Audio {
    body: Vec<u8>,
    breaks_at: usize,
}

impl Respond for Audio {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let start = request
            .headers
            .get("range")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("bytes=")?.trim_end_matches('-').parse().ok())
            .unwrap_or(0usize);
        let len = self.body.len();
        if start >= self.breaks_at {
            return ResponseTemplate::new(502);
        }
        ResponseTemplate::new(206)
            .insert_header("Content-Range", format!("bytes {start}-{}/{len}", len - 1))
            .insert_header("Content-Type", "audio/wav")
            .set_body_bytes(self.body[start..self.breaks_at.min(len)].to_vec())
    }
}

struct Harness {
    server: MockServer,
    playback: Playback,
}

impl Harness {
    async fn new(device: &str) -> Self {
        Self::with(device, None).await
    }

    async fn with(device: &str, local: Option<Arc<dyn LocalAudio>>) -> Self {
        let server = MockServer::start().await;
        for (name, breaks_at) in [("long", usize::MAX), ("broken", 200_000)] {
            Mock::given(path(format!("/{name}.wav")))
                .respond_with(Audio {
                    body: wav(100),
                    breaks_at,
                })
                .mount(&server)
                .await;
        }
        Mock::given(method("POST"))
            .and(path("/api/data/progress"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": []})))
            .mount(&server)
            .await;
        let http = HttpApi::new(build_client().unwrap(), &server.uri(), "key".into(), 2);
        let api: Arc<dyn PinepodsApi> = Arc::new(http);
        let outbox = Outbox::start(Arc::new(ApiSink::new(api.clone())), None);
        let playback = Playback::start(
            api,
            build_media_client().unwrap(),
            PlaybackConfig {
                device: Some(device.into()),
                volume: 0.0,
            },
            local,
            outbox,
        )
        .unwrap();
        Self { server, playback }
    }

    /// What the server says about episode `id`.
    async fn server_has(&self, id: i64, listen_duration: i64) {
        Mock::given(path("/api/data/get_episode_metadata"))
            .and(wiremock::matchers::body_partial_json(
                json!({"episode_id": id}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "episode": {"episodeid": id, "listenduration": listen_duration,
                            "episodeduration": 100}
            })))
            .mount(&self.server)
            .await;
    }

    fn episode(&self, id: i64, file: &str, listen_duration: i64) -> Episode {
        Episode {
            episode_id: id,
            episode_url: format!("{}/{file}.wav", self.server.uri()),
            episode_duration: 100,
            listen_duration: Some(listen_duration),
            ..Default::default()
        }
    }

    async fn until(&self, what: &str, test: impl Fn(&PlayerState) -> bool) -> PlayerState {
        let mut state = self.playback.subscribe();
        let wait = async { state.wait_for(|s| test(s)).await.unwrap().clone() };
        match tokio::time::timeout(Duration::from_secs(20), wait).await {
            Ok(state) => state,
            Err(_) => panic!("never {what}: {:?}", self.playback.get_state()),
        }
    }

    async fn playing(&self, id: i64) -> PlayerState {
        self.until("playing", |s| {
            s.playback_state == PlaybackState::Playing
                && s.current_episode.as_ref().map(|e| e.episode_id) == Some(id)
        })
        .await
    }

    /// The positions reported for episode `id`, in order.
    async fn reported(&self, id: i64) -> Vec<i64> {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let requests = self.server.received_requests().await.unwrap();
        requests
            .iter()
            .filter(|r| r.url.path() == "/api/data/progress")
            .flat_map(|r| {
                let body: serde_json::Value = r.body_json().unwrap();
                body["updates"].as_array().unwrap().clone()
            })
            .filter(|u| u["episode_id"] == id)
            .map(|u| u["position"].as_f64().unwrap() as i64)
            .collect()
    }
}

fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_seek_reports_where_it_went() {
    let h = Harness::new(test_device::FAST).await;
    h.playback.play_episode(h.episode(1, "long", 0)).unwrap();
    h.playing(1).await;
    h.playback.seek(secs(60)).unwrap();
    assert_eq!(h.reported(1).await, [60]);
}

#[tokio::test(flavor = "multi_thread")]
async fn going_back_to_an_episode_from_an_old_list_resumes_where_it_was_left() {
    let h = Harness::new(test_device::FAST).await;
    h.server_has(1, 0).await;
    h.playback.play_episode(h.episode(1, "long", 0)).unwrap();
    h.playing(1).await;
    h.playback.seek(secs(40)).unwrap();
    h.playback.play_episode(h.episode(2, "long", 0)).unwrap();
    h.playing(2).await;
    h.playback.play_episode(h.episode(1, "long", 0)).unwrap();
    let state = h.playing(1).await;
    assert!(state.current_position >= secs(40), "{state:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_episode_played_on_another_device_since_resumes_from_there() {
    let h = Harness::new(test_device::FAST).await;
    h.server_has(1, 70).await;
    h.playback.play_episode(h.episode(1, "long", 5)).unwrap();
    let state = h.playing(1).await;
    assert!(state.current_position >= secs(70), "{state:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chosen_start_wins_over_the_saved_position() {
    let h = Harness::new(test_device::FAST).await;
    h.server_has(1, 70).await;
    h.playback
        .play_episode_from(h.episode(1, "long", 5), secs(20))
        .unwrap();
    let state = h.playing(1).await;
    assert!(state.current_position < secs(60), "{state:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn play_tries_again_after_giving_up() {
    let h = Harness::new(test_device::FAST).await;
    Mock::given(path("/down.wav"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&h.server)
        .await;
    h.playback.play_episode(h.episode(1, "down", 30)).unwrap();
    let failed = |s: &PlayerState| matches!(s.playback_state, PlaybackState::Error(_));
    h.until("failed", failed).await;
    let asked = h.server.received_requests().await.unwrap().len();
    h.playback.resume().unwrap();
    h.until("loading", |s| !failed(s)).await;
    h.until("failed again", failed).await;
    assert!(h.server.received_requests().await.unwrap().len() > asked);
}

#[tokio::test(flavor = "multi_thread")]
async fn playing_after_stop_carries_on_when_the_length_is_unknown() {
    let h = Harness::new(test_device::FAST).await;
    let mut episode = h.episode(1, "gone", 0);
    episode.episode_duration = 0;
    h.playback.play_episode_from(episode, secs(33)).unwrap();
    h.until("failed", |s| {
        matches!(s.playback_state, PlaybackState::Error(_))
    })
    .await;
    h.playback.resume().unwrap();
    let state = h
        .until("loading", |s| s.playback_state == PlaybackState::Loading)
        .await;
    assert_eq!(state.current_position, secs(33));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_always_breaks_in_the_same_place_is_given_up_on() {
    let h = Harness::new(test_device::FAST).await;
    h.playback.play_episode(h.episode(1, "broken", 0)).unwrap();
    h.until("failed", |s| {
        matches!(s.playback_state, PlaybackState::Error(_))
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_sound_device_it_says_so() {
    let h = Harness::new(test_device::MISSING).await;
    h.playback.play_episode(h.episode(1, "long", 0)).unwrap();
    let state = h
        .until("failed", |s| {
            matches!(s.playback_state, PlaybackState::Error(_))
        })
        .await;
    assert!(state.reconnecting.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn skips_still_apply_when_the_audio_took_two_tries_to_open() {
    let h = Harness::new(test_device::FAST).await;
    Mock::given(path("/flaky.wav"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&h.server)
        .await;
    Mock::given(path("/flaky.wav"))
        .respond_with(Audio {
            body: wav(100),
            breaks_at: usize::MAX,
        })
        .mount(&h.server)
        .await;
    Mock::given(path_regex("skip_segments"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(300))
                .set_body_json(json!({"segments": [
                    {"kind": "ad", "start_time": 50.0, "end_time": 60.0, "status": "active"}
                ]})),
        )
        .mount(&h.server)
        .await;
    h.playback.play_episode(h.episode(1, "flaky", 0)).unwrap();
    h.playing(1).await;
    h.until("told about the ad", |s| s.skips.ads == 1).await;
}

/// Downloads, and the queue as last seen.
struct Shelf {
    dir: tempfile::TempDir,
    episodes: std::sync::Mutex<Vec<Episode>>,
    queue: std::sync::Mutex<Option<QueueMemory>>,
}

impl Shelf {
    fn holding(ids: &[i64]) -> Arc<Self> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("e.wav"), wav(20)).unwrap();
        let episode = |id: &i64| Episode {
            episode_id: *id,
            episode_url: "http://127.0.0.1:1/gone.wav".into(),
            episode_duration: 20,
            ..Default::default()
        };
        Arc::new(Self {
            dir,
            episodes: std::sync::Mutex::new(ids.iter().map(episode).collect()),
            queue: Default::default(),
        })
    }

    fn get(&self, key: EpisodeKey) -> Option<Episode> {
        let episodes = self.episodes.lock().unwrap();
        episodes.iter().find(|e| e.key() == key).cloned()
    }
}

impl LocalAudio for Shelf {
    fn local_file(&self, episode: EpisodeKey) -> Option<PathBuf> {
        self.get(episode).map(|_| self.dir.path().join("e.wav"))
    }

    fn finished(&self, episode: EpisodeKey) {
        for e in self.episodes.lock().unwrap().iter_mut() {
            e.completed |= e.key() == episode;
        }
    }

    fn unplayed(&self, episode: EpisodeKey) -> Option<Episode> {
        self.get(episode).filter(|e| !e.completed)
    }

    fn queue_seen(&self, queue: QueueMemory) {
        *self.queue.lock().unwrap() = Some(queue);
    }

    fn last_queue(&self) -> Option<QueueMemory> {
        self.queue.lock().unwrap().clone()
    }
}

/// Plays downloaded episode 1 with the queue 1, 3, 2 while the server is there, then
/// takes the server away.
async fn lose_the_server_while_playing(carry_on: bool) -> (Harness, Arc<Shelf>) {
    let shelf = Shelf::holding(&[1, 2, 4]);
    let player = Harness::with(test_device::FAST, Some(shelf.clone())).await;
    Mock::given(path("/api/data/get_auto_play_queue/2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"enabled": carry_on})))
        .mount(&player.server)
        .await;
    let queue = [1, 3, 2]
        .iter()
        .enumerate()
        .map(|(at, id)| json!({"episodeid": id, "queueposition": at + 1}))
        .collect::<Vec<_>>();
    Mock::given(path("/api/data/get_queued_episodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": queue})))
        .mount(&player.server)
        .await;
    player
        .playback
        .play_episode(shelf.get(player.episode(1, "x", 0).key()).unwrap())
        .unwrap();
    player.playing(1).await;
    player.playback.pause().unwrap();
    for _ in 0..200 {
        if shelf.last_queue().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(shelf.last_queue().is_some(), "never looked at the queue");
    player.server.reset().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(503))
        .mount(&player.server)
        .await;
    player.playback.resume().unwrap();
    (player, shelf)
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_server_the_queue_goes_on_with_what_is_downloaded() {
    let (player, _shelf) = lose_the_server_while_playing(true).await;
    // 3 is next in the queue, but isn't here.
    player
        .until("playing the next download", |s| {
            s.current_episode
                .as_ref()
                .is_some_and(|e| e.episode_id == 2)
        })
        .await;
    // 4 is downloaded but not in the queue.
    player
        .until("stopped at the end of the queue", |s| {
            s.playback_state == PlaybackState::Stopped
        })
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let now = player.playback.get_state().current_episode.unwrap();
    assert_eq!(now.episode_id, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queue_set_not_to_carry_on_does_not_offline_either() {
    let (player, _shelf) = lose_the_server_while_playing(false).await;
    player
        .until("stopped", |s| s.playback_state == PlaybackState::Stopped)
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let now = player.playback.get_state().current_episode.unwrap();
    assert_eq!(now.episode_id, 1);
}
