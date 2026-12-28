//! Asking about transcripts, outside its own page: whether it exists at all, and the entries on
//! the search, episode and podcast pages. Every one of them shows nothing unless the server says
//! it's ready, which takes AI being on and a language model that answers.

use crate::components::context::{NotificationState, UIState};
use crate::components::gen_components::{FallbackImage, DEFAULT_EPISODE_ART};
use crate::components::gen_funcs::{format_date, format_time_rm_hour};
use crate::components::i18n::{use_translation, I18n};
use crate::components::labels::{creds, use_signed_in};
use crate::components::modal::Modal;
use crate::components::transcript_hits::play_from;
use crate::requests::ask_req::{self, AskEpisode, AskError, CatchUp, Chapters, Summary};
use crate::requests::episode::Episode;
use crate::requests::notify::toast_error;
use crate::requests::pod_req::{call_fetch_podcasting_2_data, call_get_ai_status_full, FetchPodcasting2DataRequest};
use gloo_events::EventListener;
use gloo_timers::callback::{Interval, Timeout};
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yew_router::history::{BrowserHistory, History};
use yew_router::prelude::use_location;
use yewdux::prelude::*;

/// Whether the feature exists on this server right now.
#[derive(Clone, PartialEq, Default, Store)]
pub struct AskState {
    pub ready: bool,
    /// The model runs on another server.
    pub remote: bool,
    /// Who the two above were looked up for; None before the first answer.
    pub known_for: Option<(String, i32)>,
    /// A question typed elsewhere, for the page to ask when it opens. Never taken from a link.
    pub pending: Option<String>,
}

/// The server refused: hide everything at once.
pub fn gone() {
    Dispatch::<AskState>::global().reduce_mut(|s| s.ready = false);
}

/// Ask the server again.
pub fn refresh() {
    let Some((server, api_key, user_id)) = creds() else { return };
    spawn_local(async move {
        // No answer at all says nothing about AI; keep what's known.
        let Ok(status) = call_get_ai_status_full(&server, &Some(api_key)).await else { return };
        // Signed out or switched accounts in the meantime.
        if !creds().is_some_and(|(s, _, u)| s == server && u == user_id) {
            return;
        }
        let next = (status.ask_ready, status.ask_remote, Some((server, user_id)));
        let dispatch = Dispatch::<AskState>::global();
        let now = dispatch.get();
        if (now.ready, now.remote, now.known_for.clone()) != next {
            dispatch.reduce_mut(|s| (s.ready, s.remote, s.known_for) = next);
        }
    });
}

#[hook]
pub fn use_ask_ready() -> bool {
    *use_selector(|s: &AskState| s.ready)
}

/// Keeps [`AskState`] true: looked up on sign-in, on every page change, when the window gets
/// attention again and, while the feature is showing, regularly.
#[function_component(AskWatcher)]
pub fn ask_watcher() -> Html {
    let signed_in = use_signed_in();
    let path = use_location().map(|l| l.path().to_string()).unwrap_or_default();
    use_effect_with(((*signed_in).clone(), path), |(signed_in, _)| {
        if signed_in.is_none() {
            Dispatch::<AskState>::global().set(AskState::default());
        } else {
            refresh();
        }
    });
    use_effect_with((), |_| {
        let window = web_sys::window().unwrap();
        let focus = EventListener::new(&window, "focus", |_| refresh());
        let mut ticks = 0u32;
        let interval = Interval::new(10_000, move || {
            ticks += 1;
            let on_page = web_sys::window().and_then(|w| w.location().pathname().ok()).is_some_and(|p| p == "/ask");
            if Dispatch::<AskState>::global().get().ready && (on_page || ticks % 6 == 0) {
                refresh();
            }
        });
        move || drop((focus, interval))
    });
    html! {}
}

pub fn error_text(i18n: &I18n, e: &AskError) -> String {
    match e {
        AskError::Refused(Some(message)) => message.clone(),
        _ => i18n.t("ask.request_failed"),
    }
}

/// What a failed question or summary shows, from the server's code.
pub fn failure_text(i18n: &I18n, code: Option<&str>) -> String {
    i18n.t(match code {
        Some("unreachable") => "ask.failed_unreachable",
        Some("refused") => "ask.failed_refused",
        Some("timeout") => "ask.failed_timeout",
        Some("stopped" | "interrupted") => "ask.failed_stopped",
        _ => "ask.failed",
    })
}

pub fn stage_text(i18n: &I18n, stage: Option<&str>) -> String {
    i18n.t(match stage {
        Some("waiting") => "ask.stage_waiting",
        Some("searching") => "ask.stage_searching",
        Some("writing") => "ask.stage_writing",
        Some("checking") => "ask.stage_checking",
        _ => "ask.stage_reading",
    })
}

#[derive(Properties, PartialEq)]
pub struct RemoteNoticeProps {
    /// What is sent, as a translation key.
    #[prop_or("ask.remote_notice")]
    pub text: &'static str,
}

/// Said wherever something can be asked while the model runs elsewhere.
#[function_component(RemoteNotice)]
pub fn remote_notice(props: &RemoteNoticeProps) -> Html {
    let (i18n, _) = use_translation();
    let remote = use_selector(|s: &AskState| s.remote);
    html! {
        if *remote {
            <p class="ask-notice"><i class="ph ph-cloud-arrow-up"></i><span>{ i18n.t(props.text) }</span></p>
        }
    }
}

/// As the player wants it.
pub fn playable(e: &AskEpisode) -> Episode {
    Episode {
        episodeid: e.episode_id,
        podcastid: e.podcast_id,
        episodetitle: e.title.clone(),
        podcastname: e.podcast.clone(),
        episodeartwork: e.artwork.clone(),
        artworkurl: e.artwork.clone(),
        episodeurl: e.audio_url.clone(),
        episodeduration: e.duration as i32,
        episodepubdate: e.published.clone(),
        downloaded: e.downloaded,
        ..Default::default()
    }
}

pub fn date_of(e: &AskEpisode) -> String {
    if e.published.is_empty() { String::new() } else { format_date(&e.published) }
}

fn open(url: String) -> Callback<MouseEvent> {
    Callback::from(move |e: MouseEvent| {
        e.prevent_default();
        BrowserHistory::new().push(url.clone());
    })
}

/// On the search page: ask what was typed instead of looking for the words.
#[derive(Properties, PartialEq)]
pub struct AskSearchEntryProps {
    pub query: AttrValue,
}

#[function_component(AskSearchEntry)]
pub fn ask_search_entry(props: &AskSearchEntryProps) -> Html {
    let (i18n, _) = use_translation();
    if !use_ask_ready() {
        return html! {};
    }
    let query = props.query.trim().to_string();
    let onclick = {
        let query = query.clone();
        Callback::from(move |_: MouseEvent| {
            let pending = (!query.is_empty()).then(|| query.clone());
            Dispatch::<AskState>::global().reduce_mut(|s| s.pending = pending);
            BrowserHistory::new().push("/ask");
        })
    };
    html! {
        <button type="button" class="ask-entry" {onclick}>
            <span class="ask-entry-icon"><i class="ph ph-chats-circle"></i></span>
            <span class="ask-entry-text">
                <strong>{ i18n.t("ask.title") }</strong>
                <span>{ if query.is_empty() { i18n.t("ask.search_hint") } else { format!("“{query}”") } }</span>
            </span>
            <i class="ph ph-arrow-right"></i>
        </button>
    }
}

/// Call `f` in a while, dropping the call before it.
#[hook]
pub fn use_poll(again: bool, f: Callback<()>, round: u32) {
    use_effect_with((again, round), move |(again, _)| {
        let timer = again.then(|| Timeout::new(1500, move || f.emit(())));
        move || drop(timer)
    });
}

#[derive(Properties, PartialEq)]
struct PointsProps {
    summary: Summary,
    /// Plays the episode from a time.
    on_seek: Callback<(f64, MouseEvent)>,
}

#[function_component(SummaryText)]
fn summary_text(props: &PointsProps) -> Html {
    let (i18n, _) = use_translation();
    html! {
        <>
            <p class="ask-summary">{ props.summary.summary.clone().unwrap_or_default() }</p>
            <ul class="ts-moments">
                { for props.summary.points.iter().map(|p| {
                    let time = p.start.map(|t| {
                        let on_seek = props.on_seek.clone();
                        html! {
                            <button type="button" class="ts-moment-time" title={i18n.t("ask.play_from")}
                                onclick={Callback::from(move |e: MouseEvent| on_seek.emit((t, e)))}>
                                <i class="ph ph-play"></i>{ format_time_rm_hour(t as i32) }
                            </button>
                        }
                    });
                    html! {
                        <li class="ts-moment">{ time.unwrap_or_default() }<span class="ts-moment-text">{ &p.text }</span></li>
                    }
                }) }
            </ul>
        </>
    }
}

pub fn progress(i18n: &I18n, stage: Option<&str>, progress: f64) -> Html {
    html! {
        <div class="ask-working" role="status">
            <i class="ph ph-circle-notch ts-spin"></i>
            <span>{ stage_text(i18n, stage) }</span>
            if progress > 0.0 {
                <span class="ask-bar"><span style={format!("width:{:.0}%", progress.clamp(0.0, 1.0) * 100.0)}></span></span>
            }
        </div>
    }
}

/// Tell the page whether a section has anything to show, and that it hasn't once it is gone.
#[hook]
fn use_offer(offer: bool, on_offer: &Callback<bool>) {
    use_effect_with((offer, on_offer.clone()), |(offer, on_offer)| {
        on_offer.emit(*offer);
        let on_offer = on_offer.clone();
        move || on_offer.emit(false)
    });
}

#[derive(Properties, PartialEq)]
pub struct EpisodeSummaryProps {
    pub episode_id: i32,
    pub on_seek: Callback<(f64, MouseEvent)>,
    /// Told whether there is anything to show.
    #[prop_or_default]
    pub on_offer: Callback<bool>,
}

/// On the episode page: its summary, or a way to get one, and a way to ask about it. Only for
/// episodes with a transcript.
#[function_component(EpisodeSummary)]
pub fn episode_summary(props: &EpisodeSummaryProps) -> Html {
    let (i18n, _) = use_translation();
    let ready = use_ask_ready();
    let summary = use_state(|| None::<Summary>);
    let round = use_state(|| 0u32);
    let id = props.episode_id;

    let load = {
        let (summary, round) = (summary.clone(), round.clone());
        Callback::from(move |_: ()| {
            let (summary, round) = (summary.clone(), round.clone());
            spawn_local(async move {
                if let Ok(s) = ask_req::call_get_summary(id).await {
                    summary.set(Some(s));
                }
                round.set(*round + 1);
            });
        })
    };
    {
        let (load, summary) = (load.clone(), summary.clone());
        use_effect_with((id, ready), move |(_, ready)| {
            summary.set(None);
            if *ready {
                load.emit(());
            }
        });
    }
    use_poll(ready && summary.as_ref().is_some_and(|s| s.status == "running"), load, *round);

    let shown = (*summary).clone().filter(|s| ready && s.episode_id == id && s.status != "no_transcript");
    use_offer(shown.is_some(), &props.on_offer);
    let Some(s) = shown else {
        return html! {};
    };
    let start = {
        let (summary, i18n) = (summary.clone(), i18n.clone());
        Callback::from(move |_: MouseEvent| {
            let (summary, i18n) = (summary.clone(), i18n.clone());
            spawn_local(async move {
                match ask_req::call_start_summary(id).await {
                    Ok(s) => summary.set(Some(s)),
                    Err(AskError::Gone) => {}
                    Err(e) => toast_error(&Dispatch::<NotificationState>::global(), error_text(&i18n, &e)),
                }
            });
        })
    };
    let ask = html! {
        <button type="button" class="inbox-tool ask-tool" onclick={open(format!("/ask?episode_id={id}"))}>
            <i class="ph ph-chats-circle"></i><span>{ i18n.t("ask.ask_episode") }</span>
        </button>
    };
    html! {
        <section class="ask-card">
            <header class="ask-card-head">
                <h3><i class="ph ph-article"></i>{ i18n.t("ask.summary") }</h3>
                <div class="ask-card-tools">
                    if s.status == "none" || s.status == "failed" {
                        <button type="button" class="inbox-tool ask-tool" onclick={start}>
                            <i class="ph ph-text-align-left"></i>
                            <span>{ i18n.t(if s.status == "failed" { "ask.try_again" } else { "ask.summarise" }) }</span>
                        </button>
                    }
                    { ask }
                </div>
            </header>
            { match s.status.as_str() {
                "ready" => html! {
                    <>
                        <SummaryText summary={s.clone()} on_seek={props.on_seek.clone()} />
                        <p class="ask-fine">{ i18n.t(if s.source.as_deref() == Some("upload") { "ask.summary_yours" } else { "ask.summary_note" }) }</p>
                    </>
                },
                "running" => progress(&i18n, s.stage.as_deref(), s.progress),
                "failed" => html! { <p class="ask-fine">{ failure_text(&i18n, s.error.as_deref()) }</p> },
                _ => html! { <><p class="ask-fine">{ i18n.t("ask.summary_hint") }</p><RemoteNotice /></> },
            } }
        </section>
    }
}

/// Show the chapters that were just made, on the page and in the player.
async fn show_chapters(episode_id: i32, on_page: impl Fn() -> bool) {
    let Some((server, api_key, user_id)) = creds() else { return };
    let request = FetchPodcasting2DataRequest { episode_id, user_id };
    let Ok(data) = call_fetch_podcasting_2_data(&server, &Some(api_key), &request).await else { return };
    let on_page = on_page();
    Dispatch::<UIState>::global().reduce_mut(|state| {
        if state.currently_playing.as_ref().is_some_and(|c| c.episode_id == episode_id) {
            state.episode_chapters = Some(data.chapters.clone());
        }
        if on_page {
            state.episode_page_chapters = Some(data.chapters);
            state.episode_page_chapters_from = data.chapters_source;
            state.episode_page_chapters_approximate = data.chapters_approximate;
        }
    });
}

#[derive(Properties, PartialEq)]
pub struct EpisodeChaptersProps {
    pub episode_id: i32,
    /// The episode shows chapters made from its transcript; otherwise it has none.
    #[prop_or_default]
    pub made: bool,
    /// Their times may be off.
    #[prop_or_default]
    pub approximate: bool,
    /// Told whether there is anything to show.
    #[prop_or_default]
    pub on_offer: Callback<bool>,
}

/// On the episode page: a way to get chapters for an episode without, or what to know about the
/// ones made for it. Only for episodes with a transcript.
#[function_component(EpisodeChapters)]
pub fn episode_chapters(props: &EpisodeChaptersProps) -> Html {
    let (i18n, _) = use_translation();
    let ready = use_ask_ready();
    let chapters = use_state(|| None::<Chapters>);
    let round = use_state(|| 0u32);
    let here = use_mut_ref(|| true);
    let id = props.episode_id;
    {
        let here = here.clone();
        use_effect_with((), move |_| move || *here.borrow_mut() = false);
    }

    let load = {
        let (chapters, round, here) = (chapters.clone(), round.clone(), here.clone());
        Callback::from(move |_: ()| {
            let (chapters, round, here) = (chapters.clone(), round.clone(), here.clone());
            spawn_local(async move {
                if let Ok(now) = ask_req::call_get_chapters(id).await {
                    let was_running = chapters.as_ref().is_some_and(|c| c.status == "running");
                    if was_running && now.status == "ready" {
                        show_chapters(id, || *here.borrow()).await;
                    }
                    chapters.set(Some(now));
                }
                round.set(*round + 1);
            });
        })
    };
    {
        let load = load.clone();
        use_effect_with((id, ready), move |(_, ready)| {
            if *ready {
                load.emit(());
            }
        });
    }
    use_poll(ready && chapters.as_ref().is_some_and(|c| c.status == "running"), load, *round);

    let start = {
        let (chapters, i18n, again) = (chapters.clone(), i18n.clone(), props.made);
        Callback::from(move |_: MouseEvent| {
            let (chapters, i18n) = (chapters.clone(), i18n.clone());
            spawn_local(async move {
                match ask_req::call_make_chapters(id, again).await {
                    Ok(now) => chapters.set(Some(now)),
                    Err(AskError::Gone) => {}
                    Err(e) => toast_error(&Dispatch::<NotificationState>::global(), error_text(&i18n, &e)),
                }
            });
        })
    };
    let now = (*chapters).clone().filter(|c| ready && c.status != "no_transcript");
    use_offer(now.is_some(), &props.on_offer);
    let running = now.as_ref().filter(|c| c.status == "running").map(|c| progress(&i18n, c.stage.as_deref(), c.progress));
    let failed = now.as_ref().filter(|c| c.status == "failed").map(|c| failure_text(&i18n, c.error.as_deref()));
    let button = |label: String| html! {
        <button type="button" class="inbox-tool ask-tool" onclick={start.clone()}>
            <i class="ph ph-list-numbers"></i><span>{ label }</span>
        </button>
    };
    if props.made {
        return html! {
            <div class="ask-chapters">
                <p class="ask-fine">
                    { i18n.t("ask.chapters_note") }
                    if props.approximate { {" "}{ i18n.t("ask.chapters_approximate") } }
                </p>
                if let Some(running) = running {
                    { running }
                } else if now.is_some() {
                    if let Some(failed) = failed { <p class="ask-fine">{ failed }</p> }
                    { button(i18n.t("ask.chapters_again")) }
                }
            </div>
        };
    }
    let Some(now) = now else { return html! {} };
    let idle = now.status == "none" || now.status == "failed";
    html! {
        <section class="ask-card">
            <header class="ask-card-head">
                <h3><i class="ph ph-list-numbers"></i>{ i18n.t("audio.chapters") }</h3>
                <div class="ask-card-tools">
                    if idle { { button(i18n.t(if failed.is_some() { "ask.try_again" } else { "ask.make_chapters" })) } }
                </div>
            </header>
            if let Some(running) = running {
                { running }
            } else if let Some(failed) = failed {
                <p class="ask-fine">{ failed }</p>
            } else if idle {
                <p class="ask-fine">{ i18n.t("ask.chapters_hint") }</p>
                <RemoteNotice />
            }
        </section>
    }
}

#[derive(Properties, PartialEq)]
pub struct PodcastAskProps {
    pub podcast_id: i32,
}

/// On the podcast page: catch up on unplayed episodes, or ask about the podcast.
#[function_component(PodcastAsk)]
pub fn podcast_ask(props: &PodcastAskProps) -> Html {
    let (i18n, _) = use_translation();
    let showing = use_state(|| false);
    if !use_ask_ready() {
        return html! {};
    }
    let id = props.podcast_id;
    let show = |on: bool| {
        let showing = showing.clone();
        move || showing.set(on)
    };
    html! {
        <div class="ask-podcast">
            <button type="button" class="inbox-tool ask-tool" onclick={let show = show(true); Callback::from(move |_: MouseEvent| show())}>
                <i class="ph ph-fast-forward"></i><span>{ i18n.t("ask.catch_up") }</span>
            </button>
            <button type="button" class="inbox-tool ask-tool" onclick={open(format!("/ask?podcast_id={id}"))}>
                <i class="ph ph-chats-circle"></i><span>{ i18n.t("ask.ask_podcast") }</span>
            </button>
            if *showing {
                <CatchUpModal podcast_id={id} on_close={let show = show(false); Callback::from(move |_: ()| show())} />
            }
        </div>
    }
}

#[derive(Properties, PartialEq)]
struct CatchUpProps {
    podcast_id: i32,
    on_close: Callback<()>,
}

#[function_component(CatchUpModal)]
fn catch_up_modal(props: &CatchUpProps) -> Html {
    let (i18n, _) = use_translation();
    let view = use_state(|| None::<CatchUp>);
    let round = use_state(|| 0u32);
    let failed = use_state(|| None::<String>);
    let id = props.podcast_id;
    let load = {
        let (view, round, failed, i18n) = (view.clone(), round.clone(), failed.clone(), i18n.clone());
        Callback::from(move |_: ()| {
            let (view, round, failed, i18n) = (view.clone(), round.clone(), failed.clone(), i18n.clone());
            spawn_local(async move {
                match ask_req::call_get_catch_up(id).await {
                    Ok(v) => {
                        failed.set(None);
                        view.set(Some(v));
                    }
                    Err(e) => failed.set(Some(error_text(&i18n, &e))),
                }
                round.set(*round + 1);
            });
        })
    };
    {
        let load = load.clone();
        use_effect_with(id, move |_| load.emit(()));
    }
    let with = |status: &str| view.as_ref().map_or(0, |v| v.episodes.iter().filter(|e| e.summary.status == status).count());
    let (running, missing) = (with("running"), with("none") + with("failed"));
    use_poll(running > 0, load, *round);

    let start = {
        let (view, failed, i18n) = (view.clone(), failed.clone(), i18n.clone());
        Callback::from(move |_: MouseEvent| {
            let (view, failed, i18n) = (view.clone(), failed.clone(), i18n.clone());
            spawn_local(async move {
                match ask_req::call_start_catch_up(id).await {
                    Ok(v) => {
                        failed.set(None);
                        view.set(Some(v));
                    }
                    Err(e) => failed.set(Some(error_text(&i18n, &e))),
                }
            });
        })
    };
    let footer = (missing > 0 && running == 0).then(|| html! {
        <button type="button" class="pm-btn pm-btn--primary" onclick={start}>
            <i class="ph ph-text-align-left"></i>
            { if missing == 1 { i18n.t("ask.summarise_one") } else { i18n.t("ask.summarise_many").replace("{count}", &missing.to_string()) } }
        </button>
    });
    let episode = |e: &ask_req::CatchUpEpisode| {
        let on_seek = {
            let episode = playable(&e.episode);
            Callback::from(move |(t, ev): (f64, MouseEvent)| play_from(episode.clone(), t, ev))
        };
        let s = &e.summary;
        html! {
            <article class="ask-catch" key={e.episode.episode_id}>
                <header class="ask-source-head">
                    <FallbackImage size={Some(128)} src={e.episode.artwork.clone()} fallback={DEFAULT_EPISODE_ART} alt="" class="ask-source-art" />
                    <div>
                        <button type="button" class="ln-group-title" onclick={open(format!("/episode?episode_id={}", e.episode.episode_id))}>{ &e.episode.title }</button>
                        <span class="ln-group-podcast">{ date_of(&e.episode) }</span>
                    </div>
                </header>
                { match s.status.as_str() {
                    "ready" => html! { <SummaryText summary={s.clone()} {on_seek} /> },
                    "running" => progress(&i18n, s.stage.as_deref(), s.progress),
                    "failed" => html! { <p class="ask-fine">{ failure_text(&i18n, s.error.as_deref()) }</p> },
                    "no_transcript" => html! { <p class="ask-fine">{ i18n.t("ask.no_transcript") }</p> },
                    _ => html! { <p class="ask-fine">{ i18n.t("ask.no_summary_yet") }</p> },
                } }
            </article>
        }
    };
    html! {
        <Modal title={i18n.t("ask.catch_up")} subtitle={Some(AttrValue::from(i18n.t("ask.catch_up_hint")))} icon={Some(AttrValue::from("ph-fast-forward"))}
            on_close={props.on_close.clone()} {footer}>
            if let Some(message) = &*failed {
                <p class="ask-error" role="alert">{ message }</p>
            }
            if missing > 0 {
                <RemoteNotice />
            }
            { match &*view {
                None if failed.is_none() => html! { <div class="ts-skeleton"><div class="ts-skeleton-row"></div><div class="ts-skeleton-row"></div></div> },
                None => html! {},
                Some(v) if v.episodes.is_empty() => html! { <p class="ask-fine">{ i18n.t("ask.all_caught_up") }</p> },
                Some(v) => html! { { for v.episodes.iter().map(episode) } },
            } }
        </Modal>
    }
}
