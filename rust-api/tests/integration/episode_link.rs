//! Adding one episode from a link: what the server finds behind it, what it refuses to open, and
//! the episodes it keeps without a podcast feed.

use crate::harness::fixtures::Fixture;
use crate::harness::*;

const MP3: &[u8] = b"ID3\x04\x00\x00\x00\x00\x00\x00not really audio";

async fn find(app: &TestApp, user: &TestUser, url: &str) -> Value {
    app.post("/api/data/find_linked_episode").key(user).json(&json!({ "user_id": user.id, "url": url })).send().await.ok_json()
}

fn html(body: &str) -> Fixture {
    Fixture::new("text/html; charset=utf-8", body.to_string())
}

fn assert_nothing(found: &Value) {
    assert_eq!(found["kind"], "nothing", "{found}");
    assert_eq!(found["episodes"], json!([]), "{found}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_to_a_file_is_kept_without_a_podcast() {
    let app = TestApp::new().await;
    let user = app.user("linker").await;
    let url = app.fixtures().serve("/My%20Talk.mp3", Fixture::new("audio/mpeg", MP3));

    let found = find(&app, &user, &url).await;
    assert_eq!(found["kind"], "episode", "{found}");
    let episode = &found["episodes"][0];
    assert_eq!(episode["title"], "My Talk");
    assert_eq!(episode["audio_url"], url);
    assert_eq!(episode["feed_url"], Value::Null);
    assert_eq!(int(&app, r#"SELECT COUNT(*) FROM "Episodes""#).await, Some(0), "looking stores nothing");

    let add = |title: &str| {
        json!({ "user_id": user.id, "audio_url": url, "title": title, "description": "<script>alert(1)</script> talk", "podcast_title": "A & B",
                "page_url": "https://show.example/ep?a=\"><img>", "artwork_url": "javascript:alert(1)", "duration": 90, "pub_date": "2026-01-02T03:04:05Z" })
    };
    let added = app.post("/api/data/add_single_episode").key(&user).json(&add("My <b>Talk</b>")).send().await.ok_json();
    let (episode, podcast) = (added["episode_id"].as_i64().unwrap(), added["podcast_id"].as_i64().unwrap());
    let again = app.post("/api/data/add_single_episode").key(&user).json(&add("Other")).send().await.ok_json();
    assert_eq!(again, added, "the same address is the same episode");

    let stored = text(&app, &format!(r#"SELECT EpisodeDescription FROM "Episodes" WHERE EpisodeID = {episode}"#)).await.unwrap();
    assert!(!stored.contains("<script") && !stored.contains("<img"), "{stored}");
    assert!(stored.contains("A &amp; B"), "{stored}");
    assert_eq!(text(&app, &format!(r#"SELECT EpisodeArtwork FROM "Episodes" WHERE EpisodeID = {episode}"#)).await.unwrap_or_default(), "");

    // It works like any episode, and isn't a subscription.
    app.post("/api/data/queue_pod").key(&user).json(&json!({ "episode_id": episode, "user_id": user.id, "is_youtube": false })).send().await.assert_ok();
    app.post("/api/data/save_episode").key(&user).json(&json!({ "episode_id": episode, "user_id": user.id, "is_youtube": false })).send().await.assert_ok();
    let saved = app.get(&format!("/api/data/saved_episode_list/{}", user.id)).key(&user).send().await.ok_json();
    assert_eq!(saved["saved_episodes"][0]["podcastname"], "Single episodes", "{saved}");
    assert!(app.podcasts(&user).await.is_empty(), "not in the library");
    app.refresh().await;

    // Its podcast page works for clients that open it by feed address.
    let feed = app.get("/api/data/fetch_podcast_feed").key(&user).query("podcast_feed", "single://episodes").send().await.ok_json();
    assert_eq!(feed["episodes"].as_array().unwrap().len(), 1, "{feed}");
    assert_eq!(feed["episodes"][0]["enclosure_url"], url);
    let resolved = app
        .post("/api/data/resolve_feed_episode")
        .key(&user)
        .json(&json!({ "user_id": user.id, "feed_url": "single://episodes", "episode_url": url, "episode_title": "" }))
        .send()
        .await
        .ok_json();
    assert_eq!((resolved["episode_id"].as_i64(), resolved["podcast_id"].as_i64()), (Some(episode), Some(podcast)));
}

#[tokio::test(flavor = "multi_thread")]
async fn single_episodes_are_each_users_own() {
    let app = TestApp::new().await;
    let (one, two) = (app.user("one").await, app.user("two").await);
    let url = app.fixtures().serve("/a.mp3", Fixture::new("audio/mpeg", MP3));
    let body = |user: &TestUser| json!({ "user_id": user.id, "audio_url": url, "title": "A" });
    let mine = app.post("/api/data/add_single_episode").key(&one).json(&body(&one)).send().await.ok_json();
    let theirs = app.post("/api/data/add_single_episode").key(&two).json(&body(&two)).send().await.ok_json();
    assert_ne!(mine["episode_id"], theirs["episode_id"]);
    assert_ne!(mine["podcast_id"], theirs["podcast_id"]);
    let feed = app.get("/api/data/fetch_podcast_feed").key(&two).query("podcast_feed", "single://episodes").send().await.ok_json();
    assert_eq!(feed["episodes"].as_array().unwrap().len(), 1);

    app.post("/api/data/add_single_episode").key(&two).json(&body(&one)).send().await.assert_status(403);
    app.post("/api/data/find_linked_episode").key(&two).json(&json!({ "user_id": one.id, "url": "x" })).send().await.assert_status(403);
    app.post("/api/data/find_linked_episode").json(&json!({ "user_id": one.id, "url": "x" })).send().await.assert_status(401);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_leads_to_its_feeds_episode() {
    let app = TestApp::new().await;
    let user = app.user("linker").await;
    let fixtures = app.fixtures();
    let mut feed = Feed::with_episodes("The Show", 3);
    let page = fixtures.url("/episodes/two");
    feed.episodes[1].extra = format!("<link>{page}/</link>");
    let feed_url = app.feed("show.xml", &feed);
    let head = format!(r#"<link rel="alternate" type="application/rss+xml" href="{feed_url}">"#);

    // By address, though the page's own audio is a tracker's copy and its title another one.
    fixtures.serve("/episodes/two", html(&format!(r#"<html><head>{head}<title>Listen</title></head><audio src="https://cdn.example/x.mp3"></audio></html>"#)));
    let found = find(&app, &user, &format!("{page}?utm_source=mail")).await;
    assert_eq!(found["kind"], "episode", "{found}");
    assert_eq!(found["episodes"][0]["title"], "Episode 2");
    assert_eq!(found["episodes"][0]["podcast_title"], "The Show");
    assert_eq!(found["episodes"][0]["feed_url"], feed_url);

    // By GUID, then by title.
    let by_guid = fixtures.serve(
        "/guid",
        html(&format!(r#"<html><head>{head}<script type="application/ld+json">{{"@type":"PodcastEpisode","name":"Renamed","identifier":"guid-3"}}</script></head></html>"#)),
    );
    assert_eq!(find(&app, &user, &by_guid).await["episodes"][0]["title"], "Episode 3");
    let by_title = fixtures.serve("/title", html(&format!("<html><head>{head}<title>Episode 1 | The Show</title></head></html>")));
    let found = find(&app, &user, &by_title).await;
    assert_eq!(found["episodes"][0]["title"], "Episode 1");

    // What it found can be kept without subscribing.
    let e = &found["episodes"][0];
    app.post("/api/data/resolve_feed_episode")
        .key(&user)
        .json(&json!({ "user_id": user.id, "feed_url": e["feed_url"], "episode_url": e["audio_url"], "episode_title": e["title"] }))
        .send()
        .await
        .assert_ok();
    assert!(app.podcasts(&user).await.is_empty());

    // A page of the show, or its feed, offers its episodes, newest first.
    let home = fixtures.serve("/home", html(&format!("<html><head>{head}<title>The Show</title></head></html>")));
    for url in [home, feed_url.clone()] {
        let found = find(&app, &user, &url).await;
        assert_eq!(found["kind"], "podcast", "{found}");
        assert_eq!(found["episodes"][0]["title"], "Episode 3");
        assert_eq!(found["episodes"].as_array().unwrap().len(), 3);
    }
    let one = find(&app, &user, &format!("{feed_url}#guid-1")).await;
    assert_eq!((one["kind"].as_str(), one["episodes"][0]["title"].as_str()), (Some("episode"), Some("Episode 1")), "{one}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_without_a_feed_gives_its_own_audio() {
    let app = TestApp::new().await;
    let user = app.user("linker").await;
    let fixtures = app.fixtures();
    let audio = fixtures.serve("/audio/one.mp3", Fixture::new("audio/mpeg", MP3));
    let not_audio = fixtures.serve("/audio/player", html("<html>a player</html>"));
    let page = fixtures.serve(
        "/one",
        html(&format!(
            r#"<html><head><meta property="og:title" content="One &lt;i&gt;"><meta property="og:site_name" content="The Site">
            <meta property="og:audio" content="{not_audio}"><meta name="twitter:player:stream" content="http://169.254.169.254/a.mp3"></head>
            <body><audio><source src="audio/one.mp3"></audio></body></html>"#
        )),
    );
    let found = find(&app, &user, &page).await;
    assert_eq!(found["kind"], "episode", "{found}");
    let episode = &found["episodes"][0];
    assert_eq!(episode["audio_url"], audio);
    assert_eq!(episode["title"], "One <i>", "plain text, for the client to show as text");
    assert_eq!(episode["podcast_title"], "The Site");
    assert_eq!(episode["feed_url"], Value::Null);
    assert_eq!(episode["page_url"], page);

    let plain = fixtures.serve("/plain", html("<html><title>Just words</title></html>"));
    let found = find(&app, &user, &plain).await;
    assert_nothing(&found);
    assert_eq!(found["problem"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn addresses_it_must_not_open_are_refused() {
    let app = TestApp::new().await;
    let user = app.user("linker").await;
    let fixtures = app.fixtures();
    let refused = |found: Value, problem: &str| {
        assert_nothing(&found);
        assert_eq!(found["problem"], problem, "{found}");
        assert!(!found.to_string().contains("169.254"), "says nothing about the address: {found}");
    };

    for url in ["http://169.254.169.254/latest/meta-data/", "http://10.0.0.1/a.mp3", "http://192.168.1.1/", "http://[fd00::1]/a.mp3", "http://0x7f.1.example.invalid@10.1.1.1/"] {
        refused(find(&app, &user, url).await, "blocked");
    }
    for url in ["file:///etc/passwd", "ftp://example.com/a.mp3", "gopher://example.com/", "nonsense", ""] {
        refused(find(&app, &user, url).await, "invalid");
    }

    // A redirect is held to the same rules, straight away or a hop later.
    let bad = fixtures.serve("/redirect", Fixture::new("text/html", "").status(302).header("location", "http://169.254.169.254/latest/"));
    refused(find(&app, &user, &bad).await, "blocked");
    let hop = fixtures.serve("/hop", Fixture::new("text/html", "").status(302).header("location", &bad));
    refused(find(&app, &user, &hop).await, "blocked");
    let file = fixtures.serve("/scheme", Fixture::new("text/html", "").status(302).header("location", "file:///etc/passwd"));
    assert_nothing(&find(&app, &user, &file).await);

    // So are the feed and audio a page names.
    let page = fixtures.serve(
        "/page",
        html(&format!(
            r#"<html><head><link rel="alternate" type="application/rss+xml" href="http://10.0.0.1/feed.xml">
            <link rel="alternate" type="application/rss+xml" href="{bad}">
            <meta property="og:audio" content="{bad}"><meta name="twitter:player:stream" content="http://10.0.0.1/a.mp3"></head></html>"#
        )),
    );
    assert_nothing(&find(&app, &user, &page).await);

    // And an address given as already found.
    for url in ["http://10.0.0.1/a.mp3", "file:///etc/passwd", "local:///opt/pinepods/a.mp3", ""] {
        app.post("/api/data/add_single_episode").key(&user).json(&json!({ "user_id": user.id, "audio_url": url, "title": "x" })).send().await.assert_status(400);
    }

    let missing = fixtures.serve("/missing", html("gone").status(404));
    refused(find(&app, &user, &missing).await, "unreachable");
}

#[tokio::test(flavor = "multi_thread")]
async fn huge_pages_and_other_types_are_survived() {
    let app = TestApp::new().await;
    let user = app.user("linker").await;
    let fixtures = app.fixtures();
    let audio = fixtures.serve("/a.mp3", Fixture::new("audio/mpeg", MP3));
    let filler = "<p>filler</p>".repeat(700_000);

    // Only the start of a page is read.
    let late = fixtures.serve("/late", html(&format!(r#"<html><body>{filler}<audio src="{audio}"></audio></body></html>"#)));
    assert_nothing(&find(&app, &user, &late).await);
    let early = fixtures.serve("/early", html(&format!(r#"<html><head><meta property="og:audio" content="{audio}"></head><body>{filler}</body></html>"#)));
    assert_eq!(find(&app, &user, &early).await["episodes"][0]["audio_url"], audio);

    // Other types aren't read, whatever they say inside.
    let inside = format!(r#"<html><head><meta property="og:audio" content="{audio}"></head></html>"#);
    for (path, content_type) in [("/x.json", "application/json"), ("/x.pdf", "application/pdf"), ("/x.png", "image/png"), ("/x.exe", "application/octet-stream")] {
        let url = fixtures.serve(path, Fixture::new(content_type, inside.clone()));
        assert_nothing(&find(&app, &user, &url).await);
    }
    // A page isn't audio because its name says so.
    let fake = fixtures.serve("/fake.mp3", html("<html>no</html>"));
    assert_nothing(&find(&app, &user, &fake).await);
}
