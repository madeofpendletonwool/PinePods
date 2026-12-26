//! Checks the calls the app makes against a real server. Ignored unless asked for:
//! it changes podcasts, playlists and settings, so give it a throwaway server.
//!
//! `PINEPODS_SERVER=… PINEPODS_API_KEY=… cargo test -p pinepods-core --test server -- --ignored`

use pinepods_core::api::admin::{AiFeatures, AiKeys, AiSetup, AiSwitch, EpisodeEdit, OidcSetup};
use pinepods_core::api::bulk::PodcastChanges;
use pinepods_core::api::{
    HttpApi, LinkKind, NotesQuery, PinepodsApi, PlaylistRules, PodcastEdit, PodcastOption,
    QueueOrder, SettingsApi as _,
};
use pinepods_core::net::{Client, Connection};

async fn api() -> HttpApi {
    let var = |name| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
    let (server, key) = (var("PINEPODS_SERVER"), var("PINEPODS_API_KEY"));
    let client = reqwest::Client::new();
    let who: serde_json::Value = client
        .get(format!("{server}/api/data/get_user"))
        .header("Api-Key", &key)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let user = who["retrieved_id"].as_i64().expect("a user id");
    let client = Client::build(reqwest::Client::builder(), Connection::global()).unwrap();
    HttpApi::new(client, &server, key, user)
}

#[tokio::test]
#[ignore = "needs a throwaway server"]
async fn playlists() {
    let api = api().await;
    for left in api.get_playlists().await.unwrap() {
        if left.name.starts_with("Contract test") {
            api.delete_playlist(left.playlist_id).await.unwrap();
        }
    }
    let podcast = api.get_podcasts().await.unwrap()[0].podcastid;
    let mut rules = PlaylistRules {
        name: "Contract test".into(),
        podcast_ids: Some(vec![podcast]),
        play_progress_min: Some(5.),
        play_progress_max: Some(90.),
        min_duration: Some(5),
        max_duration: Some(90),
        time_filter_hours: Some(24 * 365),
        max_episodes: Some(12),
        podcast_order: Some("alternate".into()),
        ..Default::default()
    };
    let id = api.create_playlist(&rules).await.unwrap();
    assert_eq!(api.playlist_rules(id).await.unwrap(), rules);

    rules.name = "Contract test, renamed".into();
    rules.podcast_ids = None;
    rules.max_duration = None;
    rules.podcast_order = None;
    rules.group_by_podcast = true;
    rules.sort_order = "duration_asc".into();
    api.update_playlist(id, &rules).await.unwrap();
    assert_eq!(api.playlist_rules(id).await.unwrap(), rules);

    api.delete_playlist(id).await.unwrap();
    let left = api.get_playlists().await.unwrap();
    assert!(left.iter().all(|p| p.playlist_id != id));
}

#[tokio::test]
#[ignore = "needs a throwaway server"]
async fn podcast_details() {
    let api = api().await;
    let podcasts = api.get_podcasts().await.unwrap();
    let id = podcasts.last().unwrap().podcastid;

    for on in [false, true] {
        api.set_auto_refresh(id, on).await.unwrap();
        assert_eq!(api.auto_refresh(id).await.unwrap(), on);
        api.show_in_feed(id, on).await.unwrap();
        assert_eq!(api.shown_in_feed(id).await.unwrap(), on);
        api.show_in_inbox(id, on).await.unwrap();
        assert_eq!(api.shown_in_inbox(id).await.unwrap(), on);
    }
    for on in [true, false] {
        api.set_auto_queue(id, on).await.unwrap();
        assert_eq!(api.auto_queue(id).await.unwrap().auto_queue, on);
        api.set_auto_play_next(id, on).await.unwrap();
        assert_eq!(api.auto_play_next(id).await.unwrap(), on);
        api.set_favorite(id, on).await.unwrap();
        api.use_podcast_covers(Some(id), on).await.unwrap();
        assert_eq!(api.uses_podcast_covers(Some(id)).await.unwrap(), on);
    }
    api.set_priority(id, 2).await.unwrap();
    assert_eq!(api.auto_queue(id).await.unwrap().priority, Some(2));
    api.set_priority(id, 0).await.unwrap();

    api.set_category(id, "Contract", true).await.unwrap();
    api.set_category(id, "Contract", false).await.unwrap();
    let author = podcasts.last().unwrap().author.clone();
    api.edit_podcast(
        id,
        &PodcastEdit {
            author: Some(author),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    api.check_for_episodes(id).await.unwrap();

    let other = podcasts[podcasts.len() - 2].podcastid;
    api.merge_podcast(id, other).await.unwrap();
    assert_eq!(api.merged_podcasts(id).await.unwrap(), [other]);
    api.unmerge_podcast(id, other).await.unwrap();
    assert!(api.merged_podcasts(id).await.unwrap().is_empty());
}

#[tokio::test]
#[ignore = "needs a throwaway server"]
async fn account_settings() {
    let api = api().await;
    let clock = api.account_clock().await.unwrap();
    api.set_time_format(24).await.unwrap();
    api.set_date_format("EUR").await.unwrap();
    let changed = api.account_clock().await.unwrap();
    assert_eq!(
        (changed.timeformat, changed.dateformat.as_str()),
        (24, "EUR")
    );
    api.set_time_format(clock.timeformat).await.unwrap();
    api.set_date_format(&clock.dateformat).await.unwrap();

    let days = api.inbox_days().await.unwrap();
    api.set_inbox_days(30).await.unwrap();
    assert_eq!(api.inbox_days().await.unwrap(), 30);
    api.set_inbox_days(days).await.unwrap();

    let on = api.get_auto_play_queue().await.unwrap();
    api.set_auto_play_queue(!on).await.unwrap();
    assert_eq!(api.get_auto_play_queue().await.unwrap(), !on);
    api.set_auto_play_queue(on).await.unwrap();

    api.apply_to_all(PodcastOption::AutoPlayNext, false)
        .await
        .unwrap();
    let wanted = api.sponsorblock().await.unwrap();
    assert_eq!(api.set_sponsorblock(&wanted).await.unwrap(), wanted);
    api.new_podcast_defaults().await.unwrap();
    api.theme_settings().await.unwrap();
    api.keep_latest(None).await.unwrap();
    api.auto_delete(None).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a throwaway server"]
async fn server_settings() {
    let api = api().await;
    let on = api.feeds_enabled().await.unwrap();
    api.toggle_feeds().await.unwrap();
    assert_eq!(api.feeds_enabled().await.unwrap(), !on);
    api.toggle_feeds().await.unwrap();
    api.ytdlp().await.unwrap();
    api.sync_devices().await.unwrap();
    api.backup_files().await.unwrap();
    api.feed_problems().await.unwrap();
    api.shared_links().await.unwrap();

    let before = api.trusted_networks().await.unwrap().len();
    api.trust_network("10.99.0.0/24", "Contract").await.unwrap();
    let networks = api.trusted_networks().await.unwrap();
    assert_eq!(networks.len(), before + 1);
    let added = networks.iter().find(|n| n.value == "10.99.0.0/24").unwrap();
    api.distrust_network(added.id).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a throwaway server"]
async fn episodes() {
    let api = api().await;
    let episodes = api.get_recent_episodes().await.unwrap();
    let keys: Vec<_> = episodes.iter().take(3).map(|e| e.key()).collect();
    api.set_hidden(&keys[..1], true).await.unwrap();
    api.set_hidden(&keys[..1], false).await.unwrap();
    for key in &keys {
        api.queue_episode(*key, None).await.ok();
    }
    for order in [
        QueueOrder::Shuffle,
        QueueOrder::SmartShuffle,
        QueueOrder::DurationAsc,
        QueueOrder::Priority,
    ] {
        api.sort_queue(order, false, true, None).await.unwrap();
    }

    let id = api
        .add_note(Some(keys[0]), None, Some(3.), Some(9.), "said \"this\"")
        .await
        .unwrap()
        .note_id;
    let notes = api
        .notes(&NotesQuery {
            episode: Some(keys[0]),
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(notes.notes.iter().any(|n| n.note_id == id));
    api.delete_note(id).await.unwrap();

    api.activity().await.unwrap();
    api.active_tasks().await.unwrap();
    api.followed_people().await.unwrap();
    api.search_transcripts("the").await.unwrap();
    api.inbox(None).await.unwrap();
    api.labels().await.unwrap();
}

/// `PINEPODS_TEST_FEED` is a feed the server may fetch.
#[tokio::test]
#[ignore = "needs a throwaway server"]
async fn links() {
    let api = api().await;
    let nothing = api.find_linked_episode("not a link").await.unwrap();
    assert_eq!(nothing.kind, LinkKind::Nothing);
    assert_eq!(nothing.problem.as_deref(), Some("invalid"));

    let Ok(feed) = std::env::var("PINEPODS_TEST_FEED") else {
        return;
    };
    let found = api.find_linked_episode(&feed).await.unwrap();
    assert_eq!(found.kind, LinkKind::Podcast);
    let key = api.keep_linked_episode(&found.episodes[0]).await.unwrap();
    let kept = api.get_episode_metadata(key).await.unwrap();
    assert_eq!(kept.episode_title, found.episodes[0].title);
}

#[tokio::test]
#[ignore = "needs a throwaway server"]
async fn admin_setup() {
    let api = api().await;
    let before = api.ai_features().await.unwrap();
    api.set_ai_enabled(true).await.unwrap();
    let old = api.ai_setup().await.unwrap();
    let setup = AiSetup {
        transcription_backend: "openai".into(),
        transcription_url: "http://127.0.0.1:9/v1".into(),
        transcription_remote_model: "tiny".into(),
        ..old.clone()
    };
    api.set_ai_setup(&setup, &AiKeys::default()).await.unwrap();
    assert_eq!(api.ai_setup().await.unwrap(), setup);
    api.set_ai_setup(&old, &AiKeys::default()).await.unwrap();
    let wanted = AiFeatures {
        auto_transcribe_all: true,
        auto_queued_only: true,
        ..before
    };
    api.set_ai_defaults(&wanted).await.unwrap();
    let now = api.ai_features().await.unwrap();
    assert!(now.enabled && now.auto_transcribe_all && now.auto_queued_only);
    api.set_ai_defaults(&before).await.unwrap();
    api.set_ai_enabled(before.enabled).await.unwrap();

    let provider = OidcSetup {
        provider_name: "Contract test".into(),
        client_id: "pinepods".into(),
        client_secret: "secret".into(),
        authorization_url: "https://id.example.org/authorize".into(),
        token_url: "https://id.example.org/token".into(),
        user_info_url: "https://id.example.org/userinfo".into(),
        button_text: "Sign in".into(),
        scope: "openid".into(),
        button_color: "#000000".into(),
        button_text_color: "#ffffff".into(),
        ..Default::default()
    };
    api.save_oidc(&provider).await.unwrap();
    let find = |all: Vec<OidcSetup>| all.into_iter().find(|p| p.client_id == "pinepods");
    let mut saved = find(api.oidc_setups().await.unwrap()).unwrap();
    assert_eq!(saved.token_url, provider.token_url);
    saved.button_text = "Enter".into();
    saved.client_secret.clear();
    api.save_oidc(&saved).await.unwrap();
    let changed = find(api.oidc_setups().await.unwrap()).unwrap();
    assert_eq!(changed.button_text, "Enter");
    api.remove_oidc(changed.provider_id).await.unwrap();
    assert!(find(api.oidc_setups().await.unwrap()).is_none());

    api.media_folders("").await.unwrap();
}

#[tokio::test]
#[ignore = "needs a throwaway server"]
async fn episode_details() {
    let api = api().await;
    let podcast = api.get_podcasts().await.unwrap()[0].podcastid;
    for which in [AiSwitch::Transcribe, AiSwitch::FindAds, AiSwitch::SkipAds] {
        let old = api.ai_switch(podcast, which).await.unwrap();
        api.set_ai_switch(podcast, which, !old).await.unwrap();
        assert_eq!(api.ai_switch(podcast, which).await.unwrap(), !old);
        api.set_ai_switch(podcast, which, old).await.unwrap();
    }

    // Only episodes of local podcasts can be edited.
    let recent = api.get_recent_episodes().await.unwrap();
    let Some(local) = recent
        .iter()
        .find(|e| e.episode_url.starts_with("local://"))
    else {
        return;
    };
    let episode = local.episode_id;
    let before = api.episode_details(episode).await.unwrap();
    let edit = EpisodeEdit {
        title: Some("A better title".into()),
        ..Default::default()
    };
    api.edit_episode(episode, &edit).await.unwrap();
    let edited = api.episode_details(episode).await.unwrap();
    assert_eq!(edited.title, "A better title");
    assert_eq!(edited.description, before.description);
    assert!(!edited.edited.is_empty());
    api.reset_episode(episode).await.unwrap();
    assert!(
        api.episode_details(episode)
            .await
            .unwrap()
            .edited
            .is_empty()
    );
}

#[tokio::test]
#[ignore = "needs a throwaway server"]
async fn several_podcasts() {
    let api = api().await;
    let mut ids: Vec<i64> = api
        .get_podcasts()
        .await
        .unwrap()
        .iter()
        .take(2)
        .map(|p| p.podcastid)
        .collect();
    ids.sort();
    let quiet = |on| PodcastChanges {
        inbox: Some(on),
        ..Default::default()
    };
    assert_eq!(
        api.change_podcasts(&ids, &quiet(false)).await.unwrap(),
        ids.clone()
    );
    assert!(!api.shown_in_inbox(ids[1]).await.unwrap());
    api.change_podcasts(&ids, &quiet(true)).await.unwrap();
    assert!(api.shown_in_inbox(ids[1]).await.unwrap());
    // Not ours, so it's refused.
    assert!(api.remove_podcasts(&[999_999]).await.is_err());

    api.set_delete_after(30).await.unwrap();
    api.set_podcast_delete_after(ids[0], Some(7)).await.unwrap();
    let own = api.delete_after(Some(ids[0])).await.unwrap();
    assert_eq!((own.days, own.customized), (7, true));
    api.set_podcast_delete_after(ids[0], None).await.unwrap();
    assert!(!api.delete_after(Some(ids[0])).await.unwrap().customized);
    assert_eq!(api.delete_after(None).await.unwrap().days, 30);
    api.set_delete_after(0).await.unwrap();

    api.set_video_days(ids[0], 90).await.unwrap();
    assert_eq!(api.video_days(ids[0]).await.unwrap(), 90);
    api.set_video_days(ids[0], 0).await.unwrap();

    let before = api.download_extras().await.unwrap();
    let mut extras = before.clone();
    extras.folder_cover = !before.folder_cover;
    api.set_download_extras(&extras).await.unwrap();
    assert_eq!(api.download_extras().await.unwrap(), extras);
    api.set_download_extras(&before).await.unwrap();
}

/// Backs the server up to a file, changes something, and puts the file back.
#[tokio::test]
#[ignore = "needs a throwaway server"]
async fn restore_a_backup() {
    let api = api().await;
    let file = std::env::temp_dir().join(format!("pinepods-restore-{}.sql", std::process::id()));
    let password = std::env::var("PINEPODS_TEST_DB_PASSWORD").unwrap_or_default();
    let before = api.inbox_days().await.unwrap();
    let size = api.backup_server(&password, &file).await.unwrap();
    assert!(size > 0);
    let other = if before == 14 { 60 } else { 14 };
    api.set_inbox_days(other).await.unwrap();
    assert_eq!(api.inbox_days().await.unwrap(), other);

    let restored = api.restore_from_file(&file, &password).await;
    std::fs::remove_file(&file).unwrap();
    restored.unwrap();
    // The server turns requests away for a moment while it swaps the data.
    let mut now = None;
    for _ in 0..120 {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        if matches!(api.restoring().await, Ok(false)) {
            now = api.inbox_days().await.ok();
            if now == Some(before) {
                break;
            }
        }
    }
    assert_eq!(now, Some(before));
}
