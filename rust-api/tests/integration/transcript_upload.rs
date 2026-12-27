//! Transcripts users upload themselves: private to them, replaceable, searchable.

use crate::harness::http::TestResponse;
use crate::harness::sql;
use crate::harness::*;

const MULTIPART: &str = "multipart/form-data; boundary=pinepodstestboundary";
pub(crate) const SRT: &[u8] = b"1\n00:00:01,000 --> 00:00:04,000\nWelcome aboard\n\n2\n00:01:30,500 --> 00:01:35,000\nToday <i>zeppelins</i> --> and more\n";

pub(crate) async fn upload(app: &TestApp, key: &TestUser, user_id: i32, episode: i32, name: &str, file: &[u8]) -> TestResponse {
    let mut body = Vec::new();
    for (field, value) in [("episode_id", episode), ("user_id", user_id)] {
        body.extend(format!("--pinepodstestboundary\r\nContent-Disposition: form-data; name=\"{field}\"\r\n\r\n{value}\r\n").bytes());
    }
    body.extend(format!("--pinepodstestboundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\n").bytes());
    body.extend(file);
    body.extend(b"\r\n--pinepodstestboundary--\r\n");
    app.post("/api/data/uploaded_transcript").key(key).raw_body(body, MULTIPART).send().await
}

async fn remove(app: &TestApp, key: &TestUser, user_id: i32, episode: i32) -> TestResponse {
    app.delete("/api/data/uploaded_transcript").key(key).query("episode_id", episode).query("user_id", user_id).send().await
}

pub(crate) async fn stored(app: &TestApp, u: &TestUser, episode: i32) -> Value {
    app.get("/api/data/episode_transcript").key(u).query("episode_id", episode).query("user_id", u.id).send().await.ok_json()
}

async fn view(app: &TestApp, u: &TestUser, episode: i32) -> Value {
    app.post("/api/data/fetch_transcript")
        .key(u)
        .json(&json!({ "url": format!("pinepods-internal://transcript/upload/{episode}") }))
        .send()
        .await
        .ok_json()
}

async fn search(app: &TestApp, u: &TestUser, q: &str) -> Value {
    app.get("/api/data/transcripts/search").key(u).query("q", q).send().await.ok_json()
}

/// Two users following the same show, and their shared episode.
async fn setup() -> (TestApp, TestUser, TestUser, i32, i32) {
    let app = TestApp::new().await;
    let (alice, bob) = (app.user("alice").await, app.user("bob").await);
    let url = app.feed("show.xml", &Feed::with_episodes("Show", 1));
    let pod = app.subscribe(&alice, &url, 1).await;
    app.subscribe(&bob, &url, 1).await;
    let episode = app.episode_id(&alice, pod, "Episode 1").await;
    (app, alice, bob, pod, episode)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_is_shown_searched_replaced_and_removed() {
    let (app, alice, _, _, episode) = setup().await;
    assert_eq!(stored(&app, &alice, episode).await, json!({ "transcript": null, "uploaded": null, "is_youtube": false }));
    assert_eq!(view(&app, &alice, episode).await["success"], false);

    let made = upload(&app, &alice, alice.id, episode, "talk.srt", SRT).await.ok_json();
    assert_eq!(made["source"], "upload");
    let segments: Value = serde_json::from_str(made["segments"].as_str().unwrap()).unwrap();
    assert_eq!(segments[1]["start"], 90.5);
    assert_eq!(segments[1]["text"], "Today zeppelins --> and more");
    assert_eq!(stored(&app, &alice, episode).await["uploaded"], made);
    let shown = view(&app, &alice, episode).await["content"].as_str().unwrap().to_string();
    assert!(shown.contains("00:01:30,500 --> 00:01:35,000\nToday zeppelins -> and more"), "{shown}");

    let hits = search(&app, &alice, "zeppelins").await;
    assert_eq!(hits["total"], 1, "{hits:#}");
    assert_eq!(hits["results"][0]["source"], "upload");
    assert_eq!(hits["results"][0]["moments"][0]["start"], 90.5);

    // Plain text replaces it, markup and all, without times.
    upload(&app, &alice, alice.id, episode, "talk.txt", b"Ann: <img src=x onerror=alert(1)> balloons").await.assert_ok();
    let now = stored(&app, &alice, episode).await["uploaded"].clone();
    assert_eq!(now["segments"], Value::Null, "{now}");
    assert_eq!(now["full_text"], "Ann: <img src=x onerror=alert(1)> balloons");
    assert_eq!(view(&app, &alice, episode).await["content"], "Ann: <img src=x onerror=alert(1)> balloons\n");
    assert_eq!(search(&app, &alice, "zeppelins").await["total"], 0);
    assert_eq!(search(&app, &alice, "balloons").await["total"], 1);
    assert_eq!(sql::int(&app, r#"SELECT COUNT(*) FROM "EpisodeTranscripts""#).await, Some(1));

    assert_eq!(remove(&app, &alice, alice.id, episode).await.ok_json()["removed"], true);
    assert_eq!(remove(&app, &alice, alice.id, episode).await.ok_json()["removed"], false);
    assert_eq!(stored(&app, &alice, episode).await["uploaded"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn uploads_are_private_and_leave_other_transcripts_alone() {
    let (app, alice, bob, pod, episode) = setup().await;
    sql::exec(&app, &format!(
        r#"INSERT INTO "EpisodeTranscripts" (EpisodeID, Source, Status, TranscriptText) VALUES ({episode}, 'generated', 'complete', 'made by the server')"#
    ))
    .await;
    upload(&app, &alice, alice.id, episode, "a.txt", b"zeppelins by alice").await.assert_ok();

    let theirs = stored(&app, &bob, episode).await;
    assert_eq!(theirs["uploaded"], Value::Null);
    assert_eq!(theirs["transcript"]["full_text"], "made by the server");
    assert_eq!(view(&app, &bob, episode).await["success"], false);
    assert_eq!(search(&app, &bob, "zeppelins").await["total"], 0);
    assert_eq!(search(&app, &alice, "zeppelins").await["total"], 1);
    assert_eq!(remove(&app, &bob, bob.id, episode).await.ok_json()["removed"], false);

    upload(&app, &bob, bob.id, episode, "b.txt", b"airships by bob").await.assert_ok();
    assert_eq!(stored(&app, &alice, episode).await["uploaded"]["full_text"], "zeppelins by alice");
    assert_eq!(stored(&app, &alice, episode).await["transcript"]["full_text"], "made by the server");

    // Not in someone else's name, and not for episodes of podcasts one doesn't have.
    upload(&app, &bob, alice.id, episode, "a.txt", b"x").await.assert_status(403);
    remove(&app, &bob, alice.id, episode).await.assert_status(403);
    let stranger = app.user("stranger").await;
    let refused = upload(&app, &stranger, stranger.id, episode, "a.txt", b"x").await;
    assert!(matches!(refused.status.as_u16(), 403 | 404), "{}", refused.status);

    // Unsubscribing takes the user's own upload along, nobody else's.
    app.post("/api/data/remove_podcast_id")
        .key(&alice)
        .json(&json!({ "podcast_id": pod, "user_id": alice.id, "is_youtube": false }))
        .send()
        .await
        .assert_ok();
    let left = sql::int(&app, r#"SELECT COUNT(*) FROM "EpisodeTranscripts" WHERE Source = 'upload'"#).await;
    assert_eq!(left, Some(1));
    assert_eq!(stored(&app, &bob, episode).await["uploaded"]["full_text"], "airships by bob");
}

#[tokio::test(flavor = "multi_thread")]
async fn files_that_are_no_transcript_are_refused() {
    let (app, alice, _, _, episode) = setup().await;
    let huge = vec![b'a'; 5 * 1024 * 1024 + 1];
    for (name, file) in [
        ("a.pdf", &b"%PDF-1.7"[..]),
        ("a.txt", b"%PDF-1.7"),
        ("a.txt", b"nul\0byte"),
        ("a.vtt", b"WEBVTT\n\nno cues"),
        ("a.srt", b""),
        ("a.txt", &huge),
    ] {
        upload(&app, &alice, alice.id, episode, name, file).await.assert_status(400);
    }
    assert_eq!(stored(&app, &alice, episode).await["uploaded"], Value::Null);

    // UTF-16 with a byte order mark, as Windows Notepad saves it.
    let utf16: Vec<u8> = std::iter::once(0xFEFFu16).chain("Grüße 你好 🎈".encode_utf16()).flat_map(u16::to_le_bytes).collect();
    upload(&app, &alice, alice.id, episode, "NOTES.TXT", &utf16).await.assert_ok();
    assert_eq!(stored(&app, &alice, episode).await["uploaded"]["full_text"], "Grüße 你好 🎈");
}

#[tokio::test(flavor = "multi_thread")]
async fn notes_quote_only_shared_transcripts_and_the_users_own() {
    let (app, alice, bob, _, episode) = setup().await;
    for user in [&alice, &bob] {
        app.post("/api/data/notes").key(user).json(&json!({ "episode_id": episode, "start": 91, "end": 94 })).send().await.assert_ok();
    }
    upload(&app, &alice, alice.id, episode, "a.srt", SRT).await.assert_ok();

    let quoted = |user: &TestUser| {
        let list = app.get("/api/data/notes").key(user).query("transcript", "true");
        let exports = ["markdown", "json"].map(|f| app.get("/api/data/notes/export").key(user).query("format", f));
        async move {
            let excerpt = list.send().await.ok_json()["notes"][0]["transcript"].clone();
            let mut exported = String::new();
            for export in exports {
                let answer = export.send().await;
                answer.assert_ok();
                exported += &answer.text();
            }
            (excerpt, exported)
        }
    };
    let (excerpt, exported) = quoted(&alice).await;
    assert!(excerpt.as_str().unwrap().contains("zeppelins"), "{excerpt}");
    assert_eq!(exported.matches("zeppelins").count(), 2, "{exported}");
    let (excerpt, exported) = quoted(&bob).await;
    assert!(excerpt.is_null(), "{excerpt}");
    assert!(!exported.contains("zeppelins"), "{exported}");

    let other = String::from_utf8_lossy(SRT).replace("zeppelins", "airships");
    upload(&app, &bob, bob.id, episode, "b.srt", other.as_bytes()).await.assert_ok();
    assert!(quoted(&bob).await.0.as_str().unwrap().contains("airships"));
    assert!(quoted(&alice).await.0.as_str().unwrap().contains("zeppelins"));
}
