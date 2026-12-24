//! Trusted networks: an admin lets the server fetch from private addresses it otherwise refuses,
//! and the checker explains what the guard does with a URL.

use pinepods_api::services::url_guard::ensure_safe_public_url;

use crate::harness::*;

#[tokio::test(flavor = "multi_thread")]
async fn admins_trust_private_networks_and_the_guard_follows() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let user = app.user("trust").await;
    let target = "http://192.168.77.5:13378/feed.xml";

    // Admin only.
    app.get("/api/data/trusted_networks").key(&user).send().await.assert_status(403);
    app.post("/api/data/trusted_networks").key(&user).json(&json!({ "value": "192.168.77.0/24" })).send().await.assert_status(403);
    app.post("/api/data/trusted_networks/check").key(&user).json(&json!({ "url": target })).send().await.assert_status(403);

    let list = app.get("/api/data/trusted_networks").key(admin).send().await.ok_json();
    assert_eq!(list["entries"], json!([]), "{list}");

    // Refused, and the checker says why and what would allow it.
    assert!(ensure_safe_public_url(target).is_err());
    let check = app.post("/api/data/trusted_networks/check").key(admin).json(&json!({ "url": target })).send().await.ok_json();
    assert_eq!(check["report"]["allowed"], false, "{check}");
    assert_eq!(check["report"]["addresses"][0]["verdict"], "blocked", "{check}");
    assert_eq!(check["report"]["addresses"][0]["kind"], "private", "{check}");
    assert_eq!(check["report"]["addresses"][0]["block"], "192.168.0.0/16", "{check}");
    let suggested: Vec<&str> = check["suggestions"].as_array().unwrap().iter().map(|s| s["value"].as_str().unwrap()).collect();
    assert_eq!(suggested, ["192.168.77.5/32", "192.168.0.0/16"], "{check}");

    // What can't be trusted is refused with a reason.
    for (value, error) in [("8.8.8.8", "public"), ("169.254.169.254", "not_trustable"), ("0.0.0.0/0", "too_wide"), ("not a host", "invalid")] {
        let r = app.post("/api/data/trusted_networks").key(admin).json(&json!({ "value": value })).send().await.ok_json();
        assert_eq!(r["error"], error, "{value}: {r}");
    }

    // Trust the network (typed loosely): it's stored normalised and described.
    let r = app.post("/api/data/trusted_networks").key(admin).json(&json!({ "value": " 192.168.77.9/24 ", "label": "Ad stripper" })).send().await.ok_json();
    let entry = &r["entry"];
    assert_eq!(entry["value"], "192.168.77.0/24", "{r}");
    assert_eq!(entry["label"], "Ad stripper");
    assert_eq!(entry["kind"], "network");
    assert_eq!(entry["address_kind"], "private");
    assert_eq!(entry["last"], "192.168.77.255");
    assert_eq!(entry["address_count"], 256);
    let id = entry["id"].as_i64().unwrap();
    let dup = app.post("/api/data/trusted_networks").key(admin).json(&json!({ "value": "192.168.77.0/24" })).send().await.ok_json();
    assert_eq!(dup["error"], "exists", "{dup}");

    assert!(ensure_safe_public_url(target).is_ok());
    assert!(ensure_safe_public_url("http://192.168.78.5/").is_err(), "only the trusted /24");
    let check = app.post("/api/data/trusted_networks/check").key(admin).json(&json!({ "url": target })).send().await.ok_json();
    assert_eq!(check["report"]["allowed"], true, "{check}");
    assert_eq!(check["report"]["addresses"][0]["trusted_by"], "192.168.77.0/24", "{check}");
    assert_eq!(check["suggestions"], json!([]));

    // Host names and wildcards are stored as typed, a pasted URL as its host.
    let r = app.post("/api/data/trusted_networks").key(admin).json(&json!({ "value": "https://Feeds.Home.Lan:8443/x.xml" })).send().await.ok_json();
    assert_eq!(r["entry"]["value"], "feeds.home.lan", "{r}");
    assert_eq!(r["entry"]["kind"], "host");
    let host_id = r["entry"]["id"].as_i64().unwrap();
    let list = app.get("/api/data/trusted_networks").key(admin).send().await.ok_json();
    assert_eq!(list["entries"].as_array().unwrap().len(), 2, "{list}");

    // Link-local is never fetched from, trusted or not.
    let check = app.post("/api/data/trusted_networks/check").key(admin).json(&json!({ "url": "http://169.254.169.254/latest/meta-data/" })).send().await.ok_json();
    assert_eq!(check["report"]["addresses"][0]["verdict"], "never", "{check}");
    assert_eq!(check["suggestions"], json!([]));

    // Removing it refuses the address again.
    app.delete(&format!("/api/data/trusted_networks/{id}")).key(admin).send().await.ok_json();
    app.delete(&format!("/api/data/trusted_networks/{id}")).key(admin).send().await.assert_status(404);
    app.delete(&format!("/api/data/trusted_networks/{host_id}")).key(admin).send().await.ok_json();
    assert!(ensure_safe_public_url(target).is_err());
}
