//! "Add an episode from a link": paste a link, see what the server found, then save, queue or
//! play it. Everything shown comes from someone else's page, so it is only ever shown as text.

use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yew_router::history::{BrowserHistory, History};
use yewdux::prelude::*;

use crate::components::audio::on_play_click;
use crate::components::context::{AppState, UIState};
use crate::components::gen_components::FallbackImage;
use crate::components::gen_funcs::format_time;
use crate::components::i18n::use_translation;
use crate::components::modal::Modal;
use crate::requests::link_req::{call_find_linked_episode, keep_linked_episode, LinkResult, LinkedEpisode, OldServer};
use crate::components::in_inbox::{self, InboxState};
use crate::components::labels::refresh_inbox_count;
use crate::requests::inbox_req::{call_add_inbox, EpisodeRef};
use crate::requests::pod_req::{call_queue_episode, call_save_episode, QueuePodcastRequest, SavePodcastRequest};

#[derive(Clone, PartialEq)]
enum View {
    Asking,
    Looking,
    /// A translation key.
    Problem(&'static str),
    Nothing,
    Podcast,
    Episode(LinkedEpisode),
}

/// The day of an RFC 3339 date.
fn day(date: &Option<String>) -> Option<String> {
    let date = chrono::DateTime::parse_from_rfc3339(date.as_deref()?).ok()?;
    Some(date.format("%Y-%m-%d").to_string())
}

fn facts(e: &LinkedEpisode) -> String {
    let length = e.duration.filter(|d| *d > 0).map(|d| format_time(d));
    [day(&e.pub_date), length].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

fn error_key(error: &anyhow::Error) -> &'static str {
    if error.is::<OldServer>() {
        "link_episode.old_server"
    } else {
        "link_episode.failed"
    }
}

#[derive(Properties, PartialEq)]
pub struct LinkEpisodeButtonProps {
    #[prop_or("dsc-chip")]
    pub class: &'static str,
    #[prop_or_default]
    pub text_class: Option<&'static str>,
}

/// The button that opens the dialog.
#[function_component(LinkEpisodeButton)]
pub fn link_episode_button(props: &LinkEpisodeButtonProps) -> Html {
    let (i18n, _) = use_translation();
    let open = use_state(|| false);
    let show = {
        let open = open.clone();
        Callback::from(move |_: MouseEvent| open.set(true))
    };
    let hide = {
        let open = open.clone();
        Callback::from(move |_: ()| open.set(false))
    };
    html! {
        <>
            <button type="button" class={props.class} onclick={show} aria-label={i18n.t("link_episode.open")}>
                <i class="ph ph-link"></i><span class={props.text_class}>{ i18n.t("link_episode.open") }</span>
            </button>
            if *open {
                <LinkEpisodeModal on_close={hide} />
            }
        </>
    }
}

#[derive(Properties, PartialEq)]
pub struct LinkEpisodeModalProps {
    pub on_close: Callback<()>,
}

#[function_component(LinkEpisodeModal)]
pub fn link_episode_modal(props: &LinkEpisodeModalProps) -> Html {
    let (i18n, _) = use_translation();
    let link = use_state(String::new);
    let inbox_on = use_selector(|s: &InboxState| s.supported);
    use_effect_with((), |_| in_inbox::look_up(Vec::new()));
    let view = use_state(|| View::Asking);
    let found = use_state(LinkResult::default);
    let busy = use_state(|| false);
    // The translation keys of what was done with the episode, and of what went wrong.
    let done = use_state(Vec::<&'static str>::new);
    let action_error = use_state(|| None::<&'static str>);
    // Only the newest search may answer.
    let search_id = use_mut_ref(|| 0u32);
    let auth = use_selector(|s: &AppState| {
        (
            s.auth_details.as_ref().map(|a| a.server_name.clone()).unwrap_or_default(),
            s.auth_details.as_ref().and_then(|a| a.api_key.clone()).unwrap_or_default(),
            s.user_details.as_ref().map(|u| u.UserID).unwrap_or_default(),
        )
    });

    let on_input = {
        let link = link.clone();
        Callback::from(move |e: InputEvent| link.set(e.target_unchecked_into::<web_sys::HtmlInputElement>().value()))
    };
    let on_find = {
        let (link, view, found, done, action_error) = (link.clone(), view.clone(), found.clone(), done.clone(), action_error.clone());
        let (search_id, auth) = (search_id.clone(), auth.clone());
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            let url = link.trim().to_string();
            if url.is_empty() {
                return;
            }
            *search_id.borrow_mut() += 1;
            let mine = *search_id.borrow();
            view.set(View::Looking);
            done.set(Vec::new());
            action_error.set(None);
            let (view, found, search_id) = (view.clone(), found.clone(), search_id.clone());
            let (server, key, uid) = (*auth).clone();
            spawn_local(async move {
                let result = call_find_linked_episode(&server, &key, uid, &url).await;
                if *search_id.borrow() != mine {
                    return;
                }
                view.set(match &result {
                    Err(e) => View::Problem(error_key(e)),
                    Ok(r) => match (r.problem.as_deref(), r.kind.as_str(), r.episodes.first()) {
                        (Some("invalid"), ..) => View::Problem("link_episode.invalid"),
                        (Some("blocked"), ..) => View::Problem("link_episode.blocked"),
                        (Some(_), ..) => View::Problem("link_episode.unreachable"),
                        (_, "podcast", Some(_)) => View::Podcast,
                        (_, "episode", Some(episode)) => View::Episode(episode.clone()),
                        _ => View::Nothing,
                    },
                });
                found.set(result.unwrap_or_default());
            });
        })
    };

    // Keep the episode, then do `what` with it.
    let act = |what: &'static str| {
        let (busy, done, action_error, auth, view) = (busy.clone(), done.clone(), action_error.clone(), auth.clone(), view.clone());
        let on_close = props.on_close.clone();
        Callback::from(move |e: MouseEvent| {
            let View::Episode(episode) = (*view).clone() else { return };
            if *busy {
                return;
            }
            busy.set(true);
            action_error.set(None);
            let (busy, done, action_error, on_close) = (busy.clone(), done.clone(), action_error.clone(), on_close.clone());
            let (server, key, uid) = (*auth).clone();
            spawn_local(async move {
                let result = async {
                    let kept = keep_linked_episode(&server, &key, uid, &episode).await?;
                    let api_key = Some(key.clone());
                    match what {
                        "save" => {
                            let request = SavePodcastRequest { episode_id: kept.episodeid, user_id: uid, is_youtube: false };
                            call_save_episode(&server, &api_key, &request).await?;
                        }
                        "inbox" => {
                            call_add_inbox(&server, &key, &[EpisodeRef::from(&kept)]).await?;
                            refresh_inbox_count();
                        }
                        "queue" => {
                            let request = QueuePodcastRequest {
                                episode_id: kept.episodeid,
                                user_id: uid,
                                is_youtube: false,
                                playing_episode_id: None,
                                playing_is_youtube: None,
                                position: None,
                            };
                            call_queue_episode(&server, &api_key, &request).await?;
                        }
                        _ => {
                            let dispatch = Dispatch::<UIState>::global();
                            on_play_click(kept, key.clone(), uid, server.clone(), dispatch.clone(), dispatch.get(), false, false, None).emit(e);
                        }
                    }
                    Ok::<_, anyhow::Error>(())
                }
                .await;
                busy.set(false);
                match result {
                    Ok(()) if what == "play" => on_close.emit(()),
                    Ok(()) => {
                        let mut all = (*done).clone();
                        all.push(what);
                        done.set(all);
                    }
                    Err(e) => action_error.set(Some(error_key(&e))),
                }
            });
        })
    };

    let search_instead = {
        let on_close = props.on_close.clone();
        Callback::from(move |_: MouseEvent| {
            on_close.emit(());
            BrowserHistory::new().push("/discover");
        })
    };
    let search_on = crate::components::context::use_server_features().search;

    let body = match &*view {
        View::Asking => html! {},
        View::Looking => html! { <p class="pm-text">{ i18n.t("link_episode.finding") }</p> },
        View::Problem(key) => html! {
            <p class="pm-error" role="alert"><i class="ph ph-warning-circle"></i>{ i18n.t(key) }</p>
        },
        View::Nothing => html! {
            <div class="pm-callout">
                <i class="ph ph-binoculars"></i>
                <div>
                    <p class="pm-text"><strong>{ i18n.t("link_episode.nothing_title") }</strong></p>
                    <p class="pm-text">{ i18n.t("link_episode.nothing_message") }</p>
                    if search_on {
                        <button type="button" class="pm-btn link-ep-search" onclick={search_instead}>
                            <i class="ph ph-magnifying-glass"></i>{ i18n.t("link_episode.search") }
                        </button>
                    }
                </div>
            </div>
        },
        View::Podcast => html! {
            <>
                <p class="pm-text">{ i18n.t("link_episode.pick") }</p>
                <ul class="link-ep-list">
                    { for found.episodes.iter().map(|e| {
                        let onclick = {
                            let (view, episode, done) = (view.clone(), e.clone(), done.clone());
                            Callback::from(move |_: MouseEvent| {
                                done.set(Vec::new());
                                view.set(View::Episode(episode.clone()));
                            })
                        };
                        html! {
                            <li><button type="button" class="link-ep-row" {onclick}>
                                <span class="link-ep-title">{ &e.title }</span>
                                <span class="pm-hint">{ facts(e) }</span>
                            </button></li>
                        }
                    }) }
                </ul>
            </>
        },
        View::Episode(e) => {
            let back = (found.kind == "podcast").then(|| {
                let view = view.clone();
                let onclick = Callback::from(move |_: MouseEvent| view.set(View::Podcast));
                html! { <button type="button" class="pm-btn pm-btn--ghost link-ep-back" {onclick}><i class="ph ph-arrow-left"></i>{ i18n.t("link_episode.back") }</button> }
            });
            html! {
                <>
                    { back.unwrap_or_default() }
                    <div class="pm-card link-ep-found">
                        <FallbackImage size={Some(256)} src={e.artwork_url.clone().unwrap_or_default()} alt="" class="link-ep-art" />
                        <div class="link-ep-text">
                            <span class="link-ep-title">{ &e.title }</span>
                            if let Some(show) = &e.podcast_title {
                                <span class="pm-text">{ show }</span>
                            }
                            <span class="pm-hint">{ facts(e) }</span>
                        </div>
                    </div>
                    if let Some(description) = &e.description {
                        <p class="pm-text link-ep-desc">{ description }</p>
                    }
                    if e.feed_url.is_none() {
                        <p class="pm-hint">{ i18n.t("link_episode.standalone") }</p>
                    }
                    if let Some(key) = *action_error {
                        <p class="pm-error" role="alert"><i class="ph ph-warning-circle"></i>{ i18n.t(key) }</p>
                    }
                </>
            }
        }
    };

    let footer = matches!(&*view, View::Episode(_)).then(|| {
        let (saved, queued) = (done.contains(&"save"), done.contains(&"queue"));
        let in_inbox = done.contains(&"inbox");
        html! {
            <>
                <button type="button" class="pm-btn" onclick={act("play")} disabled={*busy}>
                    <i class="ph ph-play"></i>{ i18n.t("link_episode.play") }
                </button>
                <button type="button" class="pm-btn" onclick={act("queue")} disabled={*busy || queued}>
                    <i class={if queued { "ph ph-check" } else { "ph ph-queue" }}></i>
                    { i18n.t(if queued { "link_episode.queued" } else { "link_episode.queue" }) }
                </button>
                if *inbox_on {
                    <button type="button" class="pm-btn" onclick={act("inbox")} disabled={*busy || in_inbox}>
                        <i class={if in_inbox { "ph ph-check" } else { "ph ph-tray" }}></i>
                        { i18n.t(if in_inbox { "inbox.added" } else { "inbox.title" }) }
                    </button>
                }
                <button type="button" class="pm-btn pm-btn--primary" onclick={act("save")} disabled={*busy || saved}>
                    <i class={if saved { "ph ph-check" } else { "ph ph-bookmark-simple" }}></i>
                    { i18n.t(if saved { "link_episode.saved" } else { "link_episode.save" }) }
                </button>
            </>
        }
    });

    html! {
        <Modal title={i18n.t("link_episode.title")} subtitle={Some(AttrValue::from(i18n.t("link_episode.subtitle")))}
            icon={Some(AttrValue::from("ph-link"))} on_close={props.on_close.clone()} footer={footer}>
            <form class="pm-field" onsubmit={on_find}>
                <label class="pm-label" for="link-episode-url">{ i18n.t("link_episode.label") }</label>
                <div class="pm-row">
                    <input id="link-episode-url" class="pm-input" type="text" inputmode="url" autocomplete="off" spellcheck="false"
                        placeholder="https://" maxlength="4096" value={(*link).clone()} oninput={on_input} />
                    <button type="submit" class="pm-btn pm-btn--primary" disabled={link.trim().is_empty() || *view == View::Looking}>
                        { i18n.t("link_episode.find") }
                    </button>
                </div>
                <p class="pm-hint">{ i18n.t("link_episode.hint") }</p>
            </form>
            { body }
        </Modal>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::wasm_bindgen_test;

    #[wasm_bindgen_test]
    fn facts_show_what_is_known() {
        let mut e = LinkedEpisode { pub_date: Some("2026-03-01T23:00:00+00:00".into()), duration: Some(0), ..Default::default() };
        assert_eq!(facts(&e), "2026-03-01");
        e.duration = Some(3725);
        e.pub_date = Some("yesterday".into());
        assert_eq!(facts(&e), format_time(3725));
    }

    #[wasm_bindgen_test]
    fn an_old_server_is_told_apart() {
        assert_eq!(error_key(&OldServer.into()), "link_episode.old_server");
        assert_eq!(error_key(&anyhow::anyhow!("x")), "link_episode.failed");
    }
}
