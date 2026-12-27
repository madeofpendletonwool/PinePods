//! Plugins: off until an admin turns them on, and tokens that open plugin routes and nothing else.

use std::time::Duration;

use pinepods_api::services::plugins::{self, PluginCaller, Scope};

use super::demo::{demo_app, start};
use crate::harness::*;
use crate::support::openapi::Spec;

const ME: &str = "/api/plugin/v1/me";

#[tokio::test(flavor = "multi_thread")]
async fn a_token_says_whose_it_is_while_plugins_are_on() {
    let app = TestApp::new().await;
    let user = app.user("owner").await;
    assert!(!plugins::db::enabled(app.db()).await.unwrap(), "off by default");
    let refused = plugins::create(&app.state, user.id, "Too early", &[Scope::Queue]).await;
    assert!(refused.is_err(), "nobody makes a plugin while they're off");

    let plugin = app.plugin(&user, &[Scope::Queue, Scope::Devices, Scope::Queue]).await;
    let me = app.get(ME).bearer(&plugin.token).send().await.ok_json();
    assert_eq!(me, json!({ "plugin_id": plugin.id, "name": "Test plugin", "scopes": ["devices", "queue"], "user_id": user.id }));

    // Off: refused, and it works again once it's back on.
    plugins::set_enabled(&app.state, false).await.unwrap();
    app.get(ME).bearer(&plugin.token).send().await.assert_status(403);
    assert!(!plugins::is_active(&app.state, plugin.id).await.unwrap());
    app.enable_plugins().await;
    app.get(ME).bearer(&plugin.token).send().await.assert_ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_is_only_taken_from_the_authorization_header() {
    let app = TestApp::new().await;
    let user = app.user("owner").await;
    let token = app.plugin(&user, &[Scope::Queue]).await.token;

    app.get(ME).send().await.assert_status(401);
    app.get(ME).query("token", &token).query("api_key", &token).query("access_token", &token).send().await.assert_status(401);
    app.get(ME).api_key(&token).send().await.assert_status(401);
    app.get(ME).basic_auth(&user.username, &token).send().await.assert_status(401);
    app.get(ME).header("Authorization", &token).send().await.assert_status(401);
    app.get(ME).bearer(&format!("{token}0")).send().await.assert_status(401);
    app.get(ME).bearer(&token).bearer(&token).send().await.assert_status(401);
    app.get(ME).bearer(&token).send().await.assert_ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_does_only_what_its_scopes_say() {
    let app = TestApp::new().await;
    let user = app.user("owner").await;
    let plugin = app.plugin(&user, &[Scope::Playback]).await;
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("authorization", format!("Bearer {}", plugin.token).parse().unwrap());

    let caller = plugins::authorize(&app.state, &headers, Scope::Playback).await.unwrap();
    assert_eq!(caller, PluginCaller { plugin_id: plugin.id, user_id: user.id, name: "Test plugin".into() });
    for scope in [Scope::Devices, Scope::Progress, Scope::Queue] {
        let refused = plugins::authorize(&app.state, &headers, scope).await.unwrap_err();
        assert!(matches!(refused, pinepods_api::error::AppError::Authorization(_)), "{refused}");
    }
}

/// Every route in the API, with the credential of the other kind.
#[tokio::test(flavor = "multi_thread")]
async fn plugin_tokens_and_api_keys_never_work_for_each_other() {
    let app = TestApp::new().await;
    let admin = app.admin().await.clone();
    let user = app.user("owner").await;
    // The most a token can be: every scope, for an admin.
    let token = app.plugin(&admin, &Scope::ALL).await.token;
    let spec = Spec::load();
    let user_id = admin.id;
    let ov = move |name: &str| ["user_id", "userid"].contains(&name).then(|| json!(user_id));

    let (mut plugin_routes, mut other_routes, mut failures) = (0, 0, Vec::new());
    for op in spec.operations().iter().filter(|o| o.secured) {
        let to = |uri: &str| {
            let mut req = app.request(op.method.clone(), uri);
            if let Some((bytes, ct)) = spec.body(op, &ov) {
                req = req.raw_body(bytes, ct);
            }
            req
        };
        let uri = spec.uri(op, &ov);
        let request = || to(&uri);
        // Media routes take their key there; the generated value makes way.
        let in_query = |key: &str| {
            let (path, query) = uri.split_once('?').unwrap_or((&uri, ""));
            let kept = query.split('&').filter(|p| !p.is_empty() && !p.starts_with("api_key="));
            to(&format!("{path}?{}", kept.chain([format!("api_key={key}").as_str()]).collect::<Vec<_>>().join("&")))
        };
        let attempts = if op.plugin {
            plugin_routes += 1;
            vec![
                ("admin API key", request().key(&admin)),
                ("API key", request().key(&user)),
                ("API key as a bearer token", request().bearer(&admin.api_key)),
                ("API key in the query", in_query(&admin.api_key)),
            ]
        } else {
            other_routes += 1;
            vec![
                ("token", request().bearer(&token)),
                ("token as an API key", request().api_key(&token)),
                ("token in X-API-Key", request().header("X-API-Key", &token)),
                ("token in the query", in_query(&token)),
            ]
        };
        for (what, req) in attempts {
            let resp = req.send().await;
            if ![401, 403].contains(&resp.status.as_u16()) {
                failures.push(format!("  {} with {what}: {}", op.label(), resp.status));
            }
        }
    }
    assert!(plugin_routes >= 1 && other_routes > 200, "{plugin_routes} plugin routes, {other_routes} others");
    assert!(failures.is_empty(), "accepted the wrong credential:\n{}", failures.join("\n"));

    // Routes outside the document.
    for path in ["/ws/api/tasks", "/ws/api/data/episodes", "/ws/api/nowplaying"] {
        let path = format!("{path}/{}", admin.id);
        for req in [app.get(&path).query("api_key", &token), app.get(&path).bearer(&token)] {
            let resp = req.query("device_id", "x").send().await;
            assert!((400..500).contains(&resp.status.as_u16()), "{path}: {}", resp.status);
        }
    }
    for req in [
        app.get(&format!("/api/feed/{}", admin.id)).query("api_key", &token),
        app.get(&format!("/api/2/devices/{}.json", admin.username)).basic_auth(&admin.username, &token),
        app.get("/api/data/get_key").basic_auth(&admin.username, &token),
    ] {
        let resp = req.send().await;
        assert!([401, 403].contains(&resp.status.as_u16()), "{}: {}", resp.uri.replace(&token, "..."), resp.status);
    }
}

/// Wait for a connection to be told to stop, much sooner than its regular check would.
async fn stops(what: &str, waiting: tokio::task::JoinHandle<()>) {
    tokio::time::timeout(Duration::from_secs(10), waiting).await.unwrap_or_else(|_| panic!("{what}: still running")).unwrap();
}

fn keep_open(state: &pinepods_api::AppState, plugin: &TestPlugin) -> tokio::task::JoinHandle<()> {
    let caller = PluginCaller { plugin_id: plugin.id, user_id: plugin.user_id, name: String::new() };
    let state = state.clone();
    tokio::spawn(async move { plugins::until_revoked(&state, &caller).await })
}

#[tokio::test(flavor = "multi_thread")]
async fn revoking_switching_off_and_deleting_the_user_stop_a_plugin_at_once() {
    let app = TestApp::new().await;
    let admin = app.admin().await.clone();
    let (user, leaver) = (app.user("owner").await, app.user("leaver").await);
    let revoked = app.plugin(&user, &Scope::ALL).await;
    let kept = app.plugin(&user, &Scope::ALL).await;
    let orphan = app.plugin(&leaver, &Scope::ALL).await;

    let (a, b, c) = (keep_open(&app.state, &revoked), keep_open(&app.state, &kept), keep_open(&app.state, &orphan));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!a.is_finished() && !b.is_finished() && !c.is_finished());

    app.get(ME).bearer(&revoked.token).send().await.assert_ok();
    assert!(plugins::revoke(&app.state, revoked.id, Some(user.id)).await.unwrap());
    app.get(ME).bearer(&revoked.token).send().await.assert_status(401);
    assert!(!plugins::is_active(&app.state, revoked.id).await.unwrap());
    stops("revoked", a).await;

    app.delete(&format!("/api/data/user/delete/{}", leaver.id)).key(&admin).send().await.assert_ok();
    app.get(ME).bearer(&orphan.token).send().await.assert_status(401);
    stops("its user was deleted", c).await;
    assert_eq!(int(&app, &format!(r#"SELECT COUNT(*) FROM "Plugins" WHERE UserID = {}"#, leaver.id)).await, Some(0));

    // The other plugin went on through all that.
    app.get(ME).bearer(&kept.token).send().await.assert_ok();
    assert!(!b.is_finished());
    plugins::set_enabled(&app.state, false).await.unwrap();
    app.get(ME).bearer(&kept.token).send().await.assert_status(403);
    stops("switched off", b).await;
}

/// A second process on the same database and Valkey.
#[tokio::test(flavor = "multi_thread")]
async fn a_revocation_reaches_the_other_replicas() {
    let app = TestApp::new().await;
    if !app.state.redis_client.is_shared() {
        return; // only one process can use an in-memory store
    }
    let user = app.user("owner").await;
    let (first, second) = (app.plugin(&user, &Scope::ALL).await, app.plugin(&user, &Scope::ALL).await);
    let mut replica = app.state.clone();
    replica.plugins = Default::default();
    replica.instance_id = std::sync::Arc::from(format!("replica-{}", app.tag).as_str());

    let (a, b) = (keep_open(&replica, &first), keep_open(&replica, &second));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(plugins::revoke(&app.state, first.id, None).await.unwrap());
    stops("revoked elsewhere", a).await;
    assert!(!b.is_finished());
    plugins::set_enabled(&app.state, false).await.unwrap();
    stops("switched off elsewhere", b).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn last_seen_is_written_about_once_a_minute() {
    let app = TestApp::new().await;
    let user = app.user("owner").await;
    let plugin = app.plugin(&user, &[Scope::Queue]).await;
    let seen = || async { plugins::db::list(app.db(), Some(user.id)).await.unwrap()[0].last_seen };
    assert_eq!(seen().await, None);
    app.get(ME).bearer(&plugin.token).send().await.assert_ok();
    let first = seen().await.expect("seen");
    assert!((chrono::Utc::now() - first).num_seconds().abs() < 30, "{first}");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    app.get(ME).bearer(&plugin.token).send().await.assert_ok();
    assert_eq!(seen().await, Some(first));

    exec(&app, &format!(r#"UPDATE "Plugins" SET LastSeen = '2025-01-01 00:00:00' WHERE PluginID = {}"#, plugin.id)).await;
    app.get(ME).bearer(&plugin.token).send().await.assert_ok();
    assert!(seen().await.unwrap() >= first);
}

const MINE: &str = "/api/data/plugins";
const ADMIN: &str = "/api/data/plugins/admin";

async fn switch(app: &TestApp, who: &TestUser, on: bool) -> crate::harness::http::TestResponse {
    app.put(ADMIN).key(who).json(&json!({ "enabled": on })).send().await
}

async fn create(app: &TestApp, who: &TestUser, name: &str, scopes: Value) -> crate::harness::http::TestResponse {
    app.post(MINE).key(who).json(&json!({ "name": name, "scopes": scopes })).send().await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_user_makes_plugins_once_an_admin_allows_it() {
    let app = TestApp::new().await;
    let admin = app.admin().await.clone();
    let user = app.user("owner").await;
    let config = || async { app.get("/api/data/config").key(&user).send().await.ok_json()["plugins_enabled"].clone() };

    // Off until an admin says so.
    assert_eq!(config().await, false);
    assert_eq!(app.get(ADMIN).key(&admin).send().await.ok_json(), json!({ "enabled": false, "plugins": [] }));
    create(&app, &user, "Early", json!(["queue"])).await.assert_status(403);
    switch(&app, &user, true).await.assert_status(403);
    app.get(ADMIN).key(&user).send().await.assert_status(403);
    assert_eq!(switch(&app, &admin, true).await.ok_json()["enabled"], true);
    assert_eq!(config().await, true);

    let made = create(&app, &user, "  Music Assistant ", json!(["queue", "devices"])).await.ok_json();
    let token = made["token"].as_str().expect("token").to_string();
    assert!(token.starts_with("ppl_") && token.len() == 68);
    let plugin = &made["plugin"];
    assert_eq!(plugin["name"], "Music Assistant");
    assert_eq!(plugin["scopes"], json!(["devices", "queue"]));
    assert_eq!(plugin["username"], user.username.as_str());
    assert_eq!(plugin["last_seen"], Value::Null);
    app.get(ME).bearer(&token).send().await.assert_ok();

    // Neither the token nor its hash is ever shown again.
    let stored = text(&app, &format!(r#"SELECT TokenHash FROM "Plugins" WHERE PluginID = {}"#, plugin["id"])).await.unwrap();
    assert!(!stored.contains(&token[4..]));
    for (path, who) in [(MINE, &user), (ADMIN, &admin)] {
        let resp = app.get(path).key(who).send().await;
        let list = resp.ok_json();
        assert_eq!(list["plugins"][0]["id"], plugin["id"], "{list}");
        assert!(list["plugins"][0]["last_seen"].is_string(), "{list}");
        assert!(list["plugins"][0].as_object().unwrap().keys().all(|k| !k.contains("token")), "{list}");
        assert!(!resp.text().contains(&token[4..]) && !resp.text().contains(&stored));
    }

    // Off again: refused at once, and nothing new.
    switch(&app, &admin, false).await.assert_ok();
    app.get(ME).bearer(&token).send().await.assert_status(403);
    create(&app, &user, "Late", json!(["queue"])).await.assert_status(403);
}

#[tokio::test(flavor = "multi_thread")]
async fn unusable_plugins_are_refused_and_there_is_a_limit() {
    let app = TestApp::new().await;
    app.enable_plugins().await;
    let user = app.user("owner").await;
    let long = "x".repeat(65);
    for (name, scopes, status) in [
        ("", json!(["queue"]), 400),
        ("   ", json!(["queue"]), 400),
        (long.as_str(), json!(["queue"]), 400),
        ("two\nlines", json!(["queue"]), 400),
        ("No scopes", json!([]), 400),
        ("Unknown", json!(["queue", "admin"]), 422),
        ("Wrong case", json!(["Queue"]), 422),
        ("Not a list", json!("queue"), 422),
    ] {
        create(&app, &user, name, scopes).await.assert_status(status);
    }
    app.post(MINE).key(&user).json(&json!({ "name": "For another", "scopes": ["queue"], "user_id": 1 })).send().await.assert_status(422);
    assert_eq!(app.get(MINE).key(&user).send().await.ok_json()["plugins"], json!([]));

    // All at once, so none of them sees the others coming.
    let attempts = (0..plugins::MAX_PER_USER + 5).map(|n| {
        let (app, user) = (&app, &user);
        async move { create(app, user, &format!("Plugin {n} \u{1f399}"), json!(["queue"])).await.status.as_u16() }
    });
    let answers = futures::future::join_all(attempts).await;
    let made = answers.iter().filter(|s| **s == 200).count();
    assert_eq!(made as i64, plugins::MAX_PER_USER, "{answers:?}");
    assert_eq!(answers.iter().filter(|s| **s == 409).count(), 5, "{answers:?}");
    // Someone else still can.
    let other = app.user("other").await;
    create(&app, &other, "Mine", json!(["queue"])).await.assert_ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_owner_and_admins_see_and_revoke_a_plugin() {
    let app = TestApp::new().await;
    let admin = app.admin().await.clone();
    let (alice, bob) = (app.user("alice").await, app.user("bob").await);
    let (first, second) = (app.plugin(&alice, &[Scope::Queue]).await, app.plugin(&alice, &[Scope::Queue]).await);
    let bobs = app.plugin(&bob, &[Scope::Queue]).await;
    let path = |id: i32| format!("{MINE}/{id}");
    let ids = |list: Value| list["plugins"].as_array().unwrap().iter().map(|p| p["id"].as_i64().unwrap() as i32).collect::<Vec<_>>();

    assert_eq!(ids(app.get(MINE).key(&bob).send().await.ok_json()), [bobs.id]);
    assert_eq!(ids(app.get(MINE).key(&admin).send().await.ok_json()), Vec::<i32>::new(), "an admin's own");
    assert_eq!(ids(app.get(ADMIN).key(&admin).send().await.ok_json()), [first.id, second.id, bobs.id]);

    // Someone else's looks like a missing one, and goes on working.
    let foreign = app.delete(&path(first.id)).key(&bob).send().await;
    let missing = app.delete(&path(i32::MAX)).key(&bob).send().await;
    foreign.assert_status(404);
    assert_eq!(foreign.text(), missing.text());
    app.get(ME).bearer(&first.token).send().await.assert_ok();
    // A plugin can't manage plugins, its own included.
    app.delete(&path(first.id)).bearer(&first.token).send().await.assert_status(401);

    let open = keep_open(&app.state, &first);
    app.delete(&path(first.id)).key(&alice).send().await.assert_ok();
    app.get(ME).bearer(&first.token).send().await.assert_status(401);
    stops("revoked by its user", open).await;
    app.delete(&path(first.id)).key(&alice).send().await.assert_status(404);

    app.delete(&path(second.id)).key(&admin).send().await.assert_ok();
    app.get(ME).bearer(&second.token).send().await.assert_status(401);
    app.get(ME).bearer(&bobs.token).send().await.assert_ok();
    // Users can still clean up while plugins are off.
    switch(&app, &admin, false).await.assert_ok();
    app.delete(&path(bobs.id)).key(&bob).send().await.assert_ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_demo_has_no_plugins() {
    let app = demo_app(|demo| demo.seed_feeds.clear()).await;
    let visitor = start(&app, &format!("198.51.100.{}", app.tag)).await;
    // Even with the switch on.
    exec(&app, r#"UPDATE "AppSettings" SET PluginsEnabled = TRUE"#).await;
    create(&app, &visitor, "Demo", json!(["queue"])).await.assert_status(403);
    app.get(MINE).key(&visitor).send().await.assert_status(403);
    app.get(ME).send().await.assert_status(403);
    assert_eq!(app.get("/api/data/config").key(&visitor).send().await.ok_json()["plugins_enabled"], false);
    assert!(plugins::create(&app.state, visitor.id, "Demo", &[Scope::Queue]).await.is_err());
}

#[derive(Clone, Default)]
struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// One thread, so everything the server does is logged to this test's subscriber.
#[tokio::test]
async fn a_token_never_reaches_the_logs() {
    let app = TestApp::new().await;
    let admin = app.admin().await.clone();
    app.enable_plugins().await;

    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new("trace"))
        .with_writer(move || writer.clone())
        .finish();
    // With only one subscriber alive, a log line another test reaches first is off for good.
    let _second = tracing::Dispatch::new(tracing_subscriber::registry());
    let guard = tracing::subscriber::set_default(subscriber);
    let made = create(&app, &admin, "Logged", json!(["queue"])).await.ok_json();
    let token = made["token"].as_str().unwrap().to_string();
    app.get(ME).bearer(&token).send().await.assert_ok();
    app.get(ME).query("token", &token).send().await.assert_status(401);
    app.get(MINE).api_key(&token).send().await.assert_status(401);
    app.delete(&format!("{MINE}/{}", made["plugin"]["id"])).key(&admin).send().await.assert_ok();
    app.get(ME).bearer(&token).send().await.assert_status(401);
    drop(guard);

    let log = String::from_utf8_lossy(&log.0.lock().unwrap()).into_owned();
    assert!(log.contains("created plugin") && log.contains(ME), "nothing was captured: {log}");
    assert!(!log.contains(&token[4..]), "{}", log.lines().filter(|l| l.contains(&token[4..])).collect::<Vec<_>>().join("\n"));
}

/// Running it again on a database that has it keeps what's there.
#[tokio::test(flavor = "multi_thread")]
async fn the_migration_can_run_again() {
    let app = TestApp::new().await;
    if app.upgrade_tests_unsupported() {
        return;
    }
    let user = app.user("owner").await;
    let plugin = app.plugin(&user, &[Scope::Queue]).await;
    rerun_migrations(&app, &["167"]).await;
    app.get(ME).bearer(&plugin.token).send().await.assert_ok();

    // And from a database without it.
    exec(&app, r#"DROP TABLE "Plugins""#).await;
    exec(&app, r#"ALTER TABLE "AppSettings" DROP COLUMN PluginsEnabled"#).await;
    rerun_migrations(&app, &["167"]).await;
    assert!(!plugins::db::enabled(app.db()).await.unwrap(), "off after an upgrade");
    let plugin = app.plugin(&user, &[Scope::Queue]).await;
    app.get(ME).bearer(&plugin.token).send().await.assert_ok();
}
