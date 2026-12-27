//! Clips: highlights with a title, their public links and pages, and their videos.

use std::path::PathBuf;

use crate::harness::fixtures::Fixture;
use crate::harness::http::TestResponse;
use crate::harness::*;
use crate::demo;
use crate::transcript_upload::upload;

const NOTES: &str = "/api/data/notes";

struct Setup {
    app: TestApp,
    user: TestUser,
    pod: i32,
    ep: i32,
}

/// A user with one episode the server has a copy of, and a transcript from the feed.
async fn setup(name: &str) -> Setup {
    let app = TestApp::new().await;
    let user = app.user(name).await;
    let audio = app.fixtures().serve(&format!("{name}/ep1.wav"), Fixture::new("audio/wav", files::wav_with_gap(12, 12)));
    let episode = Episode::new(1).enclosure(&audio).extra("<link>https://show.example/episodes/1</link>");
    let url = app.feed(&format!("{name}.xml"), &Feed::new("Clip & Show").episode(episode));
    let pod = app.subscribe(&user, &url, 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;
    let copy = files::data_dir().join(format!("{}-{name}.wav", app.tag));
    std::fs::write(&copy, files::wav_with_gap(12, 12)).unwrap();
    exec(&app, &format!(
        r#"INSERT INTO "DownloadedEpisodes" (UserID, EpisodeID, DownloadedSize, DownloadedLocation) VALUES ({}, {ep}, 1, '{}')"#,
        user.id,
        copy.display()
    ))
    .await;
    Setup { app, user, pod, ep }
}

async fn feed_transcript(app: &TestApp, ep: i32) {
    let lines = [(0.0, 4.0, "Hello there."), (4.0, 9.0, "The point is this."), (9.0, 15.0, "Goodbye now.")];
    let segments = if app.backend() == Backend::MariaDb {
        let rows: Vec<String> = lines.iter().map(|(s, e, t)| format!("JSON_OBJECT('start', {s}, 'end', {e}, 'text', '{t}')")).collect();
        format!("JSON_ARRAY({})", rows.join(", "))
    } else {
        let rows: Vec<Value> = lines.iter().map(|(s, e, t)| json!({ "start": s, "end": e, "text": t })).collect();
        format!("'{}'", Value::from(rows))
    };
    exec(app, &format!(
        r#"INSERT INTO "EpisodeTranscripts" (EpisodeID, Source, Status, TranscriptText, Segments) VALUES ({ep}, 'feed', 'complete', 'x', {segments})"#
    ))
    .await;
}

async fn clip(s: &Setup, body: Value) -> Value {
    let mut all = json!({ "episode_id": s.ep, "start": 5, "end": 8, "clip": true });
    all.as_object_mut().unwrap().extend(body.as_object().unwrap().clone());
    s.app.post(NOTES).key(&s.user).json(&all).send().await.ok_json()
}

fn id(note: &Value) -> i64 {
    note["note_id"].as_i64().unwrap()
}

async fn share(s: &Setup, note: &Value, body: Value) -> TestResponse {
    s.app.put(&format!("{NOTES}/share/{}", id(note))).key(&s.user).json(&body).send().await
}

/// The path of a clip's new link.
async fn link(s: &Setup, note: &Value) -> String {
    share(s, note, json!({})).await.ok_json()["share"]["path"].as_str().unwrap().to_string()
}

/// Files kept for a clip.
fn kept(note: &Value) -> Vec<PathBuf> {
    // The client id keeps notes of other tests' databases apart.
    use sha2::{Digest, Sha256};
    let client = note["client_id"].as_str().unwrap();
    let mut hash = Sha256::new();
    hash.update((client.len() as u64).to_le_bytes());
    hash.update(client.as_bytes());
    let prefix = format!("{}-{}-", id(note), &hex::encode(hash.finalize())[..16]);
    let dir = std::fs::read_dir(files::data_dir().join("downloads/.clips"));
    dir.into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.file_name().unwrap().to_str().unwrap().starts_with(&prefix)).collect()
}

fn contains(bytes: &[u8], word: &[u8]) -> bool {
    bytes.windows(word.len()).any(|w| w == word)
}

async fn shared_ids(app: &TestApp, user: &TestUser) -> Vec<i64> {
    let page = app.get(&format!("{NOTES}?shared=true")).key(user).send().await.ok_json();
    let ids: Vec<i64> = page["notes"].as_array().unwrap().iter().map(id).collect();
    assert_eq!(page["total"], ids.len(), "{page}");
    ids
}

async fn video(s: &Setup, user: &TestUser, note: &Value, body: Value) -> TestResponse {
    s.app.post(&format!("{NOTES}/video/{}", id(note))).key(user).json(&body).send().await
}

/// Ask until the video is done.
async fn finished_video(s: &Setup, note: &Value, body: Value) -> Value {
    for _ in 0..600 {
        let status = video(s, &s.user, note, body.clone()).await.ok_json();
        if status["status"] != "rendering" {
            return status;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    panic!("the video never got done");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clip_is_a_highlight_with_a_title() {
    let s = setup("clipper").await;
    feed_transcript(&s.app, s.ep).await;
    let untitled = clip(&s, json!({})).await;
    assert_eq!((untitled["title"].as_str(), untitled["share"].is_null()), (Some("Episode 1"), true), "the episode's title when there's none");
    let titled = clip(&s, json!({ "title": "  A\n great  one ", "start": 5.5, "end": 10, "snap": true, "text": "my words" })).await;
    assert_eq!(titled["title"], "A great one");
    assert_eq!((titled["start"].as_f64(), titled["end"].as_f64()), (Some(4.0), Some(15.0)), "moved to whole lines");
    s.app.post(NOTES).key(&s.user).json(&json!({ "episode_id": s.ep, "start": 1, "end": 2 })).send().await.assert_ok();

    let clips = s.app.get(NOTES).query("clips", "true").key(&s.user).send().await.ok_json();
    let titles: Vec<_> = clips["notes"].as_array().unwrap().iter().map(|n| n["title"].as_str().unwrap()).collect();
    assert_eq!((titles, clips["total"].as_i64()), (vec!["A great one", "Episode 1"], Some(2)), "newest first, highlights left out");
    assert_eq!(s.app.get(NOTES).query("search", "GREAT").key(&s.user).send().await.ok_json()["total"], 1);

    // An app that doesn't know clips edits one: it stays a clip.
    let path = format!("{NOTES}/{}", id(&titled));
    let put = |body: Value| s.app.put(&path).key(&s.user).json(&body).send();
    let edited = put(json!({ "start": 5, "end": 9, "text": "changed" })).await.ok_json();
    assert_eq!((edited["title"].as_str(), edited["text"].as_str()), (Some("A great one"), Some("changed")));
    assert_eq!(put(json!({ "start": 5, "end": 9, "title": "Better" })).await.ok_json()["title"], "Better");
    put(json!({ "start": 5, "end": 606 })).await.assert_status(400);
    put(json!({ "start": 5, "end": 9, "title": "x".repeat(201) })).await.assert_status(400);

    // Without an end, or when asked, it isn't one any more, and its link ends.
    let public = link(&s, &titled).await;
    s.app.get(&public).send().await.assert_ok();
    let mark = put(json!({ "start": 5 })).await.ok_json();
    assert!(mark["title"].is_null() && mark["share"].is_null(), "{mark}");
    s.app.get(&public).send().await.assert_status(404);
    assert!(put(json!({ "start": 5, "end": 9 })).await.ok_json()["title"].is_null());
    assert_eq!(put(json!({ "start": 5, "end": 9, "clip": true })).await.ok_json()["title"], "Episode 1");
    assert!(put(json!({ "start": 5, "end": 9, "clip": false })).await.ok_json()["title"].is_null());

    // The words to choose from, for whoever has the episode.
    let lines = |user: &TestUser| {
        s.app.get(&format!("{NOTES}/lines")).query("episode_id", s.ep).query("from", 5).query("to", 12).key(user).send()
    };
    let found = lines(&s.user).await.ok_json();
    assert_eq!(found["lines"], json!([{ "start": 4.0, "end": 9.0, "text": "The point is this." }, { "start": 9.0, "end": 15.0, "text": "Goodbye now." }]));
    lines(&s.app.user("outsider").await).await.assert_status(404);

    for bad in [json!({ "end": null }), json!({ "start": 5, "end": 5.4 }), json!({ "start": 0, "end": 601 })] {
        let mut body = json!({ "episode_id": s.ep, "start": 5, "end": 8, "clip": true });
        body.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
        s.app.post(NOTES).key(&s.user).json(&body).send().await.assert_status(400);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shared_page_shows_the_clip_and_nothing_else() {
    let s = setup("sharer").await;
    upload(&s.app, &s.user, s.user.id, s.ep, "mine.srt", b"1\n00:00:00,000 --> 00:00:20,000\nzeppelin words\n").await.assert_ok();
    let made = clip(&s, json!({ "title": "<b>Best</b> \"bit\"", "text": "secret thought" })).await;
    let path = link(&s, &made).await;
    assert_eq!(path.len(), "/clip/".len() + 32);

    let page = s.app.get(&path).header("host", "pods.example.com").header("x-forwarded-proto", "https").send().await;
    page.assert_ok();
    let html = page.text();
    for expected in [
        "<h1>&lt;b&gt;Best&lt;/b&gt; &quot;bit&quot;</h1>",
        "<p class=\"podcast\">Clip &amp; Show</p>",
        "<p class=\"episode\">Episode 1</p>",
        "<meta property=\"og:title\" content=\"&lt;b&gt;Best&lt;/b&gt; &quot;bit&quot;\">",
        "<meta property=\"og:description\" content=\"Episode 1 · Clip &amp; Show · 0:03\">",
        &format!("<meta property=\"og:image\" content=\"https://pods.example.com{path}/cover.jpg\">"),
        "href=\"https://show.example/episodes/1\"",
    ] {
        assert!(html.contains(expected), "{expected} not in {html}");
    }
    let fixtures = s.app.fixtures().url("");
    for secret in [&s.user.username, "secret thought", "zeppelin", "sharer.xml", ".wav", fixtures.trim_end_matches('/'), &s.user.email, "note_id"] {
        assert!(!html.contains(secret), "{secret} is on the page: {html}");
    }
    let policy = page.headers["content-security-policy"].to_str().unwrap();
    assert!(policy.starts_with("default-src 'none'") && !policy.contains("unsafe"), "{policy}");
    assert_eq!(page.headers["referrer-policy"], "no-referrer");
    assert!(page.headers["x-robots-tag"].to_str().unwrap().contains("noindex"));

    // The audio, whole and in part, and the picture.
    let audio = s.app.get(&format!("{path}/audio.mp3")).send().await;
    audio.assert_ok();
    assert_eq!(audio.headers["content-type"], "audio/mpeg");
    assert!((40_000..60_000).contains(&audio.body.len()), "{} bytes", audio.body.len());
    assert!(!audio.headers.contains_key("content-disposition"));
    let part = s.app.get(&format!("{path}/audio.mp3")).header("range", "bytes=100-199").send().await;
    part.assert_status(206);
    assert_eq!(part.body[..], audio.body[100..200]);
    let policy = part.headers["content-security-policy"].to_str().unwrap();
    assert!(policy.contains("sandbox"), "only the page itself may run scripts: {policy}");
    for asset in ["/clip/assets/page.css", "/clip/assets/player.js"] {
        s.app.get(asset).send().await.assert_ok();
    }

    // Changing the clip changes what the link plays; the link stays.
    let edited = s.app.put(&format!("{NOTES}/{}", id(&made))).key(&s.user).json(&json!({ "start": 1, "end": 7, "title": "Longer" })).send().await.ok_json();
    assert_eq!(edited["share"]["path"], path.as_str());
    assert!(s.app.get(&path).send().await.text().contains("<h1>Longer</h1>"));
    let longer = s.app.get(&format!("{path}/audio.mp3")).send().await;
    assert!((90_000..110_000).contains(&longer.body.len()), "{} bytes", longer.body.len());

    // A new title replaces the old one in the audio's tags too.
    assert!(contains(&longer.body, b"Longer"));
    s.app.put(&format!("{NOTES}/{}", id(&made))).key(&s.user).json(&json!({ "start": 1, "end": 7, "title": "Renamed" })).send().await.assert_ok();
    let renamed = s.app.get(&format!("{path}/audio.mp3")).send().await;
    assert!(contains(&renamed.body, b"Renamed") && !contains(&renamed.body, b"Longer"), "the old title is still in the audio");
    assert!(renamed.body.len().abs_diff(longer.body.len()) < 100, "{} and {} bytes", renamed.body.len(), longer.body.len());

    // The feed's owner is told nothing by the exported notes either.
    let exported = s.app.get(&format!("{NOTES}/export")).query("format", "json").key(&s.user).send().await;
    assert!(!exported.text().contains(&path));
}

#[tokio::test(flavor = "multi_thread")]
async fn links_end_when_told_or_when_their_time_is_up() {
    let s = setup("ender").await;
    let made = clip(&s, json!({})).await;
    let first = share(&s, &made, json!({ "expires_days": 7 })).await.ok_json()["share"].clone();
    let days = (first["expires_at"].as_i64().unwrap() - chrono::Utc::now().timestamp()) as f64 / 86400.0;
    assert!((6.9..7.1).contains(&days), "{days}");
    let path = first["path"].as_str().unwrap();

    // Sharing again keeps the link and moves its end.
    let again = share(&s, &made, json!({ "never_expires": true })).await.ok_json()["share"].clone();
    assert_eq!((again["path"].as_str(), again["expires_at"].is_null()), (Some(path), true));
    for days in [0, -1, 100_000] {
        share(&s, &made, json!({ "expires_days": days })).await.assert_status(400);
    }

    // Nobody else can see, change or end it.
    let nosy = s.app.user("nosy").await;
    let own = format!("{NOTES}/share/{}", id(&made));
    s.app.put(&own).key(&nosy).json(&json!({})).send().await.assert_status(404);
    s.app.delete(&own).key(&nosy).send().await.assert_status(404);
    s.app.get(&format!("{NOTES}/captions/{}", id(&made))).key(&nosy).send().await.assert_status(404);
    s.app.get(&format!("{NOTES}/audio/{}", id(&made))).key(&nosy).send().await.assert_status(404);
    video(&s, &nosy, &made, json!({})).await.assert_status(404);
    s.app.get(&format!("{NOTES}/video/{}", id(&made))).key(&nosy).send().await.assert_status(404);

    let gone = |path: String| {
        let app = &s.app;
        async move {
            for part in ["", "/audio.mp3", "/cover.jpg"] {
                app.get(&format!("{path}{part}")).send().await.assert_status(404);
            }
        }
    };
    // The list of working links is each user's own.
    clip(&s, json!({ "start": 30, "end": 40 })).await;
    assert_eq!(shared_ids(&s.app, &s.user).await, vec![id(&made)]);
    assert!(shared_ids(&s.app, &nosy).await.is_empty());
    s.app.get(path).send().await.assert_ok();
    assert!(s.app.delete(&own).key(&s.user).send().await.ok_json()["share"].is_null());
    gone(path.to_string()).await;
    assert!(shared_ids(&s.app, &s.user).await.is_empty(), "removed");
    let second = link(&s, &made).await;
    assert_eq!(shared_ids(&s.app, &s.user).await, vec![id(&made)]);
    assert_ne!(second, path, "an ended link never works again");
    exec(&s.app, &format!(r#"UPDATE "ListeningNotes" SET ShareExpires = '2020-01-01 00:00:00' WHERE NoteID = {}"#, id(&made))).await;
    gone(second.clone()).await;
    assert!(shared_ids(&s.app, &s.user).await.is_empty(), "ended");
    assert_ne!(link(&s, &made).await, second);

    let missing = s.app.get(&format!("/clip/{}", "0".repeat(32))).send().await;
    missing.assert_status(404);
    assert!(missing.text().contains("isn&#39;t available") && missing.headers["content-type"].to_str().unwrap().starts_with("text/html"));
    gone("/clip/not-a-key".to_string()).await;

    // Highlights that aren't clips can't be shared.
    let plain = s.app.post(NOTES).key(&s.user).json(&json!({ "episode_id": s.ep, "start": 1, "end": 2 })).send().await.ok_json();
    share(&s, &plain, json!({})).await.assert_status(404);
}

#[tokio::test(flavor = "multi_thread")]
async fn clips_of_private_feeds_need_a_confirmation_and_link_nowhere() {
    let s = setup("patron").await;
    let made = clip(&s, json!({})).await;
    assert_eq!(made["private_feed"], false);
    exec(&s.app, &format!(r#"UPDATE "Podcasts" SET Username = 'me', Password = 'hunter2' WHERE PodcastID = {}"#, s.pod)).await;
    let listed = s.app.get(NOTES).query("clips", "true").key(&s.user).send().await.ok_json();
    assert_eq!(listed["notes"][0]["private_feed"], true);

    share(&s, &made, json!({})).await.assert_status(403);
    let path = share(&s, &made, json!({ "allow_private": true })).await.ok_json()["share"]["path"].as_str().unwrap().to_string();
    let html = s.app.get(&path).send().await.text();
    assert!(!html.contains("show.example") && !html.contains("hunter2"), "{html}");
    s.app.get(&format!("{path}/audio.mp3")).send().await.assert_ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn files_go_with_the_clip() {
    let s = setup("tidy").await;
    let made = clip(&s, json!({})).await;
    let audio = |note: Value| {
        let s = &s;
        async move { s.app.get(&format!("{NOTES}/audio/{}", id(&note))).key(&s.user).send().await }
    };
    let first = audio(made.clone()).await;
    first.assert_ok();
    assert!(first.headers["content-disposition"].to_str().unwrap().contains("Episode_1_0-05.mp3"));
    assert_eq!(kept(&made).len(), 2, "audio and waveform: {:?}", kept(&made));

    // Other times make other files.
    let before = kept(&made);
    s.app.put(&format!("{NOTES}/{}", id(&made))).key(&s.user).json(&json!({ "start": 6, "end": 9 })).send().await.assert_ok();
    assert!(kept(&made).is_empty());
    audio(made.clone()).await.assert_ok();
    assert!(kept(&made).iter().all(|f| !before.contains(f)) && kept(&made).len() == 2);
    s.app.delete(&format!("{NOTES}/{}", id(&made))).key(&s.user).send().await.assert_ok();
    assert!(kept(&made).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn visitors_can_not_make_the_server_fetch_again_and_again() {
    let app = TestApp::new().await;
    let user = app.user("busy").await;
    let missing = app.fixtures().url("busy/ep1.mp3");
    let url = app.feed("busy.xml", &Feed::new("Busy Show").episode(Episode::new(1).enclosure(&missing)));
    let pod = app.subscribe(&user, &url, 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;
    let s = Setup { app, user, pod, ep };
    let made = clip(&s, json!({})).await;
    let path = link(&s, &made).await;
    let hits = || s.app.fixtures().hits("busy/ep1.mp3").len();
    eventually("the shared clip's audio to be tried", || async { (hits() > 0).then_some(()) }).await;
    let fetch = || s.app.get(&format!("{path}/audio.mp3")).send();
    let answers = futures::future::join_all((0..8).map(|_| fetch())).await;
    for answer in &answers {
        answer.assert_status(503);
        assert!(!answer.text().contains("busy"), "no word about why: {}", answer.text());
    }
    let tried = hits();
    fetch().await.assert_status(503);
    fetch().await.assert_status(503);
    assert_eq!(hits(), tried);

    let visitor = format!("203.0.113.{}", s.app.tag);
    let mut refused = None;
    for n in 0..300 {
        if s.app.get("/clip/x").header("x-forwarded-for", &visitor).send().await.status.as_u16() == 429 {
            refused = Some(n);
            break;
        }
    }
    assert_eq!(refused, Some(240));
    s.app.get(&path).header("x-forwarded-for", "203.0.113.250").send().await.assert_ok();
}

fn ffmpeg_draws_text() -> bool {
    let filters = std::process::Command::new("ffmpeg").args(["-hide_banner", "-filters"]).output().unwrap();
    String::from_utf8_lossy(&filters.stdout).contains(" ass ")
}

#[tokio::test(flavor = "multi_thread")]
async fn videos_are_made_with_the_captions_asked_for() {
    let s = setup("filmer").await;
    let made = clip(&s, json!({ "title": "It's: a {\\b1} 'title', [with] everything; %{pts}" })).await;
    let options = || async { s.app.get(&format!("{NOTES}/captions/{}", id(&made))).key(&s.user).send().await.ok_json() };
    assert_eq!(options().await, json!({ "transcript": false, "uploaded": false }));

    // Somebody else's upload is nobody's caption.
    let other = s.app.user("other").await;
    let feed = s.app.fixtures().url("filmer.xml");
    s.app.subscribe(&other, &feed, 1).await;
    upload(&s.app, &other, other.id, s.ep, "o.srt", b"1\n00:00:00,000 --> 00:00:20,000\ntheirs\n").await.assert_ok();
    assert_eq!(options().await, json!({ "transcript": false, "uploaded": false }));
    upload(&s.app, &s.user, s.user.id, s.ep, "m.srt", b"1\n00:00:00,000 --> 00:00:20,000\nmine\n").await.assert_ok();
    assert_eq!(options().await, json!({ "transcript": false, "uploaded": true }), "one's own only when asked for");
    feed_transcript(&s.app, s.ep).await;
    assert_eq!(options().await, json!({ "transcript": true, "uploaded": true }));

    if !ffmpeg_draws_text() {
        eprintln!("not rendered: this ffmpeg is built without libass");
        return;
    }
    let started = video(&s, &s.user, &made, json!({ "shape": "square" })).await.ok_json();
    assert_eq!(started["status"], "rendering");
    let file = |query: &'static [(&str, &str)]| {
        let mut request = s.app.get(&format!("{NOTES}/video/{}", id(&made))).key(&s.user);
        for (k, v) in query {
            request = request.query(k, v);
        }
        request.send()
    };
    assert_eq!(finished_video(&s, &made, json!({ "shape": "square" })).await["status"], "ready");
    let square = file(&[("shape", "square")]).await;
    square.assert_ok();
    assert_eq!((square.headers["content-type"].to_str().unwrap(), &square.body[4..8]), ("video/mp4", &b"ftyp"[..]));
    file(&[("shape", "square"), ("captions", "none")]).await.assert_status(404);
    file(&[("shape", "vertical")]).await.assert_status(404);
    assert_eq!(finished_video(&s, &made, json!({ "shape": "vertical", "captions": "uploaded" })).await["status"], "ready");
    file(&[("shape", "vertical"), ("captions", "uploaded")]).await.assert_ok();
    video(&s, &s.user, &made, json!({ "shape": "round" })).await.assert_status(422);

    let long = clip(&s, json!({ "start": 0, "end": 181 })).await;
    video(&s, &s.user, &long, json!({})).await.assert_status(400);

    // Deleting a clip stops its video.
    let doomed = clip(&s, json!({ "start": 0, "end": 20 })).await;
    video(&s, &s.user, &doomed, json!({})).await.assert_ok();
    video(&s, &s.user, &made, json!({ "captions": "none" })).await.assert_status(429);
    s.app.delete(&format!("{NOTES}/{}", id(&doomed))).key(&s.user).send().await.assert_ok();
    assert_eq!(finished_video(&s, &made, json!({ "captions": "none" })).await["status"], "ready", "the slot is free again");
    // Audio that was being cut at that moment goes once it's done.
    eventually("the deleted clip's files to go", || async { kept(&doomed).is_empty().then_some(()) }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn videos_from_youtube_are_clipped_by_their_own_id() {
    let app = TestApp::new().await;
    let user = app.user("tuber").await;
    let channel = app.youtube_channel("clipped").video(1, 3);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let ep = int(&app, &format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE YouTubeVideoID = '{}'"#, channel.video_id(1))).await.unwrap() as i32;
    // Where the server keeps what it downloads from YouTube.
    let copy = files::data_dir().join(format!("downloads/youtube/{}.mp3", channel.video_id(1)));
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::write(&copy, files::wav_with_gap(12, 12)).unwrap();
    let s = Setup { app, user, pod, ep };
    let made = clip(&s, json!({ "is_youtube": true })).await;
    assert_eq!((made["item"].as_str(), made["title"].as_str(), made["private_feed"].as_bool()), (Some("video"), Some("Video 1"), Some(false)));
    let path = link(&s, &made).await;
    let html = s.app.get(&path).send().await.text();
    assert!(html.contains(&format!("https://www.youtube.com/watch?v={}&amp;t=5s", channel.video_id(1))), "{html}");
    s.app.get(&format!("{path}/audio.mp3")).send().await.assert_ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_demo_makes_no_files() {
    let app = demo::demo_app(|_| {}).await;
    let user = demo::start(&app, &format!("192.0.2.{}", app.tag)).await;
    app.put(&format!("{NOTES}/share/1")).key(&user).json(&json!({})).send().await.assert_status(403);
    app.post(&format!("{NOTES}/video/1")).key(&user).json(&json!({})).send().await.assert_status(403);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_clip_fetches_the_feeds_transcript() {
    let app = TestApp::new().await;
    let user = app.user("early").await;
    let vtt = app.fixtures().serve("early.vtt", Fixture::new("text/vtt", "WEBVTT\n\n00:04.000 --> 00:09.000\nThe point is this.\n"));
    let episode = Episode::new(1).extra(&format!("<podcast:transcript url=\"{vtt}\" type=\"text/vtt\"/>"));
    let url = app.feed("early.xml", &Feed::new("Early").episode(episode));
    let pod = app.subscribe(&user, &url, 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;
    let s = Setup { app, user, pod, ep };
    let made = clip(&s, json!({ "snap": true })).await;
    assert_eq!((made["start"].as_f64(), made["end"].as_f64()), (Some(4.0), Some(9.0)), "{made:#}");
}
