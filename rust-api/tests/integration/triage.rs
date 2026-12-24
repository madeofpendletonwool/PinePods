//! Keeping unwanted episodes out of the way: hidden episodes, podcasts left out of the feed, and
//! marking a back catalogue as completed.

use crate::harness::*;

fn ids(list: &Value) -> Vec<i32> {
    let list = list.as_array().unwrap_or_else(|| panic!("not a list: {list}"));
    list.iter().map(|e| e["episodeid"].as_i64().unwrap() as i32).collect()
}

fn sorted(mut v: Vec<i32>) -> Vec<i32> {
    v.sort_unstable();
    v
}

/// A user subscribed to a four-episode show: the podcast id and the episode ids in order.
async fn setup(app: &TestApp, name: &str) -> (TestUser, i32, Vec<i32>) {
    let user = app.user(name).await;
    let url = app.feed(&format!("{name}.xml"), &Feed::with_episodes("Triage Show", 4));
    let pod = app.subscribe(&user, &url, 4).await;
    let mut eps = Vec::new();
    for n in 1..=4 {
        eps.push(app.episode_id(&user, pod, &format!("Episode {n}")).await);
    }
    (user, pod, sorted(eps))
}

async fn mark(app: &TestApp, u: &TestUser, action: &str, eps: &[i32], youtube: bool) -> i64 {
    let refs: Vec<Value> = eps.iter().map(|id| json!({ "episode_id": id, "is_youtube": youtube })).collect();
    let body = app.post(&format!("/api/data/episodes/{action}")).key(u).json(&json!({ "episodes": refs })).send().await.ok_json();
    body["changed"].as_i64().unwrap()
}

async fn feed(app: &TestApp, u: &TestUser) -> Vec<i32> {
    let body = app.get(&format!("/api/data/return_episodes/{}", u.id)).key(u).send().await.ok_json();
    sorted(ids(&body["episodes"]))
}

async fn home(app: &TestApp, u: &TestUser) -> Value {
    app.get("/api/data/home_overview").key(u).query("user_id", u.id).send().await.ok_json()
}

async fn inbox(app: &TestApp, u: &TestUser) -> Vec<i32> {
    sorted(ids(&app.get("/api/data/inbox").key(u).send().await.ok_json()["episodes"]))
}

async fn podcast_page(app: &TestApp, u: &TestUser, pod: i32, filter: &str) -> Value {
    app.get("/api/data/podcast_episodes").key(u).query("user_id", u.id).query("podcast_id", pod).query("filter", filter).send().await.ok_json()
}

/// The episodes of a podcast page, checked against its total.
async fn page_ids(app: &TestApp, u: &TestUser, pod: i32, filter: &str) -> Vec<i32> {
    let body = podcast_page(app, u, pod, filter).await;
    let list = body["episodes"].as_array().unwrap();
    assert_eq!(body["total"], list.len(), "{filter}: {body}");
    sorted(list.iter().map(|e| e["Episodeid"].as_i64().or(e["episodeid"].as_i64()).unwrap() as i32).collect())
}

async fn unplayed(app: &TestApp, u: &TestUser, pod: i32) -> i64 {
    let pods = app.podcasts(u).await;
    pods.iter().find(|p| p["podcastid"] == pod).unwrap()["unplayed_count"].as_i64().unwrap()
}

async fn new_playlist(app: &TestApp, u: &TestUser, extra: Value) -> i32 {
    let mut body = json!({
        "user_id": u.id, "name": format!("List {extra}"), "include_unplayed": true, "include_partially_played": true,
        "include_played": false, "sort_order": "date_asc", "group_by_podcast": false, "icon_name": "ph-playlist",
    });
    body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    let created = app.post("/api/data/create_playlist").key(u).json(&body).send().await.ok_json();
    created["playlist_id"].as_i64().unwrap() as i32
}

async fn playlists(app: &TestApp, u: &TestUser) -> Vec<Value> {
    let all = app.get("/api/data/get_playlists").key(u).query("user_id", u.id).send().await.ok_json();
    all["playlists"].as_array().unwrap().clone()
}

/// A playlist's episodes, checked against the count shown for it.
async fn playlist(app: &TestApp, u: &TestUser, id: i32) -> Vec<i32> {
    let body = app.get("/api/data/get_playlist_episodes").key(u).query("user_id", u.id).query("playlist_id", id).send().await.ok_json();
    let eps = sorted(ids(&body["episodes"]));
    let listed = playlists(app, u).await.into_iter().find(|p| p["playlist_id"] == id).unwrap();
    assert_eq!(listed["episode_count"], eps.len(), "count of {}", listed["name"]);
    eps
}

async fn system_playlist(app: &TestApp, u: &TestUser, name: &str) -> Vec<i32> {
    let id = playlists(app, u).await.iter().find(|p| p["name"] == name).unwrap_or_else(|| panic!("no {name}"))["playlist_id"].as_i64().unwrap();
    playlist(app, u, id as i32).await
}

async fn rss_titles(app: &TestApp, u: &TestUser, query: &[(&str, String)]) -> usize {
    let key = app.get("/api/data/get_rss_key").key(u).query("user_id", u.id).send().await.ok_json();
    let mut req = app.get(&format!("/api/feed/{}", u.id)).query("api_key", key["rss_key"].as_str().unwrap());
    for (k, v) in query {
        req = req.query(k, v);
    }
    let r = req.send().await;
    r.assert_ok();
    r.text().matches("<item>").count()
}

#[tokio::test(flavor = "multi_thread")]
async fn hidden_episodes_leave_every_list_but_their_own() {
    let app = TestApp::new().await;
    let (user, pod, eps) = setup(&app, "hider").await;
    app.post("/api/data/toggle_rss_feeds").key(&user).send().await.assert_ok();
    let list = new_playlist(&app, &user, json!({ "podcast_ids": [pod] })).await;
    let everything = new_playlist(&app, &user, json!({ "include_played": true })).await;
    assert_eq!(playlist(&app, &user, list).await.len(), 4);
    // One started, one queued.
    app.post("/api/data/progress").key(&user)
        .json(&json!({ "sent_at": 2_000_000_000_000i64, "client": "web", "updates": [{ "episode_id": eps[0], "position": 60.0, "listened": 60.0, "at": 2_000_000_000_000i64 }] }))
        .send().await.assert_ok();
    app.post("/api/data/queue_pod").key(&user).json(&json!({ "episode_id": eps[1], "user_id": user.id, "is_youtube": false })).send().await.assert_ok();

    assert_eq!(mark(&app, &user, "hide", &eps[..2], false).await, 2);
    let left = &eps[2..];
    assert_eq!(feed(&app, &user).await, left);
    assert_eq!(inbox(&app, &user).await, left);
    let overview = home(&app, &user).await;
    assert_eq!(sorted(ids(&overview["recent_episodes"])), left);
    assert!(ids(&overview["in_progress_episodes"]).is_empty(), "{overview}");
    assert_eq!(playlist(&app, &user, list).await, left);
    assert_eq!(playlist(&app, &user, everything).await, left);
    assert_eq!(system_playlist(&app, &user, "Currently Listening").await, [0i32; 0]);
    assert_eq!(unplayed(&app, &user, pod).await, 2);
    assert_eq!(rss_titles(&app, &user, &[]).await, 2);
    assert_eq!(rss_titles(&app, &user, &[("podcast_id", pod.to_string())]).await, 2);
    assert_eq!(rss_titles(&app, &user, &[("source", "playlist".into()), ("id", list.to_string())]).await, 2);
    assert_eq!(int(&app, &format!(r#"SELECT COUNT(*) FROM "EpisodeQueue" WHERE UserID = {}"#, user.id)).await, Some(0), "left the queue");

    // The podcast's page has them under their own filter only.
    assert_eq!(page_ids(&app, &user, pod, "all").await, left);
    assert_eq!(page_ids(&app, &user, pod, "incomplete").await, left);
    assert_eq!(page_ids(&app, &user, pod, "in_progress").await, [0i32; 0]);
    assert_eq!(page_ids(&app, &user, pod, "hidden").await, &eps[..2]);
    let hidden = podcast_page(&app, &user, pod, "hidden").await;
    assert!(hidden["episodes"].as_array().unwrap().iter().all(|e| e["hidden"] == true), "{hidden}");

    // Search still finds them, and says so; its unplayed filter doesn't.
    let search = |filter: &'static str| {
        app.post("/api/data/search_data").key(&user).query("filter", filter).json(&json!({ "user_id": user.id, "search_term": "Episode" }))
    };
    let found = search("all").send().await.ok_json();
    let flagged: Vec<i32> = found["data"].as_array().unwrap().iter().filter(|e| e["hidden"] == true).map(|e| e["episodeid"].as_i64().unwrap() as i32).collect();
    assert_eq!((found["data"].as_array().unwrap().len(), sorted(flagged)), (4, eps[..2].to_vec()));
    assert_eq!(search("unplayed").send().await.ok_json()["data"].as_array().unwrap().len(), 2);

    // Not finished, as far as statistics go.
    let report = app.get("/api/data/listening_report").key(&user).query("user_id", user.id).send().await.ok_json();
    assert_eq!(report["finished"], 0, "{report}");

    // Hiding again changes nothing; unhiding puts them back where they were.
    assert_eq!(mark(&app, &user, "hide", &eps[..2], false).await, 0);
    assert_eq!(mark(&app, &user, "unhide", &eps[..2], false).await, 2);
    assert_eq!(feed(&app, &user).await, eps);
    assert_eq!(unplayed(&app, &user, pod).await, 4);
    assert_eq!(ids(&home(&app, &user).await["in_progress_episodes"]), [eps[0]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn hiding_is_per_user_and_only_for_your_podcasts() {
    let app = TestApp::new().await;
    let alice = app.user("alice").await;
    let bob = app.user("bob").await;
    let url = app.feed("shared.xml", &Feed::with_episodes("Shared", 2));
    let a = app.subscribe(&alice, &url, 2).await;
    app.subscribe(&bob, &url, 2).await;
    let e1 = app.episode_id(&alice, a, "Episode 1").await;
    assert_eq!(mark(&app, &alice, "hide", &[e1], false).await, 1);
    assert_eq!((feed(&app, &alice).await.len(), feed(&app, &bob).await.len()), (1, 2));

    let carol = app.user("carol").await;
    assert_eq!(mark(&app, &carol, "hide", &[e1], false).await, 0, "not her podcast");
    assert_eq!(int(&app, &format!(r#"SELECT COUNT(*) FROM "UserEpisodeState" WHERE UserID = {}"#, carol.id)).await, Some(0));
    for (path, body) in [("complete", json!({})), ("feed", json!({ "feed": false }))] {
        let url = format!("/api/data/podcast/{a}/{path}");
        let r = if path == "feed" { app.put(&url) } else { app.post(&url) };
        assert!(!r.key(&carol).json(&body).send().await.is_success(), "{path} on someone else's podcast");
    }
    app.get(&format!("/api/data/podcast/{a}/feed")).key(&carol).send().await.assert_status(404);
    assert_eq!(feed(&app, &alice).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_podcast_can_be_left_out_of_the_feed() {
    let app = TestApp::new().await;
    let (user, pod, eps) = setup(&app, "quiet").await;
    app.post("/api/data/toggle_rss_feeds").key(&user).send().await.assert_ok();
    let picked = new_playlist(&app, &user, json!({ "podcast_ids": [pod] })).await;
    let every = new_playlist(&app, &user, json!({})).await;
    let path = format!("/api/data/podcast/{pod}/feed");
    assert_eq!(app.get(&path).key(&user).send().await.ok_json()["feed"], true);
    app.put(&path).key(&user).json(&json!({ "feed": false })).send().await.assert_ok();
    assert_eq!(app.get(&path).key(&user).send().await.ok_json()["feed"], false);

    assert!(feed(&app, &user).await.is_empty());
    assert!(ids(&home(&app, &user).await["recent_episodes"]).is_empty());
    assert!(playlist(&app, &user, every).await.is_empty());
    assert_eq!(rss_titles(&app, &user, &[]).await, 0);
    // Still where it was asked for, and in the inbox, which has its own switch.
    assert_eq!(page_ids(&app, &user, pod, "all").await, eps);
    assert_eq!(playlist(&app, &user, picked).await, eps);
    assert_eq!(rss_titles(&app, &user, &[("podcast_id", pod.to_string())]).await, 4);
    assert_eq!(inbox(&app, &user).await, eps);
    assert_eq!(unplayed(&app, &user, pod).await, 4);

    // An episode already started can be picked up again from the usual places.
    app.post("/api/data/progress").key(&user)
        .json(&json!({ "sent_at": 2_000_000_000_000i64, "client": "web", "updates": [{ "episode_id": eps[1], "position": 60.0, "listened": 60.0, "at": 2_000_000_000_000i64 }] }))
        .send().await.assert_ok();
    assert_eq!(ids(&home(&app, &user).await["in_progress_episodes"]), [eps[1]]);
    let body = app.get("/api/data/get_playlist_episodes").key(&user).query("user_id", user.id).query("playlist_id", every).send().await.ok_json();
    assert_eq!(ids(&body["episodes"]), [eps[1]]);

    app.put(&path).key(&user).json(&json!({ "feed": true })).send().await.assert_ok();
    assert_eq!(feed(&app, &user).await, eps);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_completed_back_catalogue_counts_as_finished_but_not_as_listening() {
    let app = TestApp::new().await;
    let user = app.user("late").await;
    let now = chrono::Utc::now();
    let mut show = Feed::new("Long Show");
    for n in 1..=130u32 {
        show = show.episode(Episode::new(n).pub_date(now - chrono::Duration::days(200 - n as i64)));
    }
    let pod = app.subscribe(&user, &app.feed("long.xml", &show), 130).await;
    let hidden = app.episode_id(&user, pod, "Episode 1").await;
    let heard = app.episode_id(&user, pod, "Episode 2").await;
    mark(&app, &user, "hide", &[hidden], false).await;
    app.post("/api/data/mark_episode_completed").key(&user).json(&json!({ "episode_id": heard, "user_id": user.id, "is_youtube": false })).send().await.assert_ok();
    let finished = |period: Option<String>| {
        let (app, user) = (&app, &user);
        async move {
            match period {
                Some(p) => app.get("/api/data/rewind").key(user).query("user_id", user.id).query("period", p).send().await.ok_json()["report"]["finished"].clone(),
                None => app.get("/api/data/listening_report").key(user).query("user_id", user.id).send().await.ok_json()["finished"].clone(),
            }
        }
    };
    let history = format!(r#"SELECT COUNT(*) FROM "UserEpisodeHistory" WHERE UserID = {}"#, user.id);
    let plays = int(&app, &history).await;
    assert_eq!(finished(None).await, 1);

    let complete = |body: Value| app.post(&format!("/api/data/podcast/{pod}/complete")).key(&user).json(&body);
    let cutoff = (now - chrono::Duration::days(100)).format("%Y-%m-%d").to_string();
    // Episode n is 200 - n days old, so 1..=99 were published on an earlier day than the cutoff.
    let preview = complete(json!({ "before": cutoff, "preview": true })).send().await.ok_json();
    assert_eq!(preview["changed"], 97, "not the hidden or the completed one");
    assert_eq!(page_ids(&app, &user, pod, "completed").await.len(), 1, "a preview changes nothing");
    assert_eq!(complete(json!({ "before": cutoff })).send().await.ok_json()["changed"], 97);
    assert_eq!(podcast_page(&app, &user, pod, "completed").await["total"], 98);
    assert_eq!(unplayed(&app, &user, pod).await, 31);
    assert_eq!(complete(json!({ "before": cutoff })).send().await.ok_json()["changed"], 0);

    assert_eq!(complete(json!({})).send().await.ok_json()["changed"], 31, "and the rest");
    assert_eq!(unplayed(&app, &user, pod).await, 0);
    complete(json!({ "before": "yesterday" })).send().await.assert_status(422);

    assert_eq!(finished(None).await, 129, "all but the hidden one");
    assert_eq!(finished(Some(now.format("%Y").to_string())).await, 129);
    assert_eq!(finished(Some(now.format("%Y-%m").to_string())).await, 129);
    assert_eq!(int(&app, &history).await, plays, "no plays recorded");
}

#[tokio::test(flavor = "multi_thread")]
async fn bulk_completed_episodes_leave_playlists_and_add_no_listening_time() {
    let app = TestApp::new().await;
    let (user, pod, eps) = setup(&app, "bulk").await;
    let list = new_playlist(&app, &user, json!({ "podcast_ids": [pod] })).await;
    app.post("/api/data/progress").key(&user)
        .json(&json!({ "sent_at": 2_000_000_000_000i64, "client": "web", "updates": [{ "episode_id": eps[0], "position": 60.0, "listened": 60.0, "at": 2_000_000_000_000i64 }] }))
        .send().await.assert_ok();
    app.post("/api/data/bulk_mark_episodes_completed").key(&user)
        .json(&json!({ "episode_ids": &eps[..3], "user_id": user.id, "is_youtube": false })).send().await.assert_ok();
    assert_eq!(playlist(&app, &user, list).await, &eps[3..], "a started episode marked completed is done");
    let report = app.get("/api/data/listening_report").key(&user).query("user_id", user.id).send().await.ok_json();
    let week = home(&app, &user).await["weekly_stats"].clone();
    assert_eq!((week["episodes_completed"].clone(), week["seconds_listened"].clone()), (json!(1), json!(60)), "of the ones played");
    // One that was completed already keeps its date.
    let date = format!(r#"UPDATE "UserEpisodeState" SET CompletedAt = '2020-01-02 03:04:05' WHERE UserID = {} AND EpisodeID = {}"#, user.id, eps[0]);
    exec(&app, &date).await;
    app.post("/api/data/bulk_mark_episodes_completed").key(&user)
        .json(&json!({ "episode_ids": eps, "user_id": user.id, "is_youtube": false })).send().await.assert_ok();
    let old = format!(r#"SELECT COUNT(*) FROM "UserEpisodeState" WHERE UserID = {} AND CompletedAt < '2021-01-01'"#, user.id);
    assert_eq!(int(&app, &old).await, Some(1));
    assert_eq!((report["finished"].clone(), report["seconds"].clone()), (json!(3), json!(60)));
    let all_time = app.get("/api/data/get_extended_stats").key(&user).query("user_id", user.id).send().await.ok_json();
    assert_eq!(all_time["episodes_completed"], json!(eps.len()), "all time agrees with the months: {all_time}");
    assert_eq!(all_time["completion_rate"], json!(0), "of the episodes started, by how much was heard");
}

#[tokio::test(flavor = "multi_thread")]
async fn videos_can_be_hidden_and_completed_too() {
    let app = TestApp::new().await;
    let user = app.user("viewer").await;
    let channel = app.youtube_channel("triage").video(1, 1).video(2, 2).video(3, 3);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let video = |n: u32| {
        let (app, id) = (&app, channel.video_id(n));
        async move { int(app, &format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE YouTubeVideoID = '{id}' AND PodcastID = {pod}"#)).await.unwrap() as i32 }
    };
    let (v1, v2, v3) = (video(1).await, video(2).await, video(3).await);
    assert_eq!(mark(&app, &user, "hide", &[v1], true).await, 1);
    assert_eq!(feed(&app, &user).await, sorted(vec![v2, v3]));
    assert_eq!(inbox(&app, &user).await, sorted(vec![v2, v3]));
    assert_eq!(unplayed(&app, &user, pod).await, 2);
    assert_eq!(page_ids(&app, &user, pod, "hidden").await, [v1]);
    assert_eq!(page_ids(&app, &user, pod, "all").await, sorted(vec![v2, v3]));

    let done = app.post(&format!("/api/data/podcast/{pod}/complete")).key(&user).json(&json!({})).send().await.ok_json();
    assert_eq!(done["changed"], 2);
    assert_eq!(int(&app, &format!(r#"SELECT COUNT(*) FROM "UserVideoHistory" WHERE UserID = {}"#, user.id)).await, Some(0));
    app.put(&format!("/api/data/podcast/{pod}/feed")).key(&user).json(&json!({ "feed": false })).send().await.assert_ok();
    assert!(feed(&app, &user).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_upgrade_can_run_again() {
    let app = TestApp::new().await;
    let (user, pod, eps) = setup(&app, "upgraded").await;
    mark(&app, &user, "hide", &eps[..1], false).await;
    app.put(&format!("/api/data/podcast/{pod}/feed")).key(&user).json(&json!({ "feed": false })).send().await.assert_ok();
    rerun_migrations(&app, &["137", "138"]).await;
    assert_eq!(page_ids(&app, &user, pod, "hidden").await, &eps[..1]);
    assert!(feed(&app, &user).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preview_counts_the_downloads_that_go_with_it() {
    let app = TestApp::new().await;
    let user = app.user("tidy").await;
    let now = chrono::Utc::now();
    let mut show = Feed::new("Downloaded Show");
    for n in 1..=7u32 {
        show = show.episode(Episode::new(n).pub_date(now - chrono::Duration::days(80 - 10 * n as i64)));
    }
    let pod = app.subscribe(&user, &app.feed("tidy.xml", &show), 7).await;
    let mut eps = Vec::new();
    for n in 1..=7 {
        eps.push(app.episode_id(&user, pod, &format!("Episode {n}")).await);
    }
    // Episode 7 isn't downloaded, and episode 6 has a date the cleanup leaves alone.
    let tomorrow = (now + chrono::Duration::days(1)).format("%Y-%m-%d %H:%M:%S").to_string();
    for (i, episode) in eps[..6].iter().enumerate() {
        let date = if i == 5 { tomorrow.as_str() } else { "2026-01-01 10:00:00" };
        exec(&app, &format!(
            r#"INSERT INTO "DownloadedEpisodes" (UserID, EpisodeID, DownloadedDate, DownloadedSize, DownloadedLocation)
               VALUES ({}, {episode}, '{date}', 5, '/nonexistent/{episode}.mp3')"#,
            user.id
        ))
        .await;
    }
    mark(&app, &user, "hide", &eps[..1], false).await;
    app.post("/api/data/mark_episode_completed").key(&user)
        .json(&json!({ "episode_id": eps[1], "user_id": user.id, "is_youtube": false })).send().await.assert_ok();

    let complete = |body: Value| {
        let request = app.post(&format!("/api/data/podcast/{pod}/complete")).key(&user).json(&body);
        async move { request.send().await.ok_json() }
    };
    let setting = |on: bool| {
        let sql = format!(r#"UPDATE "Users" SET AutoDeleteOnComplete = {on} WHERE UserID = {}"#, user.id);
        let app = &app;
        async move { exec(app, &sql).await }
    };
    let own = |value: &str| {
        let sql = format!(r#"UPDATE "Podcasts" SET AutoDeleteOnComplete = {value} WHERE PodcastID = {pod}"#);
        let app = &app;
        async move { exec(app, &sql).await }
    };
    let preview = json!({ "preview": true });
    assert_eq!(complete(preview.clone()).await, json!({ "changed": 5, "downloads_deleted": 0 }), "off by default");
    setting(true).await;
    assert_eq!(complete(preview.clone()).await["downloads_deleted"], 3, "not the hidden or the completed one");
    own("FALSE").await;
    assert_eq!(complete(preview.clone()).await["downloads_deleted"], 0, "the podcast's own setting wins");
    setting(false).await;
    own("TRUE").await;
    assert_eq!(complete(preview.clone()).await["downloads_deleted"], 3);
    // Episode 3 is 50 days old, episode 4 is 40.
    let cutoff = (now - chrono::Duration::days(45)).format("%Y-%m-%d").to_string();
    assert_eq!(complete(json!({ "preview": true, "before": cutoff })).await, json!({ "changed": 1, "downloads_deleted": 1 }));
    let feed_url = text(&app, &format!(r#"SELECT FeedURL FROM "Podcasts" WHERE PodcastID = {pod}"#)).await.unwrap();
    exec(&app, &format!(r#"UPDATE "Podcasts" SET FeedURL = 'local://tidy/1' WHERE PodcastID = {pod}"#)).await;
    assert_eq!(complete(preview.clone()).await["downloads_deleted"], 0, "local files are never deleted");
    exec(&app, &format!(r#"UPDATE "Podcasts" SET FeedURL = '{feed_url}' WHERE PodcastID = {pod}"#)).await;

    // The cleanup removes exactly what the preview said. Episode 2 was finished before and isn't due yet.
    assert_eq!(complete(json!({})).await, json!({ "changed": 5 }), "only a preview says so");
    let two_hours_ago = (now - chrono::Duration::hours(2)).format("%Y-%m-%d %H:%M:%S").to_string();
    exec(&app, &format!(r#"UPDATE "UserEpisodeState" SET CompletedAt = '{two_hours_ago}' WHERE UserID = {} AND EpisodeID <> {}"#, user.id, eps[1])).await;
    app.db().auto_delete_finished_downloads().await.unwrap();
    let mut left = Vec::new();
    for (i, episode) in eps.iter().enumerate() {
        if int(&app, &format!(r#"SELECT COUNT(*) FROM "DownloadedEpisodes" WHERE EpisodeID = {episode}"#)).await == Some(1) {
            left.push(i + 1);
        }
    }
    assert_eq!(left, [1, 2, 6]);
}
