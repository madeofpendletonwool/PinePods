use std::sync::Arc;
use std::time::Duration;

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::fetch::fetch;
use super::index::{INDEX_FILE, Index};
use super::{Downloads, Snapshot, Status, UrlFor, account_folder_name};
use crate::api::{Episode, EpisodeKey};
use crate::playback::LocalAudio;

fn body(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7 % 251) as u8).collect()
}

/// Serves `body`, honoring `Range: bytes=N-`, after `delay`.
struct Ranged {
    body: Vec<u8>,
    delay: Duration,
}

impl Respond for Ranged {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let len = self.body.len();
        let start = request
            .headers
            .get("range")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("bytes="))
            .and_then(|v| v.trim_end_matches('-').parse::<usize>().ok());
        let response = match start {
            Some(start) => ResponseTemplate::new(206)
                .insert_header("Content-Range", format!("bytes {start}-{}/{len}", len - 1))
                .insert_header("Content-Type", "audio/mpeg")
                .set_body_bytes(self.body[start..].to_vec()),
            None => ResponseTemplate::new(200)
                .insert_header("Content-Type", "audio/mpeg")
                .set_body_bytes(self.body.clone()),
        };
        response.set_delay(self.delay)
    }
}

async fn serve(responder: impl Respond + 'static) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(responder)
        .mount(&server)
        .await;
    server
}

fn episode(id: i64, url: &str) -> Episode {
    Episode {
        episode_id: id,
        episode_title: format!("Episode {id}"),
        episode_url: url.to_string(),
        episode_duration: 600,
        ..Episode::default()
    }
}

fn key(id: i64) -> EpisodeKey {
    EpisodeKey {
        episode_id: id,
        is_youtube: false,
    }
}

fn by_feed_url() -> UrlFor {
    Arc::new(|e: &Episode| e.episode_url.clone())
}

fn start(dir: &std::path::Path) -> Downloads {
    Downloads::start(
        dir.to_path_buf(),
        crate::api::http::build_media_client().unwrap(),
        by_feed_url(),
        None,
    )
    .unwrap()
}

/// Waits for the downloads to reach a state, or fails after a few seconds.
async fn until(downloads: &Downloads, what: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let mut updates = downloads.subscribe();
    let wait = async {
        loop {
            let snapshot = updates.borrow_and_update().clone();
            if what(&snapshot) {
                return snapshot;
            }
            updates.changed().await.unwrap();
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("downloads never got there")
}

fn count(snapshot: &Snapshot, want: fn(&Status) -> bool) -> usize {
    snapshot.active.iter().filter(|a| want(&a.status)).count()
}

#[tokio::test]
async fn downloads_an_episode_and_lists_it() {
    let data = body(200_000);
    let server = serve(Ranged {
        body: data.clone(),
        delay: Duration::ZERO,
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let downloads = start(dir.path());
    downloads.download(episode(1, &format!("{}/ep1.mp3", server.uri())));

    let snapshot = until(&downloads, |s| s.done.len() == 1).await;
    assert!(snapshot.active.is_empty());
    assert_eq!(snapshot.total_bytes, 200_000);
    let entry = &snapshot.done[0];
    assert_eq!(entry.file, "ep-1 Episode 1.mp3");
    let file = downloads.local_file(key(1)).unwrap();
    assert_eq!(std::fs::read(file).unwrap(), data);
    assert!(!dir.path().join("ep-1.part").exists());

    // It's in the index on disk too, so it's there after a restart.
    let saved = Index::load(dir.path());
    assert_eq!(saved.done.len(), 1);
    assert!(saved.pending.is_empty());
    drop(downloads);
    let again = start(dir.path());
    assert!(again.local_file(key(1)).is_some());
}

#[tokio::test]
async fn asking_twice_downloads_once() {
    let server = serve(Ranged {
        body: body(10_000),
        delay: Duration::from_millis(200),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let downloads = start(dir.path());
    let ep = episode(1, &format!("{}/ep1.mp3", server.uri()));
    downloads.download(ep.clone());
    downloads.download(ep.clone());
    until(&downloads, |s| s.done.len() == 1).await;
    downloads.download(ep);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    assert!(downloads.snapshot().active.is_empty());
}

#[tokio::test]
async fn resumes_a_partial_file_with_a_range_request() {
    let data = body(100_000);
    let server = serve(Ranged {
        body: data.clone(),
        delay: Duration::ZERO,
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("ep-1.part");
    std::fs::write(&part, &data[..40_000]).unwrap();
    std::fs::write(
        dir.path().join("ep-1.from.part"),
        r#"{"tag":null,"total":100000,"mime_type":null}"#,
    )
    .unwrap();

    let mut seen = Vec::new();
    let fetched = fetch(
        &crate::api::http::build_media_client().unwrap(),
        &format!("{}/ep1.mp3", server.uri()),
        &part,
        |received, total| seen.push((received, total)),
    )
    .await
    .unwrap();
    assert_eq!(fetched.bytes, 100_000);
    assert_eq!(std::fs::read(&part).unwrap(), data);
    assert_eq!(seen.first(), Some(&(40_000, Some(100_000))));
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests[0].headers.get("range").unwrap(), "bytes=40000-");
}

#[tokio::test]
async fn a_server_without_ranges_starts_the_file_over() {
    let data = body(50_000);
    let server = serve(
        ResponseTemplate::new(200)
            .insert_header("Content-Type", "audio/mpeg")
            .set_body_bytes(data.clone()),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("ep-1.part");
    std::fs::write(&part, [9u8; 1000]).unwrap();
    let fetched = fetch(
        &crate::api::http::build_media_client().unwrap(),
        &server.uri(),
        &part,
        |_, _| {},
    )
    .await
    .unwrap();
    assert_eq!(fetched.bytes, 50_000);
    assert_eq!(std::fs::read(&part).unwrap(), data);
}

#[tokio::test]
async fn web_pages_and_missing_files_fail_for_good() {
    let server = MockServer::start().await;
    Mock::given(path("/page"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw("<html></html>", "text/html; charset=utf-8"),
        )
        .mount(&server)
        .await;
    Mock::given(path("/gone"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("x.part");
    let http = crate::api::http::build_media_client().unwrap();
    let page = fetch(&http, &format!("{}/page", server.uri()), &part, |_, _| {})
        .await
        .unwrap_err();
    assert!(!page.retryable);
    let gone = fetch(&http, &format!("{}/gone", server.uri()), &part, |_, _| {})
        .await
        .unwrap_err();
    assert!(!gone.retryable);

    // The manager shows the failure and keeps it to try again later.
    let downloads = start(dir.path());
    downloads.download(episode(3, &format!("{}/gone", server.uri())));
    let snapshot = until(&downloads, |s| {
        s.active
            .iter()
            .any(|a| matches!(a.status, Status::Failed(_)))
    })
    .await;
    assert!(snapshot.done.is_empty());
    assert_eq!(Index::load(dir.path()).pending.len(), 1);
}

#[tokio::test]
async fn runs_a_limited_number_at_once() {
    let server = serve(Ranged {
        body: body(10_000),
        delay: Duration::from_millis(600),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let downloads = start(dir.path());
    for id in 1..=3 {
        downloads.download(episode(id, &format!("{}/ep{id}.mp3", server.uri())));
    }
    let snapshot = until(&downloads, |s| {
        count(s, |st| matches!(st, Status::Downloading { .. })) == super::MAX_CONCURRENT
    })
    .await;
    assert_eq!(count(&snapshot, |st| *st == Status::Queued), 1);
    let snapshot = until(&downloads, |s| s.done.len() == 3).await;
    assert!(snapshot.active.is_empty());
}

#[tokio::test]
async fn cancelling_forgets_the_download() {
    let server = serve(Ranged {
        body: body(10_000),
        delay: Duration::from_secs(5),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let downloads = start(dir.path());
    downloads.download(episode(1, &format!("{}/ep1.mp3", server.uri())));
    until(&downloads, |s| !s.active.is_empty()).await;
    downloads.cancel(key(1));
    let snapshot = downloads.snapshot();
    assert!(snapshot.active.is_empty());
    assert!(snapshot.done.is_empty());
    assert!(Index::load(dir.path()).pending.is_empty());
    assert!(!dir.path().join("ep-1.part").exists());
}

#[tokio::test]
async fn unfinished_downloads_carry_on_at_start() {
    let server = serve(Ranged {
        body: body(10_000),
        delay: Duration::ZERO,
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let mut index = Index::default();
    index.add_pending(episode(4, &format!("{}/ep4.mp3", server.uri())));
    index.save(dir.path()).unwrap();
    let downloads = start(dir.path());
    until(&downloads, |s| s.done.len() == 1).await;
    assert!(Index::load(dir.path()).pending.is_empty());
}

#[tokio::test]
async fn deleting_removes_files_and_entries() {
    let server = serve(Ranged {
        body: body(10_000),
        delay: Duration::ZERO,
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let downloads = start(dir.path());
    for id in 1..=3 {
        downloads.download(episode(id, &format!("{}/ep{id}.mp3", server.uri())));
    }
    until(&downloads, |s| s.done.len() == 3).await;
    let file = downloads.local_file(key(2)).unwrap();
    downloads.delete(key(2));
    assert!(!file.exists());
    assert!(downloads.local_file(key(2)).is_none());
    assert_eq!(downloads.snapshot().total_bytes, 20_000);

    downloads.delete_all();
    let snapshot = downloads.snapshot();
    assert!(snapshot.done.is_empty());
    assert_eq!(snapshot.total_bytes, 0);
    let left: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name != INDEX_FILE && name != "art")
        .collect();
    assert!(left.is_empty(), "left behind: {left:?}");
}

#[tokio::test]
async fn keeps_the_position_and_can_delete_after_playing() {
    let server = serve(Ranged {
        body: body(10_000),
        delay: Duration::ZERO,
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let downloads = start(dir.path());
    for id in 1..=2 {
        downloads.download(episode(id, &format!("{}/ep{id}.mp3", server.uri())));
    }
    until(&downloads, |s| s.done.len() == 2).await;

    downloads.position_saved(key(1), 123.4);
    downloads.flush();
    let saved = Index::load(dir.path());
    assert_eq!(
        saved.get(key(1)).unwrap().episode.listen_duration,
        Some(123)
    );

    downloads.finished(key(1));
    assert!(
        downloads
            .snapshot()
            .entry(key(1))
            .unwrap()
            .episode
            .completed
    );

    downloads.set_delete_after_playing(true);
    downloads.finished(key(2));
    assert!(downloads.local_file(key(2)).is_none());
    assert!(downloads.snapshot().entry(key(2)).is_none());
}

#[test]
fn account_folders_are_safe_names() {
    assert_eq!(
        account_folder_name("https://pods.example.com:8040/", 3),
        "pods_example_com_8040-3"
    );
    assert_eq!(
        account_folder_name("localhost:18050", 1),
        "localhost_18050-1"
    );
}

#[tokio::test]
async fn playing_a_finished_download_again_keeps_its_new_position() {
    let server = serve(Ranged {
        body: body(10_000),
        delay: Duration::ZERO,
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let downloads = start(dir.path());
    downloads.download(episode(1, &format!("{}/ep1.mp3", server.uri())));
    until(&downloads, |s| s.done.len() == 1).await;
    downloads.finished(key(1));
    downloads.position_saved(key(1), 200.0);
    downloads.flush();
    let entry = Index::load(dir.path());
    let entry = entry.get(key(1)).unwrap();
    assert_eq!(entry.episode.listen_duration, Some(200));
    assert!(!entry.episode.completed);
}

#[tokio::test]
async fn stopping_keeps_unfinished_downloads_for_next_time() {
    let server = serve(Ranged {
        body: body(10_000),
        delay: Duration::from_millis(500),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let downloads = start(dir.path());
    downloads.download(episode(1, &format!("{}/ep1.mp3", server.uri())));
    tokio::time::sleep(Duration::from_millis(100)).await;
    downloads.stop();
    tokio::time::sleep(Duration::from_millis(900)).await;
    let index = Index::load(dir.path());
    assert!(index.done.is_empty());
    assert_eq!(index.pending.len(), 1);
}

#[tokio::test]
async fn a_streams_playlist_is_not_an_episode() {
    let server = serve(
        ResponseTemplate::new(200).set_body_raw("#EXTM3U\n", "application/vnd.apple.mpegurl"),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let downloads = start(dir.path());
    downloads.download(episode(1, &format!("{}/live", server.uri())));
    let snapshot = until(&downloads, |s| {
        count(s, |status| matches!(status, Status::Failed(_))) == 1
    })
    .await;
    assert!(snapshot.done.is_empty());
}

#[test]
fn long_titles_in_any_script_fit_a_file_name() {
    for letter in ["a", "語", "🎙"] {
        let mut episode = episode(1_234_567, "");
        episode.episode_title = letter.repeat(300);
        let name = super::index::audio_file_name(&episode, "mp3");
        assert!(name.len() <= 255, "{}", name.len());
    }
}

/// Cuts the first answer off halfway, then serves `after`. `If-Range` is honored when
/// `checks` says so.
async fn changing(before: Vec<u8>, after: Vec<u8>, tag: bool, checks: bool) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let etag = |body: &[u8]| {
        format!(
            "\"{}-{}\"",
            body.len(),
            body[..500].iter().map(|b| u64::from(*b)).sum::<u64>()
        )
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut first = true;
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
            let header = |name: &str| {
                let line = request.lines().find(|l| l.starts_with(name))?;
                Some(line[name.len()..].trim().to_string())
            };
            let body = if first { &before } else { &after };
            let start = header("range:")
                .and_then(|v| {
                    v.strip_prefix("bytes=")?
                        .strip_suffix('-')?
                        .parse::<usize>()
                        .ok()
                })
                .filter(|_| !checks || header("if-range:").is_none_or(|t| t == etag(body)));
            let from = start.unwrap_or(0);
            let mut head = match start {
                Some(from) => format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{}\r\n",
                    body.len() - 1,
                    body.len()
                ),
                None => "HTTP/1.1 200 OK\r\n".to_string(),
            };
            if tag {
                head += &format!("ETag: {}\r\n", etag(body));
            }
            head += &format!(
                "Content-Type: audio/mpeg\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                body.len() - from
            );
            socket.write_all(head.as_bytes()).await.unwrap();
            let end = if first { body.len() / 2 } else { body.len() };
            let _ = socket.write_all(&body[from..end]).await;
            let _ = socket.shutdown().await;
            first = false;
        }
    });
    format!("http://{address}/ep1.mp3")
}

async fn interrupted_then(before: Vec<u8>, after: Vec<u8>, tag: bool, checks: bool) -> Vec<u8> {
    let url = changing(before, after, tag, checks).await;
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("ep-1.part");
    let http = crate::api::http::build_media_client().unwrap();
    let first = fetch(&http, &url, &part, |_, _| {}).await;
    assert!(first.unwrap_err().retryable);
    assert!(std::fs::metadata(&part).unwrap().len() > 0);
    fetch(&http, &url, &part, |_, _| {}).await.unwrap();
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        1,
        "nothing left over beside the file"
    );
    std::fs::read(&part).unwrap()
}

#[tokio::test]
async fn a_file_that_changed_meanwhile_starts_over() {
    let (old, mut new) = (body(100_000), body(100_000));
    new.reverse();
    for (tag, checks) in [(true, true), (true, false)] {
        let got = interrupted_then(old.clone(), new.clone(), tag, checks).await;
        assert!(got == new, "tag {tag}, checks {checks}");
    }
    // Without a tag its size can still tell.
    let longer = body(120_000).into_iter().rev().collect::<Vec<_>>();
    let got = interrupted_then(old, longer.clone(), false, false).await;
    assert!(got == longer);
}

#[tokio::test]
async fn the_same_file_carries_on() {
    let data = body(100_000);
    for (tag, checks) in [(true, true), (true, false), (false, false)] {
        let got = interrupted_then(data.clone(), data.clone(), tag, checks).await;
        assert!(got == data, "tag {tag}, checks {checks}");
    }
}
