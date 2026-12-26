//! YouTube channel refresh: new videos are found through the channel's RSS feed and yt-dlp only
//! fetches those, one run for all of them; a channel is fetched once for all its subscribers and
//! never further back than the longest cutoff among them; yt-dlp's listing stands in when the
//! feed fails; cleanup keeps the videos users hold on to.

use pinepods_api::handlers::refresh::{run_refresh_process, RefreshMessage};

use crate::harness::*;
use crate::harness::youtube::Channel;

async fn failures(app: &TestApp, pod: i32) -> Option<i64> {
    int(app, &format!(r#"SELECT COALESCE(ConsecutiveFailures, 0) FROM "Podcasts" WHERE PodcastID = {pod}"#)).await
}

#[tokio::test(flavor = "multi_thread")]
async fn only_new_videos_are_fetched_with_ytdlp_in_one_run() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("one").video(1, 3).video(2, 2).video(3, 1);
    app.publish_channel(&channel);

    let pod = app.subscribe_channel(&user, &channel, 30).await;
    assert_eq!(app.video_ids(pod).await, vec![channel.video_id(1), channel.video_id(2), channel.video_id(3)]);
    let first = app.ytdlp_detail_requests(&channel);
    assert_eq!(first.len(), 1, "the import fetches every video in one yt-dlp run: {first:?}");
    assert_eq!(first[0].len(), 3);

    let channel = channel.video(4, 0);
    app.publish_channel(&channel);
    app.refresh().await;
    assert_eq!(app.video_ids(pod).await.len(), 4);
    let requests = app.ytdlp_detail_requests(&channel);
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1], vec![channel.video_id(4)], "yt-dlp only runs for the new video");
    let title = text(&app, &format!(r#"SELECT VideoTitle FROM "YouTubeVideos" WHERE PodcastID = {pod} AND YouTubeVideoID = '{}'"#, channel.video_id(4))).await;
    assert_eq!(title.as_deref(), Some("Video 4"));
    let duration = int(&app, &format!(r#"SELECT Duration FROM "YouTubeVideos" WHERE PodcastID = {pod} AND YouTubeVideoID = '{}'"#, channel.video_id(4))).await;
    assert_eq!(duration, Some(604), "duration comes from yt-dlp");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unchanged_channel_feed_runs_no_ytdlp() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let mut channel = app.youtube_channel("same").video(1, 2).video(2, 1);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let calls = app.ytdlp_calls(&channel).len();

    // View counts change on every fetch; that alone isn't a change.
    for views in [50, 900] {
        channel.views = views;
        app.publish_channel(&channel);
        app.refresh().await;
    }
    assert_eq!(app.channel_feed_hits(&channel), 3, "the feed is still fetched every cycle");
    assert_eq!(app.ytdlp_calls(&channel).len(), calls, "no yt-dlp run for an unchanged feed");
    assert_eq!(app.video_ids(pod).await.len(), 2);
    assert_eq!(failures(&app, pod).await, Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_channel_is_fetched_once_for_all_subscribers_up_to_the_longest_cutoff() {
    let app = TestApp::new().await;
    let long = app.user("long").await;
    let short = app.user("short").await;
    let channel = app.youtube_channel("shared").video(1, 90).video(2, 45).video(3, 5);
    app.publish_channel(&channel);

    let long_pod = app.subscribe_channel(&long, &channel, 60).await;
    let short_pod = app.subscribe_channel(&short, &channel, 30).await;
    assert_eq!(app.video_ids(long_pod).await, vec![channel.video_id(2), channel.video_id(3)]);
    assert_eq!(app.video_ids(short_pod).await, vec![channel.video_id(3)]);

    let channel = channel.video(4, 0);
    app.publish_channel(&channel);
    let hits = app.channel_feed_hits(&channel);
    app.refresh().await;
    assert_eq!(app.channel_feed_hits(&channel), hits + 1, "one fetch for both subscribers");
    assert_eq!(app.ytdlp_detail_requests(&channel).last().unwrap(), &vec![channel.video_id(4)], "one yt-dlp run for both");
    assert!(app.video_ids(long_pod).await.contains(&channel.video_id(4)));
    assert!(app.video_ids(short_pod).await.contains(&channel.video_id(4)));

    let asked: Vec<String> = app.ytdlp_detail_requests(&channel).concat();
    assert!(!asked.contains(&channel.video_id(1)), "nothing past the longest cutoff is fetched: {asked:?}");
    assert!(app.ytdlp_calls(&channel).iter().all(|c| !c.contains(&channel.video_id(1))));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_feed_falls_back_to_the_ytdlp_listing() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("fallback").video(1, 2);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;

    let channel = channel.video(2, 0);
    app.publish_channel(&channel);
    app.fixtures().serve(&format!("youtube/{}.xml", channel.id), Fixture::new("text/html", "oops").status(500));
    app.refresh().await;

    assert!(app.ytdlp_calls(&channel).iter().any(|c| c.contains("--flat-playlist") && c.contains("--playlist-end 15")));
    assert_eq!(app.ytdlp_detail_requests(&channel).last().unwrap(), &vec![channel.video_id(2)]);
    assert_eq!(app.video_ids(pod).await.len(), 2);
    assert_eq!(failures(&app, pod).await, Some(0), "the channel was refreshed");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_channel_failing_both_ways_is_a_feed_problem() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("gone").video(1, 2);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;

    app.fixtures().serve(&format!("youtube/{}.xml", channel.id), Fixture::new("text/html", "gone").status(404));
    let _ = std::fs::remove_file(app.env.ytdlp_dir.join("channels").join(format!("{}.jsonl", channel.id)));
    app.refresh().await;

    assert_eq!(failures(&app, pod).await, Some(1));
    let kind = text(&app, &format!(r#"SELECT LastErrorKind FROM "Podcasts" WHERE PodcastID = {pod}"#)).await;
    assert_eq!(kind.as_deref(), Some("gone"));
    assert_eq!(app.video_ids(pod).await.len(), 1, "stored videos stay");
}

#[tokio::test(flavor = "multi_thread")]
async fn videos_ytdlp_cannot_read_are_skipped_without_failing_the_channel() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("members").video(1, 2);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;

    let channel = channel.video(2, 1).video(3, 0);
    app.publish_channel(&channel);
    app.hide_video(&channel.video_id(2));
    app.refresh().await;

    assert_eq!(app.video_ids(pod).await, vec![channel.video_id(1), channel.video_id(3)]);
    assert_eq!(failures(&app, pod).await, Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_members_only_video_alone_does_not_fail_the_channel() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("membersonly").video(1, 2);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;

    let channel = channel.video(2, 0);
    app.publish_channel(&channel);
    app.hide_video(&channel.video_id(2));
    app.refresh().await;
    app.refresh().await;

    assert_eq!(app.video_ids(pod).await, vec![channel.video_id(1)]);
    assert_eq!(failures(&app, pod).await, Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn youtube_blocking_ytdlp_fails_the_refresh_until_it_lets_up() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("botcheck").video(1, 2);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;

    let channel = channel.video(2, 0);
    app.publish_channel(&channel);
    app.block_video(&channel.video_id(2));
    app.refresh().await;
    assert_eq!(failures(&app, pod).await, Some(1));
    assert_eq!(app.video_ids(pod).await, vec![channel.video_id(1)]);

    // The unchanged feed isn't taken as already read, so the video arrives once YouTube lets up.
    let _ = std::fs::remove_file(app.env.ytdlp_dir.join("videos").join(format!("{}.blocked", channel.video_id(2))));
    app.publish_channel(&channel);
    exec(&app, &format!(r#"UPDATE "Podcasts" SET LastRefreshAttempt = '2000-01-01 00:00:00' WHERE PodcastID = {pod}"#)).await;
    app.refresh().await;
    assert_eq!(app.video_ids(pod).await, vec![channel.video_id(1), channel.video_id(2)]);
    assert_eq!(failures(&app, pod).await, Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_manual_refresh_streams_new_videos() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("stream").video(1, 2);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    // The manual refresh skips a channel refreshed moments ago.
    exec(&app, &format!(r#"UPDATE "Podcasts" SET LastRefreshSuccess = '2000-01-01 00:00:00' WHERE PodcastID = {pod}"#)).await;
    exec(&app, r#"UPDATE "Feeds" SET LastRefreshSuccess = '2000-01-01 00:00:00'"#).await;

    let channel = channel.video(2, 0);
    app.publish_channel(&channel);
    let (tx, mut rx) = tokio::sync::mpsc::channel(100);
    run_refresh_process(user.id, false, tx, app.state.clone()).await.unwrap();

    let mut streamed = Vec::new();
    while let Ok(msg) = rx.try_recv() {
        if let RefreshMessage::NewEpisode(new) = msg {
            streamed.push(new.new_episode);
        }
    }
    assert_eq!(streamed.len(), 1, "the new video is sent over the websocket");
    let video = &streamed[0];
    assert_eq!(video.podcastid, pod);
    assert_eq!(video.episodetitle, "Video 2");
    assert!(video.is_youtube);
    assert_eq!(video.episodeurl, format!("https://www.youtube.com/watch?v={}", channel.video_id(2)));
}

#[tokio::test(flavor = "multi_thread")]
async fn cleanup_keeps_old_videos_users_hold_on_to() {
    let app = TestApp::new().await;
    let user = app.user("keeper").await;
    let channel = app.youtube_channel("old").video(1, 6).video(2, 5).video(3, 4).video(4, 3).video(5, 2).video(6, 1);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;

    let id_of = |n: u32| {
        let yt = channel.video_id(n);
        let app = &app;
        async move {
            int(app, &format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE PodcastID = {pod} AND YouTubeVideoID = '{yt}'"#))
                .await
                .unwrap()
        }
    };
    let u = user.id;
    exec(&app, &format!(r#"INSERT INTO "UserVideoHistory" (UserID, VideoID, ListenDate, ListenDuration) VALUES ({u}, {}, '2026-01-01 00:00:00', 30)"#, id_of(1).await)).await;
    exec(&app, &format!(r#"INSERT INTO "SavedVideos" (UserID, VideoID) VALUES ({u}, {})"#, id_of(2).await)).await;
    exec(&app, &format!(r#"INSERT INTO "EpisodeQueue" (UserID, EpisodeID, QueuePosition, is_youtube) VALUES ({u}, {}, 1, TRUE)"#, id_of(3).await)).await;
    let playlist = match int(&app, &format!(r#"SELECT MIN(PlaylistID) FROM "Playlists" WHERE UserID = {u}"#)).await {
        Some(id) => id,
        None => {
            exec(&app, &format!(r#"INSERT INTO "Playlists" (UserID, Name) VALUES ({u}, 'Mine')"#)).await;
            int(&app, &format!(r#"SELECT MIN(PlaylistID) FROM "Playlists" WHERE UserID = {u}"#)).await.unwrap()
        }
    };
    exec(&app, &format!(r#"INSERT INTO "PlaylistContents" (PlaylistID, VideoID, Position) VALUES ({playlist}, {}, 1)"#, id_of(4).await)).await;
    exec(&app, &format!(r#"INSERT INTO "DownloadedVideos" (UserID, VideoID, DownloadedSize, DownloadedLocation) VALUES ({u}, {}, 1, '/tmp/x.mp3')"#, id_of(5).await)).await;
    // A podcast episode queued under the same number as an old video isn't the video.
    exec(&app, &format!(r#"INSERT INTO "EpisodeQueue" (UserID, EpisodeID, QueuePosition, is_youtube) VALUES ({u}, {}, 2, FALSE)"#, id_of(6).await)).await;

    exec(&app, &format!(r#"UPDATE "YouTubeVideos" SET PublishedAt = '2020-01-01 00:00:00' WHERE PodcastID = {pod}"#)).await;
    app.db().remove_old_youtube_videos(pod, chrono::Utc::now() - chrono::Duration::days(30)).await.unwrap();

    let kept = app.video_ids(pod).await;
    assert_eq!(
        kept,
        vec![channel.video_id(1), channel.video_id(2), channel.video_id(3), channel.video_id(4), channel.video_id(5)],
        "history, saved, queued, playlist and downloaded videos stay"
    );
    let queued = int(&app, &format!(r#"SELECT COUNT(*) FROM "EpisodeQueue" WHERE UserID = {u}"#)).await;
    assert_eq!(queued, Some(2), "queue rows are left alone");
}

async fn set_filter(app: &TestApp, user: &TestUser, pod: i32, filter: Value) -> Value {
    let mut body = filter;
    body["podcast_id"] = json!(pod);
    body["user_id"] = json!(user.id);
    let resp = app.post("/api/data/update_youtube_video_filter").key(user).json(&body).send().await;
    resp.assert_ok();
    resp.json()
}

#[tokio::test(flavor = "multi_thread")]
async fn filters_pick_which_new_videos_are_added() {
    let app = TestApp::new().await;
    let user = app.user("picky").await;
    let channel = app.youtube_channel("filtered").video_as(1, 5, "The Standup #1", 50);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    set_filter(&app, &user, pod, json!({ "min_minutes": 45, "max_minutes": 120, "title_contains": "standup" })).await;

    let channel = channel
        .video_as(2, 4, "The Standup #2", 60)
        .video_as(3, 3, "The Standup live stream", 180)
        .video_as(4, 2, "Short clip", 50)
        .video_as(5, 1, "Standup shorts", 10);
    app.publish_channel(&channel);
    app.refresh().await;
    assert_eq!(app.video_ids(pod).await, vec![channel.video_id(1), channel.video_id(2)]);

    let asked: Vec<String> = app.ytdlp_detail_requests(&channel).concat();
    assert!(!asked.contains(&channel.video_id(4)), "a title the filter turns down never reaches yt-dlp");
    assert!(app.ytdlp_calls(&channel).iter().all(|c| !c.contains(&channel.video_id(3)) || !c.contains("--extract-audio")), "no audio for filtered videos");

    // Videos turned down for their length aren't fetched again when the feed changes.
    let channel = channel.video_as(6, 0, "The Standup #3", 55);
    app.publish_channel(&channel);
    app.refresh().await;
    assert!(app.video_ids(pod).await.contains(&channel.video_id(6)));
    assert_eq!(app.ytdlp_detail_requests(&channel).last().unwrap(), &vec![channel.video_id(6)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_subscriber_has_its_own_filter() {
    let app = TestApp::new().await;
    let picky = app.user("picky").await;
    let all = app.user("all").await;
    let channel = app.youtube_channel("pershared").video(1, 3);
    app.publish_channel(&channel);
    let picky_pod = app.subscribe_channel(&picky, &channel, 30).await;
    let all_pod = app.subscribe_channel(&all, &channel, 30).await;
    set_filter(&app, &picky, picky_pod, json!({ "title_contains": "Podcast" })).await;

    let channel = channel.video_as(2, 1, "Weekly Podcast", 70).video_as(3, 0, "Vlog", 8);
    app.publish_channel(&channel);
    app.refresh().await;
    assert_eq!(app.video_ids(picky_pod).await, vec![channel.video_id(1), channel.video_id(2)]);
    assert_eq!(app.video_ids(all_pod).await.len(), 3);
    assert_eq!(app.ytdlp_detail_requests(&channel).last().unwrap().len(), 2, "one run for both subscribers");
}

#[tokio::test(flavor = "multi_thread")]
async fn loosening_a_filter_takes_the_listed_videos_it_turned_down() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("loosen").video(1, 3);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    set_filter(&app, &user, pod, json!({ "title_contains": "standup" })).await;

    let channel = channel.video_as(2, 1, "Something else", 30);
    app.publish_channel(&channel);
    app.refresh().await;
    assert_eq!(app.video_ids(pod).await.len(), 1);

    // The feed hasn't changed since, but the new filter is applied to it.
    set_filter(&app, &user, pod, json!({ "title_contains": "" })).await;
    app.refresh().await;
    assert_eq!(app.video_ids(pod).await, vec![channel.video_id(1), channel.video_id(2)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn video_filter_endpoints() {
    let app = TestApp::new().await;
    let user = app.user("owner").await;
    let other = app.user("other").await;
    let channel = app.youtube_channel("api").video(1, 1);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;

    let get = |who: &TestUser, user_id: i32| app.get(&format!("/api/data/youtube_video_filter?podcast_id={pod}&user_id={user_id}")).key(who).send();
    let resp = get(&user, user.id).await;
    resp.assert_ok();
    assert_eq!(resp.json(), json!({ "min_minutes": null, "max_minutes": null, "title_contains": null, "exclude_shorts": false }));

    let stored = set_filter(&app, &user, pod, json!({ "min_minutes": 0, "max_minutes": 120, "title_contains": "  The Standup " })).await;
    assert_eq!(stored, json!({ "min_minutes": null, "max_minutes": 120, "title_contains": "The Standup", "exclude_shorts": false }));
    assert_eq!(get(&user, user.id).await.json(), stored);

    let bad = |body: Value| {
        let mut body = body;
        body["podcast_id"] = json!(pod);
        body["user_id"] = json!(user.id);
        app.post("/api/data/update_youtube_video_filter").key(&user).json(&body).send()
    };
    bad(json!({ "min_minutes": 60, "max_minutes": 30 })).await.assert_status(400);
    bad(json!({ "min_minutes": -5 })).await.assert_status(400);

    get(&other, user.id).await.assert_status(403);
    get(&other, other.id).await.assert_status(404);
    app.post("/api/data/update_youtube_video_filter")
        .key(&other)
        .json(&json!({ "podcast_id": pod, "user_id": other.id, "max_minutes": 1 }))
        .send()
        .await
        .assert_status(404);
    assert_eq!(get(&user, user.id).await.json(), stored, "someone else can't change it");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zero_cutoff_keeps_every_listed_video() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("nolimit").video(1, 400).video(2, 1);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 0).await;
    assert_eq!(app.video_ids(pod).await.len(), 2);
    app.refresh().await;
    assert_eq!(app.video_ids(pod).await.len(), 2, "nothing is removed as old");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_members_only_newest_video_does_not_block_subscribing() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("membersfirst").video(1, 2).video(2, 1);
    app.publish_channel(&channel);
    app.hide_video(&channel.video_id(2));

    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let column = |c: &str| format!(r#"SELECT {c} FROM "Podcasts" WHERE PodcastID = {pod}"#);
    assert_eq!(text(&app, &column("PodcastName")).await.as_deref(), Some("membersfirst Channel"));
    assert_eq!(text(&app, &column("Description")).await.as_deref(), Some("About membersfirst Channel"));
    assert_eq!(text(&app, &column("ArtworkURL")).await, Some(format!("https://yt3.example/{}/avatar", channel.id)));
    assert_eq!(app.video_ids(pod).await, vec![channel.video_id(1)]);
}

/// A channel whose id has the real 24-character shape.
fn real_shaped(app: &TestApp, name: &str) -> Channel {
    let mut channel = app.youtube_channel(name).video(1, 1);
    channel.id = format!("{:x<24}", channel.id).chars().take(24).collect();
    channel
}

async fn add_custom(app: &TestApp, user: &TestUser, url: &str) -> Value {
    app.post("/api/data/add_custom_podcast")
        .key(user)
        .json(&json!({ "feed_url": url, "user_id": user.id }))
        .send()
        .await
        .ok_json()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_channel_url_in_custom_feed_subscribes_to_the_channel() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;

    let by_id = real_shaped(&app, "ById");
    app.publish_channel(&by_id);
    let body = add_custom(&app, &user, &format!("https://www.youtube.com/channel/{}/videos", by_id.id)).await;
    assert_eq!(body["data"]["podcastname"], by_id.name, "{body}");

    let handle = format!("h{}", app.tag);
    let by_handle = real_shaped(&app, "ByHandle");
    app.publish_channel(&by_handle);
    app.publish_handle(&by_handle, &handle);
    let body = add_custom(&app, &user, &format!("https://youtube.com/@{handle}?si=share")).await;
    assert_eq!(body["data"]["podcastname"], by_handle.name, "{body}");
    let pod = body["data"]["podcastid"].as_i64().unwrap() as i32;
    eventually("the channel's video imported", || async { (app.video_ids(pod).await.len() == 1).then_some(()) }).await;

    // Adding it again is the same subscription.
    let again = add_custom(&app, &user, &format!("@{handle}")).await;
    assert_eq!(again["data"]["podcastid"], pod, "{again}");
}

#[tokio::test(flavor = "multi_thread")]
async fn downloading_a_video_lists_it_and_deleting_it_keeps_the_shared_audio() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("dl").video(1, 1);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let yt_id = channel.video_id(1);
    let video = int(&app, &format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE PodcastID = {pod} AND YouTubeVideoID = '{yt_id}'"#))
        .await
        .unwrap();
    // The refresh keeps every video's audio on disk for streaming; stand in for that copy.
    let dir = crate::harness::files::data_dir().join("downloads").join("youtube");
    std::fs::create_dir_all(&dir).unwrap();
    let audio = dir.join(format!("{yt_id}.mp3"));
    std::fs::write(&audio, crate::harness::files::mp3_bytes()).unwrap();

    let rows = format!(r#"SELECT COUNT(*) FROM "DownloadedVideos" WHERE UserID = {} AND VideoID = {video}"#, user.id);
    let counted = format!(r#"SELECT EpisodesDownloaded FROM "UserStats" WHERE UserID = {}"#, user.id);
    app.post("/api/data/download_podcast")
        .key(&user)
        .json(&json!({ "episode_id": video, "user_id": user.id, "is_youtube": true }))
        .send()
        .await
        .assert_ok();
    eventually("the download is recorded", || async { (int(&app, &rows).await == Some(1)).then_some(()) }).await;
    assert_eq!(int(&app, &counted).await, Some(1));

    app.post("/api/data/delete_episode")
        .key(&user)
        .json(&json!({ "episode_id": video, "user_id": user.id, "is_youtube": true }))
        .send()
        .await
        .assert_ok();
    assert_eq!(int(&app, &rows).await, Some(0));
    assert_eq!(int(&app, &counted).await, Some(0));
    assert!(audio.exists(), "the audio other subscribers stream from stays");
}

#[tokio::test(flavor = "multi_thread")]
async fn excluded_shorts_are_neither_added_nor_fetched() {
    let app = TestApp::new().await;
    let picky = app.user("picky").await;
    let all = app.user("all").await;
    let channel = app.youtube_channel("noshorts").video(1, 5);
    app.publish_channel(&channel);
    let picky_pod = app.subscribe_channel(&picky, &channel, 30).await;
    set_filter(&app, &picky, picky_pod, json!({ "exclude_shorts": true })).await;

    let channel = channel.short(2, 2).video(3, 1);
    app.publish_channel(&channel);
    app.refresh().await;
    assert_eq!(app.video_ids(picky_pod).await, vec![channel.video_id(1), channel.video_id(3)]);
    assert!(app.ytdlp_calls(&channel).iter().all(|c| !c.contains(&channel.video_id(2))), "yt-dlp is never run for the Short");

    let all_pod = app.subscribe_channel(&all, &channel, 30).await;
    assert_eq!(app.video_ids(all_pod).await.len(), 3, "someone else still gets it");
    assert_eq!(app.video_ids(picky_pod).await.len(), 2);

    // Turned off again, the Short the feed still lists is added.
    set_filter(&app, &picky, picky_pod, json!({ "exclude_shorts": false })).await;
    app.refresh().await;
    assert_eq!(app.video_ids(picky_pod).await.len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn excluding_shorts_removes_only_untouched_ones() {
    let app = TestApp::new().await;
    let user = app.user("tidy").await;
    let channel = app.youtube_channel("tidy").video(1, 9);
    let channel = (2..=7).fold(channel, |c, n| c.short(n, 9 - i64::from(n))).short(8, 1);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    assert_eq!(app.video_ids(pod).await.len(), 8);

    let id_of = |n: u32| {
        let sql = format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE PodcastID = {pod} AND YouTubeVideoID = '{}'"#, channel.video_id(n));
        let app = &app;
        async move { int(app, &sql).await.unwrap() }
    };
    let u = user.id;
    exec(&app, &format!(r#"INSERT INTO "SavedVideos" (UserID, VideoID) VALUES ({u}, {})"#, id_of(2).await)).await;
    exec(&app, &format!(r#"INSERT INTO "EpisodeQueue" (UserID, EpisodeID, QueuePosition, is_youtube) VALUES ({u}, {}, 1, TRUE)"#, id_of(3).await)).await;
    exec(&app, &format!(r#"INSERT INTO "DownloadedVideos" (UserID, VideoID, DownloadedSize, DownloadedLocation) VALUES ({u}, {}, 1, '/tmp/x.mp3')"#, id_of(4).await)).await;
    exec(&app, &format!(r#"UPDATE "YouTubeVideos" SET ListenPosition = 5 WHERE VideoID = {}"#, id_of(5).await)).await;
    let note = json!({ "episode_id": id_of(8).await, "is_youtube": true, "text": "a note" });
    app.post("/api/data/notes").key(&user).json(&note).send().await.assert_ok();
    // Stored before Shorts were marked: the next refresh finds out from the feed.
    exec(&app, &format!(r#"UPDATE "YouTubeVideos" SET IsShort = FALSE WHERE VideoID = {}"#, id_of(6).await)).await;

    let stored = set_filter(&app, &user, pod, json!({ "exclude_shorts": true })).await;
    assert_eq!(stored["exclude_shorts"], true);
    let ids = |ns: &[u32]| ns.iter().map(|n| channel.video_id(*n)).collect::<Vec<_>>();
    assert_eq!(app.video_ids(pod).await, ids(&[1, 2, 3, 4, 5, 6, 8]), "the untouched Short goes at once");
    let count = int(&app, &format!(r#"SELECT EpisodeCount FROM "Podcasts" WHERE PodcastID = {pod}"#)).await;
    assert_eq!(count, Some(7));

    app.refresh().await;
    assert_eq!(app.video_ids(pod).await, ids(&[1, 2, 3, 4, 5, 8]), "saved, queued, downloaded, started and noted ones stay");
}

#[tokio::test(flavor = "multi_thread")]
async fn older_apps_leave_the_shorts_choice_alone() {
    let app = TestApp::new().await;
    let user = app.user("owner").await;
    let channel = app.youtube_channel("oldapp").video(1, 1);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    set_filter(&app, &user, pod, json!({ "exclude_shorts": true })).await;
    let stored = set_filter(&app, &user, pod, json!({ "max_minutes": 90 })).await;
    assert_eq!(stored, json!({ "min_minutes": null, "max_minutes": 90, "title_contains": null, "exclude_shorts": true }));
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_channel_keeps_audio_and_episodes_others_use() {
    let app = TestApp::new().await;
    let (leaver, stayer) = (app.user("leaver").await, app.user("stayer").await);
    let channel = app.youtube_channel("shared-audio").video(1, 2);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&leaver, &channel, 30).await;
    app.subscribe_channel(&stayer, &channel, 30).await;
    let audio = crate::harness::files::data_dir().join("downloads/youtube").join(format!("{}.mp3", channel.video_id(1)));
    std::fs::create_dir_all(audio.parent().unwrap()).unwrap();
    std::fs::write(&audio, b"audio").unwrap();

    // Episodes are numbered separately: one with a video's number has nothing to do with it.
    let show = app.subscribe(&stayer, &app.feed("show.xml", &Feed::with_episodes("Show", 1)), 1).await;
    let episode = app.episode_id(&stayer, show, "Episode 1").await;
    let taken = int(&app, &format!(r#"SELECT COUNT(*) FROM "YouTubeVideos" WHERE PodcastID = {pod} AND VideoID = {episode}"#)).await;
    if taken == Some(0) {
        exec(&app, &format!(r#"UPDATE "YouTubeVideos" SET VideoID = 100000 WHERE VideoID = {episode}"#)).await;
        exec(&app, &format!(r#"UPDATE "YouTubeVideos" SET VideoID = {episode} WHERE PodcastID = {pod}"#)).await;
    }
    exec(&app, &format!(r#"INSERT INTO "DownloadedEpisodes" (UserID, EpisodeID, DownloadedSize, DownloadedLocation) VALUES ({}, {episode}, 1, '/tmp/x.mp3')"#, stayer.id)).await;

    app.db().remove_youtube_channel_by_id(pod, leaver.id).await.unwrap();
    assert!(audio.exists(), "the other subscriber still plays it");
    assert_eq!(int(&app, r#"SELECT COUNT(*) FROM "DownloadedEpisodes""#).await, Some(1), "an episode's download isn't a video's");

    let theirs = int(&app, &format!(r#"SELECT PodcastID FROM "Podcasts" WHERE UserID = {} AND FeedURL LIKE '%youtube%'"#, stayer.id)).await.unwrap() as i32;
    app.db().remove_youtube_channel_by_id(theirs, stayer.id).await.unwrap();
    assert!(!audio.exists(), "gone with the last subscriber");
}

async fn waiting(app: &TestApp) -> i64 {
    int(app, r#"SELECT COUNT(*) FROM "YouTubeWaitingVideos""#).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_stream_is_added_once_its_recording_is_up() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let other = app.user("other").await;
    let channel = app.youtube_channel("live").video(1, 3).video(2, 0);
    app.publish_channel(&channel);
    app.patch_video(&channel, 2, json!({ "live_status": "is_live", "is_live": true, "duration": null }));

    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let other_pod = app.subscribe_channel(&other, &channel, 30).await;
    assert_eq!(app.video_ids(pod).await, vec![channel.video_id(1)], "a running stream isn't an episode");
    assert!(app.ytdlp_calls(&channel).iter().all(|c| !(c.contains("--extract-audio") && c.contains(&channel.video_id(2)))), "nor is it recorded");
    assert_eq!(waiting(&app).await, 1);

    // It ends; the channel's feed says nothing new, and the recording takes a moment.
    app.patch_video(&channel, 2, json!({ "live_status": "post_live", "duration": 100 }));
    app.refresh().await;
    app.fail_video(&channel.video_id(2), "This live event has ended.");
    app.refresh().await;
    assert_eq!(app.video_ids(pod).await.len(), 1);

    let aired = chrono::Utc::now() - chrono::Duration::hours(5);
    app.patch_video(&channel, 2, json!({ "live_status": "was_live", "duration": 7200, "release_timestamp": aired.timestamp() }));
    app.refresh().await;
    for pod in [pod, other_pod] {
        assert_eq!(app.video_ids(pod).await, vec![channel.video_id(1), channel.video_id(2)]);
        let row = |column: &str| format!(r#"SELECT {column} FROM "YouTubeVideos" WHERE PodcastID = {pod} AND YouTubeVideoID = '{}'"#, channel.video_id(2));
        assert_eq!(int(&app, &row("Duration")).await, Some(7200));
        let expected = aired.format("%Y-%m-%d %H:%M:%S");
        assert_eq!(int(&app, &format!("{} AND PublishedAt = '{expected}'", row("COUNT(*)"))).await, Some(1), "dated when it aired");
    }
    assert_eq!(waiting(&app).await, 0);

    // Later refreshes don't add it again or ask about it.
    let asked = app.ytdlp_detail_requests(&channel).len();
    app.refresh().await;
    let channel = channel.video(3, 0);
    app.fixtures().serve(&format!("youtube/{}.xml", channel.id), Fixture::new("application/atom+xml", channel.to_atom()));
    app.refresh().await;
    let rows = format!(r#"SELECT COUNT(*) FROM "YouTubeVideos" WHERE PodcastID = {pod} AND YouTubeVideoID = '{}'"#, channel.video_id(2));
    assert_eq!(int(&app, &rows).await, Some(1));
    assert!(app.ytdlp_detail_requests(&channel)[asked..].iter().all(|r| !r.contains(&channel.video_id(2))));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_premiere_is_not_lost_when_the_channel_list_moves_on() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    // Its page was made 20 days ago; by the time it airs that is before the cutoff.
    let mut channel = app.youtube_channel("premiere").video(1, 3).video(2, 20);
    app.publish_channel(&channel);
    app.fail_video(&channel.video_id(2), "Premieres in 20 days");
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    assert_eq!(app.video_ids(pod).await, vec![channel.video_id(1)]);
    assert_eq!(waiting(&app).await, 1);

    // Newer uploads push it out of the feed; one failed look doesn't drop it.
    let premiere = channel.clone();
    channel.videos.retain(|v| v.id != premiere.video_id(2));
    app.publish_channel(&channel);
    app.fail_video(&premiere.video_id(2), "Something went wrong");
    app.refresh().await;
    assert_eq!(waiting(&app).await, 1);

    let aired = chrono::Utc::now() - chrono::Duration::hours(1);
    app.patch_video(&premiere, 2, json!({
        "live_status": "not_live", "duration": 300,
        "timestamp": (aired - chrono::Duration::days(40)).timestamp(), "release_timestamp": aired.timestamp(),
    }));
    app.refresh().await;
    assert_eq!(app.video_ids(pod).await, vec![channel.video_id(1), premiere.video_id(2)]);
    assert_eq!(waiting(&app).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_without_a_recording_is_given_up() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("gone").video(1, 3).video(2, 0);
    app.publish_channel(&channel);
    app.patch_video(&channel, 2, json!({ "live_status": "is_live", "duration": null }));
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    app.fail_video(&channel.video_id(2), "This live stream recording is not available.");
    app.refresh().await;
    assert_eq!(waiting(&app).await, 1);
    exec(&app, r#"UPDATE "YouTubeWaitingVideos" SET LastLiveAt = LastLiveAt - 604900"#).await;
    app.refresh().await;
    assert_eq!(waiting(&app).await, 0);
    assert_eq!(app.video_ids(pod).await, vec![channel.video_id(1)]);
    assert_eq!(failures(&app, pod).await, Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_short_that_had_to_wait_still_meets_the_shorts_filter() {
    let app = TestApp::new().await;
    let (picky, all) = (app.user("picky").await, app.user("all").await);
    let channel = app.youtube_channel("premiered-short").video(1, 3).video(2, 0);
    app.publish_channel(&channel);
    app.fail_video(&channel.video_id(2), "Premieres in 5 hours");
    let picky_pod = app.subscribe_channel(&picky, &channel, 30).await;
    let all_pod = app.subscribe_channel(&all, &channel, 30).await;
    set_filter(&app, &picky, picky_pod, json!({ "exclude_shorts": true })).await;
    assert_eq!(waiting(&app).await, 1);

    // Only its page says that it's a Short.
    app.patch_video(&channel, 2, json!({ "live_status": "was_live", "duration": 40, "media_type": "short" }));
    app.refresh().await;
    assert_eq!(app.video_ids(all_pod).await, vec![channel.video_id(1), channel.video_id(2)]);
    assert_eq!(app.video_ids(picky_pod).await, vec![channel.video_id(1)]);
    assert_eq!(waiting(&app).await, 0, "nobody waits for it any more");
}
