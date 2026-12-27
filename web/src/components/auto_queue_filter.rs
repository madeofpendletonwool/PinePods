//! Which new episodes a podcast's auto-queue leaves out.

use web_sys::{HtmlInputElement, HtmlTextAreaElement};
use yew::prelude::*;
use yewdux::prelude::*;

use crate::components::context::{AppState, NotificationState};
use crate::components::i18n::use_translation;
use crate::requests::pod_req::{call_get_auto_queue_status, call_set_auto_queue_filter, AutoQueueFilter};

/// The non-empty lines of the phrases field.
pub fn phrases_from_text(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()
}

#[derive(Properties, PartialEq)]
pub struct AutoQueueFilterProps {
    pub podcast_id: i32,
}

/// The filter's form, read when shown. Nothing on servers without it.
#[function_component(AutoQueueFilterSettings)]
pub fn auto_queue_filter_settings(props: &AutoQueueFilterProps) -> Html {
    let (i18n, _) = use_translation();
    let (state, _) = use_store::<AppState>();
    let loaded = use_state(|| false);
    let phrases = use_state(String::new);
    let min_minutes = use_state(String::new);
    let max_minutes = use_state(String::new);
    let podcast_id = props.podcast_id;
    let account = state.auth_details.as_ref().zip(state.user_details.as_ref()).and_then(|(auth, user)| {
        Some((auth.server_name.clone(), auth.api_key.clone()?, user.UserID))
    });

    let show = {
        let (phrases, min_minutes, max_minutes) = (phrases.clone(), min_minutes.clone(), max_minutes.clone());
        move |filter: &AutoQueueFilter| {
            let minutes = |m: Option<i32>| m.map(|m| m.to_string()).unwrap_or_default();
            phrases.set(filter.skip_phrases.join("\n"));
            min_minutes.set(minutes(filter.min_minutes));
            max_minutes.set(minutes(filter.max_minutes));
        }
    };

    {
        let (loaded, show) = (loaded.clone(), show.clone());
        use_effect_with((podcast_id, account.clone()), move |(podcast_id, account)| {
            let podcast_id = *podcast_id;
            if let Some((server, key, user_id)) = account.clone().filter(|_| podcast_id > 0) {
                wasm_bindgen_futures::spawn_local(async move {
                    if let Ok(status) = call_get_auto_queue_status(&server, user_id, &Some(key), podcast_id).await {
                        if let Some(filter) = status.filter {
                            show(&filter);
                            loaded.set(true);
                        }
                    }
                });
            }
            || ()
        });
    }

    let on_minutes = |state: UseStateHandle<String>| {
        Callback::from(move |e: InputEvent| state.set(e.target_unchecked_into::<HtmlInputElement>().value()))
    };
    let on_phrases = {
        let phrases = phrases.clone();
        Callback::from(move |e: InputEvent| phrases.set(e.target_unchecked_into::<HtmlTextAreaElement>().value()))
    };

    let save = {
        let (phrases, min_minutes, max_minutes) = (phrases.clone(), min_minutes.clone(), max_minutes.clone());
        let saved_msg = i18n.t("auto_queue_filter.saved").to_string();
        let error_msg = i18n.t("auto_queue_filter.save_failed").to_string();
        Callback::from(move |e: MouseEvent| {
            e.prevent_default();
            let Some((server, key, user_id)) = account.clone() else { return };
            let filter = AutoQueueFilter {
                skip_phrases: phrases_from_text(&phrases),
                min_minutes: min_minutes.trim().parse().ok(),
                max_minutes: max_minutes.trim().parse().ok(),
            };
            let (show, saved_msg, error_msg) = (show.clone(), saved_msg.clone(), error_msg.clone());
            wasm_bindgen_futures::spawn_local(async move {
                let result = call_set_auto_queue_filter(&server, &key, user_id, podcast_id, &filter).await;
                if let Ok(stored) = &result {
                    show(stored);
                }
                Dispatch::<NotificationState>::global().reduce_mut(|s| match result {
                    Ok(_) => s.info_message = Some(saved_msg),
                    Err(e) => s.error_message = Some(format!("{error_msg}: {e}")),
                });
            });
        })
    };

    if !*loaded {
        return html! {};
    }
    html! {
        <div class="pm-setting pm-setting--stack">
            <div class="pm-setting-text">
                <span class="pm-setting-title">{ i18n.t("auto_queue_filter.title") }</span>
                <span class="pm-setting-desc">{ i18n.t("auto_queue_filter.description") }</span>
            </div>
            <div class="pm-field">
                <label class="pm-label" for="auto-queue-skip">{ i18n.t("auto_queue_filter.skip_phrases") }</label>
                <textarea id="auto-queue-skip" class="input" rows="3"
                    placeholder={i18n.t("auto_queue_filter.skip_phrases_placeholder")}
                    value={(*phrases).clone()} oninput={on_phrases} />
                <p class="pm-hint">{ i18n.t("auto_queue_filter.skip_phrases_hint") }</p>
            </div>
            <div class="flex flex-wrap items-end gap-2">
                <div>
                    <label for="auto-queue-min" class="block mb-1 text-xs">{ i18n.t("episodes_layout.youtube_min_minutes") }</label>
                    <input type="number" id="auto-queue-min" min="0" class="input pm-input-num"
                        value={(*min_minutes).clone()} oninput={on_minutes(min_minutes.clone())} />
                </div>
                <div>
                    <label for="auto-queue-max" class="block mb-1 text-xs">{ i18n.t("episodes_layout.youtube_max_minutes") }</label>
                    <input type="number" id="auto-queue-max" min="0" class="input pm-input-num"
                        value={(*max_minutes).clone()} oninput={on_minutes(max_minutes.clone())} />
                </div>
                <button type="button" class="pm-btn pm-btn--sm pm-btn--primary" onclick={save}>
                    { i18n.t("episodes_layout.save") }
                </button>
            </div>
        </div>
    }
}
