//! OIDC login: the callback's token exchange and provider discovery, against a fixture IdP.

use crate::harness::*;

/// Registers a provider whose token and userinfo endpoints are fixtures; returns its client_id.
async fn add_provider(app: &TestApp, email: &str) -> String {
    add_provider_with(app, json!({ "email": email, "name": "Oidc User" })).await
}

async fn add_provider_with(app: &TestApp, userinfo: Value) -> String {
    let admin = app.admin().await;
    let fx = app.fixtures();
    let token_url = fx.serve(
        "idp/token",
        Fixture::new("application/json", r#"{"access_token":"fixture-token","token_type":"Bearer"}"#),
    );
    let userinfo_url = fx.serve(
        "idp/userinfo",
        Fixture::new("application/json", userinfo.to_string()),
    );
    let client_id = format!("pinepods-{}", fx.namespace);
    app.post("/api/data/add_oidc_provider")
        .key(admin)
        .json(&json!({
            "provider_name": "Fixture IdP",
            "client_id": client_id,
            "client_secret": "fixture-secret",
            "authorization_url": fx.url("idp/authorize"),
            "token_url": token_url,
            "user_info_url": userinfo_url,
            "button_text": "Fixture",
            "scope": "openid email profile",
            "button_color": "#000000",
            "button_text_color": "#ffffff",
        }))
        .send()
        .await
        .assert_ok();
    client_id
}

fn form_field(body: &[u8], key: &str) -> Option<String> {
    url::form_urlencoded::parse(body).find(|(k, _)| k == key).map(|(_, v)| v.into_owned())
}

#[tokio::test(flavor = "multi_thread")]
async fn token_exchange_repeats_the_clients_redirect_uri() {
    let app = TestApp::new().await;
    let client_id = add_provider(&app, "oidc-port@example.test").await;

    // Served on a non-default port behind a proxy whose Host header drops it.
    let redirect_uri = "https://pods.example.test:12345/api/auth/callback";
    let state = format!("state-{}", app.fixtures().namespace);
    app.post("/api/auth/store_state")
        .json(&json!({
            "state": state,
            "client_id": client_id,
            "origin_url": "https://pods.example.test:12345",
            "redirect_uri": redirect_uri,
        }))
        .send()
        .await
        .assert_ok();

    let resp = app
        .get("/api/auth/callback")
        .header("host", "pods.example.test")
        .header("x-forwarded-proto", "https")
        .query("code", "fixture-code")
        .query("state", &state)
        .send()
        .await;
    let location = resp.headers.get("location").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    assert!(location.contains("api_key="), "{} {location} {}", resp.status, resp.text());
    assert!(location.starts_with("https://pods.example.test:12345/oauth/callback"), "{location}");
    assert!(location.ends_with(&format!("&state={state}")), "the client checks the login is its own: {location}");

    let hits = app.fixtures().hits("idp/token");
    assert_eq!(hits.len(), 1);
    assert_eq!(form_field(&hits[0].body, "redirect_uri").as_deref(), Some(redirect_uri));
}

#[tokio::test(flavor = "multi_thread")]
async fn token_exchange_falls_back_to_request_host_for_old_clients() {
    let app = TestApp::new().await;
    let client_id = add_provider(&app, "oidc-legacy@example.test").await;
    let state = format!("state-{}", app.fixtures().namespace);
    app.post("/api/auth/store_state")
        .json(&json!({ "state": state, "client_id": client_id, "origin_url": "https://pods.example.test" }))
        .send()
        .await
        .assert_ok();

    app.get("/api/auth/callback")
        .header("host", "pods.example.test")
        .header("x-forwarded-proto", "https")
        .query("code", "fixture-code")
        .query("state", &state)
        .send()
        .await;

    let hits = app.fixtures().hits("idp/token");
    assert_eq!(hits.len(), 1);
    assert_eq!(
        form_field(&hits[0].body, "redirect_uri").as_deref(),
        Some("https://pods.example.test/api/auth/callback")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_api_key_never_goes_to_a_foreign_origin() {
    let app = TestApp::new().await;
    let client_id = add_provider(&app, "oidc-victim@example.test").await;
    let state = format!("state-{}", app.fixtures().namespace);
    // Anyone can store a state; this one names an origin that isn't the server.
    app.post("/api/auth/store_state")
        .json(&json!({ "state": state, "client_id": client_id, "origin_url": "https://attacker.example.test" }))
        .send()
        .await
        .assert_ok();

    let resp = app
        .get("/api/auth/callback")
        .header("host", "pods.example.test")
        .header("x-forwarded-proto", "https")
        .query("code", "fixture-code")
        .query("state", &state)
        .send()
        .await;
    let location = resp.headers.get("location").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    assert!(location.starts_with("https://pods.example.test/oauth/callback?"), "{} {location}", resp.status);
    assert!(!location.contains("attacker"), "{location}");
}

#[tokio::test(flavor = "multi_thread")]
async fn store_state_rejects_foreign_redirect_uris() {
    let app = TestApp::new().await;
    for bad in ["https://evil.example.test/collect", "pinepods://auth/callback", "not a url"] {
        app.post("/api/auth/store_state")
            .json(&json!({ "state": "s", "client_id": "c", "redirect_uri": bad }))
            .send()
            .await
            .assert_status(400);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn discovery_fills_endpoints_for_admins() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let fx = app.fixtures();
    let issuer = fx.url("issuer");
    fx.serve(
        "issuer/.well-known/openid-configuration",
        Fixture::new(
            "application/json",
            json!({
                "issuer": issuer,
                "authorization_endpoint": format!("{issuer}/authorize"),
                "token_endpoint": format!("{issuer}/token"),
                "userinfo_endpoint": format!("{issuer}/userinfo"),
                "jwks_uri": format!("{issuer}/jwks"),
                "scopes_supported": ["openid", "email", "profile"],
            })
            .to_string(),
        ),
    );

    // Both the issuer and the full document URL work.
    for url in [issuer.clone(), format!("{issuer}/.well-known/openid-configuration")] {
        let doc = app.post("/api/data/oidc_discovery").key(admin).json(&json!({ "url": url })).send().await.ok_json();
        assert_eq!(doc["token_endpoint"], format!("{issuer}/token"));
        assert_eq!(doc["userinfo_endpoint"], format!("{issuer}/userinfo"));
    }

    let missing = app.post("/api/data/oidc_discovery").key(admin).json(&json!({ "url": fx.url("nowhere") })).send().await;
    missing.assert_status(400);
    assert!(missing.text().contains("404"), "{}", missing.text());
}

/// A provider that gates login on `sub` and makes one exact subject an admin; returns the
/// callback's redirect location.
async fn login_with_subject(app: &TestApp, email: &str, sub: &str) -> String {
    let admin = app.admin().await;
    let fx = app.fixtures();
    let token_url = fx.serve(
        "idp/token",
        Fixture::new("application/json", r#"{"access_token":"fixture-token","token_type":"Bearer"}"#),
    );
    let userinfo_url = fx.serve(
        "idp/userinfo",
        Fixture::new("application/json", json!({ "email": email, "name": "Oidc User", "sub": sub }).to_string()),
    );
    let client_id = format!("pinepods-{}", fx.namespace);
    app.post("/api/data/add_oidc_provider")
        .key(admin)
        .json(&json!({
            "provider_name": "Fixture IdP",
            "client_id": client_id,
            "client_secret": "fixture-secret",
            "authorization_url": fx.url("idp/authorize"),
            "token_url": token_url,
            "user_info_url": userinfo_url,
            "button_text": "Fixture",
            "scope": "openid email profile",
            "button_color": "#000000",
            "button_text_color": "#ffffff",
            "roles_claim": "sub",
            "user_role": "owner-subject",
            "admin_role": "owner-subject",
        }))
        .send()
        .await
        .assert_ok();
    oidc_login(app, &client_id).await
}

/// Runs a login through the fixture IdP and returns the redirect location.
async fn oidc_login(app: &TestApp, client_id: &str) -> String {
    let state = format!("state-{}-{}", app.fixtures().namespace, uuid::Uuid::new_v4());
    app.post("/api/auth/store_state")
        .json(&json!({ "state": state, "client_id": client_id, "origin_url": "https://pods.example.test" }))
        .send()
        .await
        .assert_ok();
    let resp = app
        .get("/api/auth/callback")
        .header("host", "pods.example.test")
        .header("x-forwarded-proto", "https")
        .query("code", "fixture-code")
        .query("state", &state)
        .send()
        .await;
    resp.headers.get("location").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scalar_role_claim_must_match_exactly() {
    let app = TestApp::new().await;
    let location = login_with_subject(&app, "owner@example.test", "owner-subject").await;
    assert!(location.contains("api_key="), "{location}");
    let admin = int(&app, r#"SELECT CASE WHEN IsAdmin THEN 1 ELSE 0 END FROM "Users" WHERE Email = 'owner@example.test'"#).await;
    assert_eq!(admin, Some(1), "the admin role matches the subject");

    let app = TestApp::new().await;
    let location = login_with_subject(&app, "other@example.test", "owner-subject-2").await;
    assert!(location.contains("error=no_access"), "{location}");
    assert!(!location.contains("api_key="), "{location}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unverified_email_cannot_claim_a_password_account() {
    let app = TestApp::new().await;
    let alice = app.user("alice").await;

    for unverified in [json!(false), json!("false")] {
        let client = add_provider_with(&app, json!({ "email": alice.email, "name": "Not Alice", "email_verified": unverified })).await;
        let location = oidc_login(&app, &client).await;
        assert!(location.contains("error=email_not_verified"), "{location}");
        assert!(!location.contains("api_key="), "{location}");
    }

    let verified = add_provider_with(&app, json!({ "email": alice.email, "name": "Alice", "email_verified": true })).await;
    assert!(oidc_login(&app, &verified).await.contains("api_key="));
}

#[tokio::test(flavor = "multi_thread")]
async fn providers_that_report_unverified_still_sign_in_their_own_accounts() {
    let app = TestApp::new().await;
    let email = format!("oidc-only-{}@example.test", app.fixtures().namespace);
    let client = add_provider_with(&app, json!({ "email": email, "name": "Oidc Only", "email_verified": false })).await;

    // First login creates the account, the second finds it by email.
    assert!(oidc_login(&app, &client).await.contains("api_key="));
    let again = oidc_login(&app, &client).await;
    assert!(again.contains("api_key="), "{again}");
}

#[tokio::test(flavor = "multi_thread")]
async fn store_state_accepts_only_known_providers_and_plain_origins() {
    let app = TestApp::new().await;
    let client_id = add_provider(&app, "oidc-origin@example.test").await;
    let injected = "pinepods://auth/callback?x=';alert(1)//";
    for (client, origin) in [
        (client_id.as_str(), injected),
        (client_id.as_str(), "pinepods://auth/callback/extra"),
        (client_id.as_str(), "javascript:alert(1)"),
        ("no-such-provider", "pinepods://auth/callback"),
    ] {
        app.post("/api/auth/store_state")
            .json(&json!({ "state": "s", "client_id": client, "origin_url": origin }))
            .send()
            .await
            .assert_status(400);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_app_link_page_runs_only_its_own_script() {
    use base64::Engine as _;
    use sha2::Digest as _;
    let app = TestApp::new().await;
    let client_id = add_provider(&app, "oidc-mobile@example.test").await;
    let state = format!("state-{}", app.fixtures().namespace);
    app.post("/api/auth/store_state")
        .json(&json!({ "state": state, "client_id": client_id, "origin_url": "pinepods://auth/callback" }))
        .send()
        .await
        .assert_ok();

    let resp = app
        .get("/api/auth/callback")
        .header("host", "pods.example.test")
        .query("code", "fixture-code")
        .query("state", &state)
        .send()
        .await;
    let body = resp.text();
    assert!(body.contains(r#"data-href="pinepods://auth/callback?api_key="#), "{body}");

    let script = body.split("<script>").nth(1).and_then(|rest| rest.split("</script>").next()).expect("one script");
    assert_eq!(body.matches("<script").count(), 1, "{body}");
    assert!(!script.contains("api_key"), "the link is data, not script: {script}");
    let hash = base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(script.as_bytes()));
    let csp = resp.headers.get("content-security-policy").and_then(|v| v.to_str().ok()).unwrap_or_default();
    assert!(csp.contains(&format!("script-src 'sha256-{hash}'")), "{csp}");
    assert!(csp.contains("default-src 'none'"), "{csp}");
}

/// Serves new userinfo for the app's provider (the next login sees it).
fn set_userinfo(app: &TestApp, userinfo: Value) {
    app.fixtures().serve("idp/userinfo", Fixture::new("application/json", userinfo.to_string()));
}

async fn user_id_for(app: &TestApp, location: &str) -> i64 {
    let key = location.split("api_key=").nth(1).and_then(|rest| rest.split('&').next()).expect("api_key in redirect");
    int(app, &format!(r#"SELECT userid FROM "APIKeys" WHERE apikey = '{key}'"#)).await.expect("key's user")
}

#[tokio::test(flavor = "multi_thread")]
async fn an_identity_signs_in_as_itself_whatever_email_it_claims() {
    let app = TestApp::new().await;
    let victim = app.user("victim").await;
    let own_email = format!("eve-{}@example.test", app.fixtures().namespace);
    let client = add_provider_with(&app, json!({ "sub": "eve", "email": own_email, "name": "Eve" })).await;
    let eve = user_id_for(&app, &oidc_login(&app, &client).await).await;

    // Eve changes her provider email to the victim's. Verified or not, she stays herself.
    for verified in [json!(false), json!(true)] {
        set_userinfo(&app, json!({ "sub": "eve", "email": victim.email, "name": "Eve", "email_verified": verified }));
        let location = oidc_login(&app, &client).await;
        assert_eq!(user_id_for(&app, &location).await, eve, "{location}");
    }
    let name = text(&app, &format!(r#"SELECT fullname FROM "Users" WHERE email = '{}'"#, victim.email)).await;
    assert_ne!(name.as_deref(), Some("Eve"), "the victim's account was not touched");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_identity_needs_a_verified_email_to_claim_a_password_account() {
    let app = TestApp::new().await;
    let victim = app.user("victim").await;
    let client = add_provider_with(&app, json!({ "sub": "intruder", "email": victim.email, "name": "Intruder" })).await;

    // Unverified, or the provider doesn't say: refused.
    for userinfo in [
        json!({ "sub": "intruder", "email": victim.email, "name": "Intruder" }),
        json!({ "sub": "intruder", "email": victim.email, "name": "Intruder", "email_verified": false }),
    ] {
        set_userinfo(&app, userinfo);
        let location = oidc_login(&app, &client).await;
        assert!(location.contains("error=email_not_verified"), "{location}");
    }

    // Verified: the account is linked to that identity, which keeps it after an email change.
    set_userinfo(&app, json!({ "sub": "owner", "email": victim.email, "name": "Owner", "email_verified": true }));
    let owner = user_id_for(&app, &oidc_login(&app, &client).await).await;
    set_userinfo(&app, json!({ "sub": "owner", "email": "moved@example.test", "name": "Owner" }));
    assert_eq!(user_id_for(&app, &oidc_login(&app, &client).await).await, owner);

    // Now linked, another identity can't take it even with a verified email.
    set_userinfo(&app, json!({ "sub": "other", "email": victim.email, "name": "Other", "email_verified": true }));
    let location = oidc_login(&app, &client).await;
    assert!(location.contains("error=email_not_verified"), "{location}");
}

#[tokio::test(flavor = "multi_thread")]
async fn accounts_created_before_subjects_were_kept_link_on_their_next_login() {
    let app = TestApp::new().await;
    let email = format!("legacy-{}@example.test", app.fixtures().namespace);
    let client = add_provider_with(&app, json!({ "sub": "legacy", "email": email, "name": "Legacy", "email_verified": false })).await;
    let legacy = user_id_for(&app, &oidc_login(&app, &client).await).await;
    exec(&app, &format!(r#"UPDATE "Users" SET oidc_provider_id = NULL, oidc_subject = NULL WHERE userid = {legacy}"#)).await;

    // The provider still says unverified; the account signs in and is linked again.
    assert_eq!(user_id_for(&app, &oidc_login(&app, &client).await).await, legacy);
    set_userinfo(&app, json!({ "sub": "someone-else", "email": email, "name": "X", "email_verified": true }));
    let location = oidc_login(&app, &client).await;
    assert!(location.contains("error=email_not_verified"), "{location}");
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_provider_unlinks_its_accounts() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let email = format!("linked-{}@example.test", app.fixtures().namespace);
    let client = add_provider_with(&app, json!({ "sub": "linked", "email": email, "name": "Linked" })).await;
    let user = user_id_for(&app, &oidc_login(&app, &client).await).await;
    let provider = int(&app, &format!(r#"SELECT providerid FROM "OIDCProviders" WHERE clientid = '{client}'"#)).await.unwrap();

    app.post("/api/data/remove_oidc_provider").key(admin).json(&json!(provider)).send().await.assert_ok();
    let linked = int(&app, &format!(r#"SELECT COUNT(*) FROM "Users" WHERE userid = {user} AND oidc_subject IS NOT NULL"#)).await;
    assert_eq!(linked, Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn password_sign_in_can_be_off_with_a_provider_from_the_settings() {
    let app = TestApp::new().await;
    add_provider(&app, "only-oidc@example.test").await;
    let mut oidc = app.state.config.oidc.clone();
    oidc.disable_standard_login = true;
    oidc.validate().unwrap();
    app.state.db_pool.ensure_sign_in_is_possible(&oidc).await.unwrap();
}
