//! Podcast priority, and the ways a smart playlist can arrange its podcasts.

use web_sys::{HtmlSelectElement, MouseEvent};
use yew::prelude::*;
use yewdux::prelude::*;

use crate::components::context::{AppState, NotificationState};
use crate::components::i18n::use_translation;
use crate::requests::pod_req::{call_get_auto_queue_status, call_set_podcast_priority};

/// Priorities with their label keys, highest first.
const PRIORITIES: [(i32, &str); 5] = [
    (2, "podcast_priority.highest"),
    (1, "podcast_priority.high"),
    (0, "podcast_priority.normal"),
    (-1, "podcast_priority.low"),
    (-2, "podcast_priority.lowest"),
];

#[derive(Properties, PartialEq)]
pub struct PodcastPrioritySelectProps {
    pub podcast_id: i32,
}

/// The podcast's priority, read when shown and saved when changed.
#[function_component(PodcastPrioritySelect)]
pub fn podcast_priority_select(props: &PodcastPrioritySelectProps) -> Html {
    let (i18n, _) = use_translation();
    let (state, _) = use_store::<AppState>();
    let priority = use_state(|| None::<i32>);
    let podcast_id = props.podcast_id;
    let account = state.auth_details.as_ref().zip(state.user_details.as_ref()).and_then(|(auth, user)| {
        Some((auth.server_name.clone(), auth.api_key.clone()?, user.UserID))
    });

    {
        let priority = priority.clone();
        use_effect_with((podcast_id, account.clone()), move |(podcast_id, account)| {
            let podcast_id = *podcast_id;
            if let Some((server, key, user_id)) = account.clone().filter(|_| podcast_id > 0) {
                wasm_bindgen_futures::spawn_local(async move {
                    if let Ok(status) = call_get_auto_queue_status(&server, user_id, &Some(key), podcast_id).await {
                        priority.set(Some(status.priority));
                    }
                });
            }
            || ()
        });
    }

    let failed = i18n.t("podcast_priority.save_failed").to_string();
    let on_change = {
        let priority = priority.clone();
        Callback::from(move |e: Event| {
            let Some(value) = e.target_unchecked_into::<HtmlSelectElement>().value().parse::<i32>().ok() else { return };
            let Some((server, key, user_id)) = account.clone() else { return };
            let (priority, before, failed) = (priority.clone(), *priority, failed.clone());
            priority.set(Some(value));
            wasm_bindgen_futures::spawn_local(async move {
                if let Err(e) = call_set_podcast_priority(&server, &key, user_id, podcast_id, value).await {
                    priority.set(before);
                    Dispatch::<NotificationState>::global()
                        .reduce_mut(|s| s.error_message = Some(format!("{failed}: {e}")));
                }
            });
        })
    };

    let Some(current) = *priority else { return html! {} };
    html! {
        <div class="pm-setting pm-setting--stack">
            <div class="pm-setting-text">
                <label class="pm-setting-title" for="podcast-priority">{ i18n.t("podcast_priority.title") }</label>
                <span class="pm-setting-desc">{ i18n.t("podcast_priority.description") }</span>
            </div>
            <select id="podcast-priority" class="select" onchange={on_change}>
                { for PRIORITIES.iter().map(|(value, label)| html! {
                    <option value={value.to_string()} selected={*value == current}>{ i18n.t(label) }</option>
                }) }
            </select>
        </div>
    }
}

/// A smart playlist's podcast arrangement: the server's `group_by_podcast` and `podcast_order`
/// as one choice.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PodcastOrder {
    #[default]
    Mixed,
    Grouped,
    Alternate,
    Priority,
}

impl PodcastOrder {
    const ALL: [Self; 4] = [Self::Mixed, Self::Grouped, Self::Alternate, Self::Priority];

    pub fn new(group_by_podcast: bool, podcast_order: Option<&str>) -> Self {
        match podcast_order {
            Some("alternate") => Self::Alternate,
            Some("priority") => Self::Priority,
            _ if group_by_podcast => Self::Grouped,
            _ => Self::Mixed,
        }
    }

    pub fn group_by_podcast(self) -> bool {
        self == Self::Grouped
    }

    pub fn podcast_order(self) -> Option<String> {
        match self {
            Self::Alternate => Some("alternate".to_string()),
            Self::Priority => Some("priority".to_string()),
            Self::Mixed | Self::Grouped => None,
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Mixed => "playlists.podcasts_mixed",
            Self::Grouped => "playlists.group_by_podcast",
            Self::Alternate => "playlists.podcasts_alternate",
            Self::Priority => "playlists.podcasts_priority",
        }
    }

    fn hint_key(self) -> Option<&'static str> {
        match self {
            Self::Alternate => Some("playlists.podcasts_alternate_hint"),
            Self::Priority => Some("playlists.podcasts_priority_hint"),
            Self::Mixed | Self::Grouped => None,
        }
    }
}

#[derive(Properties, PartialEq)]
pub struct PodcastOrderSelectProps {
    pub value: PodcastOrder,
    pub on_change: Callback<PodcastOrder>,
}

/// The form field for [`PodcastOrder`].
#[function_component(PodcastOrderSelect)]
pub fn podcast_order_select(props: &PodcastOrderSelectProps) -> Html {
    let (i18n, _) = use_translation();
    let onchange = props.on_change.reform(|e: Event| {
        let index = e.target_unchecked_into::<HtmlSelectElement>().selected_index();
        PodcastOrder::ALL.get(index as usize).copied().unwrap_or_default()
    });
    html! {
        <div class="pm-field">
            <label class="pm-label" for="playlist-podcast-order">{ i18n.t("playlists.podcast_order") }</label>
            <select id="playlist-podcast-order" class="input" {onchange} onclick={|e: MouseEvent| e.stop_propagation()}>
                { for PodcastOrder::ALL.iter().map(|order| html! {
                    <option selected={*order == props.value}>{ i18n.t(order.label_key()) }</option>
                }) }
            </select>
            if let Some(hint) = props.value.hint_key() {
                <p class="pm-hint">{ i18n.t(hint) }</p>
            }
        </div>
    }
}
