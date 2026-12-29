//! Naming server downloads: templates, episodes that would share a name, and renaming the
//! downloads that are there already.

use std::path::{Path, PathBuf};

use id3::TagLike;
use pinepods_api::services::download_files;

use crate::harness::files::{assert_gone, data_dir, mp3_bytes};
use crate::harness::*;

fn downloads() -> PathBuf {
    data_dir().join("downloads")
}

struct Show {
    app: TestApp,
    admin: TestUser,
    user: TestUser,
    pod: i32,
    name: String,
}

impl Show {
    /// A user following a show with these episodes. Each gets audio of its own.
    async fn new(name: &str, episodes: Vec<Episode>) -> Show {
        let app = TestApp::new().await;
        let admin = app.admin().await.clone();
        let user = app.user("saver").await;
        let name = format!("{name} {}", app.tag);
        let count = episodes.len();
        let mut feed = Feed::new(&name);
        for (i, episode) in episodes.into_iter().enumerate() {
            feed = feed.episode(episode.enclosure(&audio(&app, i)));
        }
        let pod = app.subscribe(&user, &app.feed("show.xml", &feed), count).await;
        Show { app, admin, user, pod, name }
    }

    async fn name_with(&self, template: &str) {
        self.app.post("/api/data/download_naming").key(&self.admin).json(&json!({ "template": template })).send().await.assert_ok();
    }

    async fn episode(&self, title: &str) -> i32 {
        self.app.episode_id(&self.user, self.pod, title).await
    }

    async fn download(&self, user: &TestUser, episode: i32) -> PathBuf {
        self.app
            .post("/api/data/download_podcast")
            .key(user)
            .json(&json!({ "episode_id": episode, "user_id": user.id }))
            .send()
            .await
            .assert_ok();
        self.downloaded(user, episode).await
    }

    async fn downloaded(&self, user: &TestUser, episode: i32) -> PathBuf {
        PathBuf::from(eventually("episode downloaded", || self.location(user, episode)).await)
    }

    async fn location(&self, user: &TestUser, episode: i32) -> Option<String> {
        let sql = format!(r#"SELECT DownloadedLocation FROM "DownloadedEpisodes" WHERE UserID = {} AND EpisodeID = {episode}"#, user.id);
        text(&self.app, &sql).await
    }

    async fn delete(&self, user: &TestUser, episode: i32) {
        self.app
            .post("/api/data/delete_episode")
            .key(user)
            .json(&json!({ "episode_id": episode, "user_id": user.id }))
            .send()
            .await
            .assert_ok();
    }

    async fn rename_preview(&self) -> Value {
        self.app.get("/api/data/download_naming/renames").key(&self.admin).send().await.ok_json()
    }

    /// Rename what's there and wait until the old names are gone.
    async fn rename(&self) -> Value {
        let token = self.rename_preview().await["token"].clone();
        // One rename at a time, also between tests.
        let task = eventually("rename started", || async {
            let started = self.app.post("/api/data/download_naming/renames").key(&self.admin).json(&json!({ "token": token })).send().await;
            (started.status != 409).then(|| started.ok_json()["task_id"].as_str().unwrap().to_string())
        })
        .await;
        eventually("rename finished", || async {
            let task = self.app.get(&format!("/api/tasks/{task}")).key(&self.admin).send().await.ok_json();
            match task["status"].as_str() {
                Some("SUCCESS") => Some(task["result"].clone()),
                Some("FAILED") => panic!("{task}"),
                _ => None,
            }
        })
        .await
    }

    async fn play(&self, user: &TestUser, episode: i32) -> Vec<u8> {
        let played = self
            .app
            .get(&format!("/api/data/stream/{episode}"))
            .query("api_key", &user.api_key)
            .query("user_id", user.id)
            .send()
            .await;
        played.assert_ok();
        played.body.clone()
    }
}

fn audio(app: &TestApp, n: usize) -> String {
    let mut bytes = mp3_bytes();
    bytes[200] = n as u8 + 1;
    app.fixtures().serve(&format!("audio/{n}.mp3"), Fixture::new("audio/mpeg", bytes))
}

fn numbered(n: u32, season: i32) -> Episode {
    let mut episode = Episode::new(n);
    episode.season = Some(season);
    episode
}

fn unnumbered(n: u32) -> Episode {
    let mut episode = Episode::new(n);
    episode.episode_number = None;
    episode
}

fn at(path: &str) -> PathBuf {
    downloads().join(path)
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_are_named_as_before_by_default() {
    let episode = Episode::new(1).title("A: \"strange\" title?");
    let date = episode.pub_date.format("%Y-%m-%d").to_string();
    let s = Show::new("Default/Show", vec![episode]).await;
    let id = s.episode("A: \"strange\" title?").await;
    let path = s.download(&s.user, id).await;
    let folder = s.name.replace('/', "_");
    assert_eq!(path, at(&format!("{folder}/{date}_A_ _strange_ title__{}_{id}.mp3", s.user.id)));
    assert!(path.is_file());
    assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1, "nothing else is left there");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_template_names_new_downloads() {
    let s = Show::new("Seasons", vec![numbered(3, 2), unnumbered(4).title("Best/Of: 2025"), numbered(5, 12)]).await;
    s.name_with("{podcast}/[Season {season:02}/][S{season:02}E{episode:02} - ]{title}").await;

    let id = s.episode("Episode 3").await;
    assert_eq!(s.download(&s.user, id).await, at(&format!("{}/Season 02/S02E03 - Episode 3.mp3", s.name)));
    let special = s.episode("Best/Of: 2025").await;
    let path = s.download(&s.user, special).await;
    assert_eq!(path.parent().unwrap(), at(&s.name), "a title never makes a folder: {}", path.display());
    assert!(path.is_file());

    // One podcast can be named its own way.
    let set = s
        .app
        .post("/api/data/download_naming/podcast")
        .key(&s.admin)
        .json(&json!({ "podcast_id": s.pod, "template": "{podcast}/{track:03} {title:upper}" }))
        .send()
        .await
        .ok_json();
    assert_eq!(set["podcasts"][0]["podcast"], s.name.as_str(), "{set}");
    let last = s.episode("Episode 5").await;
    assert_eq!(s.download(&s.user, last).await, at(&format!("{}/003 EPISODE 5.mp3", s.name)));

    // It stays with the podcast when its feed moves.
    let moved = format!("https://moved.example/{}.xml", s.app.tag);
    exec(&s.app, &format!(r#"UPDATE "Podcasts" SET FeedURL = '{moved}' WHERE PodcastID = {}"#, s.pod)).await;
    let new_feed = s.app.db().link_feed(s.pod).await.unwrap().unwrap();
    let after = s.app.get("/api/data/download_naming").key(&s.admin).send().await.ok_json();
    assert_eq!(after["podcasts"][0]["feed_id"], new_feed, "{after}");

    let feed = after["podcasts"][0]["feed_id"].clone();
    let back = s.app.post("/api/data/download_naming/podcast").key(&s.admin).json(&json!({ "feed_id": feed })).send().await.ok_json();
    assert_eq!(back["podcasts"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn templates_are_checked_and_previewed_on_real_episodes() {
    let s = Show::new("Preview", vec![numbered(1, 1), unnumbered(2).title("Wait... What?")]).await;
    let preview = async |user: &TestUser, template: &str| {
        s.app.post("/api/data/download_naming/preview").key(user).json(&json!({ "template": template })).send().await.ok_json()
    };

    let wrong = preview(&s.admin, "{podcast}/{titel}").await;
    assert_eq!(wrong["error"]["code"], "unknown_variable", "{wrong}");
    assert_eq!((&wrong["error"]["position"], &wrong["error"]["length"]), (&json!(11), &json!(5)));
    s.app
        .post("/api/data/download_naming")
        .key(&s.admin)
        .json(&json!({ "template": "{podcast}/{titel}" }))
        .send()
        .await
        .assert_status(400);
    let naming = s.app.get("/api/data/download_naming").key(&s.admin).send().await.ok_json();
    assert_eq!(naming["template"], naming["default_template"], "a mistake isn't saved");

    // The admin follows nothing yet, so the preview makes episodes up.
    let examples = preview(&s.admin, "{podcast}/{title}").await;
    assert_eq!(examples["samples"][0]["reason"], "example", "{examples}");

    let second = s.app.second_admin("second").await;
    let feed = text(&s.app, &format!(r#"SELECT FeedURL FROM "Podcasts" WHERE PodcastID = {}"#, s.pod)).await.unwrap();
    s.app.subscribe(&second, &feed, 2).await;
    let real = preview(&second, "{podcast}/[{season}x{episode:02} ]{title}").await;
    let paths: Vec<&str> = real["samples"].as_array().unwrap().iter().map(|x| x["path"].as_str().unwrap()).collect();
    assert!(paths.contains(&format!("{}/1x01 Episode 1.mp3", s.name).as_str()), "{real}");
    assert!(paths.iter().any(|p| p.contains("/Wait... What")), "{real}");

    assert_eq!(preview(&second, "{podcast}").await["warnings"], json!(["same_names"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn episodes_with_the_same_name_keep_their_own_files() {
    let s = Show::new("Twins", vec![Episode::new(1).title("News"), Episode::new(2).title("news")]).await;
    s.name_with("{podcast}/{title}").await;
    let (first, second) = (s.episode("News").await, s.episode("news").await);
    let one = s.download(&s.user, first).await;
    let two = s.download(&s.user, second).await;
    assert_eq!(one, at(&format!("{}/News.mp3", s.name)));
    assert_eq!(two, at(&format!("{}/news ({second}).mp3", s.name)));
    assert_ne!(s.play(&s.user, first).await, s.play(&s.user, second).await);

    // A file PinePods doesn't know is never replaced.
    s.delete(&s.user, first).await;
    assert_gone(&one);
    std::fs::write(&one, b"mine").unwrap();
    assert_eq!(s.download(&s.user, first).await, at(&format!("{}/News ({first}).mp3", s.name)));
    assert_eq!(std::fs::read(&one).unwrap(), b"mine");
}

#[tokio::test(flavor = "multi_thread")]
async fn users_share_a_file_until_the_last_one_deletes_it() {
    let s = Show::new("Shared", vec![Episode::new(1)]).await;
    s.name_with("{podcast}/{title}").await;
    let other = s.app.user("other").await;
    let feed = text(&s.app, &format!(r#"SELECT FeedURL FROM "Podcasts" WHERE PodcastID = {}"#, s.pod)).await.unwrap();
    s.app.subscribe(&other, &feed, 1).await;
    let id = s.episode("Episode 1").await;

    let mine = s.download(&s.user, id).await;
    let theirs = s.download(&other, id).await;
    assert_eq!(mine, theirs);
    assert_eq!(std::fs::read_dir(mine.parent().unwrap()).unwrap().count(), 1);

    s.delete(&s.user, id).await;
    assert!(mine.is_file(), "the other user still has it");
    assert!(!s.play(&other, id).await.is_empty());
    s.delete(&other, id).await;
    assert_gone(&mine);
}

#[tokio::test(flavor = "multi_thread")]
async fn existing_downloads_are_renamed_on_request() {
    let s = Show::new("Moving", vec![numbered(1, 1), numbered(2, 1), numbered(3, 1).title("Lost")]).await;
    s.app
        .post("/api/data/download_metadata_settings")
        .key(&s.admin)
        .json(&json!({
            "folder_cover": false, "episode_cover": false, "metadata_sidecar": true,
            "metadata_format": "json", "metadata_subfolder": true,
        }))
        .send()
        .await
        .assert_ok();
    let (one, two, lost) = (s.episode("Episode 1").await, s.episode("Episode 2").await, s.episode("Lost").await);
    let mut old = Vec::new();
    for id in [one, two, lost] {
        old.push(s.download(&s.user, id).await);
    }
    let sidecar = |audio: &Path| audio.parent().unwrap().join("metadata").join(audio.with_extension("json").file_name().unwrap());
    let first_sidecar = sidecar(&old[0]);
    eventually("metadata written", || async { first_sidecar.exists().then_some(()) }).await;
    let old_folder = old[0].parent().unwrap().to_path_buf();
    std::fs::write(old_folder.join("folder.jpg"), b"cover").unwrap();
    let before = s.play(&s.user, one).await;
    std::fs::remove_file(&old[2]).unwrap();

    s.name_with("Shows/{podcast}/S{season:02}/{episode:02} {title}").await;
    assert!(old[0].is_file(), "changing the naming leaves downloads alone");
    let new = |name: &str| at(&format!("Shows/{}/S01/{name}.mp3", s.name));

    let preview = s.rename_preview().await;
    assert_eq!((&preview["renamed"], &preview["missing"], &preview["total"]), (&json!(2), &json!(1), &json!(3)), "{preview}");
    assert_eq!(preview["items"][0]["to"], format!("Shows/{}/S01/01 Episode 1.mp3", s.name));
    assert!(old[0].is_file(), "the preview changes nothing");
    s.app.post("/api/data/download_naming/renames").key(&s.admin).json(&json!({ "token": "old" })).send().await.assert_status(409);

    let report = s.rename().await;
    assert_eq!((&report["renamed"], &report["missing"], &report["failed"]), (&json!(2), &json!(1), &json!(0)), "{report}");
    assert_eq!(s.downloaded(&s.user, one).await, new("01 Episode 1"));
    assert_eq!(s.play(&s.user, one).await, before);
    assert!(sidecar(&new("01 Episode 1")).is_file());
    assert_gone(&old[0]);
    assert_gone(&first_sidecar);
    assert_eq!(std::fs::read(at(&format!("Shows/{}/folder.jpg", s.name))).unwrap(), b"cover");
    assert_eq!(s.location(&s.user, lost).await, Some(old[2].to_string_lossy().into_owned()), "a missing file keeps its place");
    assert_eq!(int(&s.app, r#"SELECT COUNT(*) FROM "DownloadRenames""#).await, Some(0));

    let again = s.rename_preview().await;
    assert_eq!((&again["renamed"], &again["unchanged"]), (&json!(0), &json!(2)), "{again}");

    s.delete(&s.user, one).await;
    assert_gone(&new("01 Episode 1"));
    assert!(new("02 Episode 2").is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn renaming_settles_names_as_the_preview_said() {
    let s = Show::new("Clash", vec![Episode::new(1).title("Same"), Episode::new(2).title("Same")]).await;
    let other = s.app.user("other").await;
    let feed = text(&s.app, &format!(r#"SELECT FeedURL FROM "Podcasts" WHERE PodcastID = {}"#, s.pod)).await.unwrap();
    s.app.subscribe(&other, &feed, 2).await;
    let ids: Vec<i32> = s.app.episodes(&s.user, s.pod).await.iter().map(|e| e["Episodeid"].as_i64().unwrap() as i32).collect();
    let mine = [s.download(&s.user, ids[0]).await, s.download(&s.user, ids[1]).await];
    let theirs = s.download(&other, ids[0]).await;
    assert_ne!(mine[0], theirs);
    let sound = s.play(&s.user, ids[1]).await;

    s.name_with("{podcast}/{title}").await;
    let preview = s.rename_preview().await;
    assert_eq!((&preview["renamed"], &preview["numbered"]), (&json!(3), &json!(1)), "{preview}");
    let planned: Vec<PathBuf> = preview["items"].as_array().unwrap().iter().map(|i| at(i["to"].as_str().unwrap())).collect();
    assert_eq!(preview["items"][2]["shared"], true, "{preview}");

    s.rename().await;
    assert_eq!(s.downloaded(&s.user, ids[0]).await, planned[0]);
    assert_eq!(s.downloaded(&s.user, ids[1]).await, planned[1]);
    assert_eq!(planned[1], at(&format!("{}/Same ({}).mp3", s.name, ids[1])));
    assert_eq!(s.downloaded(&other, ids[0]).await, planned[0], "both users' copies become one file");
    assert_eq!(s.play(&s.user, ids[1]).await, sound);
    assert_eq!(std::fs::read_dir(at(&s.name)).unwrap().count(), 2);

    // And back, where each user has a file of their own again.
    s.name_with("").await;
    s.rename().await;
    assert_eq!([s.downloaded(&s.user, ids[0]).await, s.downloaded(&s.user, ids[1]).await], mine);
    assert_eq!(s.downloaded(&other, ids[0]).await, theirs);
    assert!(mine[0].is_file() && theirs.is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_can_change_in_case_or_accents_only() {
    let s = Show::new("Spelling", vec![Episode::new(1).title("Café News")]).await;
    let id = s.episode("Café News").await;
    s.name_with("{podcast}/{title:replace(é,e)}").await;
    s.download(&s.user, id).await;
    for (template, name) in [("{podcast}/{title}", "Café News"), ("{podcast}/{title:upper}", "CAFÉ NEWS")] {
        s.name_with(template).await;
        s.rename().await;
        assert_eq!(s.downloaded(&s.user, id).await, at(&format!("{}/{name}.mp3", s.name)));
        let files: Vec<_> = std::fs::read_dir(at(&s.name)).unwrap().flatten().map(|f| f.file_name()).collect();
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(!s.play(&s.user, id).await.is_empty());
    }
}

/// Every point a rename can stop at leaves the database pointing at a file, once cleaned up.
#[tokio::test(flavor = "multi_thread")]
async fn interrupted_renames_are_finished_or_taken_back() {
    let s = Show::new("Halted", vec![Episode::new(1)]).await;
    let id = s.episode("Episode 1").await;
    let old = s.download(&s.user, id).await;
    let sound = std::fs::read(&old).unwrap();
    let new = at(&format!("{} moved/New.mp3", s.name));
    let quoted = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let journal = format!(r#"INSERT INTO "DownloadRenames" (OldPath, NewPath) VALUES ('{}', '{}')"#, quoted(&old), quoted(&new));
    let point_at = |p: &Path| format!(r#"UPDATE "DownloadedEpisodes" SET DownloadedLocation = '{}' WHERE EpisodeID = {id}"#, quoted(p));

    // What each step had done: the new name made, the old one gone, the row changed.
    for (linked, old_gone, row_changed, expected) in [
        (false, false, false, &old),
        (true, false, false, &old),
        (true, true, false, &new),
        (true, false, true, &new),
        (true, true, true, &new),
    ] {
        let _ = std::fs::remove_dir_all(new.parent().unwrap());
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, &sound).unwrap();
        if linked {
            std::fs::hard_link(&old, &new).unwrap();
        }
        if old_gone {
            std::fs::remove_file(&old).unwrap();
        }
        exec(&s.app, &point_at(if row_changed { &new } else { &old })).await;
        exec(&s.app, &journal).await;

        let step = format!("linked {linked}, old gone {old_gone}, row changed {row_changed}");
        assert_eq!(download_files::finish_interrupted(s.app.db()).await.unwrap(), 1, "{step}");
        assert_eq!(s.location(&s.user, id).await.map(PathBuf::from).as_ref(), Some(expected), "{step}");
        assert_eq!(std::fs::read(expected).unwrap(), sound, "{step}");
        let other = if expected == &old { &new } else { &old };
        assert!(!other.exists(), "{step}: {} is left", other.display());
        assert_eq!(int(&s.app, r#"SELECT COUNT(*) FROM "DownloadRenames""#).await, Some(0), "{step}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_carry_their_place_in_the_podcast() {
    // The second one is unnumbered, and still counts.
    let mut third = numbered(3, 1);
    third.episode_number = Some(2);
    let s = Show::new("Tracks", vec![numbered(1, 1), unnumbered(2), third]).await;
    let tag = |path: &Path| id3::Tag::read_from_path(path).unwrap();
    let id = s.episode("Episode 3").await;
    let path = s.download(&s.user, id).await;
    assert_eq!((tag(&path).track(), tag(&path).disc()), (Some(3), None));

    let settings = |extra: Value| {
        let mut body = json!({
            "folder_cover": false, "episode_cover": false, "metadata_sidecar": false,
            "metadata_format": "both", "metadata_subfolder": true,
        });
        body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        s.app.post("/api/data/download_metadata_settings").key(&s.admin).json(&body).send()
    };
    settings(json!({ "track_numbers": false })).await.assert_ok();
    // Apps from before the setting leave it out.
    settings(json!({})).await.assert_ok();
    let now = s.app.get("/api/data/download_metadata_settings").key(&s.admin).send().await.ok_json();
    assert_eq!(now["track_numbers"], false, "{now}");
    let two = s.episode("Episode 2").await;
    assert_eq!(tag(&s.download(&s.user, two).await).track(), None);
    settings(json!({ "track_numbers": true })).await.assert_ok();

    // Downloading everything tags the rest too.
    s.app
        .post("/api/data/download_all_podcast")
        .key(&s.user)
        .json(&json!({ "podcast_id": s.pod, "user_id": s.user.id }))
        .send()
        .await
        .assert_ok();
    let one = s.episode("Episode 1").await;
    let first = s.downloaded(&s.user, one).await;
    assert_eq!((tag(&first).track(), tag(&first).title()), (Some(1), Some("Episode 1")));
}

#[tokio::test(flavor = "multi_thread")]
async fn episode_numbers_follow_the_feed() {
    let app = TestApp::new().await;
    let user = app.user("reader").await;
    let name = format!("Numbers {}", app.tag);
    let feed = |season| Feed::new(&name).episode(numbered(1, season).extra("<itunes:episodeType>bonus</itunes:episodeType>\n"));
    let pod = app.subscribe(&user, &app.feed("show.xml", &feed(1)), 1).await;
    let id = app.episode_id(&user, pod, "Episode 1").await;
    let stored = async |column: &str| int(&app, &format!(r#"SELECT {column} FROM "Episodes" WHERE EpisodeID = {id}"#)).await;
    assert_eq!((stored("SeasonNumber").await, stored("EpisodeNumber").await), (Some(1), Some(1)));
    assert_eq!(text(&app, &format!(r#"SELECT EpisodeType FROM "Episodes" WHERE EpisodeID = {id}"#)).await.as_deref(), Some("bonus"));

    app.feed("show.xml", &feed(4));
    app.refresh().await;
    assert_eq!(stored("SeasonNumber").await, Some(4));
}

/// Servers from before the numbers were kept read each feed once more to fill them in.
#[tokio::test(flavor = "multi_thread")]
async fn upgrading_adds_the_naming_columns() {
    let s = Show::new("Upgrade", vec![numbered(7, 3)]).await;
    if s.app.upgrade_tests_unsupported() {
        return;
    }
    for (table, column) in [
        ("Episodes", "SeasonNumber"),
        ("Episodes", "EpisodeNumber"),
        ("Episodes", "EpisodeType"),
        ("AppSettings", "DownloadPathTemplate"),
        ("AppSettings", "DownloadTrackNumbers"),
        ("Feeds", "DownloadPathTemplate"),
    ] {
        exec(&s.app, &format!(r#"ALTER TABLE "{table}" DROP COLUMN {column}"#)).await;
    }
    exec(&s.app, r#"DROP TABLE "DownloadRenames""#).await;
    rerun_migrations(&s.app, &["173", "174"]).await;
    s.app.refresh().await;
    let season = int(&s.app, r#"SELECT SeasonNumber FROM "Episodes" WHERE EpisodeTitle = 'Episode 7'"#).await;
    assert_eq!(season, Some(3));
    let settings = s.app.get("/api/data/download_metadata_settings").key(&s.admin).send().await.ok_json();
    assert_eq!(settings["track_numbers"], true, "{settings}");
}
