//! Speakers and TVs as devices on the now-playing relay, against a fake Chromecast and a fake
//! UPnP renderer that speak the real protocols on loopback (`harness::fake_players`).

use std::time::Duration;

use pinepods_api::services::cast::{self, CastConfig};

use crate::harness::fake_players::{chromecast, renderer, FakeDevice, State};
use crate::harness::files::mp3_bytes;
use crate::harness::*;
use crate::now_playing::{find, has, Device};

/// A server with casting on, fast enough for tests.
struct Scene {
    app: TestApp,
    port: u16,
}

fn quick(c: &mut CastConfig) {
    c.poll = Duration::from_millis(100);
    c.idle_poll = Duration::from_millis(200);
    c.offline_after = Duration::from_millis(1500);
    c.search_time = Duration::from_millis(800);
    c.lease_key = format!("cast:test:{}", rand::random::<u64>());
}

impl Scene {
    async fn new(tweak: impl FnOnce(&mut CastConfig)) -> Scene {
        let app = TestApp::with_config(|c| {
            quick(&mut c.cast);
            tweak(&mut c.cast);
        })
        .await;
        let port = app.listen().await;
        cast::spawn(app.state.clone());
        let scene = Scene { app, port };
        scene.put("cast", json!({ "enabled": true, "server_url": format!("http://127.0.0.1:{port}/") })).await;
        scene
    }

    async fn put(&self, path: &str, body: Value) -> Value {
        let admin = self.app.admin().await;
        self.app.put(&format!("/api/data/{path}")).key(admin).json(&body).send().await.ok_json()
    }

    async fn settings(&self) -> Value {
        self.app.get("/api/data/cast").key(self.app.admin().await).send().await.ok_json()
    }

    /// Add a device by address; returns its ID on the relay.
    async fn add(&self, address: &str) -> String {
        let admin = self.app.admin().await;
        let r = self.app.post("/api/data/cast/devices").key(admin).json(&json!({ "address": address })).send().await.ok_json();
        let id = r["id"].as_i64().unwrap_or_else(|| panic!("not added: {r}"));
        eventually("device online", || async {
            let s = self.settings().await;
            s["devices"].as_array().unwrap().iter().any(|d| d["id"] == id && d["online"] == true).then_some(())
        })
        .await;
        format!("cast:{id}")
    }

    async fn allow(&self, user: &TestUser) {
        self.put(&format!("cast/users/{}", user.id), json!({ "allowed": true })).await;
    }

    /// Subscribe to a feed of `n` half-hour episodes with real audio behind them.
    async fn show(&self, user: &TestUser, n: u32) -> (i32, Vec<i32>) {
        let mut feed = Feed::new(&format!("Show {} {}", user.id, self.app.tag));
        for i in 1..=n {
            let audio = self.app.fixtures().serve(&format!("audio-{i}.mp3"), Fixture::new("audio/mpeg", mp3_bytes()));
            feed = feed.episode(Episode::new(i).enclosure(&audio).duration(Some(1800)));
        }
        let pod = self.app.subscribe(user, &self.app.feed(&format!("show-{}.xml", user.id), &feed), n as usize).await;
        let mut ids = Vec::new();
        for i in 1..=n {
            ids.push(self.app.episode_id(user, pod, &format!("Episode {i}")).await);
        }
        (pod, ids)
    }

    /// Let go of the devices and pick them up again, as a restarted server does.
    async fn restart(&self, watching: &mut Device, while_away: impl AsyncFnOnce()) {
        self.app.state.cast.detach().await;
        while_away().await;
        watching.until_devices(|d| !d.iter().any(|d| d["device_id"].as_str().unwrap().starts_with("cast:"))).await;
        self.app.state.cast.changed();
    }
}

async fn command(from: &mut Device, target: &str, action: &str, args: Value) -> Value {
    let id = format!("c{}", rand::random::<u32>());
    from.send(json!({ "type": "command", "cmd_id": id, "target_device_id": target, "action": action, "args": args })).await;
    from.expect("ack", |m| m["cmd_id"] == id.as_str()).await
}

async fn ok(from: &mut Device, target: &str, action: &str, args: Value) {
    let episode = args["episode_id"].clone();
    let ack = command(from, target, action, args).await;
    assert_eq!(ack["ok"], true, "{action}: {ack}");
    if action == "play_episode" {
        shows(from, target, |d| d["episode_id"] == episode).await;
    }
}

async fn refused(from: &mut Device, target: &str, action: &str, args: Value, reason: &str) {
    let ack = command(from, target, action, args).await;
    assert_eq!((&ack["ok"], &ack["reason"]), (&json!(false), &json!(reason)), "{action}: {ack}");
}

/// Wait until the device looks like this to the listener.
async fn shows(device: &mut Device, id: &str, check: impl Fn(&Value) -> bool) -> Value {
    let list = device.until_devices(|d| has(d, id) && check(find(d, id))).await;
    find(&list, id).clone()
}

async fn until(what: &str, device: &FakeDevice, check: impl Fn(&crate::harness::fake_players::Player) -> bool) {
    eventually(what, || async { device.with(|p| check(p)).then_some(()) }).await;
}

fn in_use(device: &Value) -> bool {
    device["in_use"] == true
}

async fn completed(app: &TestApp, user: &TestUser, ep: i32) -> bool {
    int(app, &format!(r#"SELECT COUNT(*) FROM "UserEpisodeState" WHERE UserID = {} AND EpisodeID = {ep} AND Completed = TRUE"#, user.id)).await == Some(1)
}

async fn history(app: &TestApp, user: &TestUser, ep: i32, column: &str) -> i64 {
    int(app, &format!(r#"SELECT {column} FROM "UserEpisodeHistory" WHERE UserID = {} AND EpisodeID = {ep}"#, user.id)).await.unwrap_or(-1)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_search_finds_both_kinds_and_every_app_lists_them() {
    let (tv, speaker) = (chromecast("Living room TV").await, renderer("Kitchen & hall").await);
    let s = Scene::new(|c| (c.mdns, c.ssdp) = (Some(tv.search), Some(speaker.search))).await;
    let admin = s.app.admin().await;
    let found = s.app.post("/api/data/cast/search").key(admin).send().await.ok_json();
    assert_eq!(found["devices"].as_array().unwrap().len(), 2, "{found}");
    let mut phone = Device::connect(s.port, admin, "phone").await;
    let list = phone.until_devices(|d| d.iter().filter(|d| d["device_id"].as_str().unwrap().starts_with("cast:")).count() == 2).await;
    let named = |name: &str| list.iter().find(|d| d["device_name"] == name).unwrap_or_else(|| panic!("{name} not in {list:?}"));
    let (cast, upnp) = (named("Living room TV"), named("Kitchen & hall"));
    assert_eq!((&cast["device_type"], &upnp["device_type"]), (&json!("TV"), &json!("Speaker")));
    let can = |d: &Value, what: &str| d["capabilities"].as_array().unwrap().contains(&json!(what));
    assert!(can(cast, "set_speed") && !can(upnp, "set_speed"), "UPnP has no speed");
    assert!(can(cast, "volume_set") && can(upnp, "volume_set") && can(upnp, "play_episode"));
    // A second search doesn't list them twice.
    let again = s.app.post("/api/data/cast/search").key(admin).send().await.ok_json();
    assert_eq!(again["devices"].as_array().unwrap().len(), 2, "{again}");
}

/// Everything a listener does with a device, the same for both kinds.
async fn listen(s: &Scene, device: &FakeDevice, id: &str, speed: bool) {
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 2).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;

    ok(&mut phone, id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false, "position_sec": 600 })).await;
    let shown = shows(&mut phone, id, |d| d["playing"] == true).await;
    assert_eq!((&shown["episode_id"], &shown["title"], &shown["in_use"]), (&json!(eps[0]), &json!("Episode 1"), &Value::Null));
    assert!((598.0..620.0).contains(&shown["position_sec"].as_f64().unwrap()), "{shown}");
    let position = device.with(|p| p.position());
    assert!((598.0..620.0).contains(&position), "starts where the phone was: {position}");
    let fetched = device.with(|p| p.fetched[0].clone());
    assert_eq!((fetched.status, fetched.content_type.as_str(), fetched.bytes), (200, "audio/mpeg", mp3_bytes().len()));

    ok(&mut phone, id, "pause", json!({})).await;
    assert_eq!(device.with(|p| p.state), State::Paused);
    shows(&mut phone, id, |d| d["playing"] == false && d["episode_id"] == eps[0]).await;
    ok(&mut phone, id, "seek", json!({ "position_sec": 900 })).await;
    assert_eq!(device.with(|p| p.position()), 900.0);
    eventually("the seek is recorded", || async { (history(&s.app, admin, eps[0], "ListenDuration").await == 900).then_some(()) }).await;
    ok(&mut phone, id, "play", json!({})).await;
    ok(&mut phone, id, "skip_forward", json!({ "seconds": 30 })).await;
    let at = device.with(|p| p.position());
    assert!((928.0..940.0).contains(&at), "{at}");

    ok(&mut phone, id, "volume_set", json!({ "volume_level": 60 })).await;
    assert_eq!(device.with(|p| p.volume), 60.0);
    ok(&mut phone, id, "volume_mute", json!({ "muted": true })).await;
    shows(&mut phone, id, |d| d["volume_level"] == 60.0 && d["volume_muted"] == true).await;
    if speed {
        ok(&mut phone, id, "set_speed", json!({ "speed": 1.5 })).await;
        assert_eq!(device.with(|p| p.speed), 1.5);
        shows(&mut phone, id, |d| d["speed"] == 1.5).await;
    } else {
        refused(&mut phone, id, "set_speed", json!({ "speed": 1.5 }), "unsupported").await;
    }

    ok(&mut phone, id, "stop", json!({})).await;
    until("the device is free", device, |p| p.state == State::Idle).await;
    shows(&mut phone, id, |d| d["episode_id"] == 0).await;
    let left = history(&s.app, admin, eps[0], "ListenDuration").await;
    assert!((928..960).contains(&left), "handed back where it was: {left}");
    refused(&mut phone, id, "pause", json!({}), "nothing_playing").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chromecast_is_played_paused_moved_and_stopped() {
    let tv = chromecast("TV").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&tv.address).await;
    listen(&s, &tv, &id, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_upnp_speaker_is_played_paused_moved_and_stopped() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    listen(&s, &speaker, &id, false).await;
}

/// The end of an episode: recorded as finished once, then the queue goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_speaker_that_forgets_an_early_seek_still_starts_at_the_right_place() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    speaker.with(|p| p.forgets_seeks = 1);
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false, "position_sec": 600 })).await;
    let position = speaker.with(|p| p.position());
    assert!((598.0..620.0).contains(&position), "it is at {position}");
}

async fn end_of_episode(s: &Scene, device: &FakeDevice, id: &str) {
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 2).await;
    for ep in &eps {
        s.app.post("/api/data/queue_pod").key(admin).json(&json!({ "episode_id": ep, "user_id": admin.id, "is_youtube": false })).send().await.assert_ok();
    }
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    device.with(|p| p.jump(1799.5));
    shows(&mut phone, id, |d| d["episode_id"] == eps[1] && d["playing"] == true).await;
    assert!(completed(&s.app, admin, eps[0]).await);
    // The last one: nothing follows, and the device is free again.
    device.with(|p| p.jump(1799.5));
    shows(&mut phone, id, |d| d["episode_id"] == 0).await;
    until("the device is free", device, |p| p.state == State::Idle).await;
    assert!(completed(&s.app, admin, eps[1]).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chromecast_goes_on_with_the_queue() {
    let tv = chromecast("TV").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&tv.address).await;
    end_of_episode(&s, &tv, &id).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_upnp_speaker_goes_on_with_the_queue() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    end_of_episode(&s, &speaker, &id).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn listening_is_counted_once_with_an_app_watching() {
    let tv = chromecast("TV").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&tv.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    ok(&mut phone, &id, "set_speed", json!({ "speed": 2.0 })).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    ok(&mut phone, &id, "stop", json!({})).await;
    let listened = history(&s.app, admin, eps[0], "ListenedSeconds").await;
    assert!((3..=6).contains(&listened), "wall time, not doubled by speed or by two reporters: {listened}");
    let reached = history(&s.app, admin, eps[0], "ListenDuration").await;
    assert!((7..=12).contains(&reached), "{reached}");
    let client = text(&s.app, &format!(r#"SELECT MAX(Client) FROM "ListeningLog" WHERE UserID = {}"#, admin.id)).await;
    assert_eq!(client.as_deref(), Some("speaker"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_podcasts_speed_and_skips_apply() {
    let tv = chromecast("TV").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&tv.address).await;
    let admin = s.app.admin().await;
    let (pod, eps) = s.show(admin, 1).await;
    s.app.post("/api/data/podcast/set_playback_speed").key(admin).json(&json!({ "podcast_id": pod, "playback_speed": 1.5, "user_id": admin.id })).send().await.assert_ok();
    s.app.post("/api/data/adjust_skip_times").key(admin).json(&json!({ "podcast_id": pod, "start_skip": 20, "end_skip": 60, "user_id": admin.id })).send().await.assert_ok();
    exec(
        &s.app,
        &format!(r#"INSERT INTO "EpisodeSkipSegments" (EpisodeID, Kind, StartTime, EndTime, Source) VALUES ({}, 'silence', 100, 130, 'ffmpeg')"#, eps[0]),
    )
    .await;
    s.app.post("/api/data/adjust_silence_trim").key(admin).json(&json!({ "podcast_id": pod, "user_id": admin.id, "enabled": true, "threshold": 2 })).send().await.assert_ok();
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    let (at, speed) = tv.with(|p| (p.position(), p.speed));
    assert!((20.0..30.0).contains(&at), "after the skipped start: {at}");
    assert_eq!(speed, 1.5);
    tv.with(|p| p.jump(101.0));
    until("the silence is skipped", &tv, |p| p.position() >= 130.0).await;
    tv.with(|p| p.jump(1745.0));
    shows(&mut phone, &id, |d| d["episode_id"] == 0).await;
    assert!(completed(&s.app, admin, eps[0]).await, "the skipped end counts as finished");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sleep_timer_stops_after_the_episode_and_after_minutes() {
    let tv = chromecast("TV").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&tv.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 2).await;
    s.app.post("/api/data/queue_pod").key(admin).json(&json!({ "episode_id": eps[1], "user_id": admin.id, "is_youtube": false })).send().await.assert_ok();
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    ok(&mut phone, &id, "sleep_timer", json!({ "mode": "end_of_episode" })).await;
    shows(&mut phone, &id, |d| d["sleep_timer"]["mode"] == "end_of_episode").await;
    tv.with(|p| p.jump(1799.5));
    shows(&mut phone, &id, |d| d["episode_id"] == 0).await;
    assert_eq!(tv.with(|p| p.state), State::Idle);

    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[1], "is_youtube": false })).await;
    ok(&mut phone, &id, "sleep_timer", json!({ "mode": "minutes", "minutes": 10 })).await;
    let shown = shows(&mut phone, &id, |d| d["sleep_timer"]["mode"] == "minutes").await;
    let left = shown["sleep_timer"]["ends_at"].as_i64().unwrap() - chrono::Utc::now().timestamp();
    assert!((590..=600).contains(&left), "{left}");
    refused(&mut phone, &id, "sleep_timer", json!({ "mode": "minutes", "minutes": -5 }), "invalid").await;
    ok(&mut phone, &id, "sleep_timer", json!({ "mode": "off" })).await;
    shows(&mut phone, &id, |d| d["sleep_timer"].is_null()).await;
}

async fn takeover(s: &Scene, device: &FakeDevice, id: &str) {
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false, "position_sec": 300 })).await;
    shows(&mut phone, id, |d| d["playing"] == true).await;
    device.with(|p| p.take_over());
    let shown = shows(&mut phone, id, |d| d["in_use"] == true).await;
    assert_eq!(shown["episode_id"], 0, "{shown}");
    assert!(!shown.to_string().contains("music.example"), "what the other app plays is its business");
    assert_eq!(device.with(|p| p.state), State::Playing, "the other app is left alone");
    assert!((299..310).contains(&history(&s.app, admin, eps[0], "ListenDuration").await));
    // Taking it back is a deliberate choice, and allowed.
    ok(&mut phone, id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    shows(&mut phone, id, |d| !in_use(d) && d["episode_id"] == eps[0]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn another_app_can_take_over_a_chromecast() {
    let tv = chromecast("TV").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&tv.address).await;
    takeover(&s, &tv, &id).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn another_app_can_take_over_a_upnp_speaker() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    takeover(&s, &speaker, &id).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_without_power_leaves_the_list_and_returns() {
    let tv = chromecast("TV").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&tv.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false, "position_sec": 300 })).await;
    tv.with(|p| p.offline = true);
    phone.until_devices(|d| !has(d, &id)).await;
    assert!((299..310).contains(&history(&s.app, admin, eps[0], "ListenDuration").await), "the place is kept");
    let ack = command(&mut phone, &id, "play", json!({})).await;
    assert_eq!(ack["ok"], false, "{ack}");
    // Plugged in again, it starts idle.
    tv.with(|p| {
        p.offline = false;
        p.url.clear();
        p.session = 0;
        p.stop_by_hand();
    });
    shows(&mut phone, &id, |d| d["episode_id"] == 0 && !in_use(d)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_short_interruption_ends_nothing() {
    let tv = chromecast("TV").await;
    let s = Scene::new(|c| c.offline_after = Duration::from_secs(20)).await;
    let id = s.add(&tv.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    tv.with(|p| p.offline = true);
    tokio::time::sleep(Duration::from_millis(600)).await;
    tv.with(|p| p.offline = false);
    eventually("it can be paused again", || async { (command(&mut Device::connect(s.port, admin, "x").await, &id, "pause", json!({})).await["ok"] == true).then_some(()) }).await;
    assert_eq!(tv.with(|p| p.state), State::Paused);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_server_carries_on() {
    let (tv, speaker) = (chromecast("TV").await, renderer("Speaker").await);
    let s = Scene::new(|_| {}).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 2).await;
    let (cast, upnp) = (s.add(&tv.address).await, s.add(&speaker.address).await);
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &cast, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false, "position_sec": 100 })).await;
    ok(&mut phone, &upnp, "play_episode", json!({ "episode_id": eps[1], "is_youtube": false, "position_sec": 200 })).await;
    let loads = |d: &FakeDevice, what: &str| d.commands().iter().filter(|c| *c == what).count();
    s.restart(&mut phone, async || {
        assert_eq!((tv.with(|p| p.state), speaker.with(|p| p.state)), (State::Playing, State::Playing), "they play on");
    })
    .await;
    shows(&mut phone, &cast, |d| d["episode_id"] == eps[0] && d["playing"] == true).await;
    shows(&mut phone, &upnp, |d| d["episode_id"] == eps[1] && d["playing"] == true).await;
    ok(&mut phone, &cast, "pause", json!({})).await;
    ok(&mut phone, &upnp, "pause", json!({})).await;
    assert_eq!((tv.with(|p| p.state), speaker.with(|p| p.state)), (State::Paused, State::Paused));
    assert_eq!((loads(&tv, "LOAD"), loads(&speaker, "SetAVTransportURI")), (1, 1), "nothing was started over");

    // And if they were taken by something else meanwhile, the sessions end.
    s.restart(&mut phone, async || {
        tv.with(|p| p.take_over());
        speaker.with(|p| p.take_over());
    })
    .await;
    shows(&mut phone, &cast, |d| d["episode_id"] == 0 && d["in_use"] == true).await;
    shows(&mut phone, &upnp, |d| d["episode_id"] == 0 && d["in_use"] == true).await;
    assert_eq!(int(&s.app, r#"SELECT COUNT(*) FROM "CastSessions""#).await, Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn links_open_one_episode_while_it_plays_and_carry_no_credentials() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    // A private feed: its login must stay on the server.
    let audio = s.app.fixtures().serve("private.mp3", Fixture::new("audio/mpeg", mp3_bytes()).no_head());
    let feed = Feed::new("Private").episode(Episode::new(1).enclosure(&audio));
    let pod = s.app.subscribe(admin, &s.app.feed("private.xml", &feed), 1).await;
    exec(&s.app, &format!(r#"UPDATE "Podcasts" SET Username = 'listener', Password = 'hunter2' WHERE PodcastID = {pod}"#)).await;
    let ep = s.app.episode_id(admin, pod, "Episode 1").await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": ep, "is_youtube": false })).await;

    let (url, info) = speaker.with(|p| (p.url.clone(), p.info.clone()));
    let told = format!("{url} {info}");
    for secret in ["hunter2", "listener", admin.api_key.as_str(), audio.as_str()] {
        assert!(!told.contains(secret), "{secret} in {told}");
    }
    assert!(url.starts_with(&format!("http://127.0.0.1:{}/api/data/cast/media/{ep}.mp3?token=", s.port)), "{url}");
    let login = s.app.fixtures().hits("private.mp3").last().and_then(|r| r.headers.get("authorization").cloned());
    assert_eq!(login.as_deref(), Some(app::basic("listener", "hunter2").as_str()), "the server logs in for the device");
    let stored = text(&s.app, r#"SELECT TokenHash FROM "CastSessions""#).await.unwrap();
    assert!(!url.contains(&stored), "only a hash is kept");

    let (_, token) = url.split_once("token=").unwrap();
    let path = format!("/api/data/cast/media/{ep}.mp3");
    s.app.get(&path).query("token", token).header("Range", "bytes=5-99").send().await.assert_ok();
    let asked = s.app.fixtures().hits("private.mp3").last().and_then(|r| r.headers.get("range").cloned());
    assert_eq!(asked.as_deref(), Some("bytes=5-99"), "seeking in a file fetches a part of it");
    let asked = s.app.request(axum::http::Method::HEAD, &path).query("token", token).send().await;
    asked.assert_ok();
    assert!(asked.body.is_empty());
    s.app.get(&path).query("token", &token.replace(&token[..1], "x")).send().await.assert_status(404);
    s.app.get(&path).send().await.assert_status(404);
    // The key says nothing about who the user is anywhere else.
    s.app.get("/api/data/now_playing_devices").api_key(token).query("user_id", admin.id).send().await.assert_status(401);
    ok(&mut phone, &id, "stop", json!({})).await;
    s.app.get(&path).query("token", token).send().await.assert_status(404);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_is_played_from_the_server_in_parts() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    s.app.post("/api/data/download_podcast").key(admin).json(&json!({ "episode_id": eps[0], "user_id": admin.id })).send().await.assert_ok();
    eventually("episode downloaded", || async {
        text(&s.app, &format!(r#"SELECT DownloadedLocation FROM "DownloadedEpisodes" WHERE EpisodeID = {}"#, eps[0])).await
    })
    .await;
    let before = s.app.fixtures().hits("audio-1.mp3").len();
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    let fetched = speaker.with(|p| p.fetched[0].clone());
    assert_eq!((fetched.status, fetched.content_type.as_str()), (206, "audio/mpeg"));
    assert_eq!(s.app.fixtures().hits("audio-1.mp3").len(), before, "not fetched again");
    let url = speaker.with(|p| p.url.clone());
    let path = url.split_once("/api/").map(|(_, p)| format!("/api/{p}")).unwrap();
    let part = s.app.get(&path).header("Range", "bytes=10-19").send().await;
    part.assert_status(206);
    assert_eq!(part.body.len(), 10);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_public_episode_goes_to_a_chromecast_directly_but_not_to_upnp() {
    let (tv, speaker) = (chromecast("TV").await, renderer("Speaker").await);
    let s = Scene::new(|_| {}).await;
    let admin = s.app.admin().await;
    // An address literal, so nothing is looked up or fetched.
    let feed = Feed::new("Public").episode(Episode::new(1).enclosure("https://93.184.215.14/1.mp3"));
    let pod = s.app.subscribe(admin, &s.app.feed("public.xml", &feed), 1).await;
    exec(&s.app, &format!(r#"UPDATE "Podcasts" SET FeedURL = 'https://feeds.example/public.xml' WHERE PodcastID = {pod}"#)).await;
    let ep = s.app.episode_id(admin, pod, "Episode 1").await;
    let (cast, _) = (s.add(&tv.address).await, s.add(&speaker.address).await);
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &cast, "play_episode", json!({ "episode_id": ep, "is_youtube": false })).await;
    assert_eq!(tv.with(|p| p.url.clone()), "https://93.184.215.14/1.mp3");
}

#[tokio::test(flavor = "multi_thread")]
async fn why_something_cannot_be_played_is_said() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let other = s.app.user("other").await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    let url = s.app.feed("theirs.xml", &Feed::with_episodes("Theirs", 1));
    let theirs = s.app.subscribe(&other, &url, 1).await;
    let ep = s.app.episode_id(&other, theirs, "Episode 1").await;
    refused(&mut phone, &id, "play_episode", json!({ "episode_id": ep, "is_youtube": false }), "not_found").await;
    refused(&mut phone, &id, "play_episode", json!({}), "invalid").await;
    refused(&mut phone, &id, "explode", json!({}), "nothing_playing").await;
    refused(&mut phone, "cast:999", "play", json!({}), "offline").await;

    // A web page where the audio should be.
    s.app.fixtures().serve("audio-1.mp3", Fixture::new("text/html", "<html>Log in</html>"));
    refused(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false }), "unplayable").await;
    assert_eq!(speaker.with(|p| p.state), State::Idle);
    assert_eq!(int(&s.app, r#"SELECT COUNT(*) FROM "CastSessions""#).await, Some(0));
    // An address where the server isn't.
    s.put("cast", json!({ "server_url": "http://127.0.0.1:9" })).await;
    refused(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false }), "cannot_reach_server").await;
    // Some say they play before they have anything to play.
    speaker.with(|p| p.claims_to_play = true);
    refused(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false }), "cannot_reach_server").await;
    assert_eq!((speaker.with(|p| p.state), sessions(&s).await), (State::Idle, Some(0)));
}

#[tokio::test(flavor = "multi_thread")]
async fn others_need_permission_and_see_only_that_a_device_is_in_use() {
    let tv = chromecast("TV").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&tv.address).await;
    let admin = s.app.admin().await;
    let guest = s.app.user("guest").await;
    let (_, eps) = s.show(admin, 1).await;
    let (_, guest_eps) = s.show(&guest, 1).await;
    let mut tablet = Device::connect(s.port, &guest, "tablet").await;
    let list = tablet.until_devices(|d| has(d, "tablet")).await;
    assert!(!has(&list, &id), "not without permission: {list:?}");
    assert_eq!(command(&mut tablet, &id, "play_episode", json!({ "episode_id": guest_eps[0], "is_youtube": false })).await["ok"], false);
    assert!(tv.commands().is_empty(), "{:?}", tv.commands());

    s.allow(&guest).await;
    shows(&mut tablet, &id, |d| !in_use(d)).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    let shown = shows(&mut tablet, &id, |d| d["in_use"] == true).await;
    assert_eq!((&shown["episode_id"], &shown["title"], &shown["position_sec"], &shown["playing"]), (&json!(0), &json!(""), &json!(0.0), &json!(false)));
    assert_eq!(shown["capabilities"], json!(["none"]));
    assert!(shown["volume_level"].is_null() && shown["artwork_url"].as_str().unwrap_or_default().is_empty(), "{shown}");
    for action in ["pause", "stop", "seek", "volume_set", "play_episode", "sleep_timer"] {
        refused(&mut tablet, &id, action, json!({ "episode_id": guest_eps[0], "position_sec": 5, "volume_level": 99, "mode": "off" }), "in_use").await;
    }
    assert_eq!((tv.with(|p| p.state), tv.with(|p| p.volume)), (State::Playing, 40.0));

    ok(&mut phone, &id, "stop", json!({})).await;
    shows(&mut tablet, &id, |d| !in_use(d)).await;
    ok(&mut tablet, &id, "play_episode", json!({ "episode_id": guest_eps[0], "is_youtube": false })).await;
    // Taking the permission away stops it.
    s.put(&format!("cast/users/{}", guest.id), json!({ "allowed": false })).await;
    tablet.until_devices(|d| !has(d, &id)).await;
    until("the device is free", &tv, |p| p.state == State::Idle).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_a_device_or_casting_off_stops_it() {
    let tv = chromecast("TV").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&tv.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    let device = id.trim_start_matches("cast:");
    s.put(&format!("cast/devices/{device}"), json!({ "enabled": false, "name": "Den" })).await;
    phone.until_devices(|d| !has(d, &id)).await;
    until("the device is free", &tv, |p| p.state == State::Idle).await;
    s.put(&format!("cast/devices/{device}"), json!({ "enabled": true })).await;
    assert_eq!(shows(&mut phone, &id, |_| true).await["device_name"], "Den");
    s.put(&format!("cast/devices/{device}"), json!({ "name": "" })).await;
    shows(&mut phone, &id, |d| d["device_name"] != "Den").await;
    s.put("cast", json!({ "enabled": false })).await;
    phone.until_devices(|d| !has(d, &id)).await;
    s.app.post("/api/data/cast/search").key(admin).send().await.assert_status(400);
}

#[tokio::test(flavor = "multi_thread")]
async fn casting_is_off_and_only_admins_manage_it() {
    let app = TestApp::new().await;
    let user = app.user("user").await;
    let admin = app.admin().await;
    let s = app.get("/api/data/cast").key(admin).send().await.ok_json();
    assert_eq!((&s["enabled"], &s["server_url"]), (&json!(false), &Value::Null));
    let allowed = |s: &Value, id: i32| s["users"].as_array().unwrap().iter().find(|u| u["user_id"] == id).unwrap()["allowed"].clone();
    assert_eq!((allowed(&s, admin.id), allowed(&s, user.id)), (json!(true), json!(false)));
    let calls = [
        app.get("/api/data/cast"),
        app.put("/api/data/cast").json(&json!({ "enabled": true })),
        app.post("/api/data/cast/search"),
        app.post("/api/data/cast/devices").json(&json!({ "address": "127.0.0.1" })),
        app.put("/api/data/cast/devices/1").json(&json!({ "enabled": true })),
        app.delete("/api/data/cast/devices/1"),
        app.put(&format!("/api/data/cast/users/{}", user.id)).json(&json!({ "allowed": true })),
    ];
    for call in calls {
        call.key(&user).send().await.assert_status(403);
    }
    for bad in ["ftp://x", "192.168.1.5", "http://u:p@192.168.1.5", "http://192.168.1.5/?x=1"] {
        app.put("/api/data/cast").key(admin).json(&json!({ "server_url": bad })).send().await.assert_status(400);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_on_untrusted_networks_are_not_contacted() {
    let app = TestApp::with_config(|c| quick(&mut c.cast)).await;
    let admin = app.admin().await;
    app.put("/api/data/cast").key(admin).json(&json!({ "enabled": true })).send().await.assert_ok();
    let add = async |address: &str| app.post("/api/data/cast/devices").key(admin).json(&json!({ "address": address })).send().await.ok_json();
    let r = add("192.168.77.5").await;
    assert_eq!(r["error"], "not_trusted", "{r}");
    assert!(r["suggestions"].to_string().contains("192.168.77.5"), "{r}");
    for never in ["169.254.169.254", "http://169.254.169.254/latest/meta-data"] {
        assert_eq!(add(never).await["error"], "not_found", "cloud metadata can't be trusted");
    }
    for bad in ["", "file:///etc/passwd", "gopher://127.0.0.1/", "a b"] {
        assert_eq!(add(bad).await["error"], "invalid", "{bad}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn hostile_devices_get_nowhere() {
    let bad = renderer("Bad").await;
    let honest = crate::harness::fake_players::renderer_description("Bad", "bad");
    let s = Scene::new(|c| c.ssdp = Some(bad.search)).await;
    let admin = s.app.admin().await;
    let target = s.app.fixtures().serve("internal", Fixture::new("text/xml", honest.clone()));
    let hits = |s: &Scene| s.app.fixtures().hits("internal").len();
    let search = async || {
        s.app.post("/api/data/cast/search").key(admin).send().await.ok_json()["devices"].as_array().unwrap().len()
    };

    bad.describe(302, Some(("location", &target)), "");
    assert_eq!(search().await, 0, "redirects aren't followed");
    let elsewhere = honest.replace("/ctl/AVTransport", &target.replace("127.0.0.1", "127.0.0.2"));
    bad.describe(200, None, &elsewhere);
    assert_eq!(search().await, 0, "controls on another address are refused");
    let bomb = format!("<!DOCTYPE x [<!ENTITY a \"{}\">]>{}", "a".repeat(1000), honest.replace("Bad", "&a;"));
    bad.describe(200, None, &bomb);
    assert_eq!(search().await, 0, "no entities");
    bad.describe(200, None, &honest.replace("</root>", &format!("{}</root>", " ".repeat(400_000))));
    assert_eq!(search().await, 0, "too large");
    bad.describe(200, None, "\u{0}\u{1} not xml <<<");
    assert_eq!(search().await, 0);
    assert_eq!(hits(&s), 0);
    // An answer that points at somebody else.
    bad.advertise("http://169.254.169.254/latest/meta-data");
    assert_eq!(search().await, 0);
    bad.advertise("http://localhost/description.xml");
    assert_eq!(search().await, 0);

    // An honest-looking one with a name full of control characters and markup.
    bad.advertise(&bad.address);
    bad.describe(200, None, &honest.replace("Bad", &format!("&lt;b&gt;\u{85}{}", "x".repeat(500))));
    assert_eq!(search().await, 1);
    let name = s.settings().await["devices"][0]["name"].as_str().unwrap().to_string();
    assert!(name.starts_with("<b>x") && name.chars().count() <= 100, "{name}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_speaker_that_only_answers_multicast_is_added_by_its_address() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    // Its web server's port: a search sent there gets no answer.
    let address = speaker.address.strip_prefix("http://").unwrap().split('/').next().unwrap();
    s.add(address).await;
    assert_eq!(s.settings().await["devices"][0]["name"], "Speaker");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_is_not_a_chromecast_is_not_added() {
    let s = Scene::new(|_| {}).await;
    let admin = s.app.admin().await;
    // Speaks something else, and says nothing at all.
    let web = s.app.fixtures().url("").replace("http://", "");
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    for address in [web.split('/').next().unwrap().to_string(), silent.local_addr().unwrap().to_string()] {
        let r = s.app.post("/api/data/cast/devices").key(admin).json(&json!({ "address": address })).send().await.ok_json();
        assert_eq!(r["error"], "not_found", "{r}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_goes_to_a_tv_as_video() {
    let (tv, speaker) = (chromecast("TV").await, renderer("Speaker").await);
    let s = Scene::new(|c| c.mdns = Some(tv.search)).await;
    let admin = s.app.admin().await;
    s.app.post("/api/data/cast/search").key(admin).send().await.assert_ok();
    let video = s.app.fixtures().serve("ep.mp4", Fixture::new("video/mp4", vec![1u8; 5000]));
    let feed = Feed::new("Video").episode(Episode::new(1).enclosure(&video).video());
    let pod = s.app.subscribe(admin, &s.app.feed("video.xml", &feed), 1).await;
    let ep = s.app.episode_id(admin, pod, "Episode 1").await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    let list = phone.until_devices(|d| d.iter().any(|d| d["device_type"] == "TV")).await;
    let id = list.iter().find(|d| d["device_type"] == "TV").unwrap()["device_id"].as_str().unwrap().to_string();
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": ep, "is_youtube": false })).await;
    let (info, fetched) = tv.with(|p| (p.info.clone(), p.fetched[0].clone()));
    assert!(info.contains("video/mp4"), "{info}");
    assert_eq!(fetched.content_type, "video/mp4");
    drop(speaker);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_demo_has_no_devices() {
    let tv = chromecast("TV").await;
    let app = TestApp::with_config(|c| {
        quick(&mut c.cast);
        c.cast.mdns = Some(tv.search);
        c.demo.enabled = true;
    })
    .await;
    exec(&app, r#"UPDATE "AppSettings" SET CastEnabled = TRUE"#).await;
    cast::spawn(app.state.clone());
    let visitor = app.post("/api/data/demo_session").header("x-forwarded-for", "203.0.113.9").send().await.ok_json();
    let key = visitor["api_key"].as_str().unwrap();
    app.get("/api/data/cast").api_key(key).send().await.assert_status(403);
    app.put("/api/data/cast").api_key(key).json(&json!({ "enabled": true })).send().await.assert_status(403);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(app.state.cast.online().await.is_empty());
    assert_eq!(int(&app, r#"SELECT COUNT(*) FROM "CastDevices""#).await, Some(0), "nothing was searched for");
    app.get("/api/data/cast/media/1.mp3").query("token", "a".repeat(64)).send().await.assert_status(403);
}

/// Another app reports where the user is now.
async fn listened_elsewhere(s: &Scene, user: &TestUser, ep: i32, position: i32) {
    let now = chrono::Utc::now().timestamp_millis();
    let body = json!({ "sent_at": now, "client": "ios", "updates": [{ "episode_id": ep, "is_youtube": false, "position": position, "at": now, "listened": 5 }] });
    s.app.post("/api/data/progress").key(user).json(&body).send().await.assert_ok();
    assert_eq!(history(&s.app, user, ep, "ListenDuration").await, position as i64);
}

async fn queue(s: &Scene, user: &TestUser, eps: &[i32]) {
    for ep in eps {
        s.app.post("/api/data/queue_pod").key(user).json(&json!({ "episode_id": ep, "user_id": user.id, "is_youtube": false })).send().await.assert_ok();
    }
}

async fn sessions(s: &Scene) -> Option<i64> {
    int(&s.app, r#"SELECT COUNT(*) FROM "CastSessions""#).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forgotten_speaker_does_not_undo_listening_elsewhere() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|c| c.release_after = Duration::from_secs(3)).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    let play = json!({ "episode_id": eps[0], "is_youtube": false, "position_sec": 300 });
    ok(&mut phone, &id, "play_episode", play.clone()).await;
    ok(&mut phone, &id, "pause", json!({})).await;
    eventually("the pause is recorded", || async { (history(&s.app, admin, eps[0], "ListenDuration").await >= 300).then_some(()) }).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    listened_elsewhere(&s, admin, eps[0], 900).await;
    until("the paused speaker is let go", &speaker, |p| p.state == State::Idle).await;
    assert_eq!(history(&s.app, admin, eps[0], "ListenDuration").await, 900);

    // The same when the server was away and finds the speaker stopped.
    ok(&mut phone, &id, "play_episode", play).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    s.restart(&mut phone, async || {
        tokio::time::sleep(Duration::from_millis(1200)).await;
        listened_elsewhere(&s, admin, eps[0], 1200).await;
        speaker.with(|p| p.stop_by_hand());
    })
    .await;
    eventually("the session ends", || async { (sessions(&s).await == Some(0)).then_some(()) }).await;
    assert_eq!(history(&s.app, admin, eps[0], "ListenDuration").await, 1200);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_speaker_that_stopped_while_the_server_was_away_did_not_finish() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false, "position_sec": 300 })).await;
    s.restart(&mut phone, async || {
        speaker.with(|p| p.stop_by_hand());
        exec(&s.app, r#"UPDATE "CastSessions" SET UpdatedAt = UpdatedAt - 36000"#).await;
    })
    .await;
    eventually("the session ends", || async { (sessions(&s).await == Some(0)).then_some(()) }).await;
    assert!(!completed(&s.app, admin, eps[0]).await, "ten hours away, but it was at five minutes");
    let at = history(&s.app, admin, eps[0], "ListenDuration").await;
    assert!((300..310).contains(&at), "{at}");
}

/// The connection drops just before the end and is back just after.
async fn end_unheard(s: &Scene, device: &FakeDevice, id: &str) {
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 2).await;
    queue(s, admin, &eps).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    device.with(|p| p.jump(1797.0));
    eventually("the jump is noticed", || async { (history(&s.app, admin, eps[0], "ListenDuration").await >= 1797).then_some(()) }).await;
    device.with(|p| p.offline = true);
    tokio::time::sleep(Duration::from_secs(4)).await;
    device.with(|p| {
        p.offline = false;
        p.session = 0;
        p.stop_by_hand();
    });
    shows(&mut phone, id, |d| d["episode_id"] == eps[1] && d["playing"] == true).await;
    assert!(completed(&s.app, admin, eps[0]).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chromecast_that_finished_unheard_goes_on() {
    let tv = chromecast("TV").await;
    let s = Scene::new(|c| c.offline_after = Duration::from_secs(20)).await;
    let id = s.add(&tv.address).await;
    end_unheard(&s, &tv, &id).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_upnp_speaker_that_finished_unheard_goes_on() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|c| c.offline_after = Duration::from_secs(20)).await;
    let id = s.add(&speaker.address).await;
    end_unheard(&s, &speaker, &id).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_end_between_two_questions_is_an_end() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    speaker.with(|p| p.jump(1797.0));
    eventually("the jump is noticed", || async { (history(&s.app, admin, eps[0], "ListenDuration").await >= 1797).then_some(()) }).await;
    speaker.with(|p| p.ends_mid_look = true);
    shows(&mut phone, &id, |d| d["episode_id"] == 0).await;
    assert!(completed(&s.app, admin, eps[0]).await);
    assert_eq!(history(&s.app, admin, eps[0], "ListenDuration").await, 1800);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_speaker_that_comes_back_still_playing_is_picked_up() {
    let (tv, speaker) = (chromecast("TV").await, renderer("Speaker").await);
    let s = Scene::new(|_| {}).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 2).await;
    for (i, (device, address)) in [(&tv, &tv.address), (&speaker.device, &speaker.address)].into_iter().enumerate() {
        let id = s.add(address).await;
        let mut phone = Device::connect(s.port, admin, &format!("phone{i}")).await;
        ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[i], "is_youtube": false, "position_sec": 300 })).await;
        let loaded = device.commands();
        device.with(|p| p.offline = true);
        // Not answering takes a while to notice.
        tokio::time::sleep(Duration::from_secs(4)).await;
        phone.until_devices(|d| !has(d, &id)).await;
        device.with(|p| p.offline = false);
        let shown = shows(&mut phone, &id, |d| d["episode_id"] == eps[i] && d["playing"] == true).await;
        assert!(shown["position_sec"].as_f64().unwrap() > 301.0, "{shown}");
        assert_eq!(device.commands(), loaded, "it wasn't started over");
        let url = device.with(|p| p.url.clone());
        s.app.get(&format!("/api/{}", url.split_once("/api/").unwrap().1)).send().await.assert_ok();
        ok(&mut phone, &id, "stop", json!({})).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_follows_but_cannot_be_played_frees_the_speaker() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 2).await;
    queue(&s, admin, &eps).await;
    exec(&s.app, &format!(r#"UPDATE "Episodes" SET EpisodeURL = 'local://gone/x.mp3' WHERE EpisodeID = {}"#, eps[1])).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    let url = speaker.with(|p| p.url.clone());
    speaker.with(|p| p.jump(1799.5));
    shows(&mut phone, &id, |d| d["episode_id"] == 0).await;
    eventually("the session ends", || async { (sessions(&s).await == Some(0)).then_some(()) }).await;
    s.app.get(&format!("/api/{}", url.split_once("/api/").unwrap().1)).send().await.assert_status(404);
}

#[tokio::test(flavor = "multi_thread")]
async fn next_goes_through_the_whole_queue() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 3).await;
    queue(&s, admin, &eps).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    for ep in [eps[1], eps[2], eps[0]] {
        ok(&mut phone, &id, "next", json!({})).await;
        shows(&mut phone, &id, |d| d["episode_id"] == ep).await;
    }
    // Asking for the next one isn't playing on by itself.
    exec(&s.app, &format!(r#"UPDATE "UserSettings" SET AutoPlayQueue = FALSE WHERE UserID = {}"#, admin.id)).await;
    ok(&mut phone, &id, "next", json!({})).await;
    shows(&mut phone, &id, |d| d["episode_id"] == eps[1]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sleep_timer_that_ran_out_while_paused_is_over() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    ok(&mut phone, &id, "sleep_timer", json!({ "mode": "minutes", "minutes": 5 })).await;
    ok(&mut phone, &id, "pause", json!({})).await;
    s.restart(&mut phone, async || {
        exec(&s.app, r#"UPDATE "CastSessions" SET SleepTimer = '{"mode":"minutes","ends_at":1000}'"#).await;
    })
    .await;
    shows(&mut phone, &id, |d| d["episode_id"] == eps[0] && d["playing"] == false).await;
    ok(&mut phone, &id, "play", json!({})).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(speaker.with(|p| p.state), State::Playing);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chromecast_may_take_a_moment_to_load() {
    let tv = chromecast("TV").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&tv.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    tv.with(|p| p.slow_loads = 3);
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_error_right_after_the_start_is_not_a_failure() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    speaker.with(|p| p.busy_loads = 1);
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_id_from_before_episodes_were_merged_still_plays() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    exec(&s.app, &format!(r#"INSERT INTO "EpisodeIDAliases" (OldEpisodeID, EpisodeID) VALUES (999999, {})"#, eps[0])).await;
    s.app.state.merged_episodes.reset();
    let mut phone = Device::connect(s.port, admin, "phone").await;
    let ack = command(&mut phone, &id, "play_episode", json!({ "episode_id": 999999, "is_youtube": false })).await;
    assert_eq!(ack["ok"], true, "{ack}");
    shows(&mut phone, &id, |d| d["episode_id"] == eps[0]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopping_server_leaves_its_devices_to_the_next_one() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    s.app.state.cast.stop(&s.app.state).await;
    s.app.state.cast.changed();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(s.app.state.cast.online().await.is_empty(), "it doesn't take them back");
    assert!(!s.app.state.redis_client.exists(&s.app.state.cast.config().lease_key).await.unwrap());
    assert_eq!((speaker.with(|p| p.state), sessions(&s).await), (State::Playing, Some(1)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_device_at_an_old_address_is_its_own() {
    use cast::db::{devices, rename_device, save_found, set_device_enabled, Found, Kind};
    let app = TestApp::new().await;
    let found = |key: &str, address: &str| Found { kind: Kind::Cast, key: key.into(), name: key.into(), model: None, address: address.into(), video: false };
    let old = save_found(app.db(), &found("cast:a", "192.168.1.5:8009"), false).await.unwrap();
    rename_device(app.db(), old.id, Some("Bedroom")).await.unwrap();
    set_device_enabled(app.db(), old.id, false).await.unwrap();
    let new = save_found(app.db(), &found("cast:b", "192.168.1.5:8009"), false).await.unwrap();
    assert!(new.id != old.id && new.enabled && new.name == "cast:b", "{new:?}");
    save_found(app.db(), &found("cast:a", "192.168.1.6:8009"), false).await.unwrap();
    let all = devices(app.db()).await.unwrap();
    assert_eq!(all.iter().map(|d| (d.name.as_str(), d.address.as_str())).collect::<Vec<_>>(), [("Bedroom", "192.168.1.6:8009"), ("cast:b", "192.168.1.5:8009")]);
    // One added by address gets its id from a search, and keeps it.
    let by_address = save_found(app.db(), &found("cast@192.168.1.7:8009", "192.168.1.7:8009"), true).await.unwrap();
    assert_eq!(save_found(app.db(), &found("cast:c", "192.168.1.7:8009"), false).await.unwrap().id, by_address.id);
    assert_eq!(save_found(app.db(), &found("cast@192.168.1.7:8009", "192.168.1.7:8009"), true).await.unwrap().key, "cast:c");
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_casting_off_while_a_speaker_is_away_keeps_the_place() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false, "position_sec": 300 })).await;
    speaker.with(|p| p.offline = true);
    tokio::time::sleep(Duration::from_secs(5)).await;
    phone.until_devices(|d| !has(d, &id)).await;
    s.put("cast", json!({ "enabled": false })).await;
    eventually("the session ends", || async { (sessions(&s).await == Some(0)).then_some(()) }).await;
    let at = history(&s.app, admin, eps[0], "ListenDuration").await;
    assert!((300..303).contains(&at), "{at}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_post_without_audio_is_not_sent() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    exec(&s.app, &format!(r#"UPDATE "Episodes" SET EpisodeURL = '' WHERE EpisodeID = {}"#, eps[0])).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    refused(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false }), "unplayable").await;
    assert!(speaker.commands().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_speaker_that_gets_nowhere_is_let_go() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|c| c.stuck_after = Duration::from_secs(12)).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false, "position_sec": 300 })).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    speaker.with(|p| {
        p.jump(303.0);
        p.stuck = true;
    });
    tokio::time::sleep(Duration::from_secs(8)).await;
    until("it's let go", &speaker, |p| p.state == State::Idle).await;
    eventually("the session ends", || async { (sessions(&s).await == Some(0)).then_some(()) }).await;
    assert!((300..310).contains(&history(&s.app, admin, eps[0], "ListenDuration").await));
    let listened = history(&s.app, admin, eps[0], "ListenedSeconds").await;
    assert!(listened <= 10, "waiting isn't listening: {listened}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_speaker_without_a_clock_plays_on_and_finishes() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|c| c.stuck_after = Duration::from_secs(6)).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 2).await;
    speaker.with(|p| p.no_clock = true);
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false, "position_sec": 0 })).await;
    tokio::time::sleep(Duration::from_secs(9)).await;
    assert_eq!(speaker.with(|p| p.state), State::Playing, "it isn't stuck");
    ok(&mut phone, &id, "pause", json!({})).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    ok(&mut phone, &id, "stop", json!({})).await;
    let at = history(&s.app, admin, eps[0], "ListenDuration").await;
    assert!((8..=12).contains(&at), "going by the clock: {at}");

    // From the middle, and to the end.
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[1], "is_youtube": false, "position_sec": 1790 })).await;
    let shown = shows(&mut phone, &id, |d| d["episode_id"] == eps[1]).await;
    assert!(shown["position_sec"].as_f64().unwrap() >= 1790.0, "{shown}");
    tokio::time::sleep(Duration::from_secs(8)).await;
    speaker.with(|p| p.stop_by_hand());
    eventually("finished", || async { completed(&s.app, admin, eps[1]).await.then_some(()) }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_cannot_be_played_is_passed_over() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 5).await;
    queue(&s, admin, &eps).await;
    for gone in [eps[1], eps[2]] {
        exec(&s.app, &format!(r#"UPDATE "Episodes" SET EpisodeURL = 'local://gone/x.mp3' WHERE EpisodeID = {gone}"#)).await;
    }
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    speaker.with(|p| p.jump(1799.5));
    shows(&mut phone, &id, |d| d["episode_id"] == eps[3]).await;
    assert!(completed(&s.app, admin, eps[0]).await);
    // Asked for: past the end of the queue and around, but never back onto the same one.
    ok(&mut phone, &id, "next", json!({})).await;
    shows(&mut phone, &id, |d| d["episode_id"] == eps[4]).await;
    ok(&mut phone, &id, "next", json!({})).await;
    shows(&mut phone, &id, |d| d["episode_id"] == eps[3]).await;
    for gone in [eps[1], eps[2]] {
        assert!(!completed(&s.app, admin, gone).await, "never played");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sleep_timer_outlives_a_change_of_episode() {
    let tv = chromecast("TV").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&tv.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 2).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    ok(&mut phone, &id, "sleep_timer", json!({ "mode": "minutes", "minutes": 10 })).await;
    let before = shows(&mut phone, &id, |d| d["sleep_timer"]["mode"] == "minutes").await["sleep_timer"].clone();
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[1], "is_youtube": false })).await;
    let after = shows(&mut phone, &id, |d| d["episode_id"] == eps[1]).await["sleep_timer"].clone();
    assert_eq!(after, before);
    ok(&mut phone, &id, "stop", json!({})).await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false })).await;
    assert!(shows(&mut phone, &id, |d| d["episode_id"] == eps[0]).await["sleep_timer"].is_null(), "stopping ends it");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_time_in_the_skipped_start_can_be_asked_for() {
    let tv = chromecast("TV").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&tv.address).await;
    let admin = s.app.admin().await;
    let (pod, eps) = s.show(admin, 1).await;
    s.app.post("/api/data/adjust_skip_times").key(admin).json(&json!({ "podcast_id": pod, "start_skip": 60, "end_skip": 0, "user_id": admin.id })).send().await.assert_ok();
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false, "position_sec": 15 })).await;
    let at = tv.with(|p| p.position());
    assert!((15.0..30.0).contains(&at), "{at}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_device_cannot_be_changed() {
    let s = Scene::new(|_| {}).await;
    let admin = s.app.admin().await;
    for change in [json!({ "name": "X" }), json!({ "enabled": false }), json!({})] {
        s.app.put("/api/data/cast/devices/987654").key(admin).json(&change).send().await.assert_status(404);
    }
    s.app.delete("/api/data/cast/devices/987654").key(admin).send().await.assert_status(404);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_playing_the_same_episode_keeps_the_place() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    let mut phone = Device::connect(s.port, admin, "phone").await;
    ok(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false, "position_sec": 1000 })).await;
    let mut tablet = Device::connect(s.port, admin, "tablet").await;
    tablet.report(eps[0], 200.0, true).await;
    phone.until_devices(|d| has(d, "tablet") && find(d, "tablet")["playing"] == true).await;
    listened_elsewhere(&s, admin, eps[0], 210).await;
    // Moving and pausing the speaker are written at once.
    ok(&mut phone, &id, "seek", json!({ "position_sec": 1500 })).await;
    ok(&mut phone, &id, "pause", json!({})).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(history(&s.app, admin, eps[0], "ListenDuration").await, 210);
    // Once the app stops, the speaker's place counts again.
    tablet.report(eps[0], 220.0, false).await;
    phone.until_devices(|d| find(d, "tablet")["playing"] == false).await;
    ok(&mut phone, &id, "play", json!({})).await;
    ok(&mut phone, &id, "seek", json!({ "position_sec": 1600 })).await;
    let at = history(&s.app, admin, eps[0], "ListenDuration").await;
    assert!((1590..1620).contains(&at), "{at}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_that_outlasts_the_answer_still_shows_up() {
    let speaker = renderer("Speaker").await;
    let s = Scene::new(|c| c.answer_within = Duration::from_secs(1)).await;
    let id = s.add(&speaker.address).await;
    let admin = s.app.admin().await;
    let (_, eps) = s.show(admin, 1).await;
    speaker.with(|p| p.dawdles = Duration::from_secs(3));
    let mut phone = Device::connect(s.port, admin, "phone").await;
    refused(&mut phone, &id, "play_episode", json!({ "episode_id": eps[0], "is_youtube": false }), "offline").await;
    shows(&mut phone, &id, |d| d["episode_id"] == eps[0] && d["playing"] == true).await;
}

/// Ask as a plugin what follows, passing over `broken` like a player that can't play it.
async fn told(app: &TestApp, plugin: &TestPlugin, mut body: Value, broken: Option<i32>) -> Value {
    let mut passed = Vec::new();
    loop {
        let next = app.post("/api/plugin/v1/next").bearer(&plugin.token).json(&body).send().await.ok_json();
        if next.is_null() || next["episode_id"].as_i64() != broken.map(i64::from) {
            return next;
        }
        passed.push(json!({ "episode_id": body["episode_id"] }));
        body = json!({ "episode_id": next["episode_id"], "playlist_id": next["playlist_id"], "anchor": next["anchor"], "skip": body["skip"], "passed_over": passed });
    }
}

/// Skip (`S`) and finish (`F`) through the same library on a device and as a plugin that leaves
/// the queue as it is, until nothing follows.
async fn cast_and_plugin_agree(steps: &str, queued: &[usize], from_playlist: bool, plays_on: bool, broken: Option<usize>) {
    use pinepods_api::services::plugins::Scope;
    let tv = chromecast("TV").await;
    let s = Scene::new(|_| {}).await;
    let id = s.add(&tv.address).await;
    let caster = s.app.admin().await;
    let listener = &s.app.user("listener").await;
    let (mut libraries, mut lists, mut plugins) = (Vec::new(), Vec::new(), Vec::new());
    for user in [caster, listener] {
        let (pod, eps) = s.show(user, 5).await;
        queue(&s, user, &queued.iter().map(|i| eps[*i]).collect::<Vec<_>>()).await;
        if let Some(i) = broken {
            exec(&s.app, &format!(r#"UPDATE "Episodes" SET EpisodeURL = 'local://gone/x.mp3' WHERE EpisodeID = {}"#, eps[i])).await;
        }
        if plays_on {
            exec(&s.app, &format!(r#"UPDATE "Podcasts" SET AutoPlayNext = TRUE WHERE PodcastID = {pod}"#)).await;
        }
        let list = json!({
            "user_id": user.id, "name": "Mine", "include_unplayed": true, "include_partially_played": true, "include_played": false,
            "sort_order": "date_asc", "group_by_podcast": false, "icon_name": "ph-playlist", "podcast_ids": [pod], "max_episodes": 3,
        });
        let list = s.app.post("/api/data/create_playlist").key(user).json(&list).send().await.ok_json()["playlist_id"].clone();
        lists.push(if from_playlist { list } else { Value::Null });
        libraries.push(eps);
        plugins.push(s.app.plugin(user, &[Scope::Queue]).await);
    }
    let (casts, hears) = (&libraries[0], &libraries[1]);
    let index = |eps: &[i32], next: &Value| next["episode_id"].as_i64().map(|id| eps.iter().position(|e| i64::from(*e) == id).unwrap());

    let mut phone = Device::connect(s.port, caster, "phone").await;
    let mut start = json!({ "episode_id": casts[0], "is_youtube": false });
    if from_playlist {
        start["playlist_id"] = lists[0].clone();
    }
    ok(&mut phone, &id, "play_episode", start).await;
    let mut current = 0;
    let (mut cast_list, mut list, mut anchor) = (lists[0].clone(), lists[1].clone(), Value::Null);
    let (mut seen, mut ended) = (Vec::new(), false);
    for (i, step) in steps.chars().chain(std::iter::repeat('F')).take(20).enumerate() {
        let skip = step == 'S';
        let at = format!("{steps} at {i}, after {seen:?}");
        if !skip {
            // The device reports it too, but only once it gets to the end below.
            for (user, ep) in [(caster, casts[current]), (listener, hears[current])] {
                let body = json!({ "updates": [{ "episode_id": ep, "position": 1800, "finished": true }] });
                s.app.post("/api/data/progress").key(user).json(&body).send().await.assert_ok();
            }
        }
        // What the device's user is told, with the queue as the device left it.
        let same = json!({ "episode_id": casts[current], "playlist_id": cast_list, "skip": skip });
        let same = told(&s.app, &plugins[0], same, broken.map(|i| casts[i])).await;
        let next = json!({ "episode_id": hears[current], "playlist_id": list, "skip": skip, "anchor": anchor });
        let next = told(&s.app, &plugins[1], next, broken.map(|i| hears[i])).await;
        assert_eq!(index(casts, &same), index(hears, &next), "{at}");
        assert_eq!(same["source"], next["source"], "{at}");

        if skip && !same.is_null() {
            ok(&mut phone, &id, "next", json!({})).await;
        } else if skip {
            refused(&mut phone, &id, "next", json!({}), "nothing_next").await;
        } else {
            tv.with(|p| p.jump(1799.5));
        }
        let expected = if same.is_null() { json!(if skip { casts[current] } else { 0 }) } else { same["episode_id"].clone() };
        shows(&mut phone, &id, |d| d["episode_id"] == expected).await;
        if next.is_null() {
            ended = !skip;
            if ended {
                break;
            }
            continue;
        }
        current = index(hears, &next).unwrap();
        seen.push((current, next["source"].clone()));
        (cast_list, list, anchor) = (same["playlist_id"].clone(), next["playlist_id"].clone(), next["anchor"].clone());
    }
    assert!(ended && seen.len() > 3, "{seen:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_hears_the_queue_a_device_plays() {
    cast_and_plugin_agree("SFFSSF", &[0, 1, 2, 3, 4], false, false, None).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_hears_the_playlist_and_podcast_a_device_plays() {
    cast_and_plugin_agree("SF", &[0, 4, 1], true, false, None).await;
    cast_and_plugin_agree("FS", &[2, 0], false, true, None).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_passes_over_what_a_device_does() {
    cast_and_plugin_agree("SF", &[0, 1, 2, 3, 4], false, false, Some(2)).await;
}
