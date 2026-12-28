//! Admin-only editor for a podcast's extra ad detection rules. They follow the podcast's feed, so
//! every subscriber's copy gets them.

use wasm_bindgen_futures::spawn_local;
use web_sys::HtmlInputElement;
use yew::prelude::*;

use crate::components::i18n::use_translation;
use crate::components::modal::label_text;
use crate::components::setting_components::ui::{say, say_failed, use_account};
use crate::requests::pod_req::{call_get_podcast_ad_prompt, call_set_podcast_ad_prompt};

#[derive(Properties, PartialEq)]
pub struct PodcastAdPromptProps {
    pub podcast_id: i32,
}

#[function_component(PodcastAdPrompt)]
pub fn podcast_ad_prompt(props: &PodcastAdPromptProps) -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    // Shown only when the server lets this account read it (admins).
    let admin = use_state(|| false);
    let prompt = use_state(String::new);
    let saving = use_state(|| false);
    let podcast_id = props.podcast_id;

    {
        let (admin, prompt) = (admin.clone(), prompt.clone());
        let account_for_effect = account.clone();
        let ready = account.is_some();
        use_effect_with((podcast_id, ready), move |&(podcast_id, _)| {
            admin.set(false);
            if let Some((server, key, _)) = account_for_effect {
                spawn_local(async move {
                    if let Ok(Some(text)) = call_get_podcast_ad_prompt(&server, &Some(key), podcast_id).await {
                        prompt.set(text);
                        admin.set(true);
                    }
                });
            }
            || ()
        });
    }
    if !*admin {
        return html! {};
    }

    let oninput = {
        let prompt = prompt.clone();
        Callback::from(move |e: InputEvent| {
            let input = e.target_unchecked_into::<HtmlInputElement>();
            prompt.set(input.value());
        })
    };
    let on_save = {
        let (account, prompt, saving) = (account.clone(), prompt.clone(), saving.clone());
        let (saved, failed) = (i18n.t("episodes_layout.ad_prompt_saved"), i18n.t("episodes_layout.ad_prompt_error"));
        Callback::from(move |_: MouseEvent| {
            if *saving {
                return;
            }
            let Some((server, key, _)) = account.clone() else { return };
            let value = (*prompt).clone();
            let (saving, saved, failed) = (saving.clone(), saved.clone(), failed.clone());
            saving.set(true);
            spawn_local(async move {
                match call_set_podcast_ad_prompt(&server, &Some(key), podcast_id, &value).await {
                    Ok(()) => say(saved),
                    Err(e) => say_failed(&failed, e),
                }
                saving.set(false);
            });
        })
    };

    html! {
        <div class="pm-setting pm-setting--stack">
            <div class="pm-setting-text">
                <label class="pm-setting-title" for="podcast-ad-prompt">
                    { label_text(&i18n.t("episodes_layout.ad_prompt_title")) }
                </label>
                <span class="pm-setting-desc">{ &i18n.t("episodes_layout.ad_prompt_desc") }</span>
            </div>
            <textarea id="podcast-ad-prompt" class="input" rows="3" value={(*prompt).clone()} {oninput} />
            <div class="pm-inline">
                <button type="button" class="pm-btn pm-btn--sm pm-btn--primary" onclick={on_save} disabled={*saving}>
                    { i18n.t("episodes_layout.save") }
                </button>
            </div>
        </div>
    }
}
