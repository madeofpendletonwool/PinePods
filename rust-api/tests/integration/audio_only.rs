//! Playing a video podcast without its picture: the per-podcast setting, and the sound of a
//! downloaded video sent on its own.

use crate::harness::files::mp3_bytes;
use crate::harness::*;

fn ffmpeg(args: &[&str], input: Option<&std::path::Path>) -> std::process::Output {
    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-nostdin", "-y"]);
    if let Some(path) = input {
        cmd.arg("-i").arg(path);
    }
    cmd.args(args).output().expect("ffmpeg on PATH")
}

/// Three seconds of a test picture with a tone.
pub(crate) fn video_bytes(tag: &str, audio_codec: &str) -> Vec<u8> {
    let path = std::env::temp_dir().join(format!("video-{tag}-{audio_codec}.mp4"));
    let out = ffmpeg(
        &[
            "-f", "lavfi", "-i", "testsrc=size=320x240:rate=25:duration=3",
            "-f", "lavfi", "-i", "sine=frequency=440:duration=3",
            "-c:v", "mpeg4", "-b:v", "2M", "-c:a", audio_codec, "-shortest",
            path.to_str().unwrap(),
        ],
        None,
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    bytes
}

/// A user with a downloaded episode whose file is `body`.
async fn downloaded(app: &TestApp, name: &str, episode: Episode, body: Vec<u8>, kind: &str) -> (TestUser, i32, i32) {
    let user = app.user(name).await;
    let url = app.fixtures().serve(&format!("{name}.media"), Fixture::new(kind, body));
    let feed = Feed::new(&format!("Watch {name} {}", app.tag)).episode(episode.enclosure(&url));
    let pod = app.subscribe(&user, &app.feed(&format!("{name}.xml"), &feed), 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;
    app.post("/api/data/download_podcast")
        .key(&user)
        .json(&json!({ "episode_id": ep, "user_id": user.id }))
        .send()
        .await
        .assert_ok();
    eventually("episode downloaded", || async {
        text(app, &format!(r#"SELECT DownloadedLocation FROM "DownloadedEpisodes" WHERE EpisodeID = {ep}"#)).await
    })
    .await;
    (user, pod, ep)
}

async fn stream(app: &TestApp, user: &TestUser, ep: i32, audio_only: bool) -> http::TestResponse {
    let mut req = app
        .get(&format!("/api/data/stream/{ep}"))
        .query("api_key", &user.api_key)
        .query("user_id", user.id);
    if audio_only {
        req = req.query("audio_only", true);
    }
    req.send().await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_podcast_can_be_set_to_audio_only() {
    let app = TestApp::new().await;
    let user = app.user("viewer").await;
    let other = app.user("other").await;
    let url = app.feed("show.xml", &Feed::with_episodes("Watch", 1));
    let pod = app.subscribe(&user, &url, 1).await;
    let theirs = app.subscribe(&other, &url, 1).await;
    let path = format!("/api/data/podcast/{pod}/audio_only");
    let details = |u: TestUser, pod: i32| {
        let req = app
            .post("/api/data/get_play_episode_details")
            .key(&u)
            .json(&json!({ "user_id": u.id, "podcast_id": pod }));
        async move { req.send().await.ok_json()["audio_only"].clone() }
    };

    assert_eq!(app.get(&path).key(&user).send().await.ok_json()["audio_only"], false);
    assert_eq!(details(user.clone(), pod).await, false);
    // Setting it twice is fine.
    for _ in 0..2 {
        app.put(&path).key(&user).json(&json!({ "audio_only": true })).send().await.assert_ok();
    }
    assert_eq!(app.get(&path).key(&user).send().await.ok_json()["audio_only"], true);
    assert_eq!(details(user.clone(), pod).await, true);
    assert_eq!(details(other.clone(), theirs).await, false, "only for the user who set it");

    app.put(&path).key(&other).json(&json!({ "audio_only": false })).send().await.assert_status(404);
    app.get(&path).key(&other).send().await.assert_status(404);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_downloaded_videos_sound_streams_on_its_own() {
    let app = TestApp::new().await;
    for (name, codec) in [("aac", "aac"), ("mp3", "libmp3lame")] {
        let video = video_bytes(&app.tag, codec);
        let (user, _, ep) = downloaded(&app, name, Episode::new(1).video(), video, "video/mp4").await;

        let whole = stream(&app, &user, ep, false).await;
        let (first, second) = tokio::join!(stream(&app, &user, ep, true), stream(&app, &user, ep, true));
        first.assert_ok();
        second.assert_ok();
        assert_eq!(first.body, second.body);
        assert!(first.body.len() * 3 < whole.body.len(), "{} of {} bytes", first.body.len(), whole.body.len());

        let file = std::env::temp_dir().join(format!("sound-{}-{name}.m4a", app.tag));
        std::fs::write(&file, &first.body).unwrap();
        let out = ffmpeg(&["-f", "null", "-"], Some(&file));
        std::fs::remove_file(&file).unwrap();
        let log = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(out.status.success() && log.contains("Audio: aac"), "{log}");
        assert!(!log.contains("Video:"), "{log}");
        assert!(log.contains("Duration: 00:00:03"), "{log}");

        let part = app
            .get(&format!("/api/data/stream/{ep}"))
            .query("api_key", &user.api_key)
            .query("user_id", user.id)
            .query("audio_only", true)
            .header("Range", "bytes=100-199")
            .send()
            .await;
        part.assert_status(206);
        assert_eq!(part.body, first.body[100..200]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_for_the_sound_of_other_files() {
    let app = TestApp::new().await;
    // An audio episode is already just sound.
    let (user, _, ep) = downloaded(&app, "audio", Episode::new(1), mp3_bytes(), "audio/mpeg").await;
    assert_eq!(stream(&app, &user, ep, true).await.body, stream(&app, &user, ep, false).await.body);

    // A video without sound can't be played that way, and the video isn't sent in its place.
    let path = std::env::temp_dir().join(format!("silent-{}.mp4", app.tag));
    let out = ffmpeg(
        &["-f", "lavfi", "-i", "testsrc=size=64x64:duration=1", "-c:v", "mpeg4", path.to_str().unwrap()],
        None,
    );
    assert!(out.status.success());
    let silent = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let (user, _, ep) = downloaded(&app, "silent", Episode::new(1).video(), silent, "video/mp4").await;
    let resp = stream(&app, &user, ep, true).await;
    assert!(!resp.is_success(), "got {}", resp.status);

    let stranger = app.user("stranger").await;
    let resp = stream(&app, &stranger, ep, true).await;
    assert!(!resp.is_success(), "got {}", resp.status);
}
