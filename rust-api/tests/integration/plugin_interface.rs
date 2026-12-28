//! What a plugin shows in its user's apps: the description, the settings and secrets the user
//! enters, and the actions they start.

use std::time::Duration;

use pinepods_api::services::plugins::{self, Scope};

use crate::harness::http::TestResponse;
use crate::harness::*;
use crate::plugin_devices::{dial, second_replica, Plugin};

const INTERFACE: &str = "/api/plugin/v1/interface";
const STATUS: &str = "/api/plugin/v1/status";
const VALUES: &str = "/api/plugin/v1/settings";
const INTERFACES: &str = "/api/data/plugins/interfaces";
const SECRET: &str = "hunter2-correct-horse";

fn description() -> Value {
    json!({
        "description": "Plays on Music\u{202e} Assistant\nspeakers",
        "settings": [
            { "key": "url", "type": "text", "label": "Server\u{7} address", "help": "Where it is", "placeholder": "http://...", "required": true },
            { "key": "token", "type": "secret", "label": "Access token", "required": true },
            { "key": "volume", "type": "number", "label": "Start volume", "min": 0, "max": 100, "step": 5, "default": 30 },
            { "key": "announce", "type": "toggle", "label": "Announce episodes" },
            { "key": "quality", "type": "select", "label": "Quality", "options": [{ "value": "high", "label": "High" }, { "value": "low", "label": "Low" }] }
        ],
        "actions": [
            { "id": "test", "label": "Test connection", "icon": "check", "places": ["settings"] },
            { "id": "send", "label": "Send to kitchen", "icon": "rocket", "places": ["episode", "podcast"], "confirm": "Stop what's playing?" }
        ]
    })
}

async fn describe(app: &TestApp, plugin: &TestPlugin, body: Value) -> TestResponse {
    app.put(INTERFACE).bearer(&plugin.token).json(&body).send().await
}

fn settings_path(plugin: &TestPlugin) -> String {
    format!("/api/data/plugins/{}/settings", plugin.id)
}

async fn save(app: &TestApp, user: &TestUser, plugin: &TestPlugin, values: Value) -> TestResponse {
    app.put(&settings_path(plugin)).key(user).json(&json!({ "values": values })).send().await
}

async fn run(app: &TestApp, user: &TestUser, plugin: &TestPlugin, action: &str, target: Value) -> TestResponse {
    app.post(&format!("/api/data/plugins/{}/actions/{action}", plugin.id)).key(user).json(&json!({ "target": target })).send().await
}

async fn values(app: &TestApp, plugin: &TestPlugin) -> Value {
    app.get(VALUES).bearer(&plugin.token).send().await.ok_json()["values"].clone()
}

/// The value the app gets for a setting; for a secret, whether it's set.
fn shown(settings: &Value, key: &str) -> Value {
    let setting = settings["settings"].as_array().unwrap().iter().find(|s| s["key"] == key).unwrap_or_else(|| panic!("{key} not in {settings}"));
    if setting["type"] == "secret" {
        assert!(setting.get("value").is_none(), "{setting}");
        return setting["is_set"].clone();
    }
    assert!(setting.get("is_set").is_none(), "{setting}");
    setting["value"].clone()
}

struct Scene {
    app: TestApp,
    port: u16,
    user: TestUser,
    plugin: TestPlugin,
}

/// A plugin that described itself, with only the `interface` scope.
async fn scene() -> Scene {
    let app = TestApp::new().await;
    let port = app.listen().await;
    let user = app.user("owner").await;
    let plugin = app.plugin(&user, &[Scope::Interface]).await;
    describe(&app, &plugin, description()).await.assert_ok();
    Scene { app, port, user, plugin }
}

impl Scene {
    async fn connect(&self) -> Plugin {
        Plugin::connect(self.port, &self.plugin.token).await
    }

    async fn show(&self, user: &TestUser) -> (i32, i32) {
        let feed = Feed::with_episodes(&format!("Show {}", user.id), 1);
        let podcast = self.app.subscribe(user, &self.app.feed(&format!("show-{}.xml", user.id), &feed), 1).await;
        (podcast, self.app.episode_id(user, podcast, "Episode 1").await)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_describes_itself_and_its_user_sees_it() {
    let app = TestApp::new().await;
    let admin = app.admin().await.clone();
    let user = app.user("owner").await;
    assert_eq!(app.get(INTERFACES).key(&user).send().await.ok_json(), json!({ "plugins": [] }), "while plugins are off");
    let plugin = app.plugin(&user, &[Scope::Interface]).await;
    let quiet = app.plugin(&user, &Scope::ALL).await;
    assert_eq!(app.get(INTERFACES).key(&user).send().await.ok_json(), json!({ "plugins": [] }), "none described itself");
    assert_eq!(values(&app, &plugin).await, json!({}));

    // A status alone isn't an interface.
    let status = app.put(STATUS).bearer(&plugin.token).json(&json!({ "state": "ok", "text": "Connected,\u{202e} 6\nspeakers" })).send().await.ok_json();
    assert_eq!(status, json!({ "state": "ok", "text": "Connected, 6 speakers" }));
    assert_eq!(app.get(INTERFACES).key(&user).send().await.ok_json(), json!({ "plugins": [] }));

    let stored = describe(&app, &plugin, description()).await.ok_json();
    assert_eq!((&stored["description"], &stored["settings"][0]["label"], &stored["actions"][1]["icon"]), (&json!("Plays on Music Assistant speakers"), &json!("Server address"), &json!("plug")));
    let seen = app.get(INTERFACES).key(&user).send().await.ok_json();
    assert_eq!(
        seen,
        json!({ "plugins": [{
            "id": plugin.id,
            "name": "Test plugin",
            "description": "Plays on Music Assistant speakers",
            "connected": false,
            "status": { "state": "ok", "text": "Connected, 6 speakers" },
            "has_settings": true,
            "actions": [
                { "id": "test", "label": "Test connection", "icon": "check", "places": ["settings"], "confirm": null },
                { "id": "send", "label": "Send to kitchen", "icon": "plug", "places": ["episode", "podcast"], "confirm": "Stop what's playing?" }
            ]
        }] })
    );
    let settings = app.get(&settings_path(&plugin)).key(&user).send().await.ok_json();
    assert_eq!(
        settings,
        json!({ "settings": [
            { "key": "url", "type": "text", "label": "Server address", "help": "Where it is", "placeholder": "http://...", "required": true, "value": null },
            { "key": "token", "type": "secret", "label": "Access token", "required": true, "is_set": false },
            { "key": "volume", "type": "number", "label": "Start volume", "required": false, "min": 0, "max": 100, "step": 5, "default": 30, "value": 30 },
            { "key": "announce", "type": "toggle", "label": "Announce episodes", "required": false, "default": false, "value": false },
            { "key": "quality", "type": "select", "label": "Quality", "required": false, "options": [{ "value": "high", "label": "High" }, { "value": "low", "label": "Low" }], "value": null }
        ] })
    );
    assert_eq!(values(&app, &plugin).await, json!({ "url": null, "token": null, "volume": 30, "announce": false, "quality": null }));

    // The lists say that there is one, and nothing about it.
    for (path, who) in [("/api/data/plugins", &user), ("/api/data/plugins/admin", &admin)] {
        let resp = app.get(path).key(who).send().await;
        let list = resp.ok_json();
        assert_eq!((&list["plugins"][0]["has_interface"], &list["plugins"][1]["has_interface"]), (&json!(true), &json!(false)), "{list}");
        assert!(!resp.text().contains("Server address"), "{list}");
    }
    assert_eq!(app.get(&settings_path(&quiet)).key(&user).send().await.ok_json(), json!({ "settings": [] }));

    // Off: nothing of it is there; on again: all of it is.
    plugins::set_enabled(&app.state, false).await.unwrap();
    assert_eq!(app.get(INTERFACES).key(&user).send().await.ok_json(), json!({ "plugins": [] }));
    app.get(&settings_path(&plugin)).key(&user).send().await.assert_status(404);
    save(&app, &user, &plugin, json!({})).await.assert_status(404);
    run(&app, &user, &plugin, "test", json!({ "kind": "settings" })).await.assert_status(404);
    describe(&app, &plugin, description()).await.assert_status(403);
    app.enable_plugins().await;
    assert_eq!(app.get(INTERFACES).key(&user).send().await.ok_json(), seen);
}

/// The rules themselves are tested next to the code; this is that they apply, and say where.
#[tokio::test(flavor = "multi_thread")]
async fn a_description_that_breaks_a_rule_changes_nothing() {
    let s = scene().await;
    let before = s.app.get(INTERFACES).key(&s.user).send().await.ok_json();
    let mut wrong = description();
    wrong["settings"][4]["options"][1]["label"] = json!("x".repeat(61));
    let mut large = description();
    large["padding"] = json!("x".repeat(33 * 1024));
    for (body, field) in [
        (wrong, "settings[4].options[1].label"),
        (json!({ "settings": [{ "key": "k", "type": "html", "label": "L" }] }), "settings[0].type"),
        (json!({ "settings": [{ "key": "k", "type": "secret", "label": "L", "default": SECRET }] }), "settings[0].default"),
        (json!({ "actions": [{ "id": "a", "label": "L", "places": ["sidebar"] }] }), "actions[0].places"),
        (large, "body"),
        (json!("text"), "body"),
    ] {
        let refused = describe(&s.app, &s.plugin, body).await;
        refused.assert_status(400);
        assert!(refused.json()["message"].as_str().unwrap().contains(&format!("{field}: ")), "{field}: {}", refused.text());
        assert!(!refused.text().contains(SECRET));
    }
    s.app.put(INTERFACE).bearer(&s.plugin.token).raw_body(b"{".to_vec(), "application/json").send().await.assert_status(400);
    s.app.put(INTERFACE).bearer(&s.plugin.token).raw_body(vec![b' '; 65 * 1024], "application/json").send().await.assert_status(413);
    for status in [json!({ "state": "great", "text": "x" }), json!({ "state": "ok", "text": "x".repeat(301) }), json!({})] {
        s.app.put(STATUS).bearer(&s.plugin.token).json(&status).send().await.assert_status(400);
    }
    assert_eq!(s.app.get(INTERFACES).key(&s.user).send().await.ok_json(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_user_enters_settings_and_the_plugin_reads_them() {
    let s = scene().await;
    let mut socket = s.connect().await;
    let saved = save(&s.app, &s.user, &s.plugin, json!({ "url": "http://ma:8095", "token": SECRET, "volume": 45.5, "quality": "low", "announce": true })).await;
    let settings = saved.ok_json();
    assert_eq!(settings, s.app.get(&settings_path(&s.plugin)).key(&s.user).send().await.ok_json());
    assert_eq!(["url", "token", "volume", "quality", "announce"].map(|k| shown(&settings, k)), [json!("http://ma:8095"), json!(true), json!(45.5), json!("low"), json!(true)]);
    // Told that they changed, and not what to.
    assert_eq!(socket.expect("settings_changed").await, json!({ "type": "settings_changed" }));
    assert_eq!(values(&s.app, &s.plugin).await, json!({ "url": "http://ma:8095", "token": SECRET, "volume": 45.5, "quality": "low", "announce": true }));

    // Only what's sent changes; a null clears.
    let settings = save(&s.app, &s.user, &s.plugin, json!({ "volume": null, "quality": null })).await.ok_json();
    assert_eq!(["url", "token", "volume", "quality"].map(|k| shown(&settings, k)), [json!("http://ma:8095"), json!(true), json!(30), Value::Null]);
    socket.expect("settings_changed").await;
    // The same again isn't a change.
    save(&s.app, &s.user, &s.plugin, json!({ "volume": null, "url": "http://ma:8095" })).await.assert_ok();
    save(&s.app, &s.user, &s.plugin, json!({})).await.assert_ok();
    socket.quiet().await;

    for (sent, fields) in [
        (json!({ "volume": 101 }), json!({ "volume": "out_of_range" })),
        (json!({ "volume": "50", "quality": "medium", "made-up": 1 }), json!({ "volume": "invalid", "quality": "invalid", "made-up": "invalid" })),
        (json!({ "url": "x".repeat(2001), "token": "x".repeat(2001) }), json!({ "url": "too_long", "token": "too_long" })),
        (json!({ "url": "", "token": null, "volume": 5 }), json!({ "url": "required", "token": "required" })),
    ] {
        let refused = save(&s.app, &s.user, &s.plugin, sent).await;
        refused.assert_status(400);
        assert_eq!(refused.json(), json!({ "error": "invalid_settings", "fields": fields }));
    }
    for body in [json!({}), json!({ "values": [SECRET] }), json!({ "values": SECRET }), json!([SECRET])] {
        let refused = s.app.put(&settings_path(&s.plugin)).key(&s.user).json(&body).send().await;
        refused.assert_status(400);
        assert!(!refused.text().contains(SECRET));
    }
    socket.quiet().await;
    assert_eq!(values(&s.app, &s.plugin).await, json!({ "url": "http://ma:8095", "token": SECRET, "volume": 30, "quality": null, "announce": true }));

    // As long as they may be, in any language.
    let long = "\u{1f399}".repeat(2000);
    save(&s.app, &s.user, &s.plugin, json!({ "url": long, "token": long })).await.assert_ok();
    assert_eq!(values(&s.app, &s.plugin).await["token"], long);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_description_keeps_the_values_that_still_fit() {
    let s = scene().await;
    save(&s.app, &s.user, &s.plugin, json!({ "url": "http://ma", "token": SECRET, "volume": 80, "quality": "low" })).await.assert_ok();
    // The same one again, as on every start of the plugin.
    describe(&s.app, &s.plugin, description()).await.assert_ok();
    assert_eq!(values(&s.app, &s.plugin).await["token"], SECRET);

    let new = json!({ "settings": [
        { "key": "token", "type": "text", "label": "Not a secret now" },
        { "key": "url", "type": "text", "label": "Renamed" },
        { "key": "volume", "type": "number", "label": "Quieter", "max": 50, "default": 10 },
        { "key": "quality", "type": "toggle", "label": "Other type" }
    ] });
    describe(&s.app, &s.plugin, new).await.assert_ok();
    let resp = s.app.get(&settings_path(&s.plugin)).key(&s.user).send().await;
    let settings = resp.ok_json();
    assert_eq!(["token", "url", "volume", "quality"].map(|k| shown(&settings, k)), [Value::Null, json!("http://ma"), json!(10), json!(false)]);
    assert!(!resp.text().contains(SECRET));
    // What changed its type is dropped for good; the number only waited for its range.
    describe(&s.app, &s.plugin, description()).await.assert_ok();
    assert_eq!(values(&s.app, &s.plugin).await, json!({ "url": "http://ma", "token": null, "volume": 80, "quality": null, "announce": false }));
    describe(&s.app, &s.plugin, json!({})).await.assert_ok();
    let left = s.app.get(INTERFACES).key(&s.user).send().await.ok_json();
    assert_eq!((&left["plugins"][0]["has_settings"], &left["plugins"][0]["actions"]), (&json!(false), &json!([])), "{left}");
}

/// A plugin that offers the speakers it can reach.
#[tokio::test(flavor = "multi_thread")]
async fn a_choice_survives_its_option_being_away() {
    let s = scene().await;
    let offer = async |speakers: &[&str]| {
        let options: Vec<_> = speakers.iter().map(|id| json!({ "value": id, "label": id })).collect();
        let settings = json!([
            { "key": "speaker", "type": "select", "label": "Speaker", "required": true, "options": options },
            { "key": "volume", "type": "number", "label": "Volume" }
        ]);
        describe(&s.app, &s.plugin, json!({ "settings": settings })).await.assert_ok();
    };
    let in_app = async || shown(&s.app.get(&settings_path(&s.plugin)).key(&s.user).send().await.ok_json(), "speaker");
    offer(&["den", "kitchen"]).await;
    save(&s.app, &s.user, &s.plugin, json!({ "speaker": "kitchen" })).await.assert_ok();

    offer(&["den"]).await;
    assert_eq!((&values(&s.app, &s.plugin).await["speaker"], in_app().await), (&Value::Null, Value::Null));
    save(&s.app, &s.user, &s.plugin, json!({ "volume": 5 })).await.assert_ok();
    offer(&["den", "kitchen"]).await;
    assert_eq!((values(&s.app, &s.plugin).await, in_app().await), (json!({ "speaker": "kitchen", "volume": 5 }), json!("kitchen")));
}

/// Two apps saving at once, while the plugin starts.
#[tokio::test(flavor = "multi_thread")]
async fn changes_at_the_same_time_all_count() {
    let s = scene().await;
    save(&s.app, &s.user, &s.plugin, json!({ "url": "http://ma", "token": SECRET })).await.assert_ok();
    let (a, b, c) = tokio::join!(
        save(&s.app, &s.user, &s.plugin, json!({ "volume": 5 })),
        save(&s.app, &s.user, &s.plugin, json!({ "quality": "high" })),
        describe(&s.app, &s.plugin, description()),
    );
    for resp in [a, b, c] {
        resp.assert_ok();
    }
    assert_eq!(values(&s.app, &s.plugin).await, json!({ "url": "http://ma", "token": SECRET, "volume": 5, "quality": "high", "announce": false }));
}

// One thread, so everything the server does is logged to this test's subscriber.
#[tokio::test]
async fn a_secret_stays_between_the_user_and_the_plugin() {
    let app = TestApp::new().await;
    let admin = app.admin().await.clone();
    let user = app.user("owner").await;
    let plugin = app.plugin(&user, &[Scope::Interface]).await;
    let (log, guard) = Log::capture();
    describe(&app, &plugin, description()).await.assert_ok();

    let mut responses = vec![
        save(&app, &user, &plugin, json!({ "url": "http://ma", "token": SECRET })).await,
        save(&app, &user, &plugin, json!({ "volume": 500, "token": format!("{SECRET}2") })).await,
        save(&app, &user, &plugin, json!({ "volume": SECRET })).await,
        save(&app, &admin, &plugin, json!({ "token": SECRET })).await,
        app.put(&settings_path(&plugin)).key(&user).json(&json!({ "values": SECRET })).send().await,
    ];
    let paths = [settings_path(&plugin), INTERFACES.into(), "/api/data/plugins".into(), "/api/data/plugins/admin".into(), "/api/data/config".into()];
    for path in &paths {
        for who in [&user, &admin] {
            responses.push(app.get(path).key(who).send().await);
        }
    }
    let read = app.get(VALUES).bearer(&plugin.token).send().await;
    assert_eq!((read.ok_json()["values"]["token"].as_str(), read.headers["cache-control"].to_str().unwrap()), (Some(SECRET), "no-store"));
    drop(guard);

    for resp in &responses {
        assert!(!resp.text().contains(SECRET), "{}: {}", resp.uri, resp.text());
    }
    let log = log.text();
    assert!(log.contains(VALUES), "nothing was captured");
    assert!(!log.contains(SECRET), "{}", log.lines().filter(|l| l.contains(SECRET)).collect::<Vec<_>>().join("\n"));
    // Nor can it be read in the database, and neither can the address.
    let stored = text(&app, &format!(r#"SELECT SettingValues FROM "Plugins" WHERE PluginID = {}"#, plugin.id)).await.unwrap();
    assert!(!stored.contains("hunter2") && !stored.contains("http://ma") && !stored.contains("token"), "{stored}");

    // Under another key it's lost, not an error: it can be entered again.
    exec(&app, r#"UPDATE "AppSettings" SET EncryptionKey = 'MDEyMzQ1Njc4OTAxMjM0NTY3ODkwMTIzNDU2Nzg5MDE='"#).await;
    assert_eq!(shown(&app.get(&settings_path(&plugin)).key(&user).send().await.ok_json(), "token"), false);
    save(&app, &user, &plugin, json!({ "url": "http://ma", "token": SECRET })).await.assert_ok();
    assert_eq!(values(&app, &plugin).await["token"], SECRET);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_is_only_there_for_its_owner() {
    let s = scene().await;
    save(&s.app, &s.user, &s.plugin, json!({ "url": "http://ma", "token": SECRET })).await.assert_ok();
    let mut socket = s.connect().await;
    let missing = TestPlugin { id: i32::MAX, user_id: 0, token: String::new() };
    for who in [&s.app.user("other").await, s.app.admin().await] {
        assert_eq!(s.app.get(INTERFACES).key(who).send().await.ok_json(), json!({ "plugins": [] }));
        let settings = |plugin: &TestPlugin| s.app.get(&settings_path(plugin)).key(who).send();
        let answers = [
            [settings(&s.plugin).await, settings(&missing).await],
            [save(&s.app, who, &s.plugin, json!({ "volume": 1 })).await, save(&s.app, who, &missing, json!({ "volume": 1 })).await],
            [run(&s.app, who, &s.plugin, "test", json!({ "kind": "settings" })).await, run(&s.app, who, &missing, "test", json!({ "kind": "settings" })).await],
        ];
        for [foreign, missing] in &answers {
            foreign.assert_status(404);
            assert_eq!(foreign.text(), missing.text());
        }
    }
    socket.quiet().await;
    assert_eq!(values(&s.app, &s.plugin).await["volume"], 30);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_takes_the_scope() {
    let app = TestApp::new().await;
    let user = app.user("owner").await;
    let others = app.plugin(&user, &[Scope::Devices, Scope::Playback, Scope::Progress, Scope::Queue]).await;
    describe(&app, &others, description()).await.assert_status(403);
    app.put(STATUS).bearer(&others.token).json(&json!({ "state": "ok", "text": "x" })).send().await.assert_status(403);
    app.get(VALUES).bearer(&others.token).send().await.assert_status(403);
    assert_eq!(app.get(INTERFACES).key(&user).send().await.ok_json(), json!({ "plugins": [] }));

    // And opens nothing else.
    let port = app.listen().await;
    let plugin = app.plugin(&user, &[Scope::Interface]).await;
    app.post("/api/plugin/v1/playback").bearer(&plugin.token).json(&json!({ "episode_id": 1 })).send().await.assert_status(403);
    let mut socket = Plugin::connect(port, &plugin.token).await;
    for message in [
        json!({ "type": "register", "device_id": "kitchen", "name": "Kitchen" }),
        json!({ "type": "report", "device_id": "kitchen" }),
        json!({ "type": "unregister", "device_id": "kitchen" }),
    ] {
        socket.send(message).await;
        assert_eq!(socket.expect("error").await["code"], "missing_scope");
    }
    let devices = app.get("/api/data/now_playing_devices").key(&user).query("user_id", user.id).send().await.ok_json();
    assert_eq!(devices["devices"], json!([]));
    let neither = app.plugin(&user, &[Scope::Playback, Scope::Progress, Scope::Queue]).await;
    assert_eq!(dial(port, "", &[("authorization", format!("Bearer {}", neither.token))]).await.err(), Some(403));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_action_reaches_the_plugin_and_its_answer_the_user() {
    let s = scene().await;
    let (podcast, episode) = s.show(&s.user).await;
    let offline = run(&s.app, &s.user, &s.plugin, "send", json!({ "kind": "episode", "episode_id": episode })).await.ok_json();
    assert_eq!(offline, json!({ "ok": false, "message": null, "reason": "offline" }));

    let mut socket = s.connect().await;
    assert_eq!(s.app.get(INTERFACES).key(&s.user).send().await.ok_json()["plugins"][0]["connected"], true);
    let long = format!("Playing\u{202e} in\n{}", "x".repeat(300));
    let cut = format!("Playing in {}", "x".repeat(189));
    for (action, target, sent, answer, result) in [
        (
            "send",
            json!({ "kind": "episode", "episode_id": episode, "title": "from the app" }),
            json!({ "kind": "episode", "episode_id": episode, "is_youtube": false, "title": "Episode 1" }),
            json!({ "ok": true, "message": long }),
            json!({ "ok": true, "message": cut }),
        ),
        ("send", json!({ "kind": "podcast", "podcast_id": podcast }), json!({ "kind": "podcast", "podcast_id": podcast }), json!({ "ok": true }), json!({ "ok": true, "message": null })),
        (
            "test",
            json!({ "kind": "settings" }),
            json!({ "kind": "settings" }),
            json!({ "ok": false, "message": "Wrong token", "reason": "in_use" }),
            json!({ "ok": false, "message": "Wrong token", "reason": "refused" }),
        ),
    ] {
        let asked = run(&s.app, &s.user, &s.plugin, action, target);
        let plugin = async {
            let msg = socket.expect("action").await;
            assert_eq!(msg["action"], action, "{msg}");
            for (name, value) in sent.as_object().unwrap() {
                assert_eq!(&msg["target"][name], value, "{msg}");
            }
            socket.send(json!({ "type": "result", "cmd_id": "made-up", "ok": true })).await;
            let mut reply = answer;
            reply.as_object_mut().unwrap().extend([("type".into(), json!("result")), ("cmd_id".into(), msg["cmd_id"].clone())]);
            socket.send(reply).await;
        };
        let (got, ()) = tokio::join!(asked, plugin);
        assert_eq!(got.ok_json(), result);
    }

    // Not offered there, or not the user's: the plugin never hears of it.
    let (theirs, foreign) = s.show(&s.app.user("other").await).await;
    for (action, target) in [
        ("send", json!({ "kind": "settings" })),
        ("test", json!({ "kind": "episode", "episode_id": episode })),
        ("made-up", json!({ "kind": "settings" })),
        ("send", json!({ "kind": "episode", "episode_id": foreign })),
        ("send", json!({ "kind": "episode", "episode_id": episode, "is_youtube": true })),
        ("send", json!({ "kind": "episode", "episode_id": -1 })),
        ("send", json!({ "kind": "podcast", "podcast_id": theirs })),
    ] {
        run(&s.app, &s.user, &s.plugin, action, target).await.assert_status(404);
    }
    run(&s.app, &s.user, &s.plugin, "send", json!({ "kind": "user", "user_id": 1 })).await.assert_status(422);
    socket.quiet().await;

    drop(socket);
    eventually("it's gone", || async { (s.app.get(INTERFACES).key(&s.user).send().await.ok_json()["plugins"][0]["connected"] == false).then_some(()) }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_action_nobody_answers_times_out() {
    let s = scene().await;
    let mut socket = s.connect().await;
    let started = std::time::Instant::now();
    let got = run(&s.app, &s.user, &s.plugin, "test", json!({ "kind": "settings" })).await.ok_json();
    assert_eq!(got, json!({ "ok": false, "message": null, "reason": "timeout" }));
    assert!((19..40).contains(&started.elapsed().as_secs()), "{:?}", started.elapsed());
    // A late answer is ignored, and the connection goes on.
    let late = socket.expect("action").await["cmd_id"].clone();
    socket.send(json!({ "type": "result", "cmd_id": late, "ok": true })).await;
    socket.quiet().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn losing_the_plugin_ends_the_wait_for_an_action() {
    let s = scene().await;
    let started = std::time::Instant::now();
    for revoke in [false, true] {
        let mut socket = s.connect().await;
        let asked = run(&s.app, &s.user, &s.plugin, "test", json!({ "kind": "settings" }));
        let lose = async {
            socket.expect("action").await;
            if revoke {
                assert!(plugins::revoke(&s.app.state, s.plugin.id, None).await.unwrap());
            } else {
                plugins::set_enabled(&s.app.state, false).await.unwrap();
            }
            assert_eq!(socket.closed().await, 4001);
        };
        let (got, ()) = tokio::join!(asked, lose);
        assert_eq!(got.ok_json()["reason"], "offline");
        s.app.enable_plugins().await;
    }
    assert!(started.elapsed() < Duration::from_secs(19), "{:?}", started.elapsed());
    run(&s.app, &s.user, &s.plugin, "test", json!({ "kind": "settings" })).await.assert_status(404);
}

#[tokio::test(flavor = "multi_thread")]
async fn actions_are_limited_per_user() {
    let s = scene().await;
    let test = async |user: &TestUser, plugin: &TestPlugin| run(&s.app, user, plugin, "test", json!({ "kind": "settings" })).await.status.as_u16();
    for _ in 0..30 {
        assert_eq!(test(&s.user, &s.plugin).await, 200);
    }
    assert_eq!(test(&s.user, &s.plugin).await, 429);
    let other = s.app.user("other").await;
    let plugin = s.app.plugin(&other, &[Scope::Interface]).await;
    describe(&s.app, &plugin, description()).await.assert_ok();
    assert_eq!(test(&other, &plugin).await, 200);

    // So is the plugin.
    let mut answers = Vec::new();
    for _ in 0..61 {
        answers.push(s.app.get(VALUES).bearer(&s.plugin.token).send().await.status.as_u16());
    }
    assert!(answers.starts_with(&[200; 50]) && answers.ends_with(&[429]), "{answers:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn it_works_from_another_replica() {
    let s = scene().await;
    if !s.app.state.redis_client.is_shared() {
        return; // nothing to share it with
    }
    let (_, second_port) = second_replica(&s.app).await;
    let mut socket = Plugin::connect(second_port, &s.plugin.token).await;
    let (_, episode) = s.show(&s.user).await;
    let test = || run(&s.app, &s.user, &s.plugin, "send", json!({ "kind": "episode", "episode_id": episode }));
    let connected = || async { s.app.get(INTERFACES).key(&s.user).send().await.ok_json()["plugins"][0]["connected"].clone() };
    assert_eq!(connected().await, true);

    // The first ones can be too early for the bridge.
    let mut told = false;
    for volume in 0..20 {
        save(&s.app, &s.user, &s.plugin, json!({ "url": "http://ma", "token": SECRET, "volume": volume })).await.assert_ok();
        if tokio::time::timeout(Duration::from_millis(500), futures::StreamExt::next(&mut socket.socket)).await.is_ok() {
            told = true;
            break;
        }
    }
    assert!(told, "settings_changed never came");
    while tokio::time::timeout(Duration::from_millis(500), futures::StreamExt::next(&mut socket.socket)).await.is_ok() {}

    for (ok, message, result) in [
        (true, "Works", json!({ "ok": true, "message": "Works" })),
        (false, "Wrong token", json!({ "ok": false, "message": "Wrong token", "reason": "refused" })),
    ] {
        let plugin = async {
            let msg = socket.expect("action").await;
            assert_eq!((&msg["action"], &msg["target"]["title"], &msg["target"]["podcast"]), (&json!("send"), &json!("Episode 1"), &json!(format!("Show {}", s.user.id))), "{msg}");
            socket.send(json!({ "type": "result", "cmd_id": msg["cmd_id"], "ok": ok, "message": message })).await;
        };
        let (got, ()) = tokio::join!(test(), plugin);
        assert_eq!(got.ok_json(), result);
    }

    // Revoked over here while it's working on something over there.
    let lose = async {
        socket.expect("action").await;
        plugins::set_enabled(&s.app.state, false).await.unwrap();
        assert_eq!(socket.closed().await, 4001);
    };
    let started = std::time::Instant::now();
    let (got, ()) = tokio::join!(test(), lose);
    assert_eq!(got.ok_json()["reason"], "offline");
    s.app.enable_plugins().await;
    assert_eq!(connected().await, false);
    assert_eq!(test().await.ok_json()["reason"], "offline");
    assert!(started.elapsed() < Duration::from_secs(19), "{:?}", started.elapsed());
}

/// What the plugin gets for a target.
async fn told(s: &Scene, socket: &mut Plugin, target: Value) -> Value {
    let plugin = async {
        let msg = socket.expect("action").await;
        socket.send(json!({ "type": "result", "cmd_id": msg["cmd_id"], "ok": true })).await;
        msg["target"].clone()
    };
    let (got, target) = tokio::join!(run(&s.app, &s.user, &s.plugin, "send", target), plugin);
    got.assert_ok();
    target
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_is_told_what_was_chosen() {
    let s = scene().await;
    let mut socket = s.connect().await;
    let (pod, ep) = s.show(&s.user).await;
    // Address literals, so nothing is looked up.
    let set = async |table: &str, id: &str, values: &str| exec(&s.app, &format!(r#"UPDATE "{table}" SET {values} WHERE {id}"#)).await;
    let (is_pod, is_ep) = (format!("PodcastID = {pod}"), format!("EpisodeID = {ep}"));
    set("Podcasts", &is_pod, "PodcastName = 'The Show', Author = 'Someone', FeedURL = 'https://93.184.215.14/show.xml', WebsiteURL = 'https://93.184.215.14/', ArtworkURL = 'https://93.184.215.14/show.jpg'").await;
    set("Episodes", &is_ep, "EpisodeURL = 'https://93.184.215.14/1.mp3', EpisodeArtwork = '', EpisodeDuration = 1800, EpisodePubDate = '2026-12-27 10:00:00'").await;
    let chosen = json!({ "kind": "episode", "episode_id": ep, "title": "from the app", "url": "https://evil.example", "podcast": "x", "extra": 1 });
    let public = json!({
        "kind": "episode", "episode_id": ep, "is_youtube": false, "title": "Episode 1", "podcast": "The Show", "duration": 1800,
        "published": "2026-12-27T10:00:00Z", "url": "https://93.184.215.14/1.mp3", "artwork": "https://93.184.215.14/show.jpg"
    });
    assert_eq!(told(&s, &mut socket, chosen.clone()).await, public);
    let show = json!({ "kind": "podcast", "podcast_id": pod, "feed_url": "https://evil.example" });
    assert_eq!(
        told(&s, &mut socket, show.clone()).await,
        json!({
            "kind": "podcast", "podcast_id": pod, "title": "The Show", "author": "Someone", "url": "https://93.184.215.14/",
            "feed_url": "https://93.184.215.14/show.xml", "artwork": "https://93.184.215.14/show.jpg"
        })
    );

    // Nothing on the server's own network, and no login or key in an address.
    set("Episodes", &is_ep, "EpisodeURL = 'http://user:pw@93.184.215.14/1.mp3', EpisodeArtwork = 'http://10.0.0.5/a.jpg', EpisodeDuration = 0").await;
    set("Podcasts", &is_pod, "WebsiteURL = 'https://93.184.215.14/?token=abc', Author = '', ArtworkURL = 'http://127.0.0.1/a.jpg'").await;
    let t = told(&s, &mut socket, chosen.clone()).await;
    assert_eq!([&t["url"], &t["artwork"], &t["duration"]], [&Value::Null; 3], "{t}");
    let t = told(&s, &mut socket, show.clone()).await;
    assert_eq!([&t["url"], &t["artwork"], &t["author"]], [&Value::Null; 3], "{t}");

    // A feed with a login keeps every address to itself, also the harmless ones.
    set("Episodes", &is_ep, "EpisodeURL = 'https://93.184.215.14/1.mp3', EpisodeArtwork = 'https://93.184.215.14/1.jpg'").await;
    set("Podcasts", &is_pod, "Username = 'listener7', Password = 'hunter2', WebsiteURL = 'https://93.184.215.14/', ArtworkURL = 'https://93.184.215.14/show.jpg'").await;
    for target in [chosen, show] {
        let t = told(&s, &mut socket, target).await;
        assert!(t["title"].is_string(), "{t}");
        for secret in ["93.184", "listener7", "hunter2", "http"] {
            assert!(!t.to_string().contains(secret), "{t}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_file_is_only_named_by_its_title() {
    let s = scene().await;
    let mut socket = s.connect().await;
    let name = format!("plugin-ui-{}", s.app.tag);
    std::fs::write(files::local_media_folder(&name).join("one.mp3"), files::mp3_bytes()).unwrap();
    let body = json!({ "user_id": s.user.id, "directory_path": name, "podcast_name": "Folder" });
    let added = s.app.post("/api/data/add_local_podcast").key(&s.user).json(&body).send().await.ok_json();
    let pod = added["data"]["podcastid"].as_i64().unwrap() as i32;
    let ep = s.app.episodes(&s.user, pod).await[0]["Episodeid"].as_i64().unwrap();
    for target in [json!({ "kind": "episode", "episode_id": ep }), json!({ "kind": "podcast", "podcast_id": pod })] {
        let t = told(&s, &mut socket, target).await;
        assert!(t["title"].is_string() && t["url"].is_null() && t["artwork"].is_null(), "{t}");
        assert!(!t.to_string().contains("one.mp3") && !t.to_string().contains("local://") && !t.to_string().contains(&name), "{t}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_comes_with_its_public_page() {
    let s = scene().await;
    let mut socket = s.connect().await;
    let channel = s.app.youtube_channel("plugin-ui").video(1, 2);
    s.app.publish_channel(&channel);
    let pod = s.app.subscribe_channel(&s.user, &channel, 30).await;
    let video = int(&s.app, &format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE PodcastID = {pod}"#)).await.unwrap();
    let t = told(&s, &mut socket, json!({ "kind": "episode", "episode_id": video, "is_youtube": true })).await;
    assert_eq!((&t["is_youtube"], &t["url"]), (&json!(true), &json!(format!("https://www.youtube.com/watch?v={}", channel.video_id(1)))), "{t}");
    assert!(t["title"].is_string(), "{t}");
    let t = told(&s, &mut socket, json!({ "kind": "podcast", "podcast_id": pod })).await;
    assert!(t["url"].as_str().unwrap().starts_with("https://www.youtube.com/channel/") && t["feed_url"].is_null(), "{t}");
}
