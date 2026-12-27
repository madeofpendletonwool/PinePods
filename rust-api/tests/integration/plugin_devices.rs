//! Devices a plugin brings over its own socket, as the user's apps see and control them.

use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pinepods_api::handlers::nowplaying::{spawn_nowplaying_bridge, NowPlayingManager};
use pinepods_api::services::plugin_devices::{MAX_DEVICES, MAX_FRAME};
use pinepods_api::services::plugins::{self, Scope};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, protocol::frame::coding::CloseCode, Error, Message};

use crate::harness::plugins::TestPlugin;
use crate::harness::*;
use crate::now_playing::{find, has, Device};

const ALL: &[&str] = &["play", "pause", "seek", "play_episode", "volume_set"];

struct Plugin {
    socket: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
}

/// The HTTP status of a refused connection.
async fn dial(port: u16, query: &str, headers: &[(&'static str, String)]) -> Result<Plugin, u16> {
    let mut request = format!("ws://127.0.0.1:{port}/ws/api/plugin/devices{query}").into_client_request().unwrap();
    for (name, value) in headers {
        request.headers_mut().insert(*name, value.parse().unwrap());
    }
    match tokio_tungstenite::connect_async(request).await {
        Ok((socket, _)) => Ok(Plugin { socket }),
        Err(Error::Http(response)) => Err(response.status().as_u16()),
        Err(e) => panic!("{e}"),
    }
}

impl Plugin {
    async fn connect(port: u16, token: &str) -> Plugin {
        let mut plugin = dial(port, "", &[("authorization", format!("Bearer {token}"))]).await.expect("connect");
        let ready = plugin.expect("ready").await;
        assert_eq!(ready["protocol"], 1, "{ready}");
        plugin
    }

    async fn send(&mut self, message: Value) {
        self.socket.send(Message::text(message.to_string())).await.unwrap();
    }

    /// The next message, which has to be of `kind`.
    async fn expect(&mut self, kind: &str) -> Value {
        let wait = async {
            loop {
                match self.socket.next().await {
                    Some(Ok(Message::Text(text))) => return serde_json::from_str::<Value>(text.as_str()).unwrap(),
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    other => panic!("socket ended waiting for {kind}: {other:?}"),
                }
            }
        };
        let value = tokio::time::timeout(Duration::from_secs(20), wait).await.unwrap_or_else(|_| panic!("timed out waiting for {kind}"));
        assert_eq!(value["type"], kind, "{value}");
        value
    }

    async fn quiet(&mut self) {
        let next = tokio::time::timeout(Duration::from_millis(300), self.socket.next()).await;
        assert!(next.is_err(), "{next:?}");
    }

    /// Register a device; returns its id on the relay.
    async fn register(&mut self, id: &str, capabilities: &[&str]) -> String {
        self.send(json!({ "type": "register", "device_id": id, "name": format!("{id} speaker"), "device_type": "speaker", "capabilities": capabilities })).await;
        let registered = self.expect("registered").await;
        assert_eq!(registered["device_id"], id, "{registered}");
        registered["relay_id"].as_str().unwrap().to_string()
    }

    async fn report(&mut self, id: &str, episode: i32, position: f64) {
        self.send(json!({ "type": "report", "device_id": id, "episode_id": episode, "position_sec": position, "playing": true, "volume_level": 40 })).await;
    }

    /// The close code the server ends this with.
    async fn closed(&mut self) -> u16 {
        let wait = async {
            loop {
                match self.socket.next().await {
                    Some(Ok(Message::Close(Some(frame)))) => return u16::from(frame.code),
                    Some(Ok(_)) => {}
                    other => panic!("ended without a code: {other:?}"),
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(10), wait).await.expect("closed")
    }
}

async fn command(from: &mut Device, target: &str, action: &str, args: Value) {
    from.send(json!({ "type": "command", "cmd_id": "c", "target_device_id": target, "action": action, "args": args })).await;
}

async fn refused(from: &mut Device, target: &str, action: &str, reason: &str) {
    command(from, target, action, json!({})).await;
    let ack = from.expect("ack", |_| true).await;
    assert_eq!((&ack["ok"], &ack["reason"]), (&json!(false), &json!(reason)), "{ack}");
}

async fn listed(app: &TestApp, user: &TestUser) -> Vec<Value> {
    let body = app.get("/api/data/now_playing_devices").key(user).query("user_id", user.id).send().await.ok_json();
    body["devices"].as_array().unwrap().clone()
}

struct Scene {
    app: TestApp,
    port: u16,
    user: TestUser,
    plugin: TestPlugin,
}

impl Scene {
    async fn new() -> Scene {
        // How long a command waits; long enough for a busy test machine.
        Self::answering_within(Duration::from_secs(20)).await
    }

    async fn answering_within(limit: Duration) -> Scene {
        let app = TestApp::with_config(|c| c.cast.answer_within = limit).await;
        let port = app.listen().await;
        let user = app.user("listener").await;
        let plugin = app.plugin(&user, &[Scope::Devices]).await;
        Scene { app, port, user, plugin }
    }

    async fn connect(&self) -> Plugin {
        Plugin::connect(self.port, &self.plugin.token).await
    }

    async fn phone(&self) -> Device {
        Device::connect(self.port, &self.user, "phone").await
    }

    async fn episode(&self, user: &TestUser, title: &str) -> i32 {
        let feed = Feed::new(&format!("Show {} {}", user.id, self.app.tag)).episode(Episode::new(1).title(title).duration(Some(1800)));
        let pod = self.app.subscribe(user, &self.app.feed(&format!("show-{}.xml", user.id), &feed), 1).await;
        self.app.episode_id(user, pod, title).await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_socket_brings_many_devices() {
    let s = Scene::new().await;
    let episode = s.episode(&s.user, "The real title").await;
    let mut phone = s.phone().await;
    let mut plugin = s.connect().await;
    let kitchen = plugin.register("kitchen", ALL).await;
    let den = plugin.register("den", &["pause", "self_destruct"]).await;
    assert_eq!(kitchen, format!("plugin:{}:kitchen", s.plugin.id));

    plugin
        .send(json!({ "type": "report", "device_id": "kitchen", "episode_id": episode, "title": "Fake", "artwork_url": "https://evil.example/x.png",
            "position_sec": 61.5, "duration_sec": 1790, "playing": true, "speed": 1.25, "volume_level": 30, "volume_muted": false, "sleep_timer": { "mode": "end_of_episode" } }))
        .await;
    let list = phone.until_devices(|d| has(d, &den) && has(d, &kitchen) && find(d, &kitchen)["episode_id"] == episode).await;
    let shown = find(&list, &kitchen);
    assert_eq!((&shown["title"], &shown["device_type"], &shown["device_name"]), (&json!("The real title"), &json!("Speaker"), &json!("kitchen speaker")), "{shown}");
    assert!(!shown["artwork_url"].as_str().unwrap().contains("evil"), "{shown}");
    assert_eq!((&shown["position_sec"], &shown["duration_sec"], &shown["speed"]), (&json!(61.5), &json!(1790.0), &json!(1.25)), "{shown}");
    assert_eq!((&shown["volume_level"], &shown["volume_muted"], &shown["sleep_timer"]["mode"]), (&json!(30.0), &json!(false), &json!("end_of_episode")), "{shown}");
    let idle = find(&list, &den);
    assert_eq!((&idle["episode_id"], &idle["capabilities"]), (&json!(0), &json!(["pause"])), "{idle}");

    // The same episode isn't looked up again.
    exec(&s.app, &format!(r#"UPDATE "Episodes" SET EpisodeTitle = 'Renamed' WHERE EpisodeID = {episode}"#)).await;
    plugin.report("kitchen", episode, 70.0).await;
    let list = phone.until_devices(|d| find(d, &kitchen)["position_sec"] == 70.0).await;
    assert_eq!(find(&list, &kitchen)["title"], "The real title");

    // A rename keeps what it plays.
    plugin.send(json!({ "type": "register", "device_id": "kitchen", "name": "Cook's", "device_type": "tv", "capabilities": ["play"] })).await;
    plugin.expect("registered").await;
    let list = phone.until_devices(|d| find(d, &kitchen)["device_name"] == "Cook's").await;
    assert_eq!((&find(&list, &kitchen)["device_type"], &find(&list, &kitchen)["episode_id"]), (&json!("TV"), &json!(episode)));

    plugin.send(json!({ "type": "unregister", "device_id": "den" })).await;
    phone.until_devices(|d| !has(d, &den) && has(d, &kitchen)).await;
    drop(plugin);
    phone.until_devices(|d| !has(d, &kitchen) && has(d, "phone")).await;
    assert!(!has(&listed(&s.app, &s.user).await, &kitchen));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_comes_back_with_its_result() {
    let s = Scene::new().await;
    let mut phone = s.phone().await;
    let mut plugin = s.connect().await;
    let kitchen = plugin.register("kitchen", ALL).await;
    plugin.register("den", ALL).await;

    command(&mut phone, &kitchen, "seek", json!({ "position_sec": 12 })).await;
    let sent = plugin.expect("command").await;
    assert_eq!((&sent["device_id"], &sent["action"], &sent["args"]["position_sec"]), (&json!("kitchen"), &json!("seek"), &json!(12)), "{sent}");
    plugin.send(json!({ "type": "result", "cmd_id": "made-up", "ok": false, "reason": "offline" })).await;
    plugin.send(json!({ "type": "result", "cmd_id": sent["cmd_id"], "ok": true })).await;
    let ack = phone.expect("ack", |_| true).await;
    assert_eq!((&ack["ok"], &ack["cmd_id"], &ack["target_device_id"]), (&json!(true), &json!("c"), &json!(kitchen)), "{ack}");

    // Only the reasons the apps have words for get through; a second answer changes nothing.
    for (said, told) in [("not_downloaded", "not_downloaded"), ("<script>", "refused")] {
        command(&mut phone, &kitchen, "play", json!({})).await;
        let id = plugin.expect("command").await["cmd_id"].clone();
        for ok in [false, true] {
            plugin.send(json!({ "type": "result", "cmd_id": id, "ok": ok, "reason": said })).await;
        }
        let ack = phone.expect("ack", |_| true).await;
        assert_eq!((&ack["ok"], &ack["reason"]), (&json!(false), &json!(told)), "{ack}");
    }

    refused(&mut phone, &kitchen, "next", "unsupported").await;
    plugin.quiet().await;

    // Gone while it was asked.
    command(&mut phone, &kitchen, "pause", json!({})).await;
    plugin.expect("command").await;
    plugin.send(json!({ "type": "unregister", "device_id": "kitchen" })).await;
    let ack = phone.expect("ack", |_| true).await;
    assert_eq!(ack["reason"], "offline", "{ack}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_nobody_answers_times_out() {
    let s = Scene::answering_within(Duration::from_millis(700)).await;
    let mut phone = s.phone().await;
    let mut plugin = s.connect().await;
    let kitchen = plugin.register("kitchen", ALL).await;
    refused(&mut phone, &kitchen, "pause", "offline").await;
    let late = plugin.expect("command").await["cmd_id"].clone();
    plugin.send(json!({ "type": "result", "cmd_id": late, "ok": true })).await;
    plugin.quiet().await;
    // Still in business.
    plugin.register("den", ALL).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_and_episodes_stay_with_their_user() {
    let s = Scene::new().await;
    let other = s.app.user("other").await;
    let theirs = s.episode(&other, "Private").await;
    let ours = s.episode(&s.user, "Ours").await;
    let mut phone = s.phone().await;
    let mut stranger = Device::connect(s.port, &other, "stranger").await;
    let mut plugin = s.connect().await;
    let kitchen = plugin.register("kitchen", ALL).await;
    plugin.report("kitchen", ours, 5.0).await;
    phone.until_devices(|d| has(d, &kitchen) && find(d, &kitchen)["episode_id"] == ours).await;

    assert!(!has(&listed(&s.app, &other).await, &kitchen));
    refused(&mut stranger, &kitchen, "pause", "offline").await;
    plugin.quiet().await;

    let mut answers = Vec::new();
    for episode in [theirs, 2_147_483_000, -4] {
        plugin.report("kitchen", episode, 5.0).await;
        let mut error = plugin.expect("error").await;
        assert_eq!(error["code"], "unknown_episode", "{error}");
        error["device_id"].take();
        answers.push(error);
    }
    assert!(answers.iter().all(|a| *a == answers[0]), "a foreign and a missing one look the same: {answers:?}");
    let list = phone.until_devices(|d| find(d, &kitchen)["episode_id"] == 0).await;
    let shown = find(&list, &kitchen);
    assert_eq!((&shown["title"], &shown["playing"], &shown["volume_level"]), (&json!(""), &json!(false), &json!(40.0)), "{shown}");

    // Another plugin can use the same name without getting in the way.
    let second = s.app.plugin(&s.user, &[Scope::Devices]).await;
    let mut more = Plugin::connect(s.port, &second.token).await;
    let twin = more.register("kitchen", ALL).await;
    assert_ne!(twin, kitchen);
    phone.until_devices(|d| has(d, &kitchen) && has(d, &twin)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_newer_connection_replaces_the_older() {
    let s = Scene::new().await;
    let mut phone = s.phone().await;
    let mut old = s.connect().await;
    let kitchen = old.register("kitchen", ALL).await;
    let den = old.register("den", ALL).await;
    phone.until_devices(|d| has(d, &kitchen) && has(d, &den)).await;

    let mut new = s.connect().await;
    assert_eq!(old.closed().await, 4000);
    new.register("kitchen", ALL).await;
    phone.until_devices(|d| has(d, &kitchen) && !has(d, &den)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let now = listed(&s.app, &s.user).await;
    assert!(has(&now, &kitchen) && !has(&now, &den), "{now:?}");
    command(&mut phone, &kitchen, "pause", json!({})).await;
    new.expect("command").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_newer_connection_replaces_one_on_another_replica() {
    let s = Scene::new().await;
    if !s.app.state.redis_client.is_shared() {
        return; // nothing to share it with
    }
    let mut state = s.app.state.clone();
    state.now_playing_manager = Arc::new(NowPlayingManager::new());
    state.instance_id = Arc::from(format!("second-{}", s.app.tag).as_str());
    state.plugins = Default::default();
    let router = {
        let state = state.clone();
        std::thread::Builder::new().stack_size(8 << 20).spawn(move || pinepods_api::create_app(state)).unwrap().join().unwrap()
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let second_port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, router).await });
    spawn_nowplaying_bridge(s.app.state.clone());
    spawn_nowplaying_bridge(state.clone());

    let mut phone = Device::connect(second_port, &s.user, "phone").await;
    let mut old = s.connect().await;
    let kitchen = old.register("kitchen", ALL).await;
    let den = old.register("den", ALL).await;
    // Seen over there once the bridge is up.
    eventually("the bridge", || async {
        s.app.state.now_playing_manager.plugins.recheck(s.plugin.id);
        listed(&s.app, &s.user).await.iter().any(|d| d["device_id"] == den.as_str()).then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    let mut new = Plugin::connect(second_port, &s.plugin.token).await;
    new.register("kitchen", ALL).await;
    assert_eq!(old.closed().await, 4000);
    phone.until_devices(|d| has(d, &kitchen) && !has(d, &den)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let now = listed(&s.app, &s.user).await;
    assert!(has(&now, &kitchen) && !has(&now, &den), "{now:?}");

    // Revoked on one replica, closed on the other.
    assert!(plugins::revoke(&s.app.state, s.plugin.id, None).await.unwrap());
    assert_eq!(new.closed().await, 4001);
    phone.until_devices(|d| !has(d, &kitchen)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn losing_the_right_to_connect_ends_it_at_once() {
    let s = Scene::new().await;
    let mut phone = s.phone().await;

    let mut plugin = s.connect().await;
    let kitchen = plugin.register("kitchen", ALL).await;
    phone.until_devices(|d| has(d, &kitchen)).await;
    plugins::set_enabled(&s.app.state, false).await.unwrap();
    assert_eq!(plugin.closed().await, 4001);
    phone.until_devices(|d| !has(d, &kitchen)).await;
    refused(&mut phone, &kitchen, "pause", "offline").await;
    let bearer = [("authorization", format!("Bearer {}", s.plugin.token))];
    assert_eq!(dial(s.port, "", &bearer).await.err(), Some(403));

    s.app.enable_plugins().await;
    let mut plugin = s.connect().await;
    plugin.register("kitchen", ALL).await;
    phone.until_devices(|d| has(d, &kitchen)).await;
    plugins::revoke(&s.app.state, s.plugin.id, None).await.unwrap();
    assert_eq!(plugin.closed().await, 4001);
    phone.until_devices(|d| !has(d, &kitchen)).await;
    assert_eq!(dial(s.port, "", &bearer).await.err(), Some(401));

    let third = s.app.plugin(&s.user, &[Scope::Devices]).await;
    let mut plugin = Plugin::connect(s.port, &third.token).await;
    let kitchen = plugin.register("kitchen", ALL).await;
    phone.until_devices(|d| has(d, &kitchen)).await;
    s.app.delete(&format!("/api/data/user/delete/{}", s.user.id)).key(s.app.admin().await).send().await.assert_ok();
    assert_eq!(plugin.closed().await, 4001);
    eventually("the devices are gone", || async {
        s.app.state.redis_client.get_now_playing_devices(s.user.id).await.unwrap().iter().all(|d| d.device_id != kitchen).then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn too_much_ends_it_with_a_reason() {
    let s = Scene::new().await;
    let mut phone = s.phone().await;

    // As big as allowed is only a bad message.
    let mut plugin = s.connect().await;
    plugin.socket.send(Message::text("x".repeat(MAX_FRAME))).await.unwrap();
    assert_eq!(plugin.expect("error").await["code"], "invalid_message");
    let kitchen = plugin.register("kitchen", ALL).await;
    phone.until_devices(|d| has(d, &kitchen)).await;
    plugin.socket.send(Message::text("x".repeat(MAX_FRAME + 1))).await.unwrap();
    assert_eq!(plugin.closed().await, u16::from(CloseCode::Size));
    phone.until_devices(|d| !has(d, &kitchen)).await;

    let mut plugin = s.connect().await;
    plugin.register("kitchen", ALL).await;
    let flood = async {
        for _ in 0..5000 {
            if plugin.socket.feed(Message::text(r#"{"type":"result","cmd_id":"x","ok":true}"#)).await.is_err() {
                break;
            }
        }
        let _ = plugin.socket.flush().await;
    };
    flood.await;
    assert_eq!(plugin.closed().await, 4002);
    phone.until_devices(|d| !has(d, &kitchen)).await;

    let mut plugin = s.connect().await;
    for i in 0..MAX_DEVICES {
        plugin.register(&format!("d{i}"), &["pause"]).await;
    }
    plugin.send(json!({ "type": "register", "device_id": "one-more", "name": "x" })).await;
    assert_eq!(plugin.closed().await, 4004);
    eventually("all of them are gone", || async { (listed(&s.app, &s.user).await.len() == 1).then_some(()) }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_that_stops_reading_is_dropped() {
    let s = Scene::new().await;
    let mut phone = s.phone().await;
    let mut plugin = s.connect().await;
    let mut devices = Vec::new();
    for i in 0..MAX_DEVICES {
        devices.push(plugin.register(&format!("d{i}"), &["pause"]).await);
    }
    phone.until_devices(|d| d.len() == MAX_DEVICES + 1).await;
    // More than the network holds on to, and nobody reads it.
    let filler = "x".repeat(4000);
    for _ in 0..32 {
        for device in &devices {
            command(&mut phone, device, "pause", json!({ "filler": filler })).await;
        }
    }
    phone.until_devices(|d| d.len() == 1).await;
    drop(plugin);
}

#[tokio::test(flavor = "multi_thread")]
async fn mistakes_are_answered_and_forgiven() {
    let s = Scene::new().await;
    let mut plugin = s.connect().await;
    for (message, code) in [
        (json!({ "type": "devices" }), "invalid_message"),
        (json!([1, 2]), "invalid_message"),
        (json!({ "type": "register", "device_id": "two words", "name": "x" }), "invalid_device"),
        (json!({ "type": "register", "device_id": "x", "name": " " }), "invalid_device"),
        (json!({ "type": "report", "device_id": "never-registered", "episode_id": 0 }), "unknown_device"),
        (json!({ "type": "unregister", "device_id": "never-registered" }), "unknown_device"),
    ] {
        plugin.send(message.clone()).await;
        assert_eq!(plugin.expect("error").await["code"], code, "{message}");
    }
    plugin.register("kitchen", ALL).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_plugin_token_in_the_header_opens_it() {
    let s = Scene::new().await;
    let token = &s.plugin.token;
    let queue_only = s.app.plugin(&s.user, &[Scope::Queue]).await;
    let key = &s.user.api_key;
    for (what, query, headers, status) in [
        ("nothing", String::new(), vec![], 401),
        ("the token as api_key", format!("?api_key={token}"), vec![], 401),
        ("the token as token", format!("?token={token}"), vec![], 401),
        ("the token in Api-Key", String::new(), vec![("api-key", token.clone())], 401),
        ("an API key", String::new(), vec![("api-key", key.clone())], 401),
        ("an API key as bearer", String::new(), vec![("authorization", format!("Bearer {key}"))], 401),
        ("an API key in the query", format!("?api_key={key}"), vec![], 401),
        ("another scope", String::new(), vec![("authorization", format!("Bearer {}", queue_only.token))], 403),
    ] {
        assert_eq!(dial(s.port, &query, &headers).await.err(), Some(status), "{what}");
    }
    // And the apps' own socket doesn't take a plugin's token.
    let apps = format!("ws://127.0.0.1:{}/ws/api/nowplaying/{}?api_key={token}&device_id=x", s.port, s.user.id);
    assert!(tokio_tungstenite::connect_async(apps).await.is_err());
}
