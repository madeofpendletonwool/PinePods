//! What can be done with an episode's transcript: make one with AI, upload one, download it, and
//! find ads in it. Shows the job while it runs and loads the result when it's done.

use crate::components::context::{AppState, EpisodeStatusState, NotificationState};
use crate::components::gen_funcs::{format_time, save_bytes};
use crate::components::i18n::use_translation;
use crate::components::transcript_upload::use_transcript_upload;
use crate::requests::pod_req::{
    call_adjust_ad_segment_review, call_detect_ads, call_export_episode_transcript, call_get_ai_status_full,
    call_get_episode_skip_segments, call_get_episode_transcript, call_transcribe_episode, AdAudio,
    AdSegmentReviewRequest, SkipSegment, StoredTranscript,
};
use crate::requests::task_reqs::fetch_active_tasks;
use gloo_events::EventListener;
use gloo_timers::callback::Interval;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yewdux::prelude::*;

const TRANSCRIBE: &[&str] = &["transcribe_episode"];
const DETECT_ADS: &[&str] = &["detect_ads"];
const DOWNLOAD: &[&str] = &["podcast_download", "download_episode"];
/// How often to ask about a running job, in case its live updates don't arrive.
const POLL_MS: u32 = 10_000;

/// The latest background job of a kind for an episode.
#[derive(Clone, PartialEq, Debug)]
pub struct Job {
    pub id: String,
    pub status: String,
    pub progress: f64,
    pub message: Option<String>,
}

impl Job {
    pub fn finished(&self) -> bool {
        matches!(self.status.as_str(), "SUCCESS" | "FAILED")
    }
}

pub fn latest_job(state: &NotificationState, episode_id: i32, is_youtube: bool, kinds: &[&str]) -> Option<Job> {
    let wanted = episode_id.to_string();
    state
        .active_tasks
        .iter()
        .flatten()
        .filter(|t| kinds.contains(&t.r#type.as_str()) && t.is_youtube == is_youtube)
        .filter(|t| {
            let id = t.item_id.as_ref().or_else(|| t.details.as_ref().and_then(|d| d.get("episode_id")));
            id == Some(&wanted)
        })
        .max_by(|a, b| a.started_at.cmp(&b.started_at))
        .map(|t| Job {
            id: t.task_id.clone(),
            status: t.status.clone(),
            progress: t.progress,
            message: t.detail.clone().or_else(|| t.details.as_ref().and_then(|d| d.get("status_text").cloned())),
        })
}

/// How the last job watched here ended.
#[derive(Clone, PartialEq)]
enum Outcome {
    TranscribeFailed(Option<String>),
    AdsFailed(Option<String>),
    AdsSearched,
}

/// What was asked for here and hasn't shown up as a job yet.
#[derive(Clone, Copy, PartialEq)]
enum Asked {
    Transcribe,
    Ads,
    AdsAfterDownload,
}

#[derive(Clone, PartialEq)]
pub struct TranscriptToolsArgs {
    pub episode_id: i32,
    /// `episode_id` is a YouTube video's.
    pub is_youtube: bool,
    pub episode_title: String,
    pub server_name: String,
    pub api_key: String,
    pub ai_available: bool,
    pub ads_available: bool,
    pub can_upload: bool,
    /// The user has this episode downloaded to the server.
    pub downloaded: bool,
    /// The podcast publishes a transcript itself.
    pub has_feed: bool,
}

pub struct TranscriptTools {
    /// False until the stored transcripts were asked for.
    pub loaded: bool,
    /// The finished AI transcript.
    pub generated: bool,
    pub uploaded: Option<StoredTranscript>,
    /// Goes up when a transcript is made, uploaded or removed here.
    pub changes: u32,
    /// The kind of transcript that was just added here ("generated" or "upload").
    pub newest: Option<&'static str>,
    pub ad_ranges: Vec<(f64, f64)>,
    /// The buttons. Empty when nothing can be done.
    pub actions: Html,
    pub has_actions: bool,
    /// Running jobs, what they found, and the detected ads.
    pub panels: Html,
}

#[hook]
pub fn use_transcript_tools(args: TranscriptToolsArgs) -> TranscriptTools {
    let (i18n, _) = use_translation();
    let user_id = use_selector(|s: &AppState| s.user_details.as_ref().map(|u| u.UserID));
    let user_id = *user_id;
    let (episode_id, is_youtube) = (args.episode_id, args.is_youtube);

    let loaded = use_state(|| false);
    let generated = use_state(|| None::<StoredTranscript>);
    let uploaded = use_state(|| None::<StoredTranscript>);
    let upload_supported = use_state(|| false);
    let changes = use_state(|| 0u32);
    let newest = use_state(|| None::<&'static str>);
    let ads = use_state(Vec::<SkipSegment>::new);
    let ad_audio = use_state(|| None::<AdAudio>);
    let asked = use_state(|| None::<Asked>);
    let outcome = use_state(|| None::<Outcome>);
    let choosing = use_state(|| false);
    let menu_open = use_state(|| false);
    let menu_ref = use_node_ref();

    let load_transcripts = {
        let (server, key) = (args.server_name.clone(), args.api_key.clone());
        let (loaded, generated, uploaded, upload_supported) =
            (loaded.clone(), generated.clone(), uploaded.clone(), upload_supported.clone());
        let (changes, newest) = (changes.clone(), newest.clone());
        // `made`: a transcription just finished, so show what it made.
        Callback::from(move |made: bool| {
            let Some(user_id) = user_id else { return };
            let (server, key) = (server.clone(), key.clone());
            let (loaded, generated, uploaded, upload_supported) =
                (loaded.clone(), generated.clone(), uploaded.clone(), upload_supported.clone());
            let (changes, newest) = (changes.clone(), newest.clone());
            spawn_local(async move {
                if let Ok(t) = call_get_episode_transcript(&server, &Some(key), user_id, episode_id, is_youtube).await {
                    let complete = t.generated.as_ref().is_some_and(|g| g.status == "complete");
                    generated.set(t.generated);
                    uploaded.set(t.uploaded);
                    upload_supported.set(t.can_upload);
                    if made && complete {
                        newest.set(Some("generated"));
                        changes.set(*changes + 1);
                    }
                }
                loaded.set(true);
            });
        })
    };
    // `searched`: a search for ads just finished.
    let load_ads = {
        let (server, key) = (args.server_name.clone(), args.api_key.clone());
        let (ads, ad_audio, outcome) = (ads.clone(), ad_audio.clone(), outcome.clone());
        Callback::from(move |searched: bool| {
            let Some(user_id) = user_id else { return };
            let (server, key) = (server.clone(), key.clone());
            let (ads, ad_audio, outcome) = (ads.clone(), ad_audio.clone(), outcome.clone());
            spawn_local(async move {
                if let Ok(info) = call_get_episode_skip_segments(&server, &Some(key), user_id, episode_id, is_youtube).await {
                    ads.set(info.segments.into_iter().filter(|s| s.kind == "ad").collect());
                    ad_audio.set(info.ad_audio);
                    if searched {
                        outcome.set(Some(Outcome::AdsSearched));
                    }
                }
            });
        })
    };
    {
        let (load_transcripts, load_ads) = (load_transcripts.clone(), load_ads.clone());
        use_effect_with((episode_id, is_youtube, user_id), move |_| {
            load_transcripts.emit(false);
            load_ads.emit(false);
        });
    }

    // Whether the admin allows server downloads (offered as the accurate way to detect ads).
    let downloads_enabled = use_state(|| false);
    {
        let downloads_enabled = downloads_enabled.clone();
        let (server, key) = (args.server_name.clone(), args.api_key.clone());
        use_effect_with(args.ads_available, move |available| {
            if *available {
                spawn_local(async move {
                    if let Ok(st) = call_get_ai_status_full(&server, &Some(key)).await {
                        downloads_enabled.set(st.downloads_enabled);
                    }
                });
            }
        });
    }
    let server_copy = use_selector_with_deps(
        |s: &EpisodeStatusState, id| s.downloaded_episodes.is_server_download(*id),
        episode_id,
    );
    // Every copy of a video is the same, so its ads fit without downloading it first.
    let on_server = is_youtube || args.downloaded || *server_copy;

    let jobs: Rc<[Option<Job>; 3]> = use_selector_with_deps(
        |s: &NotificationState, (id, video)| [TRANSCRIBE, DETECT_ADS, DOWNLOAD].map(|kinds| latest_job(s, *id, *video, kinds)),
        (episode_id, is_youtube),
    );
    let [transcribe_job, ads_job, download_job] = &*jobs;

    // Only jobs seen running here (or asked for here) count as just finished.
    let watched = use_mut_ref(Vec::<String>::new);
    let just_finished = |job: &Option<Job>, was_asked: bool| -> bool {
        let Some(job) = job else { return false };
        let mut watched = watched.borrow_mut();
        let seen = watched.iter().position(|id| *id == job.id);
        if !job.finished() {
            if seen.is_none() {
                watched.push(job.id.clone());
            }
            return false;
        }
        if let Some(i) = seen {
            watched.remove(i);
        }
        seen.is_some() || was_asked
    };
    let key_of = |job: &Option<Job>| job.as_ref().map(|j| (j.id.clone(), j.finished()));
    {
        let finished = use_memo(key_of(transcribe_job), |_| just_finished(transcribe_job, *asked == Some(Asked::Transcribe)));
        let (asked, outcome, load, job) = (asked.clone(), outcome.clone(), load_transcripts.clone(), transcribe_job.clone());
        use_effect_with(key_of(transcribe_job), move |_| {
            if job.is_some() && *asked == Some(Asked::Transcribe) {
                asked.set(None);
            }
            if let (true, Some(job)) = (*finished, job) {
                if job.status == "FAILED" {
                    outcome.set(Some(Outcome::TranscribeFailed(job.message)));
                }
                load.emit(true);
            }
        });
    }
    {
        let ads_asked = matches!(*asked, Some(Asked::Ads | Asked::AdsAfterDownload));
        let finished = use_memo(key_of(ads_job), |_| just_finished(ads_job, ads_asked));
        let (asked, outcome, job) = (asked.clone(), outcome.clone(), ads_job.clone());
        let (load, load_ads, had_transcript) = (load_transcripts.clone(), load_ads.clone(), generated.is_some());
        use_effect_with(key_of(ads_job), move |_| {
            if job.is_some() && ads_asked {
                asked.set(None);
            }
            if let (true, Some(job)) = (*finished, job) {
                if job.status == "FAILED" {
                    outcome.set(Some(Outcome::AdsFailed(job.message)));
                } else {
                    load_ads.emit(true);
                }
                // Finding ads makes a transcript first when there is none.
                load.emit(!had_transcript);
            }
        });
    }
    {
        let waiting = *asked == Some(Asked::AdsAfterDownload);
        let failed = use_memo(key_of(download_job), |_| {
            just_finished(download_job, waiting) && download_job.as_ref().is_some_and(|j| j.status == "FAILED")
        });
        let (asked, outcome, job) = (asked.clone(), outcome.clone(), download_job.clone());
        use_effect_with(key_of(download_job), move |_| {
            if waiting && *failed {
                asked.set(None);
                outcome.set(Some(Outcome::AdsFailed(job.and_then(|j| j.message))));
            }
        });
    }

    // A job that ended while the connection was down leaves the list without saying how.
    {
        let ids: Vec<String> = jobs.iter().flatten().map(|j| j.id.clone()).collect();
        let (watched, load, load_ads) = (watched.clone(), load_transcripts.clone(), load_ads.clone());
        let new_transcript = !generated.as_ref().is_some_and(|g| g.status == "complete");
        use_effect_with(ids, move |ids| {
            let mut watched = watched.borrow_mut();
            let before = watched.len();
            watched.retain(|id| ids.contains(id));
            if watched.len() < before {
                load.emit(new_transcript);
                load_ads.emit(false);
            }
        });
    }

    let stored_status = generated.as_ref().map(|t| t.status.clone());
    let ai_complete = stored_status.as_deref() == Some("complete");
    let stored_running = matches!(stored_status.as_deref(), Some("running" | "pending"));
    let running = |job: &Option<Job>| job.as_ref().is_some_and(|j| !j.finished());
    let transcribing = running(transcribe_job) || stored_running || *asked == Some(Asked::Transcribe);
    let detecting = running(ads_job) || matches!(*asked, Some(Asked::Ads | Asked::AdsAfterDownload));

    // Live updates may not get through, for example behind a proxy without WebSockets: ask until
    // it's done. A transcription started elsewhere is only known from its stored status.
    {
        let load = load_transcripts.clone();
        let (server, key) = (args.server_name.clone(), args.api_key.clone());
        use_effect_with((transcribing || detecting, stored_running), move |&(busy, stored_running)| {
            let timer = busy.then(|| {
                Interval::new(POLL_MS, move || {
                    let (load, server, key) = (load.clone(), server.clone(), key.clone());
                    let Some(user_id) = user_id else { return };
                    spawn_local(async move {
                        let _ = fetch_active_tasks(server.clone(), user_id, key.clone(), Dispatch::global()).await;
                        if !stored_running {
                            return;
                        }
                        if let Ok(t) = call_get_episode_transcript(&server, &Some(key), user_id, episode_id, is_youtube).await {
                            if t.generated.is_some_and(|g| !matches!(g.status.as_str(), "running" | "pending")) {
                                load.emit(true);
                            }
                        }
                    });
                })
            });
            move || drop(timer)
        });
    }

    let fail_toast = |text: String| {
        Callback::from(move |e: String| {
            let text = text.clone();
            Dispatch::<NotificationState>::global().reduce_mut(move |s| s.error_message = Some(format!("{text}: {e}")));
        })
    };
    let transcribe = {
        let (server, key) = (args.server_name.clone(), args.api_key.clone());
        let (asked, outcome, menu_open) = (asked.clone(), outcome.clone(), menu_open.clone());
        let failed = fail_toast(i18n.t("episode.transcription_start_error"));
        Callback::from(move |_: MouseEvent| {
            let Some(user_id) = user_id else { return };
            menu_open.set(false);
            outcome.set(None);
            asked.set(Some(Asked::Transcribe));
            let (server, key, asked, failed) = (server.clone(), key.clone(), asked.clone(), failed.clone());
            spawn_local(async move {
                // The server only replaces a finished transcript when forced.
                if let Err(e) = call_transcribe_episode(&server, &Some(key), episode_id, user_id, ai_complete, is_youtube).await {
                    asked.set(None);
                    failed.emit(e.to_string());
                }
            });
        })
    };
    // Ads that are inserted dynamically differ between copies of an episode, so detecting on a
    // fresh stream can give times that don't fit what the user later plays; the server copy is the
    // reliable one.
    let detect = {
        let (server, key) = (args.server_name.clone(), args.api_key.clone());
        let (asked, outcome, choosing) = (asked.clone(), outcome.clone(), choosing.clone());
        let failed = fail_toast(i18n.t("episode.ad_detection_error"));
        Callback::from(move |download_first: bool| {
            let Some(user_id) = user_id else { return };
            choosing.set(false);
            outcome.set(None);
            asked.set(Some(if download_first { Asked::AdsAfterDownload } else { Asked::Ads }));
            let (server, key, asked, failed) = (server.clone(), key.clone(), asked.clone(), failed.clone());
            spawn_local(async move {
                if let Err(e) = call_detect_ads(&server, &Some(key), episode_id, user_id, true, download_first, is_youtube).await {
                    asked.set(None);
                    failed.emit(e.to_string());
                }
            });
        })
    };
    let ask_detect = {
        let (detect, choosing, offer) = (detect.clone(), choosing.clone(), !on_server && *downloads_enabled);
        Callback::from(move |_: MouseEvent| if offer { choosing.set(true) } else { detect.emit(false) })
    };

    let on_upload = {
        let (uploaded, changes, newest) = (uploaded.clone(), changes.clone(), newest.clone());
        Callback::from(move |t: Option<StoredTranscript>| {
            newest.set(t.is_some().then_some("upload"));
            uploaded.set(t);
            changes.set(*changes + 1);
        })
    };
    let upload = use_transcript_upload(episode_id, args.server_name.clone(), args.api_key.clone(), on_upload);

    // The menu closes on a press elsewhere and on Escape.
    {
        let (menu_open, menu_ref) = (menu_open.clone(), menu_ref.clone());
        use_effect_with(*menu_open, move |open| {
            let document = web_sys::window().and_then(|w| w.document()).filter(|_| *open);
            let listeners = document.map(|document| {
                let close = menu_open.clone();
                let press = EventListener::new(&document, "click", move |e| {
                    let target = e.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok());
                    if !menu_ref.get().is_some_and(|menu| menu.contains(target.as_ref())) {
                        close.set(false);
                    }
                });
                let key = EventListener::new(&document, "keydown", move |e| {
                    if e.dyn_ref::<web_sys::KeyboardEvent>().is_some_and(|e| e.key() == "Escape") {
                        menu_open.set(false);
                    }
                });
                (press, key)
            });
            move || drop(listeners)
        });
    }

    let can_upload = args.can_upload && *upload_supported;
    let has_any = args.has_feed || ai_complete || uploaded.is_some();
    let menu_item = |icon: &'static str, label: String, disabled: bool, action: Callback<MouseEvent>| {
        let menu_open = menu_open.clone();
        let onclick = Callback::from(move |e: MouseEvent| {
            menu_open.set(false);
            action.emit(e);
        });
        html! {
            <button type="button" role="menuitem" {onclick} {disabled}><i class={classes!("ph", icon)}></i>{ label }</button>
        }
    };
    let mut menu: Vec<Html> = Vec::new();
    if can_upload && uploaded.is_some() {
        menu.push(menu_item("ph-upload-simple", i18n.t("episode.replace_transcript"), upload.busy, upload.pick.clone()));
        menu.push(menu_item("ph-trash", i18n.t("episode.remove_transcript"), upload.busy, upload.ask_remove.clone()));
    }
    if args.ai_available && ai_complete {
        menu.push(menu_item("ph-arrow-clockwise", i18n.t("episode.regenerate_ai_transcript"), transcribing, transcribe.clone()));
    }
    if ai_complete {
        for format in ["srt", "vtt", "txt"] {
            let (server, key, title) = (args.server_name.clone(), args.api_key.clone(), args.episode_title.clone());
            let failed = fail_toast(i18n.t("episode.transcript_download_failed"));
            let action = Callback::from(move |_: MouseEvent| {
                let Some(user_id) = user_id else { return };
                let (server, key, title, failed) = (server.clone(), key.clone(), title.clone(), failed.clone());
                spawn_local(async move {
                    match call_export_episode_transcript(&server, &key, user_id, episode_id, is_youtube, format).await {
                        Ok(content) => save_bytes(
                            &transcript_file_name(&title, episode_id, format),
                            "text/plain;charset=utf-8",
                            content.as_bytes(),
                        ),
                        Err(e) => failed.emit(e.to_string()),
                    }
                });
            });
            let label = i18n.t("episode.download_transcript_as").replace("{format}", &format.to_uppercase());
            menu.push(menu_item("ph-download-simple", label, false, action));
        }
    }

    let offer_generate = args.ai_available && !ai_complete;
    let offer_upload = can_upload && uploaded.is_none();
    let has_actions = offer_generate || offer_upload || args.ads_available || !menu.is_empty();
    let toggle_menu = {
        let menu_open = menu_open.clone();
        Callback::from(move |_: MouseEvent| menu_open.set(!*menu_open))
    };
    let actions = html! {
        <div class="tt-actions">
            if offer_generate {
                <button type="button" class={classes!("inbox-tool", (!has_any).then_some("tt-primary"))}
                    onclick={transcribe.clone()} disabled={transcribing}>
                    <i class="ph ph-text-aa"></i>{ i18n.t("episode.generate_ai_transcript") }
                </button>
            }
            if offer_upload {
                <button type="button" class="inbox-tool" onclick={upload.pick.clone()} disabled={upload.busy}
                    title={i18n.t("episode.upload_transcript_hint")}>
                    if upload.busy {
                        <span class="tt-spin" aria-hidden="true"></span>{ i18n.t("episode.transcript_uploading") }
                    } else {
                        <i class="ph ph-upload-simple"></i>{ i18n.t("episode.upload_transcript") }
                    }
                </button>
            }
            if args.ads_available {
                <button type="button" class="inbox-tool" onclick={ask_detect.clone()} disabled={detecting}>
                    <i class="ph ph-magnifying-glass"></i>{ i18n.t("episode.detect_ads") }
                </button>
            }
            if !menu.is_empty() {
                <div class="tt-more" ref={menu_ref}>
                    <button type="button" class="inbox-tool tt-more-btn" onclick={toggle_menu} aria-haspopup="menu"
                        aria-expanded={menu_open.to_string()} aria-label={i18n.t("episode.transcript_more")}
                        title={i18n.t("episode.transcript_more")}>
                        <i class="ph ph-dots-three"></i>
                    </button>
                    if *menu_open {
                        <div class="tt-menu" role="menu">{ for menu }</div>
                    }
                </div>
            }
            { upload.dialogs.clone() }
        </div>
    };

    let progress = |label: String, job: Option<&Job>| {
        let pct = job.map(|j| j.progress.clamp(0.0, 100.0).round() as i32).filter(|p| *p > 1);
        html! {
            <div class="tt-job" role="status">
                <span class="tt-spin" aria-hidden="true"></span>
                <div class="tt-job-body">
                    <div class="tt-job-line">
                        <span>{ label }</span>
                        if let Some(p) = pct { <span class="tt-job-pct">{ format!("{p}%") }</span> }
                    </div>
                    <div class={classes!("tt-track", pct.is_none().then_some("is-waiting"))}>
                        <div style={format!("width:{}%", pct.unwrap_or(30))}></div>
                    </div>
                    <small>{ i18n.t("episode.job_leave_hint") }</small>
                </div>
            </div>
        }
    };
    let waiting_turn = |job: &Option<Job>| job.as_ref().is_some_and(|j| j.status == "PENDING" && j.message.as_deref() == Some("Queued"));
    let transcribe_label = if waiting_turn(transcribe_job) { "episode.transcribe_queued" } else { "episode.transcribing_now" };
    let live = |job: &'_ Option<Job>| job.clone().filter(|j| !j.finished());

    let failure = |title: String, reason: &Option<String>, retry: Callback<MouseEvent>| {
        let dismiss = { let outcome = outcome.clone(); Callback::from(move |_: MouseEvent| outcome.set(None)) };
        html! {
            <div class="ep-ad-notice is-error" role="alert">
                <i class="ph ph-warning-circle"></i>
                <div class="ep-ad-notice-body">
                    <strong>{ title }</strong>
                    if let Some(reason) = reason { <span class="tt-reason">{ reason }</span> }
                    <div class="ep-ad-notice-actions">
                        <button type="button" class="inbox-tool" onclick={retry}><i class="ph ph-arrow-clockwise"></i>{ i18n.t("episode.try_again") }</button>
                        <button type="button" class="inbox-tool" onclick={dismiss}>{ i18n.t("episode.dismiss") }</button>
                    </div>
                </div>
            </div>
        }
    };
    let result = match &*outcome {
        Some(Outcome::TranscribeFailed(reason)) if !transcribing => failure(i18n.t("episode.transcribe_failed"), reason, transcribe.clone()),
        Some(Outcome::AdsFailed(reason)) if !detecting => failure(i18n.t("episode.ad_detection_failed"), reason, ask_detect.clone()),
        Some(Outcome::AdsSearched) if !ads.iter().any(|s| s.detected()) && !detecting => html! {
            <div class="ep-ad-notice is-ok" role="status">
                <i class="ph ph-check-circle"></i>
                <div class="ep-ad-notice-body"><span>{ i18n.t("episode.no_ads_found") }</span></div>
            </div>
        },
        _ => html! {},
    };

    let review = {
        let (server, key, load_ads) = (args.server_name.clone(), args.api_key.clone(), load_ads.clone());
        Callback::from(move |(segment_id, status): (i32, &'static str)| {
            let Some(user_id) = user_id else { return };
            let (server, key, load_ads) = (server.clone(), key.clone(), load_ads.clone());
            spawn_local(async move {
                let req = AdSegmentReviewRequest { segment_id, user_id, status: status.to_string(), is_youtube };
                let _ = call_adjust_ad_segment_review(&server, &Some(key), &req).await;
                load_ads.emit(false);
            });
        })
    };
    let press = |download_first: bool| {
        let detect = detect.clone();
        Callback::from(move |_: MouseEvent| detect.emit(download_first))
    };

    let panels = html! {
        <>
            if *choosing && !detecting {
                <div class="ep-ad-notice">
                    <i class="ph ph-warning"></i>
                    <div class="ep-ad-notice-body">
                        <span>{ i18n.t("episode.ad_detect_not_downloaded") }</span>
                        <div class="ep-ad-notice-actions">
                            <button type="button" class="inbox-tool tt-primary" onclick={press(true)}>
                                <i class="ph ph-cloud-arrow-down"></i>{ i18n.t("episode.ad_detect_download_first") }
                            </button>
                            <button type="button" class="inbox-tool" onclick={press(false)}>{ i18n.t("episode.ad_detect_stream_anyway") }</button>
                            <button type="button" class="inbox-tool" onclick={{ let c = choosing.clone(); Callback::from(move |_: MouseEvent| c.set(false)) }}>
                                { i18n.t("episode.cancel") }
                            </button>
                        </div>
                    </div>
                </div>
            }
            if transcribing { { progress(i18n.t(transcribe_label), live(transcribe_job).as_ref()) } }
            if detecting {
                if *asked == Some(Asked::AdsAfterDownload) {
                    { progress(i18n.t("episode.ad_detection_downloading"), live(download_job).as_ref()) }
                } else {
                    { progress(i18n.t("episode.detecting_ads"), live(ads_job).as_ref()) }
                }
            }
            { result }
            if !ads.is_empty() {
                <details class="tt-ads">
                    <summary>
                        <i class="ph ph-caret-right"></i>
                        <span>{ i18n.t("episode.detected_ads") }</span>
                        <span class="tt-count">{ ads.len() }</span>
                    </summary>
                    { ad_accuracy(&i18n, ad_audio.as_ref(), *downloads_enabled && !detecting, press(true)) }
                    { for ads.iter().map(|seg| {
                        let id = seg.segment_id;
                        let skipping = matches!(seg.status.as_deref(), Some("active" | "confirmed"));
                        let detected = seg.detected();
                        let confirm = { let r = review.clone(); Callback::from(move |_: MouseEvent| r.emit((id, "confirmed"))) };
                        let deny = { let r = review.clone(); Callback::from(move |_: MouseEvent| r.emit((id, "rejected"))) };
                        html! {
                            <div class="ep-ad-review-row" key={format!("{}{id}", if detected { "" } else { "sb" })}>
                                <span class="ep-ad-review-range">
                                    { format!("{} – {}", format_time(seg.start_time as i32), format_time(seg.end_time as i32)) }
                                </span>
                                <span class={ if skipping { "ep-ad-status skipping" } else { "ep-ad-status kept" } }>
                                    { if skipping { i18n.t("episode.ad_skipping") } else { i18n.t("episode.ad_kept") } }
                                </span>
                                if !detected {
                                    <span class="ep-ad-source" title={i18n.t("episode.ad_from_sponsorblock")}>{ "SponsorBlock" }</span>
                                } else {
                                <button type="button" class="ep-ad-btn confirm" onclick={confirm} title={i18n.t("episode.ad_skip_this")} aria-label={i18n.t("episode.ad_skip_this")}>
                                    <i class="ph ph-check"></i>
                                </button>
                                <button type="button" class="ep-ad-btn deny" onclick={deny} title={i18n.t("episode.ad_keep_this")} aria-label={i18n.t("episode.ad_keep_this")}>
                                    <i class="ph ph-x"></i>
                                </button>
                                }
                            </div>
                        }
                    }) }
                </details>
            }
        </>
    };

    TranscriptTools {
        loaded: *loaded,
        generated: ai_complete,
        uploaded: (*uploaded).clone(),
        changes: *changes,
        newest: *newest,
        ad_ranges: ads.iter().map(|s| (s.start_time, s.end_time)).collect(),
        actions,
        has_actions,
        panels,
    }
}

/// How the ad times relate to what this user plays.
fn ad_accuracy(
    i18n: &crate::components::i18n::I18n,
    audio: Option<&AdAudio>,
    offer_download: bool,
    download: Callback<MouseEvent>,
) -> Html {
    let (ok, text) = match audio.map(|a| a.download.as_str()) {
        Some("match") => (true, "episode.ad_accuracy_match"),
        Some("mismatch") => (false, "episode.ad_accuracy_mismatch"),
        Some("none") => (false, "episode.ad_accuracy_streaming"),
        _ => return html! {},
    };
    html! {
        <div class={classes!("ep-ad-notice", ok.then_some("is-ok"))}>
            <i class={classes!("ph", if ok { "ph-check-circle" } else { "ph-warning" })}></i>
            <div class="ep-ad-notice-body">
                <span>{ i18n.t(text) }</span>
                if offer_download && text == "episode.ad_accuracy_streaming" {
                    <div class="ep-ad-notice-actions">
                        <button type="button" class="inbox-tool" onclick={download}>
                            <i class="ph ph-cloud-arrow-down"></i>{ i18n.t("episode.ad_detect_download_first") }
                        </button>
                    </div>
                }
            </div>
        </div>
    }
}

/// "<episode title> - transcript.<ext>", with characters file systems reject replaced.
fn transcript_file_name(title: &str, episode_id: i32, ext: &str) -> String {
    let clean: String = title
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '_' } else { c })
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        format!("episode-{} - transcript.{}", episode_id, ext)
    } else {
        format!("{} - transcript.{}", clean, ext)
    }
}
