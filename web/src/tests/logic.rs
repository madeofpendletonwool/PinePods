//! Logic the pages rely on that doesn't need a browser.

use wasm_bindgen_test::*;

use crate::components::gen_funcs::*;

#[wasm_bindgen_test]
fn dates_from_either_database_format_the_same() {
    assert_eq!(format_date("2026-03-09T14:05:06"), "03-09-2026");
    assert_eq!(format_date("2026-03-09T14:05:06.123456"), "03-09-2026");
}

#[wasm_bindgen_test]
fn an_unreadable_date_falls_back_instead_of_failing() {
    assert_eq!(format_date("not a date"), "01-01-1970");
}

#[wasm_bindgen_test]
fn long_descriptions_are_cut_and_flagged() {
    assert_eq!(truncate_description("short".into(), 10), ("short".to_string(), false));
    assert_eq!(truncate_description("exactly ten".into(), 11), ("exactly ten".to_string(), false));
    assert_eq!(truncate_description("a longer description".into(), 8), ("a longer...".to_string(), true));
}

#[wasm_bindgen_test]
fn truncating_counts_characters_not_bytes() {
    let text = "é".repeat(10);
    assert_eq!(truncate_description(text.clone(), 15), (text, false), "nothing was cut, so no ellipsis");
    assert_eq!(truncate_description("日本語のテキスト".into(), 3), ("日本語...".to_string(), true));
}

#[wasm_bindgen_test]
fn links_in_descriptions_open_elsewhere_and_scripts_are_removed() {
    let clean = sanitize_html_with_blank_target(
        r#"<a href="https://example.com" onclick="steal()">site</a><script>steal()</script>"#,
    );
    assert!(clean.contains(r#"target="_blank""#), "{clean}");
    assert!(clean.contains(r#"href="https://example.com""#), "{clean}");
    assert!(!clean.contains("script"), "{clean}");
    assert!(!clean.contains("onclick"), "{clean}");
}

#[wasm_bindgen_test]
fn javascript_links_are_removed() {
    let clean = sanitize_html_with_blank_target(r#"<a href="javascript:steal()">site</a>"#);
    assert!(!clean.contains("javascript:"), "{clean}");
}

#[wasm_bindgen_test]
fn sign_up_details_are_checked() {
    assert!(validate_user_input("sam", "secret1", "sam@example.com").is_empty());
    assert_eq!(
        validate_user_input("  ", "short", "nope"),
        vec![ValidationError::UsernameTooShort, ValidationError::PasswordTooShort, ValidationError::InvalidEmail],
    );
    assert_eq!(validate_username(""), vec![ValidationError::UsernameTooShort]);
    assert_eq!(validate_password("12345"), vec![ValidationError::PasswordTooShort]);
    assert!(validate_password("123456").is_empty());
    for bad in ["", "plain", "a@b", "a b@c.d", "@c.d"] {
        assert_eq!(validate_email(bad), vec![ValidationError::InvalidEmail], "{bad}");
    }
    assert!(validate_email("a.b+c@sub.example.org").is_empty());
}

#[wasm_bindgen_test]
fn passwords_are_hashed_with_argon2_and_a_fresh_salt() {
    let first = encode_password("secret").unwrap();
    let second = encode_password("secret").unwrap();
    assert!(first.starts_with("$argon2id$"), "{first}");
    assert_ne!(first, second);
    assert!(!first.contains("secret"));
}

#[wasm_bindgen_test]
fn times_are_shown_as_clocks() {
    assert_eq!(format_time(0), "00:00:00");
    assert_eq!(format_time(3725), "01:02:05");
    assert_eq!(format_time_rm_hour(125), "02:05");
    assert_eq!(format_time_rm_hour(3725), "01:02:05");
    assert_eq!(format_time_mins(125), "02:05");
}

#[wasm_bindgen_test]
fn typed_times_become_seconds() {
    assert_eq!(convert_time_to_seconds("01:02:05").unwrap(), 3725);
    assert_eq!(convert_time_to_seconds("02:05").unwrap(), 125);
    assert_eq!(convert_time_to_seconds("45").unwrap(), 45);
    for bad in ["", "abc", "1:2:3:4", "1:xx"] {
        assert!(convert_time_to_seconds(bad).is_err(), "{bad}");
    }
}

#[wasm_bindgen_test]
fn timestamps_become_the_servers_date_format() {
    assert_eq!(unix_timestamp_to_datetime_string(0), "1970-01-01 00:00:00.000");
    assert_eq!(unix_timestamp_to_datetime_string(1_700_000_000), "2023-11-14 22:13:20.000");
}

#[wasm_bindgen_test]
fn server_errors_are_reduced_to_their_message() {
    assert_eq!(format_error_message(r#"{"detail":"Not allowed"}"#), "Not allowed");
    assert_eq!(format_error_message(r#"{"message":"Try later"}"#), "Try later");
    assert_eq!(format_error_message(r#"{"error":"Broken"}"#), "Broken");
    assert_eq!(format_error_message("Error sending test notification: bad topic"), "bad topic");
    assert_eq!(format_error_message("plain failure"), "plain failure");
    assert_eq!(format_error_message(r#"{"other":1}"#), r#"{"other":1}"#);
}

#[wasm_bindgen_test]
fn gravatars_use_the_address_hash_and_a_size() {
    let url = generate_gravatar_url(&Some("someone@example.com".to_string()), 80);
    assert!(url.contains(&calculate_gravatar_hash(&"someone@example.com".to_string())), "{url}");
    assert!(url.contains("80"), "{url}");
    assert!(!url.contains("someone@example.com"), "the address itself isn't sent: {url}");
}

mod media_session {
    use crate::components::media_session::{effect, Action, Effect, SKIP_SECONDS};
    use wasm_bindgen_test::*;

    #[wasm_bindgen_test]
    fn track_keys_skip_within_the_episode() {
        assert_eq!(effect(Action::NextTrack, None, None), Some(Effect::SeekBy(SKIP_SECONDS)));
        assert_eq!(effect(Action::PreviousTrack, None, None), Some(Effect::SeekBy(-SKIP_SECONDS)));
    }

    #[wasm_bindgen_test]
    fn seek_keys_use_the_offset_the_os_asks_for() {
        assert_eq!(effect(Action::SeekForward, Some(30.0), None), Some(Effect::SeekBy(30.0)));
        assert_eq!(effect(Action::SeekBackward, Some(10.0), None), Some(Effect::SeekBy(-10.0)));
        assert_eq!(effect(Action::SeekForward, None, None), Some(Effect::SeekBy(SKIP_SECONDS)));
        for bad in [0.0, -5.0, f64::NAN, f64::INFINITY] {
            assert_eq!(effect(Action::SeekBackward, Some(bad), None), Some(Effect::SeekBy(-SKIP_SECONDS)));
        }
    }

    #[wasm_bindgen_test]
    fn scrubbing_needs_a_usable_time() {
        assert_eq!(effect(Action::SeekTo, None, Some(42.5)), Some(Effect::SeekTo(42.5)));
        assert_eq!(effect(Action::SeekTo, None, Some(0.0)), Some(Effect::SeekTo(0.0)));
        assert_eq!(effect(Action::SeekTo, None, None), None);
        assert_eq!(effect(Action::SeekTo, None, Some(-1.0)), None);
        assert_eq!(effect(Action::SeekTo, None, Some(f64::NAN)), None);
    }

    #[wasm_bindgen_test]
    fn play_and_pause_are_explicit_not_toggles() {
        assert_eq!(effect(Action::Play, None, None), Some(Effect::Play));
        assert_eq!(effect(Action::Pause, None, None), Some(Effect::Pause));
    }

    #[wasm_bindgen_test]
    fn every_action_has_its_spec_name() {
        let names: Vec<_> = Action::ALL.iter().map(|a| a.name()).collect();
        assert_eq!(
            names,
            ["play", "pause", "seekbackward", "seekforward", "previoustrack", "nexttrack", "seekto"]
        );
    }
}

// --- listening progress ------------------------------------------------------------------

mod progress {
    use wasm_bindgen_test::*;

    use crate::components::progress::*;

    const T0: f64 = 1_700_000_000_000.0;

    fn playing(position: f64) -> Sample {
        Sample { episode_id: 7, is_youtube: false, position, duration: 1800.0, playing: true, rate: 1.0, downloaded: false }
    }

    fn paused(position: f64) -> Sample {
        Sample { playing: false, ..playing(position) }
    }

    /// Play from `from` for `seconds`, looking once a second; returns every report made.
    fn play(tracker: &mut Tracker, start: f64, from: f64, seconds: u32) -> Vec<Update> {
        (1..=seconds).flat_map(|s| tracker.observe(start + s as f64 * 1000.0, Some(playing(from + s as f64)))).collect()
    }

    fn update(episode_id: i32, position: f64, at: f64, listened: f64) -> Update {
        Update { episode_id, is_youtube: false, position, at, listened, duration: None, finished: false, speed_saved: 0.0, silence_skipped: 0.0, ads_skipped: 0.0, downloaded: false }
    }

    #[wasm_bindgen_test]
    fn a_chosen_start_counts_once_and_for_that_episode_only() {
        start_at(7, false, 435.7);
        assert_eq!(take_start(7, false), Some(435.7));
        assert_eq!(take_start(7, false), None, "playing it later resumes where it was left");
        start_at(7, false, 435.7);
        assert_eq!(take_start(8, false), None);
        assert_eq!(take_start(7, false), None, "something else was started since");
        start_at(7, false, 0.0);
        assert_eq!(take_start(7, true), None);
    }

    #[wasm_bindgen_test]
    fn time_saved_by_speed_and_skips_is_reported() {
        let mut t = Tracker::default();
        let fast = |position: f64| Sample { rate: 1.5, ..playing(position) };
        t.observe(T0, Some(fast(0.0)));
        // 30s at 1.5x covers 45s of the episode: 15s saved.
        let mut reports = Vec::new();
        for s in 1..=30 {
            if s == 10 {
                t.skipped(Skipped::Silence, 2.5);
                t.skipped(Skipped::Ad, 60.0);
            }
            reports.extend(t.observe(T0 + s as f64 * 1000.0, Some(fast(s as f64 * 1.5))));
        }
        let total = |f: fn(&Update) -> f64| reports.iter().map(f).sum::<f64>();
        assert_eq!(total(|u| u.listened), 30.0);
        assert!((total(|u| u.speed_saved) - 15.0).abs() < 1e-9);
        assert_eq!((total(|u| u.silence_skipped), total(|u| u.ads_skipped)), (2.5, 60.0));

        // Settling a sent entry that moved on keeps only what wasn't delivered.
        let mut p = Pending::default();
        let sent = Update { speed_saved: 5.0, ads_skipped: 30.0, ..update(1, 100.0, T0, 10.0) };
        p.merge(sent.clone());
        p.merge(Update { speed_saved: 2.0, ..update(1, 110.0, T0 + 10_000.0, 4.0) });
        p.settle(&[sent]);
        let left = p.get(1, false).unwrap();
        assert_eq!((left.listened, left.speed_saved, left.ads_skipped), (4.0, 2.0, 0.0));
    }

    #[wasm_bindgen_test]
    fn a_playing_episode_is_reported_every_half_minute() {
        let mut t = Tracker::default();
        // Starting isn't progress: the position came from wherever it was last saved.
        assert!(t.observe(T0, Some(playing(100.0))).is_empty());

        let reports = play(&mut t, T0, 100.0, 65);
        assert_eq!(reports.iter().map(|u| u.position).collect::<Vec<_>>(), vec![130.0, 160.0]);
        assert_eq!(reports.iter().map(|u| u.listened).collect::<Vec<_>>(), vec![30.0, 30.0], "time played since the last report");
        assert!(reports.iter().all(|u| u.duration == Some(1800.0) && !u.finished));
    }

    #[wasm_bindgen_test]
    fn nothing_is_reported_while_paused() {
        let mut t = Tracker::default();
        t.observe(T0, Some(playing(100.0)));
        let on_pause = t.observe(T0 + 5000.0, Some(paused(105.0)));
        assert_eq!(on_pause.len(), 1, "a pause is reported right away");
        assert_eq!((on_pause[0].position, on_pause[0].listened), (105.0, 5.0));
        for minute in 1..=120 {
            assert!(t.observe(T0 + 5000.0 + minute as f64 * 60_000.0, Some(paused(105.0))).is_empty());
        }
        // Playing again counts from the resume, not from the pause.
        let now = T0 + 3.0 * 3_600_000.0;
        t.observe(now, Some(playing(105.0)));
        let after = t.observe(now + 1000.0, Some(playing(106.0)));
        assert!(after.iter().all(|u| u.listened <= 1.0), "{after:?}");
    }

    #[wasm_bindgen_test]
    fn a_seek_is_reported_in_either_direction() {
        let mut t = Tracker::default();
        t.observe(T0, Some(playing(600.0)));
        let back = t.observe(T0 + 1000.0, Some(playing(30.0)));
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].position, 30.0);
        let ahead = t.observe(T0 + 2000.0, Some(playing(900.0)));
        assert_eq!(ahead[0].position, 900.0);
        // While paused too.
        t.observe(T0 + 3000.0, Some(paused(901.0)));
        let scrubbed = t.observe(T0 + 4000.0, Some(paused(120.0)));
        assert_eq!(scrubbed.len(), 1);
        assert_eq!((scrubbed[0].position, scrubbed[0].listened), (120.0, 0.0));
    }

    #[wasm_bindgen_test]
    fn faster_playback_is_not_a_seek_and_counts_real_time() {
        let mut t = Tracker::default();
        let fast = |position: f64| Sample { rate: 2.0, ..playing(position) };
        t.observe(T0, Some(fast(0.0)));
        let mut reports = Vec::new();
        for s in 1..=30 {
            reports.extend(t.observe(T0 + s as f64 * 1000.0, Some(fast(2.0 * s as f64))));
        }
        assert_eq!(reports.len(), 1, "{reports:?}");
        assert_eq!((reports[0].position, reports[0].listened), (60.0, 30.0));
    }

    #[wasm_bindgen_test]
    fn switching_episodes_reports_where_the_old_one_was_left() {
        let mut t = Tracker::default();
        t.observe(T0, Some(playing(100.0)));
        play(&mut t, T0, 100.0, 10);
        let other = Sample { episode_id: 8, ..playing(0.0) };
        let reports = t.observe(T0 + 11_000.0, Some(other));
        assert_eq!(reports.iter().map(|u| (u.episode_id, u.position)).collect::<Vec<_>>(), vec![(7, 110.0)]);
        assert_eq!(reports[0].listened, 10.0);
        // Closing the player reports too, with only the new episode's time.
        for s in 1..=4 {
            t.observe(T0 + 11_000.0 + s as f64 * 1000.0, Some(Sample { position: s as f64, ..other }));
        }
        let closed = t.observe(T0 + 16_000.0, None);
        assert_eq!((closed[0].episode_id, closed[0].position, closed[0].listened), (8, 4.0, 4.0));
    }

    #[wasm_bindgen_test]
    fn time_the_page_spent_asleep_is_not_listening() {
        let mut t = Tracker::default();
        t.observe(T0, Some(playing(100.0)));
        // The laptop lid closes for an hour mid-play.
        let woke = t.observe(T0 + 3_600_000.0, Some(playing(101.0)));
        assert!(woke.iter().all(|u| u.listened == 0.0), "{woke:?}");
    }

    #[wasm_bindgen_test]
    fn finishing_reports_the_end_and_leaving_reports_what_is_unsent() {
        let mut t = Tracker::default();
        assert!(t.finish(T0).is_none() && t.leave(T0).is_none(), "nothing loaded");
        t.observe(T0, Some(playing(1790.0)));
        play(&mut t, T0, 1790.0, 8);
        let left = t.leave(T0 + 8500.0).expect("eight seconds unsent");
        assert_eq!((left.position, left.listened, left.finished), (1798.0, 8.0, false));
        assert!(t.leave(T0 + 8600.0).is_none(), "already reported");
        let done = t.finish(T0 + 10_000.0).unwrap();
        assert_eq!((done.position, done.finished), (1800.0, true));
        assert!(t.observe(T0 + 11_000.0, Some(paused(1800.0))).is_empty(), "the stop at the end isn't another report");
    }

    #[wasm_bindgen_test]
    fn pending_keeps_one_entry_per_episode() {
        let mut p = Pending::default();
        p.merge(update(1, 100.0, T0, 30.0));
        p.merge(update(2, 5.0, T0, 5.0));
        p.merge(update(1, 40.0, T0 + 1000.0, 12.0)); // went back
        assert_eq!(p.0.len(), 2);
        let one = p.get(1, false).unwrap();
        assert_eq!((one.position, one.at, one.listened), (40.0, T0 + 1000.0, 42.0));
        // Something older arriving late adds its time but not its position.
        p.merge(update(1, 900.0, T0 - 5000.0, 3.0));
        assert_eq!((p.get(1, false).unwrap().position, p.get(1, false).unwrap().listened), (40.0, 45.0));
        assert!(p.get(1, true).is_none(), "a video with the same id is something else");
    }

    #[wasm_bindgen_test]
    fn only_what_the_server_received_is_cleared() {
        let mut p = Pending::default();
        p.merge(update(1, 100.0, T0, 30.0));
        p.merge(update(2, 5.0, T0, 5.0));
        let sent = p.0.clone();
        // Episode 1 moved on while the request was in flight.
        p.merge(update(1, 130.0, T0 + 30_000.0, 30.0));
        p.settle(&sent);
        assert_eq!(p.0.len(), 1);
        let left = &p.0[0];
        assert_eq!((left.episode_id, left.position, left.listened), (1, 130.0, 30.0), "the delivered 30s aren't sent again");
    }

    #[wasm_bindgen_test]
    fn pending_survives_storage() {
        let mut p = Pending::default();
        p.merge(Update { duration: Some(1800.0), finished: true, ..update(1, 1800.0, T0, 12.5) });
        let text = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<Pending>(&text).unwrap(), p);
        assert_eq!(serde_json::from_str::<Pending>("not json").unwrap_or_default(), Pending::default());
    }

    #[wasm_bindgen_test]
    fn the_request_carries_both_clock_readings_as_whole_milliseconds() {
        let body: serde_json::Value = serde_json::from_str(&request_body(&[update(1, 12.5, T0 - 4000.0, 3.0)], T0 + 0.7)).unwrap();
        assert_eq!(body["sent_at"], 1_700_000_000_000i64);
        assert_eq!(body["client"], crate::desktop::client_name());
        assert_eq!(body["updates"][0]["at"], 1_699_999_996_000i64);
        assert_eq!(body["updates"][0]["position"], 12.5);
        assert_eq!(body["updates"][0]["listened"], 3.0);
        assert_eq!(body["updates"][0]["finished"], false);
    }

    #[wasm_bindgen_test]
    fn an_episode_resumes_where_it_was_left_unless_that_is_the_end() {
        assert_eq!(resume_from(640.0, 1800.0), 640.0);
        assert_eq!(resume_from(1800.0, 1800.0), 0.0, "finished: start over");
        assert_eq!(resume_from(1799.0, 1800.0), 0.0);
        assert_eq!(resume_from(1700.0, 1800.0), 1700.0, "near the end is still a place to resume");
        assert_eq!(resume_from(640.0, 0.0), 640.0, "length unknown");
        assert_eq!(resume_from(-3.0, 1800.0), 0.0);
        assert_eq!(resume_from(f64::NAN, 1800.0), 0.0);
    }
}

mod desktop_downloads {
    use crate::desktop_background::{plan_podcast, played};
    use crate::requests::episode::Episode;
    use std::collections::HashSet;
    use wasm_bindgen_test::*;

    fn ep(id: i32, completed: bool) -> Episode {
        Episode { episodeid: id, podcastid: 1, completed, ..Episode::default() }
    }

    #[wasm_bindgen_test]
    fn keeps_the_newest_unplayed_and_drops_older_automatic_ones() {
        // Newest first; 9 is played, so the newest two unplayed are 8 and 7.
        let episodes = [ep(9, true), ep(8, false), ep(7, false), ep(6, false), ep(5, false)];
        let local: HashSet<i32> = [7, 6, 5, 9].into();
        let automatic: HashSet<i32> = [6, 9].into();
        let (download, remove) = plan_podcast(&episodes, 2, &local, &automatic);
        assert_eq!(download.iter().map(|e| e.episodeid).collect::<Vec<_>>(), vec![8]);
        // 6 fell out of the newest two; 9 was played. 5 was downloaded by hand, so it stays.
        assert_eq!(remove, vec![9, 6]);
    }

    #[wasm_bindgen_test]
    fn played_finds_only_downloaded_played_episodes() {
        let episodes = [ep(3, true), ep(2, true), ep(1, false)];
        let local: HashSet<i32> = [2, 1].into();
        assert_eq!(played(&episodes, &local), vec![2]);
    }
}

mod desktop_sign_in {
    use crate::desktop::{read_sign_in_link, PendingSignIn, SignInResult};
    use wasm_bindgen_test::*;

    #[wasm_bindgen_test]
    fn a_link_only_signs_in_with_the_state_started_here() {
        let pending = PendingSignIn { server: "https://pods.example".into(), state: "abc".into() };
        assert_eq!(
            read_sign_in_link("pinepods://auth/callback?api_key=k%2B1&state=abc", Some(&pending)),
            SignInResult::SignedIn { server: "https://pods.example".into(), api_key: "k+1".into() }
        );
        assert_eq!(read_sign_in_link("pinepods://auth/callback?api_key=k&state=other", Some(&pending)), SignInResult::Mismatch);
        assert_eq!(read_sign_in_link("pinepods://auth/callback?api_key=k", Some(&pending)), SignInResult::Mismatch);
        assert_eq!(read_sign_in_link("pinepods://auth/callback?api_key=k&state=abc", None), SignInResult::NotStarted);
        assert_eq!(
            read_sign_in_link("pinepods://auth/callback?error=no_access", Some(&pending)),
            SignInResult::Failed("no_access".into())
        );
    }
}

#[wasm_bindgen_test]
fn an_automatic_completion_is_read_from_the_progress_answer() {
    use crate::components::progress::Answer;
    let answer: Answer = serde_json::from_str(
        r#"{"results":[{"episode_id":4,"is_youtube":false,"found":true,"applied":true,"position":900,"completed":true,"updated_at":1},
                       {"episode_id":5,"is_youtube":false,"found":true,"applied":true,"position":30,"completed":false,"updated_at":1}]}"#,
    )
    .unwrap();
    assert_eq!(answer.completed(), vec![4]);
}

#[wasm_bindgen_test]
fn pressing_next_again_and_again_goes_round_the_whole_queue() {
    use crate::components::audio::queue_after_skip;
    use crate::requests::episode::Episode;
    let ep = |id: i32| Episode { episodeid: id, ..Default::default() };
    let ids = |q: &[Episode]| q.iter().map(|e| e.episodeid).collect::<Vec<_>>();

    let mut queue: Vec<Episode> = (1..=4).map(ep).collect();
    let mut played = Vec::new();
    for _ in 0..5 {
        let current = queue[0].episodeid;
        queue = queue_after_skip(queue, Some((current, false))).unwrap();
        played.push(queue[0].episodeid);
    }
    assert_eq!(played, [2, 3, 4, 1, 2], "forward, and round to the first one skipped");
    assert_eq!(ids(&queue), [2, 3, 4, 1], "nothing is lost");

    // Playing something further down passes over what's above it.
    let from_third = queue_after_skip((1..=4).map(ep).collect(), Some((3, false))).unwrap();
    assert_eq!(ids(&from_third), [4, 1, 2, 3]);
    // Something that isn't queued, or a video with the same id, goes on to the top.
    assert_eq!(ids(&queue_after_skip(vec![ep(1), ep(2)], Some((9, false))).unwrap()), [1, 2]);
    assert_eq!(ids(&queue_after_skip(vec![ep(1), ep(2)], Some((1, true))).unwrap()), [1, 2]);
    // Finished leftovers are passed over.
    let done = Episode { completed: true, ..ep(2) };
    assert_eq!(ids(&queue_after_skip(vec![ep(1), done, ep(3)], Some((1, false))).unwrap()), [3, 1, 2]);
    assert!(queue_after_skip(vec![ep(1)], Some((1, false))).is_none());
    assert!(queue_after_skip(Vec::new(), None).is_none());
}

#[wasm_bindgen_test]
fn a_playlists_podcast_order_is_one_choice() {
    use crate::components::podcast_order::PodcastOrder;
    for order in [PodcastOrder::Mixed, PodcastOrder::Grouped, PodcastOrder::Alternate, PodcastOrder::Priority] {
        assert_eq!(PodcastOrder::new(order.group_by_podcast(), order.podcast_order().as_deref()), order);
    }
    assert_eq!(PodcastOrder::new(true, Some("alternate")), PodcastOrder::Alternate);
}

#[wasm_bindgen_test]
fn time_left_in_the_queue_counts_what_is_still_unheard() {
    use crate::components::queue_manage_modal::queue_seconds_left;
    use crate::requests::episode::Episode;
    let ep = |id: i32, duration: i32, heard: i32| Episode {
        episodeid: id,
        episodeduration: duration,
        listenduration: heard,
        ..Default::default()
    };
    let mut done = ep(3, 5000, 100);
    done.completed = true;
    // Past the end (a wrong feed duration) counts as nothing left, not less than nothing.
    let mut queue = vec![ep(1, 1000, 0), ep(2, 600, 200), done, ep(4, 100, 150)];
    assert_eq!(queue_seconds_left(&queue, None), 1400);
    assert_eq!(queue_seconds_left(&queue, Some((1, false, 250.9))), 1150, "the live position counts");
    assert_eq!(queue_seconds_left(&queue, Some((1, true, 250.0))), 1400, "a video sharing the id doesn't");
    queue[0].is_youtube = true;
    assert_eq!(queue_seconds_left(&queue, Some((1, true, 250.0))), 1150);
    assert_eq!(queue_seconds_left(&[], None), 0);
}

#[wasm_bindgen_test]
fn skip_segments_of_the_wrong_kind_are_dropped() {
    use crate::requests::pod_req::SkipSegmentsInfo;
    let segments = r#"[{"segment_id":1,"kind":"ad","start_time":1.0,"end_time":9.0,"source":"sponsorblock","status":"active","category":"sponsor"}]"#;
    let parse = |json: String| serde_json::from_str::<SkipSegmentsInfo>(&json).unwrap();
    let video = parse(format!(r#"{{"segments":{segments},"ad_audio":null,"is_youtube":true}}"#));
    assert_eq!(video.asked_for(true).segments.len(), 1);
    // An older server doesn't know videos and answered for an episode with the same number.
    let episode = parse(format!(r#"{{"segments":{segments},"ad_audio":null}}"#));
    assert!(episode.clone().asked_for(true).segments.is_empty());
    assert_eq!(episode.asked_for(false).segments.len(), 1);
}

#[wasm_bindgen_test]
fn keep_latest_takes_whole_numbers_in_range() {
    use crate::components::setting_components::keep_latest_settings::parse_keep_latest;
    assert_eq!(parse_keep_latest(" 5 "), Some(5));
    assert_eq!(parse_keep_latest("-3"), Some(0));
    assert_eq!(parse_keep_latest("99999999999"), Some(1000));
    assert_eq!(parse_keep_latest(""), None, "an emptied field must not become keep all");
}

#[wasm_bindgen_test]
fn new_podcast_defaults_read_from_any_server_and_change_one_option() {
    use crate::requests::setting_reqs::NewPodcastDefaults;
    let mut defaults: NewPodcastDefaults = serde_json::from_str(r#"{"notifications": true, "later": 1}"#).unwrap();
    assert!(defaults.get("notifications") && !defaults.get("auto_download"));
    defaults.set("auto_download", true);
    defaults.set("unknown", true);
    assert!(defaults.auto_download && !defaults.auto_queue && !defaults.get("unknown"));
}

#[wasm_bindgen_test]
fn an_uploaded_transcript_is_read_and_shown_as_text() {
    use crate::components::transcript_upload::{is_upload, uploaded_transcript_entry};
    use crate::requests::pod_req::EpisodeTranscripts;

    let both = EpisodeTranscripts::from_response(&serde_json::json!({
        "transcript": null,
        "uploaded": {"source": "upload", "status": "complete", "full_text": "hi",
                     "segments": "[{\"start\":1.0,\"end\":2.0,\"text\":\"hi\"}]"},
    }));
    assert!(both.can_upload && both.generated.is_none());
    let mut uploaded = both.uploaded.expect("the upload");
    let timed = uploaded_transcript_entry(7, &uploaded);
    assert!(is_upload(&timed));
    assert_eq!(timed.mime_type, "application/srt");
    assert_eq!(timed.url, "pinepods-internal://transcript/upload/7");
    uploaded.segments = None;
    assert_eq!(uploaded_transcript_entry(7, &uploaded).mime_type, "text/plain");

    // Nothing uploaded yet, and a server that can't store one.
    let none = EpisodeTranscripts::from_response(&serde_json::json!({"transcript": null, "uploaded": null}));
    assert!(none.can_upload && none.uploaded.is_none());
    assert!(!EpisodeTranscripts::from_response(&serde_json::json!({"transcript": null})).can_upload);
}

#[wasm_bindgen_test]
fn auto_transcribe_without_a_mode_means_new_episodes() {
    use crate::requests::pod_req::AutoTranscribe;
    let old: AutoTranscribe = serde_json::from_str(r#"{"enabled": true}"#).unwrap();
    assert!(old.enabled && !old.queued_only);
}

mod clips {
    use super::*;
    use crate::components::clips::{to_line_start, with_end, with_line, with_start};
    use crate::requests::notes_req::{ClipShare, NotesPage, TranscriptLine};

    fn line(start: f64, end: f64) -> TranscriptLine {
        TranscriptLine { start, end, text: String::new() }
    }

    #[wasm_bindgen_test]
    fn typed_times_past_the_other_end_move_the_clip() {
        let clip = (20.0, 50.0);
        assert_eq!(with_start(clip, 30.0), (30.0, 50.0));
        assert_eq!(with_start(clip, 300.0), (300.0, 330.0));
        assert_eq!(with_end(clip, 40.0), (20.0, 40.0));
        assert_eq!(with_end(clip, 15.0), (0.0, 15.0));
        assert_eq!(with_end((300.0, 330.0), 100.0), (70.0, 100.0));
    }

    #[wasm_bindgen_test]
    fn pressing_a_line_moves_the_nearer_end_of_the_clip() {
        let clip = (10.0, 40.0);
        assert_eq!(with_line(clip, &line(4.0, 9.0)), (4.0, 40.0), "grows back");
        assert_eq!(with_line(clip, &line(42.0, 47.5)), (10.0, 47.5), "grows on");
        assert_eq!(with_line(clip, &line(14.0, 18.0)), (14.0, 40.0), "starts later");
        assert_eq!(with_line(clip, &line(33.0, 36.0)), (10.0, 36.0), "ends sooner");
    }

    #[wasm_bindgen_test]
    fn a_clip_starts_with_a_whole_line() {
        let lines = [line(0.0, 5.0), line(5.0, 9.5)];
        assert_eq!(to_line_start(7.2, &lines), 5.0);
        assert_eq!(to_line_start(5.0, &lines), 5.0);
        assert_eq!(to_line_start(9.7, &lines), 9.7, "between lines it stays");
    }

    #[wasm_bindgen_test]
    fn a_clip_link_has_an_address_and_an_end() {
        let mut share = ClipShare { path: "/clip/abc".into(), url: None, expires_at: Some(100) };
        assert_eq!(share.address("https://pods.test/"), "https://pods.test/clip/abc");
        assert!(share.is_live(99) && !share.is_live(100));
        share.url = Some("https://public.test/clip/abc".into());
        share.expires_at = None;
        assert_eq!(share.address("https://pods.test"), "https://public.test/clip/abc");
        assert!(share.is_live(i64::MAX));
    }

    #[wasm_bindgen_test]
    fn a_server_that_says_nothing_has_no_clips() {
        let page: NotesPage = serde_json::from_str(r#"{"notes": [], "total": 0}"#).unwrap();
        assert!(!page.clips);
    }
}

mod listening_notes {
    use super::*;
    use crate::components::listening_notes::{new_client_id, parse_time, span_text, spans, time_text};
    use crate::pages::notes::{group_link, group_notes};
    use crate::requests::notes_req::{Note, NoteTarget};

    fn note(item: &str, id: i32, start: Option<f64>, end: Option<f64>) -> Note {
        Note { item: item.into(), episode_id: Some(id), start, end, available: true, ..Default::default() }
    }

    #[wasm_bindgen_test]
    fn typed_times_are_understood() {
        for (typed, seconds) in [("1:23", 83.0), ("1:02:03", 3723.0), ("62:03", 3723.0), (" 90 ", 90.0), ("0:01.5", 1.5)] {
            assert_eq!(parse_time(typed), Some(seconds), "{typed}");
        }
        for typed in ["", "abc", "1:", "-1:00", "1:2:3:4", "inf", "nan"] {
            assert_eq!(parse_time(typed), None, "{typed}");
        }
    }

    #[wasm_bindgen_test]
    fn an_untouched_time_field_keeps_its_time() {
        for seconds in [0.0, 5.0, 83.4, 3723.9, 7199.0] {
            assert_eq!(parse_time(&time_text(seconds)), Some(seconds));
        }
    }

    #[wasm_bindgen_test]
    fn marks_and_highlights_show_their_span() {
        assert_eq!(span_text(&note("episode", 1, Some(65.7), None)).as_deref(), Some("1:05"));
        assert_eq!(span_text(&note("episode", 1, Some(65.0), Some(130.0))).as_deref(), Some("1:05 – 2:10"));
        assert_eq!(span_text(&note("episode", 1, None, None)), None);
        let notes = [note("episode", 1, None, None), note("episode", 1, Some(1.0), Some(2.0))];
        assert_eq!(spans(&notes), vec![(1.0, Some(2.0))], "whole-episode notes aren't on the bar");
    }

    #[wasm_bindgen_test]
    fn an_episode_and_a_video_with_one_id_stay_apart() {
        let notes = [note("episode", 1, None, None), note("episode", 1, Some(3.0), None), note("video", 1, Some(3.0), None)];
        let groups = group_notes(&notes);
        assert_eq!(groups.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(groups[1][0].target(), Some(NoteTarget::Video(1)));
        assert_eq!(group_link(&groups[1][0]).as_deref(), Some("/episode?episode_id=1&youtube=true"));
        let gone = Note { available: false, ..note("episode", 1, None, None) };
        assert_eq!(group_link(&gone), None);
    }

    #[wasm_bindgen_test]
    fn client_ids_fit_what_the_server_takes() {
        let id = new_client_id();
        assert!(id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(id, new_client_id());
    }
}

#[wasm_bindgen_test]
fn category_addresses_round_trip() {
    for name in ["News", "Society & Culture", "Musik + Kunst", "100% Käse"] {
        let url = category_url("/podcasts", Some(name));
        let query = url.strip_prefix("/podcasts?").unwrap();
        assert_eq!(category_from_query(query).as_deref(), Some(name));
    }
    assert_eq!(category_url("/podcasts", None), "/podcasts");
    assert_eq!(category_from_query("category=%20"), None);
}

#[wasm_bindgen_test]
fn auto_queue_phrases_are_one_per_line() {
    use crate::components::auto_queue_filter::phrases_from_text;
    assert_eq!(phrases_from_text(" best of \n\nrerun, part 2\r\n"), ["best of", "rerun, part 2"]);
    assert!(phrases_from_text(" \n").is_empty());
}

#[wasm_bindgen_test]
fn a_time_goes_to_the_speaker_that_has_the_episode() {
    use crate::requests::now_playing::{speaker_with, NowPlayingDevice};
    let device = |id: &str, kind: &str, episode_id: i32, playing: bool| NowPlayingDevice {
        device_id: id.into(),
        device_type: kind.into(),
        episode_id,
        playing,
        ..Default::default()
    };
    let devices = [device("phone", "iOS", 5, true), device("a", "Speaker", 5, false), device("b", "TV", 5, true), device("c", "Speaker", 0, false)];
    let id = |episode, youtube| speaker_with(&devices, episode, youtube).map(|d| d.device_id.as_str());
    assert_eq!(id(5, false), Some("b"));
    assert_eq!(id(5, true), None, "a video with the same number");
    assert_eq!((id(6, false), id(0, false)), (None, None));
}

#[wasm_bindgen_test]
fn an_episode_stops_here_once_the_speaker_it_was_sent_to_has_it() {
    use crate::components::audio::AudioPlayerProps;
    use crate::components::context::UIState;
    use crate::requests::now_playing::{answers_lost, handle_inbound, send_command, send_playback_to};
    use yewdux::Dispatch;
    let ui = Dispatch::<UIState>::global();
    let playing = |episode: i32| {
        ui.reduce_mut(|s| {
            s.currently_playing = Some(AudioPlayerProps {
                episode: Default::default(),
                src: String::new(),
                title: String::new(),
                description: String::new(),
                release_date: String::new(),
                artwork_url: String::new(),
                duration: String::new(),
                episode_id: episode,
                duration_sec: 100.0,
                start_pos_sec: 0.0,
                end_pos_sec: 0.0,
                offline: false,
                is_youtube: false,
                is_video: false,
            });
            s.audio_playing = Some(true);
        })
    };
    let list = |episode: i32| handle_inbound(&format!(r#"{{"type":"devices","devices":[{{"device_id":"cast:1","device_type":"Speaker","episode_id":{episode},"playing":true}}]}}"#));
    let here = || ui.get().currently_playing.is_some();

    // The connection drops before the answer.
    playing(5);
    list(0);
    send_playback_to("cast:1");
    list(5);
    assert!(here(), "the answer is still to come");
    answers_lost();
    list(6);
    assert!(here(), "something else is on it");
    list(5);
    assert!(!here());

    // The answer came before the speaker got going.
    playing(5);
    list(0);
    send_playback_to("cast:1");
    let id = send_command("cast:1", "pause", serde_json::Value::Null).parse::<u64>().unwrap() - 1;
    let failed = |reason: &str| handle_inbound(&format!(r#"{{"type":"ack","ok":false,"detail":"","cmd_id":"{id}","target_device_id":"cast:1","reason":"{reason}"}}"#));
    failed("offline");
    assert!(here());
    list(5);
    assert!(!here());

    // Another episode was started here meanwhile.
    playing(5);
    send_playback_to("cast:1");
    answers_lost();
    playing(7);
    list(5);
    assert!(here());
    ui.reduce_mut(|s| s.currently_playing = None);
}

#[wasm_bindgen_test]
fn a_podcast_description_keeps_its_markup_without_images() {
    let shown = card_description(r#"For you!<hr><p>See <a href="https://acast.com/privacy">acast.com</a></p><img src="x">"#);
    assert!(shown.contains("<hr>") && shown.contains("<p>See <a"), "{shown}");
    assert!(!shown.contains("&lt;") && !shown.contains("<img"), "{shown}");
    assert_eq!(plain_text("For you!<hr><p>Tom &amp; Jo</p>"), "For you! Tom & Jo");
}

#[wasm_bindgen_test]
fn a_transcript_published_in_several_formats_is_listed_once() {
    use crate::requests::pod_req::Transcript;
    let t = |url: &str, mime: &str, language: Option<&str>| Transcript {
        url: url.into(),
        mime_type: mime.into(),
        language: language.map(Into::into),
        rel: None,
    };
    let listed = crate::pages::episode::one_per_language(&[
        t("html", "text/html", None),
        t("json", "application/json", None),
        t("srt", "application/srt", None),
        t("vtt", "text/vtt", Some("")),
        t("de", "application/json", Some("de")),
    ]);
    assert_eq!(listed.iter().map(|t| t.url.as_str()).collect::<Vec<_>>(), ["vtt", "de"]);
}

mod navigation {
    use crate::components::nav_pages::{arrange, in_sections, shortcut_pages, PAGES};
    use crate::requests::navigation_req::MenuPage;
    use wasm_bindgen_test::*;

    fn saved(pages: &[(&str, bool)]) -> Vec<MenuPage> {
        pages.iter().map(|(page, shown)| MenuPage { page: page.to_string(), shown: *shown }).collect()
    }

    fn ids(menu: &[MenuPage]) -> Vec<&'static str> {
        arrange(menu).into_iter().filter(|(_, shown)| *shown).map(|(page, _)| page.id).collect()
    }

    #[wasm_bindgen_test]
    fn the_default_menu_has_every_page_but_the_queue() {
        let expected: Vec<_> = PAGES.iter().map(|p| p.id).filter(|id| *id != "queue").collect();
        assert_eq!(ids(&[]), expected);
    }

    #[wasm_bindgen_test]
    fn a_saved_menu_keeps_its_order_and_hidden_pages() {
        let mut menu = vec![("queue", true), ("gone", true)];
        menu.extend(PAGES.iter().map(|p| (p.id, p.id != "feed")));
        let shown = ids(&saved(&menu));
        assert_eq!(shown[..3], ["queue", "home", "inbox"]);
        assert_eq!(shown.len(), PAGES.len() - 1);
    }

    #[wasm_bindgen_test]
    fn a_page_added_since_the_menu_was_saved_goes_after_the_one_before_it() {
        let without_inbox: Vec<_> = PAGES.iter().rev().filter(|p| p.id != "inbox").map(|p| (p.id, true)).collect();
        let shown = ids(&saved(&without_inbox));
        let at = shown.iter().position(|id| *id == "feed").unwrap();
        assert_eq!(shown[at + 1], "inbox");
        assert_eq!(shown.len(), PAGES.len());
    }

    #[wasm_bindgen_test]
    fn headings_go_once_sections_are_mixed() {
        let pages = |ids: &[&str]| -> Vec<_> { ids.iter().map(|id| PAGES.iter().find(|p| p.id == *id).unwrap()).collect() };
        assert!(in_sections(&pages(&["podcasts", "search", "feed", "home", "discover"])));
        assert!(!in_sections(&pages(&["feed", "podcasts", "home"])));
        assert!(in_sections(&[]));
    }

    #[wasm_bindgen_test]
    fn every_page_has_its_own_id_and_icon() {
        let ids: Vec<_> = shortcut_pages().map(|p| p.id).collect();
        let icons: Vec<_> = shortcut_pages().map(|p| p.icon).collect();
        for mut seen in [ids, icons] {
            let count = seen.len();
            seen.sort();
            seen.dedup();
            assert_eq!(seen.len(), count);
        }
    }
}
