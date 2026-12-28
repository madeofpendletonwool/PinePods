//! Settings: link podcasts to their Podcast Index entries, by searching or by id.

use super::ui::{cover, empty, field, heading, icon_button, item, loading, say, say_failed, use_account};
use crate::components::context::use_server_features;
use crate::components::i18n::use_translation;
use crate::components::modal::Modal;
use crate::requests::search_pods::{call_get_podcast_info, UnifiedPodcast};
use crate::requests::setting_reqs::{
    call_get_ignored_podcasts, call_get_unmatched_podcasts, call_ignore_podcast_index_id,
    call_update_podcast_index_id, UnmatchedPodcast,
};
use wasm_bindgen_futures::spawn_local;
use web_sys::HtmlInputElement;
use yew::prelude::*;

/// Podcasts shown before "Show all".
const SHOWN: usize = 8;

#[function_component(PodcastIndexMatching)]
pub fn podcast_index_matching() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    // Podcasts without an entry, and the ones set aside.
    let podcasts = use_state(|| None::<(Vec<UnmatchedPodcast>, Vec<UnmatchedPodcast>)>);
    let matching = use_state(|| None::<UnmatchedPodcast>);
    let all = use_state(|| false);
    let show_ignored = use_state(|| false);
    let reload = use_state(|| 0u32);

    {
        let (podcasts, failed) = (podcasts.clone(), i18n.t("podcast_index_matching.load_failed"));
        use_effect_with((account.clone(), *reload), move |(account, _)| {
            if let Some((server, key, user_id)) = account.clone() {
                spawn_local(async move {
                    let unmatched = call_get_unmatched_podcasts(server.clone(), key.clone(), user_id).await;
                    let ignored = call_get_ignored_podcasts(server, key, user_id).await;
                    match (unmatched, ignored) {
                        (Ok(unmatched), Ok(ignored)) => podcasts.set(Some((unmatched.podcasts, ignored.podcasts))),
                        (Err(e), _) | (_, Err(e)) => {
                            say_failed(&failed, e);
                            podcasts.set(Some(Default::default()));
                        }
                    }
                });
            }
        });
    }

    let on_ignore = {
        let (account, reload) = (account.clone(), reload.clone());
        let failed = i18n.t("podcast_index_matching.change_failed");
        Callback::from(move |(id, ignore): (i32, bool)| {
            let Some((server, key, user_id)) = account.clone() else { return };
            let (reload, failed) = (reload.clone(), failed.clone());
            spawn_local(async move {
                match call_ignore_podcast_index_id(server, key, user_id, id, ignore).await {
                    Ok(_) => reload.set(*reload + 1),
                    Err(e) => say_failed(&failed, e),
                }
            });
        })
    };

    let Some((unmatched, ignored)) = (*podcasts).clone() else { return loading() };
    let flip = |state: &UseStateHandle<bool>| {
        let state = state.clone();
        Callback::from(move |_: MouseEvent| state.set(!*state))
    };
    let author = |p: &UnmatchedPodcast| p.author.clone().unwrap_or_default();
    let unmatched_entry = |p: &UnmatchedPodcast| {
        let id = p.podcast_id;
        let on_match = {
            let (matching, podcast) = (matching.clone(), p.clone());
            Callback::from(move |_: MouseEvent| matching.set(Some(podcast.clone())))
        };
        item(cover(p.artwork_url.as_deref()), html! { { &p.podcast_name } }, html! { { author(p) } }, html! {
            <>
                <button type="button" class="pm-btn pm-btn--sm" onclick={on_match}>{ i18n.t("podcast_index_matching.match_btn") }</button>
                { icon_button("ph-eye-slash", i18n.t("podcast_index_matching.ignore"), false, on_ignore.reform(move |_| (id, true))) }
            </>
        })
    };
    let ignored_entry = |p: &UnmatchedPodcast| {
        let id = p.podcast_id;
        item(cover(p.artwork_url.as_deref()), html! { { &p.podcast_name } }, html! { { author(p) } },
            icon_button("ph-arrow-counter-clockwise", i18n.t("podcast_index_matching.restore"), false, on_ignore.reform(move |_| (id, false))))
    };
    let shown = if *all { unmatched.len() } else { SHOWN };
    let close = {
        let matching = matching.clone();
        Callback::from(move |_: ()| matching.set(None))
    };
    let on_matched = {
        let (matching, reload) = (matching.clone(), reload.clone());
        Callback::from(move |_: ()| {
            matching.set(None);
            reload.set(*reload + 1);
        })
    };
    html! {
        <>
            if let Some(podcast) = (*matching).clone() {
                <MatchDialog {podcast} {on_matched} on_close={close} />
            }
            if unmatched.is_empty() {
                { empty("ph-check-circle", i18n.t("podcast_index_matching.all_podcasts_matched")) }
            } else {
                <div class="st-list">{ for unmatched.iter().take(shown).map(unmatched_entry) }</div>
                if unmatched.len() > SHOWN {
                    <button type="button" class="st-more" onclick={flip(&all)}>
                        if *all {
                            { i18n.t("rss_feeds.show_less") }<i class="ph ph-caret-up"></i>
                        } else {
                            { format!("{} ({})", i18n.t("rss_feeds.show_more"), unmatched.len() - SHOWN) }<i class="ph ph-caret-down"></i>
                        }
                    </button>
                }
            }
            if !ignored.is_empty() {
                { heading(format!("{} ({})", i18n.t("podcast_index_matching.ignored_podcasts"), ignored.len()), None, html! {
                    <button type="button" class="pm-btn pm-btn--sm pm-btn--ghost" onclick={flip(&show_ignored)}>
                        { i18n.t(if *show_ignored { "podcast_index_matching.hide" } else { "podcast_index_matching.show" }) }
                    </button>
                }) }
                if *show_ignored { <div class="st-list">{ for ignored.iter().map(ignored_entry) }</div> }
            }
        </>
    }
}

#[derive(Properties, PartialEq)]
struct MatchDialogProps {
    podcast: UnmatchedPodcast,
    on_matched: Callback<()>,
    on_close: Callback<()>,
}

#[function_component(MatchDialog)]
fn match_dialog(props: &MatchDialogProps) -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let search_on = use_server_features().search;
    // What was typed last: words to search for, or an entry's id.
    let words = use_state(|| props.podcast.podcast_name.clone());
    let index_id = use_state(String::new);
    // The search that is asked for; it starts with the podcast's name.
    let asked = use_state(|| props.podcast.podcast_name.clone());
    let results = use_state(|| None::<Vec<UnifiedPodcast>>);
    let busy = use_state(|| false);

    {
        let (results, account) = (results.clone(), account.clone());
        let failed = i18n.t("podcast_index_matching.search_failed");
        use_effect_with((*asked).clone(), move |asked| {
            let asked = asked.clone();
            if let Some((server, key, _)) = account.filter(|_| search_on) {
                results.set(None);
                spawn_local(async move {
                    match call_get_podcast_info(&asked, &server, &key, "podcast_index").await {
                        Ok(found) => results.set(Some(found.feeds.unwrap_or_default().into_iter().map(UnifiedPodcast::from).collect())),
                        Err(e) => {
                            say_failed(&failed, e);
                            results.set(Some(Vec::new()));
                        }
                    }
                });
            }
        });
    }

    let on_pick = {
        let (busy, on_matched, id) = (busy.clone(), props.on_matched.clone(), props.podcast.podcast_id);
        let (done, failed) = (i18n.t("podcast_index_matching.matched"), i18n.t("podcast_index_matching.change_failed"));
        Callback::from(move |entry: i32| {
            let Some((server, key, user_id)) = account.clone().filter(|_| !*busy) else { return };
            let (busy, on_matched, done, failed) = (busy.clone(), on_matched.clone(), done.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                match call_update_podcast_index_id(server, key, user_id, id, entry).await {
                    Ok(_) => {
                        say(done);
                        on_matched.emit(());
                    }
                    Err(e) => {
                        say_failed(&failed, e);
                        busy.set(false);
                    }
                }
            });
        })
    };
    let typed = |state: &UseStateHandle<String>| {
        let state = state.clone();
        Callback::from(move |e: InputEvent| state.set(e.target_unchecked_into::<HtmlInputElement>().value()))
    };
    let on_search = {
        let (words, asked) = (words.clone(), asked.clone());
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            if !words.trim().is_empty() {
                asked.set(words.trim().to_string());
            }
        })
    };
    let entered = index_id.trim().parse::<i32>().ok().filter(|id| *id > 0);
    let on_id = {
        let on_pick = on_pick.clone();
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            if let Some(id) = entered {
                on_pick.emit(id);
            }
        })
    };
    let result = |found: &UnifiedPodcast| {
        let id = found.index_id;
        html! {
            <button type="button" class="pm-list-item" disabled={*busy} onclick={on_pick.reform(move |_: MouseEvent| id)}>
                { cover(Some(&found.image)) }
                <span class="pm-list-text">
                    { &found.title }
                    <span class="st-item-about">{ &found.author }</span>
                </span>
                <span class="pm-list-meta">{ id }</span>
            </button>
        }
    };
    html! {
        <Modal title={props.podcast.podcast_name.clone()} subtitle={Some(AttrValue::from(i18n.t("podcast_index_matching.pick_entry")))}
            icon={Some(AttrValue::Static("ph-link"))} on_close={props.on_close.clone()} dismissible={!*busy}>
            if search_on {
                <form onsubmit={on_search}>
                    { field(i18n.t("podcast_index_matching.search_by_custom_terms"), None, None, html! {
                        <span class="st-input-row">
                            <input type="text" class="input" value={(*words).clone()} oninput={typed(&words)} />
                            <button type="submit" class="pm-btn" disabled={words.trim().is_empty()}>
                                <i class="ph ph-magnifying-glass"></i>{ i18n.t("podcast_index_matching.search") }
                            </button>
                        </span>
                    }) }
                </form>
                <div class="pm-list st-results">
                    { match &*results {
                        None => html! { <div class="pm-list-empty"><span class="pm-spinner"></span></div> },
                        Some(found) if found.is_empty() => html! { <div class="pm-list-empty">{ i18n.t("podcast_index_matching.no_matches_found") }</div> },
                        Some(found) => found.iter().map(result).collect::<Html>(),
                    } }
                </div>
            }
            <form onsubmit={on_id}>
                { field(i18n.t("podcast_index_matching.enter_podcast_id"), None, None, html! {
                    <span class="st-input-row">
                        <input type="text" class="input" inputmode="numeric" placeholder="920666" value={(*index_id).clone()} oninput={typed(&index_id)} />
                        <button type="submit" class="pm-btn" disabled={entered.is_none() || *busy}>{ i18n.t("podcast_index_matching.match_btn") }</button>
                    </span>
                }) }
            </form>
        </Modal>
    }
}
