//! The switch that chooses a podcast to be searched by meaning. Only there when an admin limited
//! that to chosen podcasts.

use yew::prelude::*;

use crate::components::i18n::use_translation;
use crate::requests::semantic_req::{call_choose_podcast_semantic, call_podcast_semantic, PodcastChoice};

#[derive(Properties, PartialEq)]
pub struct Props {
    pub podcast_id: i32,
}

#[function_component(PodcastSemanticSetting)]
pub fn podcast_semantic_setting(props: &Props) -> Html {
    let (i18n, _) = use_translation();
    let choice = use_state(PodcastChoice::default);
    {
        let choice = choice.clone();
        use_effect_with(props.podcast_id, move |id| {
            let id = *id;
            if id != 0 {
                wasm_bindgen_futures::spawn_local(async move { choice.set(call_podcast_semantic(id).await) });
            }
        });
    }
    if !choice.available {
        return html! {};
    }
    let on_toggle = {
        let choice = choice.clone();
        let id = props.podcast_id;
        Callback::from(move |_: MouseEvent| {
            let before = *choice;
            let choice = choice.clone();
            choice.set(PodcastChoice { enabled: !before.enabled, ..before });
            wasm_bindgen_futures::spawn_local(async move {
                if call_choose_podcast_semantic(id, !before.enabled).await.is_err() {
                    choice.set(before);
                }
            });
        })
    };
    html! {
        <section class="pm-settings">
            <label class="pm-setting">
                <span class="pm-setting-text">
                    <span class="pm-setting-title">{ i18n.t("semantic.enable") }</span>
                    <span class="pm-setting-desc">{ i18n.t("semantic.podcast_desc") }</span>
                </span>
                <span class="toggle">
                    <input type="checkbox" id="podcast-semantic" checked={choice.enabled} onclick={on_toggle} />
                    <span class="toggle-track"><span class="toggle-thumb"></span></span>
                </span>
            </label>
        </section>
    }
}
