//! The inbox (recent episodes the user hasn't dealt with) and episode labels, including labels
//! as a smart playlist filter. Episodes added by hand are the last part.

use crate::harness::*;

fn ids(list: &Value) -> Vec<i32> {
    list.as_array()
        .unwrap_or_else(|| panic!("not a list: {list}"))
        .iter()
        .map(|e| e["episodeid"].as_i64().unwrap() as i32)
        .collect()
}

async fn inbox(app: &TestApp, u: &TestUser, query: &[(&str, &str)]) -> Value {
    let mut req = app.get("/api/data/inbox").key(u);
    for (k, v) in query {
        req = req.query(k, v);
    }
    req.send().await.ok_json()
}

async fn inbox_ids(app: &TestApp, u: &TestUser) -> Vec<i32> {
    ids(&inbox(app, u, &[]).await["episodes"])
}

async fn count(app: &TestApp, u: &TestUser) -> i64 {
    app.get("/api/data/inbox/count").key(u).send().await.ok_json()["count"].as_i64().unwrap()
}

fn refs(eps: &[i32]) -> Value {
    json!({ "episodes": eps.iter().map(|id| json!({ "episode_id": id, "is_youtube": false })).collect::<Vec<_>>() })
}

/// A user subscribed to a four-episode show: the podcast id and episode ids 1..=4.
async fn setup(app: &TestApp, name: &str) -> (TestUser, i32, Vec<i32>) {
    let user = app.user(name).await;
    let url = app.feed(&format!("{name}.xml"), &Feed::with_episodes("Inbox Show", 4));
    let pod = app.subscribe(&user, &url, 4).await;
    let mut eps = Vec::new();
    for n in 1..=4 {
        eps.push(app.episode_id(&user, pod, &format!("Episode {n}")).await);
    }
    (user, pod, eps)
}

#[tokio::test(flavor = "multi_thread")]
async fn new_episodes_start_in_the_inbox_newest_first() {
    let app = TestApp::new().await;
    let (user, _, eps) = setup(&app, "fresh").await;
    let body = inbox(&app, &user, &[]).await;
    assert_eq!(ids(&body["episodes"]), [eps[3], eps[2], eps[1], eps[0]]);
    assert_eq!(body["total"], 4);
    assert_eq!(count(&app, &user).await, 4);
    let oldest = inbox(&app, &user, &[("sort", "oldest"), ("limit", "2"), ("offset", "1")]).await;
    assert_eq!(ids(&oldest["episodes"]), [eps[1], eps[2]]);
    assert_eq!(oldest["total"], 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn acting_on_an_episode_anywhere_takes_it_out() {
    let app = TestApp::new().await;
    let (user, _, eps) = setup(&app, "actor").await;
    let body = |id: i32| json!({ "episode_id": id, "user_id": user.id, "is_youtube": false });

    app.post("/api/data/queue_pod").key(&user).json(&body(eps[0])).send().await.assert_ok();
    app.post("/api/data/save_episode").key(&user).json(&body(eps[1])).send().await.assert_ok();
    app.post("/api/data/mark_episode_completed").key(&user).json(&body(eps[2])).send().await.assert_ok();
    assert_eq!(inbox_ids(&app, &user).await, [eps[3]]);

    // Listening counts too.
    app.post("/api/data/record_listen_duration")
        .key(&user)
        .json(&json!({ "episode_id": eps[3], "user_id": user.id, "listen_duration": 30.0 }))
        .send()
        .await
        .assert_ok();
    assert!(inbox_ids(&app, &user).await.is_empty());

    // Taking it back out of the queue returns it: nothing else has been done with it.
    app.post("/api/data/remove_queued_pod").key(&user).json(&body(eps[0])).send().await.assert_ok();
    assert_eq!(inbox_ids(&app, &user).await, [eps[0]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn dismissing_restoring_and_clearing() {
    let app = TestApp::new().await;
    let (user, pod, eps) = setup(&app, "triage").await;

    let r = app.post("/api/data/inbox/dismiss").key(&user).json(&refs(&[eps[3], eps[2]])).send().await.ok_json();
    assert_eq!(r["changed"], 2);
    // Twice is a no-op.
    let r = app.post("/api/data/inbox/dismiss").key(&user).json(&refs(&[eps[3]])).send().await.ok_json();
    assert_eq!(r["changed"], 0);
    assert_eq!(inbox_ids(&app, &user).await, [eps[1], eps[0]]);

    app.post("/api/data/inbox/restore").key(&user).json(&refs(&[eps[3]])).send().await.assert_ok();
    assert_eq!(inbox_ids(&app, &user).await, [eps[3], eps[1], eps[0]]);

    // Clearing one podcast only touches that podcast.
    let r = app.post("/api/data/inbox/clear").key(&user).json(&json!({ "podcast_id": pod + 1000 })).send().await.ok_json();
    assert_eq!(r["changed"], 0);
    let r = app.post("/api/data/inbox/clear").key(&user).json(&json!({})).send().await.ok_json();
    assert_eq!(r["changed"], 3);
    assert_eq!(count(&app, &user).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_podcast_can_stay_out_and_the_window_is_adjustable() {
    let app = TestApp::new().await;
    let (user, pod, eps) = setup(&app, "window").await;
    let path = format!("/api/data/podcast/{pod}/inbox");

    assert_eq!(app.get(&path).key(&user).send().await.ok_json()["inbox"], true);
    app.put(&path).key(&user).json(&json!({ "inbox": false })).send().await.assert_ok();
    assert_eq!(app.get(&path).key(&user).send().await.ok_json()["inbox"], false);
    assert!(inbox_ids(&app, &user).await.is_empty());
    app.put(&path).key(&user).json(&json!({ "inbox": true })).send().await.assert_ok();
    assert_eq!(inbox_ids(&app, &user).await.len(), 4);

    // Someone else's podcast is not found.
    let other = app.user("other").await;
    app.get(&path).key(&other).send().await.assert_status(404);
    app.put(&path).key(&other).json(&json!({ "inbox": false })).send().await.assert_status(404);

    // The fixture's episodes are about a week old.
    let settings = app.get("/api/data/inbox/settings").key(&user).send().await.ok_json();
    assert_eq!(settings["days"], 30);
    app.put("/api/data/inbox/settings").key(&user).json(&json!({ "days": 3 })).send().await.assert_ok();
    assert!(inbox_ids(&app, &user).await.is_empty());
    app.put("/api/data/inbox/settings").key(&user).json(&json!({ "days": 0 })).send().await.assert_status(400);
    app.put("/api/data/inbox/settings").key(&user).json(&json!({ "days": 365 })).send().await.assert_ok();
    assert_eq!(app.get("/api/data/inbox/settings").key(&user).send().await.ok_json()["days"], 365);
    assert_eq!(inbox_ids(&app, &user).await.len(), eps.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn labels_filter_the_inbox_and_smart_playlists() {
    let app = TestApp::new().await;
    let (user, _, eps) = setup(&app, "labeler").await;

    let later = app.post("/api/data/labels").key(&user).json(&json!({ "name": "Later", "color": "orange" })).send().await.ok_json();
    let later = later["label_id"].as_i64().unwrap() as i32;
    let listen = app.post("/api/data/labels").key(&user).json(&json!({ "name": "Listen" })).send().await.ok_json();
    assert_eq!(listen["color"], "blue");
    let listen = listen["label_id"].as_i64().unwrap() as i32;
    // Names are unique ignoring case; colors come from a fixed set.
    app.post("/api/data/labels").key(&user).json(&json!({ "name": "later" })).send().await.assert_status(409);
    app.post("/api/data/labels").key(&user).json(&json!({ "name": "X", "color": "plaid" })).send().await.assert_status(400);
    app.post("/api/data/labels").key(&user).json(&json!({ "name": "  " })).send().await.assert_status(400);

    let assign = |label: i32, eps: Vec<i32>, assigned: bool| {
        let mut body = refs(&eps);
        body["assigned"] = json!(assigned);
        app.post(&format!("/api/data/labels/{label}/episodes")).key(&user).json(&body)
    };
    assert_eq!(assign(later, vec![eps[0], eps[1]], true).send().await.ok_json()["changed"], 2);
    assign(listen, vec![eps[2]], true).send().await.assert_ok();

    let assignments = app.get("/api/data/labels/assignments").key(&user).send().await.ok_json();
    assert_eq!(assignments.as_array().unwrap().len(), 3);
    let labels = app.get("/api/data/labels").key(&user).send().await.ok_json();
    assert_eq!(labels[0]["name"], "Later");
    assert_eq!(labels[0]["episode_count"], 2);

    // Labels don't take an episode out of the inbox; they filter it.
    assert_eq!(inbox_ids(&app, &user).await.len(), 4);
    let later_q = later.to_string();
    assert_eq!(ids(&inbox(&app, &user, &[("label_id", later_q.as_str())]).await["episodes"]), [eps[1], eps[0]]);
    assert_eq!(ids(&inbox(&app, &user, &[("unlabeled", "true")]).await["episodes"]), [eps[3]]);

    // Clearing under a filter only dismisses what it shows.
    let r = app.post("/api/data/inbox/clear").key(&user).json(&json!({ "unlabeled": true })).send().await.ok_json();
    assert_eq!(r["changed"], 1);
    assert_eq!(inbox_ids(&app, &user).await, [eps[2], eps[1], eps[0]]);

    // A smart playlist limited to a label.
    let created = app
        .post("/api/data/create_playlist")
        .key(&user)
        .json(&json!({
            "user_id": user.id, "name": "Later list", "include_unplayed": true, "include_partially_played": true,
            "include_played": false, "sort_order": "date_asc", "group_by_podcast": false, "icon_name": "ph-playlist",
            "label_ids": [later],
        }))
        .send()
        .await
        .ok_json();
    let playlist = created["playlist_id"].as_i64().unwrap() as i32;
    let body = app
        .get("/api/data/get_playlist_episodes")
        .key(&user)
        .query("user_id", user.id)
        .query("playlist_id", playlist)
        .send()
        .await
        .ok_json();
    assert_eq!(ids(&body["episodes"]), [eps[0], eps[1]]);
    assert_eq!(body["playlist_info"]["label_ids"], json!([later]));
    let all = app.get("/api/data/get_playlists").key(&user).query("user_id", user.id).send().await.ok_json();
    let mine = all["playlists"].as_array().unwrap().iter().find(|p| p["playlist_id"] == playlist).unwrap().clone();
    assert_eq!(mine["label_ids"], json!([later]));
    assert_eq!(mine["episode_count"], 2);

    // Taking a label off, renaming and deleting.
    assign(later, vec![eps[0]], false).send().await.assert_ok();
    assert_eq!(ids(&inbox(&app, &user, &[("label_id", later_q.as_str())]).await["episodes"]), [eps[1]]);
    app.put(&format!("/api/data/labels/{later}")).key(&user).json(&json!({ "name": "Listen", "color": "red" })).send().await.assert_status(409);
    app.put(&format!("/api/data/labels/{later}")).key(&user).json(&json!({ "name": "Someday", "color": "red" })).send().await.assert_ok();
    app.delete(&format!("/api/data/labels/{later}")).key(&user).send().await.assert_ok();
    let labels = app.get("/api/data/labels").key(&user).send().await.ok_json();
    assert_eq!(labels.as_array().unwrap().len(), 1);
    assert_eq!(app.get("/api/data/labels/assignments").key(&user).send().await.ok_json().as_array().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn labels_and_inboxes_are_per_user() {
    let app = TestApp::new().await;
    let (owner, _, eps) = setup(&app, "owner").await;
    let intruder = app.user("intruder").await;

    let label = app.post("/api/data/labels").key(&owner).json(&json!({ "name": "Mine" })).send().await.ok_json();
    let label = label["label_id"].as_i64().unwrap() as i32;
    let mut body = refs(&[eps[0]]);
    body["assigned"] = json!(true);
    app.post(&format!("/api/data/labels/{label}/episodes")).key(&intruder).json(&body).send().await.assert_status(404);
    app.put(&format!("/api/data/labels/{label}")).key(&intruder).json(&json!({ "name": "Theirs" })).send().await.assert_status(404);
    app.delete(&format!("/api/data/labels/{label}")).key(&intruder).send().await.assert_status(404);

    // The intruder's own label can't go on the owner's episode.
    let theirs = app.post("/api/data/labels").key(&intruder).json(&json!({ "name": "Mine" })).send().await.ok_json();
    let theirs = theirs["label_id"].as_i64().unwrap() as i32;
    app.post(&format!("/api/data/labels/{theirs}/episodes")).key(&intruder).json(&body).send().await.assert_status(404);

    // Dismissing someone else's episode only changes the caller's own inbox.
    app.post("/api/data/inbox/dismiss").key(&intruder).json(&refs(&eps)).send().await.assert_ok();
    assert_eq!(inbox_ids(&app, &owner).await.len(), 4);
    assert!(inbox_ids(&app, &intruder).await.is_empty());
}

async fn add(app: &TestApp, u: &TestUser, eps: &[i32]) -> i64 {
    app.post("/api/data/inbox/add").key(u).json(&refs(eps)).send().await.ok_json()["changed"].as_i64().unwrap()
}

async fn dismiss(app: &TestApp, u: &TestUser, eps: &[i32]) {
    app.post("/api/data/inbox/dismiss").key(u).json(&refs(eps)).send().await.assert_ok();
}

async fn act(app: &TestApp, u: &TestUser, endpoint: &str, episode: i32) {
    app.post(&format!("/api/data/{endpoint}"))
        .key(u)
        .json(&json!({ "episode_id": episode, "user_id": u.id, "is_youtube": false }))
        .send()
        .await
        .assert_ok();
}

/// "Episode n" of a feed the user doesn't follow: (episode, podcast).
async fn resolve(app: &TestApp, u: &TestUser, feed_url: &str, n: i32) -> (i32, i32) {
    let body = app
        .post("/api/data/resolve_feed_episode")
        .key(u)
        .json(&json!({ "user_id": u.id, "feed_url": feed_url, "episode_url": "", "episode_title": format!("Episode {n}") }))
        .send()
        .await
        .ok_json();
    assert_eq!(body["subscribed"], false, "{body}");
    (body["episode_id"].as_i64().unwrap() as i32, body["podcast_id"].as_i64().unwrap() as i32)
}

async fn age_episodes(app: &TestApp) {
    exec(app, r#"UPDATE "Episodes" SET EpisodePubDate = '2015-01-01 00:00:00'"#).await;
}

async fn added_rows(app: &TestApp) -> i64 {
    int(app, r#"SELECT COUNT(*) FROM "InboxAdded""#).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_added_episode_stays_whatever_its_age_or_the_podcasts_inbox() {
    let app = TestApp::new().await;
    let (user, pod, eps) = setup(&app, "adder").await;
    age_episodes(&app).await;
    assert_eq!(count(&app, &user).await, 0);

    assert_eq!(add(&app, &user, &[eps[1]]).await, 1);
    assert_eq!(add(&app, &user, &[eps[1]]).await, 0, "twice is harmless");
    app.put(&format!("/api/data/podcast/{pod}/inbox")).key(&user).json(&json!({ "inbox": false })).send().await.assert_ok();
    app.put("/api/data/inbox/settings").key(&user).json(&json!({ "days": 1 })).send().await.assert_ok();
    let body = inbox(&app, &user, &[]).await;
    assert_eq!(ids(&body["episodes"]), [eps[1]]);
    assert_eq!(body["total"], 1);
    assert_eq!(count(&app, &user).await, 1);

    let there = app.post("/api/data/inbox/contains").key(&user).json(&refs(&eps)).send().await.ok_json();
    assert_eq!(there["episodes"], json!([{ "episode_id": eps[1], "is_youtube": false }]));
    let none = app.post("/api/data/inbox/contains").key(&user).json(&refs(&[])).send().await.ok_json();
    assert_eq!(none["episodes"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn added_episodes_sort_by_when_they_were_added() {
    let app = TestApp::new().await;
    let (user, pod, eps) = setup(&app, "sorter").await;
    exec(&app, &format!(r#"UPDATE "Episodes" SET EpisodePubDate = '2015-01-01 00:00:00' WHERE EpisodeID IN ({}, {})"#, eps[0], eps[1])).await;
    assert_eq!(inbox_ids(&app, &user).await, [eps[3], eps[2]]);
    add(&app, &user, &[eps[1]]).await;
    add(&app, &user, &[eps[0]]).await;
    let newest = [eps[0], eps[1], eps[3], eps[2]];
    assert_eq!(inbox_ids(&app, &user).await, newest);

    // The one that was already there can be added too, and nothing shows twice.
    assert_eq!(add(&app, &user, &[eps[2]]).await, 1);
    let newest = [eps[2], newest[0], newest[1], newest[2]];
    let mut paged = Vec::new();
    for offset in ["0", "1", "2", "3"] {
        let page = inbox(&app, &user, &[("limit", "1"), ("offset", offset)]).await;
        assert_eq!(page["total"], 4);
        paged.extend(ids(&page["episodes"]));
    }
    assert_eq!(paged, newest);
    let oldest = ids(&inbox(&app, &user, &[("sort", "oldest")]).await["episodes"]);
    assert_eq!(oldest, newest.iter().rev().copied().collect::<Vec<_>>());

    // Episodes added together share a time; pages still hold each once.
    dismiss(&app, &user, &eps).await;
    assert_eq!(add(&app, &user, &eps).await, 4);
    let mut paged = Vec::new();
    for offset in ["0", "2"] {
        paged.extend(ids(&inbox(&app, &user, &[("limit", "2"), ("offset", offset)]).await["episodes"]));
    }
    paged.sort();
    let mut all = eps.clone();
    all.sort();
    assert_eq!(paged, all);

    // The podcast filter covers added ones.
    let pod = pod.to_string();
    assert_eq!(inbox(&app, &user, &[("podcast_id", pod.as_str())]).await["total"], 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn added_episodes_leave_like_any_other_and_can_come_back() {
    let app = TestApp::new().await;
    let (user, _, eps) = setup(&app, "leaver").await;
    age_episodes(&app).await;
    let label = app.post("/api/data/labels").key(&user).json(&json!({ "name": "Later" })).send().await.ok_json()["label_id"].as_i64().unwrap();
    let mut body = refs(&[eps[0]]);
    body["assigned"] = json!(true);
    app.post(&format!("/api/data/labels/{label}/episodes")).key(&user).json(&body).send().await.assert_ok();
    add(&app, &user, &eps).await;
    assert_eq!(count(&app, &user).await, 4);
    let label = label.to_string();
    assert_eq!(ids(&inbox(&app, &user, &[("label_id", label.as_str())]).await["episodes"]), [eps[0]]);
    assert_eq!(inbox(&app, &user, &[("unlabeled", "true")]).await["total"], 3);

    act(&app, &user, "queue_pod", eps[0]).await;
    act(&app, &user, "save_episode", eps[1]).await;
    act(&app, &user, "mark_episode_completed", eps[2]).await;
    assert_eq!(inbox_ids(&app, &user).await, [eps[3]]);
    app.post("/api/data/episodes/hide").key(&user).json(&refs(&[eps[3]])).send().await.assert_ok();
    assert_eq!(count(&app, &user).await, 0);

    // Added while queued, saved, finished and hidden: they show, and the save and queue stay.
    assert_eq!(add(&app, &user, &eps).await, 4);
    assert_eq!(count(&app, &user).await, 4);
    assert_eq!(int(&app, r#"SELECT COUNT(*) FROM "SavedEpisodes""#).await, Some(1));
    assert_eq!(int(&app, r#"SELECT COUNT(*) FROM "EpisodeQueue""#).await, Some(1));
    assert_eq!(int(&app, r#"SELECT COUNT(*) FROM "UserEpisodeState" WHERE Completed = TRUE OR Hidden = TRUE"#).await, Some(0));
    let list = inbox(&app, &user, &[]).await["episodes"].clone();
    let row = |id: i32| list.as_array().unwrap().iter().find(|e| e["episodeid"] == id).unwrap().clone();
    assert_eq!((&row(eps[0])["queued"], &row(eps[0])["saved"]), (&json!(true), &json!(false)));
    assert_eq!((&row(eps[1])["queued"], &row(eps[1])["saved"]), (&json!(false), &json!(true)));
    // Only something new takes them out.
    act(&app, &user, "save_episode", eps[0]).await;
    act(&app, &user, "queue_pod", eps[1]).await;
    act(&app, &user, "mark_episode_completed", eps[2]).await;
    let mut left = inbox_ids(&app, &user).await;
    left.sort();
    assert_eq!(left, [eps[3]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_started_episode_can_be_added_and_leaves_when_finished() {
    let app = TestApp::new().await;
    let (user, _, eps) = setup(&app, "starter").await;
    let listen = |seconds: f64| {
        app.post("/api/data/record_listen_duration")
            .key(&user)
            .json(&json!({ "episode_id": eps[0], "user_id": user.id, "listen_duration": seconds }))
    };
    listen(30.0).send().await.assert_ok();
    assert!(!inbox_ids(&app, &user).await.contains(&eps[0]));
    add(&app, &user, &[eps[0]]).await;
    listen(60.0).send().await.assert_ok();
    assert_eq!(inbox(&app, &user, &[]).await["episodes"][0]["listenduration"], 60);
    assert_eq!(inbox_ids(&app, &user).await[0], eps[0], "it was already started when added");
    act(&app, &user, "mark_episode_completed", eps[0]).await;
    assert!(!inbox_ids(&app, &user).await.contains(&eps[0]));

    add(&app, &user, &[eps[1]]).await;
    app.post("/api/data/record_listen_duration")
        .key(&user)
        .json(&json!({ "episode_id": eps[1], "user_id": user.id, "listen_duration": 30.0 }))
        .send()
        .await
        .assert_ok();
    assert!(!inbox_ids(&app, &user).await.contains(&eps[1]), "playing takes out one that wasn't");
}

#[tokio::test(flavor = "multi_thread")]
async fn dismissing_restoring_and_clearing_cover_added_episodes() {
    let app = TestApp::new().await;
    let (user, _, eps) = setup(&app, "undoer").await;
    exec(&app, &format!(r#"UPDATE "Episodes" SET EpisodePubDate = '2015-01-01 00:00:00' WHERE EpisodeID = {}"#, eps[0])).await;
    add(&app, &user, &[eps[0]]).await;
    let all = [eps[0], eps[3], eps[2], eps[1]];
    assert_eq!(inbox_ids(&app, &user).await, all);

    dismiss(&app, &user, &[eps[0]]).await;
    assert_eq!(count(&app, &user).await, 3);
    // Cleaning up keeps what an undo needs.
    app.db().prune_inbox_and_labels().await.unwrap();
    app.post("/api/data/inbox/restore").key(&user).json(&refs(&[eps[0]])).send().await.assert_ok();
    assert_eq!(inbox_ids(&app, &user).await, all, "back in its place");

    let r = app.post("/api/data/inbox/clear").key(&user).json(&json!({})).send().await.ok_json();
    assert_eq!(r["changed"], 4);
    assert_eq!(count(&app, &user).await, 0);
    app.post("/api/data/inbox/restore").key(&user).json(&refs(&all)).send().await.assert_ok();
    assert_eq!(inbox_ids(&app, &user).await, all);

    dismiss(&app, &user, &[eps[1]]).await;
    assert_eq!(add(&app, &user, &[eps[1]]).await, 1, "adding a dismissed one brings it back");
    assert_eq!(inbox_ids(&app, &user).await[0], eps[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_episode_of_an_unfollowed_podcast_is_kept_while_in_the_inbox() {
    let app = TestApp::new().await;
    let user = app.user("searcher").await;
    let url = app.feed("unfollowed.xml", &Feed::with_episodes("Unfollowed", 4));
    let (ep, pod) = resolve(&app, &user, &url, 2).await;
    age_episodes(&app).await;
    add(&app, &user, &[ep]).await;
    let body = inbox(&app, &user, &[]).await;
    assert_eq!(ids(&body["episodes"]), [ep], "only the one added, not the rest of the feed");
    assert_eq!(body["episodes"][0]["podcastid"], pod);

    let clean = || async {
        exec(&app, r#"UPDATE "Podcasts" SET UnsubscribedSince = '2000-01-01 00:00:00'"#).await;
        app.db().prune_inbox_and_labels().await.unwrap();
        app.db().cleanup_unused_unsubscribed_podcasts().await.unwrap()
    };
    assert_eq!(clean().await, 0);
    assert_eq!(inbox_ids(&app, &user).await, [ep]);

    // Dismissed, it can come back for a day, then it goes.
    dismiss(&app, &user, &[ep]).await;
    assert_eq!(clean().await, 0);
    exec(&app, r#"UPDATE "InboxDismissed" SET DismissedAt = '2020-01-01 00:00:00'"#).await;
    assert_eq!(clean().await, 1);
    assert_eq!(int(&app, &format!(r#"SELECT COUNT(*) FROM "Episodes" WHERE EpisodeID = {ep}"#)).await, Some(0));
    assert_eq!(added_rows(&app).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn following_and_unfollowing_with_an_added_episode() {
    let app = TestApp::new().await;
    let user = app.user("fickle").await;
    let other = app.user("steady").await;
    let url = app.feed("fickle.xml", &Feed::with_episodes("Fickle", 4));
    app.subscribe(&other, &url, 4).await;
    let (ep, _) = resolve(&app, &user, &url, 1).await;
    add(&app, &user, &[ep]).await;
    add(&app, &other, &[ep]).await;

    let pod = app.subscribe(&user, &url, 4).await;
    let list = inbox_ids(&app, &user).await;
    assert_eq!(list.len(), 4, "the other recent episodes join it, and it shows once");
    assert_eq!(list[0], ep);

    // Unfollowing removes everything of the podcast, as it does saved and queued episodes.
    app.post("/api/data/remove_podcast_id")
        .key(&user)
        .json(&json!({ "user_id": user.id, "podcast_id": pod, "is_youtube": false }))
        .send()
        .await
        .assert_ok();
    assert_eq!(count(&app, &user).await, 0);
    assert_eq!(added_rows(&app).await, 1, "the other user's stays");
    assert_eq!(count(&app, &other).await, 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn finished_and_hidden_added_episodes_are_forgotten() {
    let app = TestApp::new().await;
    let (user, _, eps) = setup(&app, "pruner").await;
    add(&app, &user, &eps).await;
    act(&app, &user, "mark_episode_completed", eps[0]).await;
    app.post("/api/data/episodes/hide").key(&user).json(&refs(&[eps[1]])).send().await.assert_ok();
    act(&app, &user, "queue_pod", eps[2]).await;
    app.db().prune_inbox_and_labels().await.unwrap();
    assert_eq!(added_rows(&app).await, 2, "one still there, one only queued");
    act(&app, &user, "remove_queued_pod", eps[2]).await;
    assert_eq!(count(&app, &user).await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn adding_only_touches_the_callers_inbox() {
    let app = TestApp::new().await;
    let (owner, _, eps) = setup(&app, "holder").await;
    let intruder = app.user("prowler").await;
    act(&app, &owner, "mark_episode_completed", eps[0]).await;
    app.post("/api/data/inbox/add").key(&intruder).json(&refs(&eps)).send().await.assert_status(404);
    app.post("/api/data/inbox/add").key(&owner).json(&refs(&[999_999])).send().await.assert_status(404);
    let there = app.post("/api/data/inbox/contains").key(&intruder).json(&refs(&eps)).send().await.ok_json();
    assert_eq!(there["episodes"], json!([]));
    assert_eq!(added_rows(&app).await, 0);
    assert_eq!(count(&app, &owner).await, 3, "still finished for its owner");
    assert_eq!(add(&app, &owner, &[eps[0], eps[0], 999_999]).await, 1, "unknown ones are skipped");
}

#[tokio::test(flavor = "multi_thread")]
async fn videos_are_added_and_survive_the_channels_cutoff() {
    let app = TestApp::new().await;
    let user = app.user("viewer").await;
    let channel = app.youtube_channel("inboxed").video(1, 3).video(2, 2).video(3, 1);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    exec(&app, &format!(r#"UPDATE "YouTubeVideos" SET PublishedAt = '2020-01-01 00:00:00' WHERE PodcastID = {pod}"#)).await;
    assert_eq!(count(&app, &user).await, 0);
    let video = |n: u32| {
        let (yt, app) = (channel.video_id(n), &app);
        async move { int(app, &format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE YouTubeVideoID = '{yt}'"#)).await.unwrap() as i32 }
    };
    let (one, two) = (video(1).await, video(2).await);
    exec(&app, &format!(r#"UPDATE "YouTubeVideos" SET Completed = TRUE, Hidden = TRUE, ListenPosition = 90 WHERE VideoID = {two}"#)).await;
    let vids = |ids: &[i32]| json!({ "episodes": ids.iter().map(|id| json!({ "episode_id": id, "is_youtube": true })).collect::<Vec<_>>() });
    let r = app.post("/api/data/inbox/add").key(&user).json(&vids(&[one, two])).send().await.ok_json();
    assert_eq!(r["changed"], 2);
    let mut list = inbox_ids(&app, &user).await;
    list.sort();
    assert_eq!(list, [one.min(two), one.max(two)]);
    let there = app.post("/api/data/inbox/contains").key(&user).json(&vids(&[one])).send().await.ok_json();
    assert_eq!(there["episodes"], json!([{ "episode_id": one, "is_youtube": true }]));
    // An episode with a video's number isn't the video.
    let there = app.post("/api/data/inbox/contains").key(&user).json(&refs(&[one])).send().await.ok_json();
    assert_eq!(there["episodes"], json!([]));

    app.db().remove_old_youtube_videos(pod, chrono::Utc::now() - chrono::Duration::days(30)).await.unwrap();
    assert_eq!(app.video_ids(pod).await, vec![channel.video_id(1), channel.video_id(2)]);

    app.post("/api/data/save_episode")
        .key(&user)
        .json(&json!({ "episode_id": one, "user_id": user.id, "is_youtube": true }))
        .send()
        .await
        .assert_ok();
    app.post("/api/data/inbox/dismiss").key(&user).json(&vids(&[two])).send().await.assert_ok();
    assert_eq!(count(&app, &user).await, 0);
    exec(&app, r#"UPDATE "InboxDismissed" SET DismissedAt = '2020-01-01 00:00:00'"#).await;
    app.db().prune_inbox_and_labels().await.unwrap();
    app.db().remove_old_youtube_videos(pod, chrono::Utc::now() - chrono::Duration::days(30)).await.unwrap();
    assert_eq!(app.video_ids(pod).await, vec![channel.video_id(1)], "the saved one");

    app.post("/api/data/remove_saved_episode")
        .key(&user)
        .json(&json!({ "episode_id": one, "user_id": user.id, "is_youtube": true }))
        .send()
        .await
        .assert_ok();
    assert_eq!(int(&app, r#"SELECT COUNT(*) FROM "SavedVideos""#).await, Some(0));
}
