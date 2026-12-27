//! Ask about the transcripts of one's podcasts: a question, an answer whose every sentence links
//! to where it was said, follow-ups, and earlier conversations.

use crate::components::app_drawer::App_drawer;
use crate::components::ask::{date_of, error_text, failure_text, playable, stage_text, AskState, RemoteNotice};
use crate::components::audio_player_bar::AudioPlayerBar;
use crate::components::context::NotificationState;
use crate::components::gen_components::{FallbackImage, Search_nav, UseScrollToTop, DEFAULT_EPISODE_ART};
use crate::components::gen_funcs::format_time_rm_hour;
use crate::components::i18n::{use_translation, I18n};
use crate::components::labels::creds;
use crate::components::loading::Loading;
use crate::components::modal::ConfirmModal;
use crate::components::podcast_picker::PodcastPicker;
use crate::components::transcript_hits::play_from;
use crate::pages::not_found::NotFound;
use crate::requests::ask_req::{self, Answer, AskError, NewQuestion, Question, Source, ThreadInfo};
use crate::requests::notify::toast_error;
use crate::requests::pod_req::{call_get_episode_metadata, call_get_podcasts, EpisodeRequest, Podcast};
use gloo_timers::callback::Timeout;
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yew_router::history::{BrowserHistory, History};
use yew_router::prelude::use_location;
use yewdux::prelude::*;

const MAX_CHARS: usize = 500;

/// The page while the feature exists; otherwise whatever an unknown address shows.
#[function_component(Ask)]
pub fn ask() -> Html {
    let state = use_selector(|s: &AskState| (s.ready, s.known_for.is_some()));
    match *state {
        (true, _) => html! { <AskPage /> },
        (false, true) => html! { <NotFound /> },
        (false, false) => html! { <Loading /> },
    }
}

fn param(query: &str, name: &str) -> Option<i32> {
    query.trim_start_matches('?').split('&').find_map(|p| p.strip_prefix(name)?.strip_prefix('=')?.parse().ok())
}

/// Where a cited line can be read: its episode, at that time, in the transcript.
pub fn source_link(s: &Source) -> String {
    match s.start {
        Some(t) => format!("/episode?episode_id={}&t={}", s.episode_id, t.floor() as i64),
        None => format!("/episode?episode_id={}", s.episode_id),
    }
}

/// The cited episodes in the order the answer first cites them, each with its sources' numbers.
pub fn by_episode(answer: &Answer) -> Vec<(i32, Vec<usize>)> {
    let mut out: Vec<(i32, Vec<usize>)> = Vec::new();
    for (i, s) in answer.sources.iter().enumerate() {
        match out.iter_mut().find(|(id, _)| *id == s.episode_id) {
            Some((_, numbers)) => numbers.push(i),
            None => out.push((s.episode_id, vec![i])),
        }
    }
    for (_, numbers) in &mut out {
        numbers.sort_by(|a, b| answer.sources[*a].start.unwrap_or(0.0).total_cmp(&answer.sources[*b].start.unwrap_or(0.0)));
    }
    out
}

fn time_button(answer: &Answer, index: usize, i18n: &I18n) -> Html {
    let Some(source) = answer.sources.get(index) else { return html! {} };
    let Some(episode) = answer.episodes.iter().find(|e| e.episode_id == source.episode_id) else { return html! {} };
    match source.start {
        Some(t) => {
            let play = playable(episode);
            html! {
                <button type="button" class="ts-moment-time" title={format!("{}: {}", i18n.t("ask.play_from"), episode.title)}
                    aria-label={format!("{} {}, {}", i18n.t("ask.play_from"), format_time_rm_hour(t as i32), episode.title)}
                    onclick={Callback::from(move |e: MouseEvent| play_from(play.clone(), t, e))}>
                    <i class="ph ph-play"></i>{ format_time_rm_hour(t as i32) }
                </button>
            }
        }
        None => {
            let link = source_link(source);
            html! {
                <button type="button" class="ts-moment-time" title={episode.title.clone()} aria-label={episode.title.clone()}
                    onclick={Callback::from(move |_: MouseEvent| BrowserHistory::new().push(link.clone()))}>
                    <i class="ph ph-quotes"></i>
                </button>
            }
        }
    }
}

fn claims_view(a: &Answer, i18n: &I18n) -> Html {
    html! {
        <div class="ask-answer">
            { for a.claims.iter().map(|c| html! {
                <p>
                    { &c.text }{ " " }
                    <span class="ask-cites">{ for c.sources.iter().map(|n| time_button(a, n - 1, i18n)) }</span>
                </p>
            }) }
        </div>
    }
}

fn sources_view(a: &Answer, title: &str, i18n: &I18n) -> Html {
    html! {
        <div class="ask-sources">
            <h4>{ i18n.t(title) }</h4>
            { for by_episode(a).into_iter().map(|(id, numbers)| source_group(a, id, &numbers, i18n)) }
        </div>
    }
}

#[derive(Properties, PartialEq)]
struct AnswerProps {
    question: Question,
}

#[function_component(AnswerView)]
fn answer_view(props: &AnswerProps) -> Html {
    let (i18n, _) = use_translation();
    let q = &props.question;
    let body = match (q.status.as_str(), &q.answer) {
        ("running", _) => html! {
            <>
                <div class="ask-working" role="status">
                    <i class="ph ph-circle-notch ts-spin"></i><span>{ stage_text(&i18n, q.stage.as_deref()) }</span>
                </div>
                if let Some(a) = &q.so_far {
                    // Changes too often to be read out.
                    <div class="ask-so-far" aria-live="off">
                        if a.claims.is_empty() {
                            { sources_view(a, "ask.matches", &i18n) }
                        } else {
                            { claims_view(a, &i18n) }
                            { sources_view(a, "ask.sources", &i18n) }
                        }
                    </div>
                }
            </>
        },
        ("failed", _) => html! { <p class="ask-error">{ failure_text(&i18n, q.error.as_deref()) }</p> },
        (_, None) => html! {},
        (_, Some(a)) if a.claims.is_empty() => {
            let (title, text) = if a.nothing.as_deref() == Some("no_transcripts") {
                (i18n.t("ask.no_transcripts"), i18n.t("ask.no_transcripts_hint"))
            } else {
                let searched = i18n.t(if a.searched == 1 { "ask.searched_one" } else { "ask.searched_many" });
                (i18n.t("ask.nothing_found"), searched.replace("{count}", &a.searched.to_string()))
            };
            html! {
                <div class="ts-empty"><i class="ph ph-binoculars"></i><div><h4>{ title }</h4><p>{ text }</p></div></div>
            }
        }
        (_, Some(a)) => html! {
            <>
                { claims_view(a, &i18n) }
                { sources_view(a, "ask.sources", &i18n) }
            </>
        },
    };
    html! {
        <section class="ask-turn">
            <h2 class="ask-question">{ &q.question }</h2>
            { body }
        </section>
    }
}

fn source_group(answer: &Answer, episode_id: i32, numbers: &[usize], i18n: &I18n) -> Html {
    let Some(episode) = answer.episodes.iter().find(|e| e.episode_id == episode_id) else {
        return html! { <p class="ask-fine" key={episode_id}>{ i18n.t("ask.source_gone") }</p> };
    };
    let link = source_link(&answer.sources[numbers[0]]);
    let date = date_of(episode);
    html! {
        <article class="ask-source" key={episode_id}>
            <header class="ask-source-head">
                <FallbackImage size={Some(128)} src={episode.artwork.clone()} fallback={DEFAULT_EPISODE_ART} alt="" class="ask-source-art" />
                <div>
                    <button type="button" class="ln-group-title" onclick={Callback::from(move |_: MouseEvent| BrowserHistory::new().push(link.clone()))}>
                        { &episode.title }
                    </button>
                    <span class="ln-group-podcast">
                        { &episode.podcast }
                        if !date.is_empty() { { " · " }{ date } }
                    </span>
                </div>
            </header>
            <ul class="ts-moments">
                { for numbers.iter().map(|i| html! {
                    <li class="ts-moment">{ time_button(answer, *i, i18n) }<span class="ts-moment-text">{ &answer.sources[*i].text }</span></li>
                }) }
            </ul>
        </article>
    }
}

#[function_component(AskPage)]
fn ask_page() -> Html {
    let (i18n, _) = use_translation();
    let location = use_location();
    let query = location.map(|l| l.query_str().to_string()).unwrap_or_default();
    let thread_id = param(&query, "thread");
    let (link_podcast, link_episode) = (param(&query, "podcast_id"), param(&query, "episode_id"));

    let typed = use_state(String::new);
    let turns = use_state(Vec::<Question>::new);
    let loading = use_state(|| false);
    let sending = use_state(|| false);
    let threads = use_state(|| None::<Vec<ThreadInfo>>);
    let podcasts = use_state(Vec::<Podcast>::new);
    let podcast = use_state(|| None::<i32>);
    let episode_title = use_state(|| None::<String>);
    // Some(None) asks about deleting everything.
    let deleting = use_state(|| None::<Option<i32>>);
    let round = use_state(|| 0u32);
    // Answers about a conversation that isn't shown anymore are dropped.
    let shown = use_mut_ref(|| None::<i32>);
    let input = use_node_ref();
    let end = use_node_ref();

    let fail = {
        let i18n = i18n.clone();
        move |e: AskError| {
            if e != AskError::Gone {
                toast_error(&Dispatch::<NotificationState>::global(), error_text(&i18n, &e));
            }
        }
    };

    let load_threads = {
        let threads = threads.clone();
        move || {
            let threads = threads.clone();
            spawn_local(async move {
                threads.set(Some(ask_req::call_get_threads().await.unwrap_or_default()));
            });
        }
    };

    // The podcasts to choose from.
    {
        let podcasts = podcasts.clone();
        use_effect_with((), move |_| {
            spawn_local(async move {
                let Some((server, key, user)) = creds() else { return };
                if let Ok(mut list) = call_get_podcasts(&server, &Some(key), &user).await {
                    // Videos have no transcripts to ask about.
                    list.retain(|p| !p.feedurl.contains("youtube.com"));
                    list.sort_by_key(|p| p.podcastname.to_lowercase());
                    podcasts.set(list);
                }
            });
        });
    }

    // The conversation in the address, or a fresh start with the history below it.
    {
        let (turns, loading, shown, fail, podcast) = (turns.clone(), loading.clone(), shown.clone(), fail.clone(), podcast.clone());
        let load_threads = load_threads.clone();
        use_effect_with((thread_id, link_podcast), move |(thread_id, link_podcast)| {
            if *shown.borrow() == *thread_id && thread_id.is_some() {
                // The one just started here.
                return;
            }
            *shown.borrow_mut() = *thread_id;
            turns.set(Vec::new());
            podcast.set(*link_podcast);
            let Some(id) = *thread_id else {
                load_threads();
                return;
            };
            loading.set(true);
            spawn_local(async move {
                let result = ask_req::call_get_thread(id).await;
                if *shown.borrow() != Some(id) {
                    return;
                }
                loading.set(false);
                match result {
                    Ok(t) => turns.set(t.questions),
                    Err(AskError::NotFound) => BrowserHistory::new().replace("/ask"),
                    Err(e) => fail(e),
                }
            });
        });
    }

    // What the conversation, or the next question, is about.
    let scope_episode = turns.last().map_or(link_episode, |q| q.episode_id);
    let scope_podcast = turns.last().map_or(*podcast, |q| q.podcast_id);
    {
        let episode_title = episode_title.clone();
        use_effect_with(scope_episode, move |id| {
            episode_title.set(None);
            let Some(id) = *id else { return };
            spawn_local(async move {
                let Some((server, key, user)) = creds() else { return };
                let request = EpisodeRequest { episode_id: id, user_id: user, person_episode: false, is_youtube: false };
                if let Ok(e) = call_get_episode_metadata(&server, Some(key), &request).await {
                    episode_title.set(Some(e.episodetitle));
                }
            });
        });
    }

    // Follow a running question.
    let running = turns.iter().find(|q| q.status == "running").map(|q| q.ask_id);
    {
        let (turns, round, shown) = (turns.clone(), round.clone(), shown.clone());
        use_effect_with((running, *round), move |(running, _)| {
            let here = *shown.borrow();
            let timer = running.map(|id| {
                Timeout::new(800, move || {
                    spawn_local(async move {
                        let result = ask_req::call_get_question(id).await;
                        if *shown.borrow() != here {
                            return;
                        }
                        let mut now = (*turns).clone();
                        match result {
                            Ok(q) => {
                                if let Some(turn) = now.iter_mut().find(|t| t.ask_id == id) {
                                    *turn = q;
                                    turns.set(now);
                                }
                            }
                            Err(AskError::NotFound) => {
                                now.retain(|t| t.ask_id != id);
                                turns.set(now);
                            }
                            Err(_) => {}
                        }
                        round.set(*round + 1);
                    });
                })
            });
            move || drop(timer)
        });
    }
    {
        // Bring a new question into view.
        let end = end.clone();
        use_effect_with(turns.len(), move |n| {
            if let (true, Some(el)) = (*n > 1, end.cast::<web_sys::Element>()) {
                el.scroll_into_view_with_bool(false);
            }
        });
    }

    let send = {
        let (typed, turns, sending, shown, fail) = (typed.clone(), turns.clone(), sending.clone(), shown.clone(), fail.clone());
        Callback::from(move |text: String| {
            let text = text.trim().to_string();
            if text.is_empty() || *sending || running.is_some() {
                return;
            }
            sending.set(true);
            let (typed, turns, sending, shown, fail) = (typed.clone(), turns.clone(), sending.clone(), shown.clone(), fail.clone());
            let request = NewQuestion {
                question: text.clone(),
                podcast_id: scope_podcast,
                episode_id: scope_episode,
                thread_id: turns.last().map(|q| q.thread_id),
            };
            let here = *shown.borrow();
            spawn_local(async move {
                let result = ask_req::call_ask(&request).await;
                sending.set(false);
                // Whoever has gone elsewhere isn't pulled back; the question is in the history.
                let on_page = web_sys::window().and_then(|w| w.location().pathname().ok()).is_some_and(|p| p.ends_with("/ask"));
                if result.is_ok() && (!on_page || *shown.borrow() != here) {
                    return;
                }
                match result {
                    Ok(started) => {
                        typed.set(String::new());
                        let mut now = (*turns).clone();
                        now.push(Question {
                            ask_id: started.ask_id,
                            thread_id: started.thread_id,
                            question: text,
                            podcast_id: request.podcast_id,
                            episode_id: request.episode_id,
                            status: "running".to_string(),
                            ..Default::default()
                        });
                        turns.set(now);
                        if request.thread_id.is_none() {
                            *shown.borrow_mut() = Some(started.thread_id);
                            BrowserHistory::new().push(format!("/ask?thread={}", started.thread_id));
                        }
                    }
                    Err(e) => {
                        typed.set(text);
                        fail(e);
                    }
                }
            });
        })
    };

    // A question typed on the search page.
    {
        let send = send.clone();
        use_effect_with((), move |_| {
            let dispatch = Dispatch::<AskState>::global();
            if let Some(question) = dispatch.get().pending.clone() {
                dispatch.reduce_mut(|s| s.pending = None);
                send.emit(question);
            }
        });
    }

    let on_input = {
        let typed = typed.clone();
        Callback::from(move |e: InputEvent| typed.set(e.target_unchecked_into::<web_sys::HtmlTextAreaElement>().value()))
    };
    let on_key = {
        let (send, typed) = (send.clone(), typed.clone());
        Callback::from(move |e: KeyboardEvent| {
            if e.key() == "Enter" && !e.shift_key() && !e.is_composing() {
                e.prevent_default();
                send.emit((*typed).clone());
            }
        })
    };
    let on_submit = {
        let (send, typed) = (send.clone(), typed.clone());
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            send.emit((*typed).clone());
        })
    };
    let new_question = Callback::from(|_: MouseEvent| BrowserHistory::new().push("/ask"));
    let confirm_delete = {
        let (deleting, load_threads, fail) = (deleting.clone(), load_threads.clone(), fail.clone());
        Callback::from(move |_: ()| {
            let Some(which) = *deleting else { return };
            deleting.set(None);
            let (load_threads, fail) = (load_threads.clone(), fail.clone());
            spawn_local(async move {
                match ask_req::call_delete_threads(which).await {
                    Ok(()) if thread_id.is_some() => BrowserHistory::new().push("/ask"),
                    Ok(()) => load_threads(),
                    Err(e) => fail(e),
                }
            });
        })
    };

    let talking = !turns.is_empty() || thread_id.is_some();
    let scope_name = if scope_episode.is_some() {
        Some((*episode_title).clone().unwrap_or_default())
    } else {
        scope_podcast.map(|id| podcasts.iter().find(|p| p.podcastid == id).map(|p| p.podcastname.clone()).unwrap_or_default())
    };
    let scope = if let (Some(name), true) = (scope_name.clone(), talking || scope_episode.is_some()) {
        html! {
            <span class="ask-scope">
                <i class={if scope_episode.is_some() { "ph ph-waveform" } else { "ph ph-microphone-stage" }}></i>
                <span>{ name }</span>
                if !talking {
                    <button type="button" onclick={new_question.clone()} aria-label={i18n.t("ask.all_podcasts")} title={i18n.t("ask.all_podcasts")}><i class="ph ph-x"></i></button>
                }
            </span>
        }
    } else if talking {
        html! { <span class="ask-scope"><i class="ph ph-books"></i><span>{ i18n.t("ask.all_podcasts") }</span></span> }
    } else {
        let on_select = {
            let podcast = podcast.clone();
            Callback::from(move |id: Option<i32>| podcast.set(id))
        };
        html! { <PodcastPicker podcasts={(*podcasts).clone()} selected={*podcast} {on_select} label={i18n.t("ask.look_in")} /> }
    };

    let busy = *sending || running.is_some();
    let form = html! {
        <form class="ask-form" onsubmit={on_submit}>
            <textarea ref={input} rows={if talking { "1" } else { "2" }} maxlength={MAX_CHARS.to_string()} value={(*typed).clone()}
                oninput={on_input} onkeydown={on_key}
                placeholder={i18n.t(if talking { "ask.follow_up" } else { "ask.placeholder" })}
                aria-label={i18n.t(if talking { "ask.follow_up" } else { "ask.placeholder" })} />
            <div class="ask-form-row">
                { scope }
                <button type="submit" class="ask-send" disabled={busy || typed.trim().is_empty()} aria-label={i18n.t("ask.send")} title={i18n.t("ask.send")}>
                    <i class={if busy { "ph ph-circle-notch ts-spin" } else { "ph ph-arrow-up" }}></i>
                </button>
            </div>
        </form>
    };

    let history = match &*threads {
        _ if talking => html! {},
        None => html! {},
        Some(list) if list.is_empty() => html! {
            <ul class="ask-examples">
                { for ["ask.example_1", "ask.example_2", "ask.example_3"].iter().map(|key| {
                    let example = i18n.t(key);
                    let onclick = {
                        let (typed, example) = (typed.clone(), example.clone());
                        Callback::from(move |_: MouseEvent| typed.set(example.clone()))
                    };
                    html! { <li key={*key}><button type="button" {onclick}><i class="ph ph-quotes"></i>{ example }</button></li> }
                }) }
            </ul>
        },
        Some(list) => html! {
            <section class="ask-history">
                <header>
                    <h3>{ i18n.t("ask.earlier") }</h3>
                    <button type="button" class="ask-link" onclick={let deleting = deleting.clone(); Callback::from(move |_: MouseEvent| deleting.set(Some(None)))}>
                        { i18n.t("ask.delete_all") }
                    </button>
                </header>
                <ul>
                    { for list.iter().map(|t| {
                        let id = t.thread_id;
                        let deleting = deleting.clone();
                        let more = match t.questions {
                            ..=1 => None,
                            2 => Some(i18n.t("ask.one_follow_up")),
                            n => Some(i18n.t("ask.follow_ups").replace("{count}", &(n - 1).to_string())),
                        };
                        let details: Vec<String> = [t.about.clone(), more].into_iter().flatten().collect();
                        html! {
                            <li key={id}>
                                <button type="button" class="ask-history-open" onclick={Callback::from(move |_: MouseEvent| BrowserHistory::new().push(format!("/ask?thread={id}")))}>
                                    <span>{ &t.question }</span>
                                    if !details.is_empty() { <small>{ details.join(" · ") }</small> }
                                </button>
                                <button type="button" class="ln-icon-btn" aria-label={i18n.t("ask.delete")} title={i18n.t("ask.delete")}
                                    onclick={Callback::from(move |_: MouseEvent| deleting.set(Some(Some(id))))}>
                                    <i class="ph ph-trash"></i>
                                </button>
                            </li>
                        }
                    }) }
                </ul>
                <p class="ask-fine">{ i18n.t("ask.history_private") }</p>
            </section>
        },
    };

    html! {
        <>
        <div class="main-container">
            <Search_nav />
            <UseScrollToTop />
            <div class={classes!("ask-page", talking.then_some("is-talking"))}>
                if talking {
                    <div class="ask-bar-top">
                        <button type="button" class="inbox-tool ask-tool" onclick={new_question}>
                            <i class="ph ph-plus"></i><span>{ i18n.t("ask.new_question") }</span>
                        </button>
                        if let Some(id) = thread_id {
                            <button type="button" class="ln-icon-btn" aria-label={i18n.t("ask.delete")} title={i18n.t("ask.delete")}
                                onclick={let deleting = deleting.clone(); Callback::from(move |_: MouseEvent| deleting.set(Some(Some(id))))}>
                                <i class="ph ph-trash"></i>
                            </button>
                        }
                    </div>
                    if *loading { <Loading /> }
                    <div aria-live="polite">
                        { for turns.iter().map(|q| html! { <AnswerView key={q.ask_id} question={q.clone()} /> }) }
                    </div>
                    if !turns.is_empty() {
                        { form }
                        <p class="ask-fine">{ i18n.t("ask.check") }</p>
                    }
                    <div ref={end}></div>
                } else {
                    <div class="ask-hero">
                        <h1>{ i18n.t("ask.title") }</h1>
                        <p>{ i18n.t("ask.subtitle") }</p>
                    </div>
                    { form }
                    <RemoteNotice />
                    { history }
                }
            </div>
            if let Some(which) = *deleting {
                <ConfirmModal danger=true icon={Some(AttrValue::from("ph-trash"))}
                    title={i18n.t(if which.is_some() { "ask.delete_title" } else { "ask.delete_all_title" })}
                    message={Some(AttrValue::from(i18n.t("ask.delete_message")))}
                    confirm_label={i18n.t("ask.delete")} on_confirm={confirm_delete}
                    on_close={let deleting = deleting.clone(); Callback::from(move |_: ()| deleting.set(None))} />
            }
        </div>
        <App_drawer />
        <AudioPlayerBar />
        </>
    }
}
