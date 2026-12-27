//! What else is about the same: moments under a transcript search that don't have its words, and
//! episodes like the one that's open. Nothing is shown where the server has no index of meanings.

use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yew_router::history::{BrowserHistory, History};

use crate::components::ask::{date_of, playable};
use crate::components::gen_components::FallbackImage;
use crate::components::gen_funcs::format_time_rm_hour;
use crate::components::i18n::use_translation;
use crate::components::transcript_hits::{episode_link, play_from};
use crate::requests::ask_req::AskEpisode;
use crate::requests::semantic_req::{call_related_moments, call_similar_episodes, RelatedMoment};

/// What `load` finds for `key`; None until it has.
#[hook]
fn use_found<K, T, F>(key: K, load: impl Fn(K) -> F + 'static) -> Option<Vec<T>>
where
    K: Clone + PartialEq + 'static,
    T: Clone + 'static,
    F: std::future::Future<Output = Vec<T>> + 'static,
{
    let found = use_state(|| None::<Vec<T>>);
    // Answers to an earlier key come too late.
    let latest = use_mut_ref(|| None::<K>);
    {
        let found = found.clone();
        use_effect_with(key, move |key| {
            *latest.borrow_mut() = Some(key.clone());
            found.set(None);
            let (key, answer) = (key.clone(), load(key.clone()));
            spawn_local(async move {
                let answer = answer.await;
                if latest.borrow().as_ref() == Some(&key) {
                    found.set(Some(answer));
                }
            });
        });
    }
    (*found).clone()
}

#[derive(Properties, PartialEq)]
pub struct RelatedMomentsProps {
    /// The committed search.
    pub term: String,
}

#[function_component(RelatedMoments)]
pub fn related_moments(props: &RelatedMomentsProps) -> Html {
    let (i18n, _) = use_translation();
    let found = use_found(props.term.trim().to_string(), |term| async move { call_related_moments(&term).await });
    let Some(moments) = found.filter(|m| !m.is_empty()) else { return html! {} };
    let one = |m: &RelatedMoment| {
        let e = &m.episode;
        let link = episode_link(e.episode_id, m.start, "", &m.source);
        let open = Callback::from(move |_: MouseEvent| BrowserHistory::new().push(link.clone()));
        let date = date_of(e);
        html! {
            <article class="ts-hit">
                <button class="ts-hit-art" onclick={open.clone()} aria-label={e.title.clone()}>
                    <FallbackImage size={Some(128)} src={e.artwork.clone()} alt={e.title.clone()} class="ts-hit-art-img" />
                </button>
                <div class="ts-hit-body">
                    <button class="ts-hit-title" onclick={open}>{ &e.title }</button>
                    <div class="ts-hit-meta">
                        <span>{ &e.podcast }</span>
                        if !date.is_empty() { <span>{ date }</span> }
                    </div>
                    <ul class="ts-moments">
                        <li class="ts-moment">
                            if let Some(t) = m.start {
                                <button class="ts-moment-time" title={i18n.t("search.transcripts_play_from")}
                                    onclick={{ let e = playable(e); Callback::from(move |event: MouseEvent| play_from(e.clone(), t, event)) }}>
                                    <i class="ph ph-play"></i>{ format_time_rm_hour(t as i32) }
                                </button>
                            } else {
                                <span class="ts-moment-quote"><i class="ph ph-quotes"></i></span>
                            }
                            <span class="ts-moment-text related-text">{ &m.text }</span>
                        </li>
                    </ul>
                </div>
            </article>
        }
    };
    html! {
        <section class="ts-section">
            <div class="sp-sec-head ts-head">
                <h3><i class="ph ph-sparkle"></i>{ i18n.t("semantic.related_moments") }</h3>
            </div>
            <p class="related-note">{ i18n.t("semantic.related_moments_desc") }</p>
            <div class="ts-hits">{ for moments.iter().map(one) }</div>
        </section>
    }
}

#[derive(Properties, PartialEq)]
pub struct SimilarEpisodesProps {
    pub episode_id: i32,
}

#[function_component(SimilarEpisodes)]
pub fn similar_episodes(props: &SimilarEpisodesProps) -> Html {
    let (i18n, _) = use_translation();
    let found = use_found(props.episode_id, |id| async move { call_similar_episodes(id).await });
    let Some(episodes) = found.filter(|e| !e.is_empty()) else { return html! {} };
    let one = |e: &AskEpisode| {
        let url = format!("/episode?episode_id={}", e.episode_id);
        let onclick = {
            let url = url.clone();
            Callback::from(move |event: MouseEvent| {
                event.prevent_default();
                BrowserHistory::new().push(url.clone());
            })
        };
        let date = date_of(e);
        html! {
            <a class="related-episode" href={url} {onclick} key={e.episode_id}>
                <FallbackImage size={Some(128)} src={e.artwork.clone()} alt="" class="related-episode-art" />
                <span class="related-episode-text">
                    <span class="related-episode-title">{ &e.title }</span>
                    <span class="related-episode-meta">
                        { &e.podcast }
                        if !date.is_empty() { { format!(" · {date}") } }
                    </span>
                </span>
            </a>
        }
    };
    html! {
        <section class="ask-card related-episodes">
            <header class="ask-card-head"><h3><i class="ph ph-sparkle"></i>{ i18n.t("semantic.more_like_this") }</h3></header>
            <div class="related-episode-list">{ for episodes.iter().map(one) }</div>
        </section>
    }
}
