//! Putting episodes in the inbox by hand and taking them out, wherever episodes are offered.

use crate::components::context::{EpisodeStatusState, NotificationState};
use crate::components::i18n::use_translation;
use crate::components::labels::{creds, refresh_inbox_count};
use crate::components::triage::HiddenState;
use crate::requests::episode::Episode;
use crate::requests::inbox_req::{self, EpisodeRef};
use crate::requests::notify::{toast_error, toast_info};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yewdux::prelude::*;

#[derive(Default, Clone, PartialEq, Store)]
pub struct InboxState {
    /// Whether the episodes looked up so far, by `(episode_id, is_youtube)`, are in the inbox.
    pub known: Rc<HashMap<(i32, bool), bool>>,
    /// The server lets episodes be added; an older one doesn't answer look-ups.
    pub supported: bool,
}

impl InboxState {
    /// Whether all of these are in the inbox; `None` until each has been looked up.
    pub fn holds(&self, episodes: &[EpisodeRef]) -> Option<bool> {
        episodes.iter().try_fold(true, |all, e| Some(all & *self.known.get(&(e.episode_id, e.is_youtube))?))
    }

    fn note(&mut self, episodes: &[EpisodeRef], is_in: impl Fn(&EpisodeRef) -> bool) {
        let known = Rc::make_mut(&mut self.known);
        known.extend(episodes.iter().map(|e| ((e.episode_id, e.is_youtube), is_in(e))));
    }
}

/// Ask the server which of these are in the inbox. Asking about none tells whether it can say.
pub fn look_up(episodes: Vec<EpisodeRef>) {
    let Some((server, api_key, _)) = creds() else { return };
    spawn_local(async move {
        let Ok(found) = inbox_req::call_inbox_contains(&server, &api_key, &episodes).await else { return };
        let found: HashSet<(i32, bool)> = found.iter().map(|e| (e.episode_id, e.is_youtube)).collect();
        Dispatch::<InboxState>::global().reduce_mut(move |s| {
            s.supported = true;
            s.note(&episodes, |e| found.contains(&(e.episode_id, e.is_youtube)));
        });
    });
}

/// Put episodes in the inbox or take them out. `message` is the toast, `done` runs once the server
/// agreed.
pub fn set_in_inbox(episodes: Vec<EpisodeRef>, add: bool, message: String, done: impl FnOnce() + 'static) {
    let Some((server, api_key, _)) = creds() else { return };
    spawn_local(async move {
        let result = if add {
            inbox_req::call_add_inbox(&server, &api_key, &episodes).await
        } else {
            inbox_req::call_dismiss_inbox(&server, &api_key, &episodes).await
        };
        if let Err(e) = result {
            toast_error(&Dispatch::<NotificationState>::global(), e.to_string());
            return;
        }
        if add {
            // A finished or hidden episode no longer is once it's added.
            let ids: Vec<i32> = episodes.iter().map(|e| e.episode_id).collect();
            Dispatch::<EpisodeStatusState>::global().reduce_mut(move |s| {
                for id in &ids {
                    s.completed_episodes.remove(id);
                }
            });
            let shown = episodes.clone();
            Dispatch::<HiddenState>::global().reduce_mut(move |s| {
                Rc::make_mut(&mut s.changes).extend(shown.iter().map(|e| ((e.episode_id, e.is_youtube), false)));
            });
        }
        Dispatch::<InboxState>::global().reduce_mut(move |s| s.note(&episodes, |_| add));
        toast_info(&Dispatch::<NotificationState>::global(), message);
        refresh_inbox_count();
        done();
    });
}

/// Whether the episode is in the inbox, as far as is known.
#[hook]
pub fn use_in_inbox(episode: &Episode) -> Option<bool> {
    *use_selector_with_deps(|s: &InboxState, e: &EpisodeRef| s.holds(&[*e]), EpisodeRef::from(episode))
}

#[derive(Properties, PartialEq, Clone)]
pub struct InboxButtonProps {
    pub episode: Episode,
    pub class: AttrValue,
    /// Added to `class` while the episode is in the inbox.
    pub active_class: AttrValue,
    /// Only the icon.
    #[prop_or(false)]
    pub compact: bool,
    /// Whether it's queued, saved, downloaded and finished: a change can take it out.
    pub status: [bool; 4],
    #[prop_or_default]
    pub on_added: Callback<()>,
}

/// Adds the episode or takes it out; nothing when the server can't.
#[function_component(InboxButton)]
pub fn inbox_button(props: &InboxButtonProps) -> Html {
    let (i18n, _) = use_translation();
    let in_inbox = use_in_inbox(&props.episode);
    use_effect_with((EpisodeRef::from(&props.episode), props.status), |(episode, _)| look_up(vec![*episode]));
    let Some(in_inbox) = in_inbox else { return html! {} };
    let label = i18n.t(if in_inbox { "inbox.remove_from_inbox" } else { "inbox.add_to_inbox" });
    let toast = i18n.t(if in_inbox { "inbox.removed" } else { "inbox.added" });
    let onclick = {
        let (episode, on_added) = (EpisodeRef::from(&props.episode), props.on_added.clone());
        Callback::from(move |_: MouseEvent| {
            let on_added = on_added.clone();
            set_in_inbox(vec![episode], !in_inbox, toast.clone(), move || {
                if !in_inbox {
                    on_added.emit(());
                }
            });
        })
    };
    html! {
        <button {onclick} class={classes!(props.class.clone(), in_inbox.then(|| props.active_class.clone()))} title={label.clone()} aria-label={label.clone()}>
            <i class="ph ph-tray"></i>
            if !props.compact {
                <span>{ label }</span>
            }
        </button>
    }
}

#[derive(Properties, PartialEq, Clone)]
pub struct InboxBulkButtonProps {
    pub episodes: Vec<EpisodeRef>,
    pub on_done: Callback<()>,
}

/// For a selection: adds them, or takes them out when all of them are there.
#[function_component(InboxBulkButton)]
pub fn inbox_bulk_button(props: &InboxBulkButtonProps) -> Html {
    let (i18n, _) = use_translation();
    let in_inbox = use_selector_with_deps(|s: &InboxState, e: &Vec<EpisodeRef>| s.holds(e), props.episodes.clone());
    use_effect_with(props.episodes.clone(), |episodes| look_up(episodes.clone()));
    let Some(in_inbox) = *in_inbox else { return html! {} };
    let toast = i18n
        .t(if in_inbox { "inbox.episodes_removed" } else { "inbox.episodes_added" })
        .replace("{count}", &props.episodes.len().to_string());
    let onclick = {
        let (episodes, on_done) = (props.episodes.clone(), props.on_done.clone());
        Callback::from(move |_: MouseEvent| {
            let on_done = on_done.clone();
            set_in_inbox(episodes.clone(), !in_inbox, toast.clone(), move || on_done.emit(()));
        })
    };
    html! {
        <button {onclick} class="btn btn-secondary">
            <i class="ph ph-tray"></i>
            { i18n.t(if in_inbox { "inbox.remove_from_inbox" } else { "inbox.add_to_inbox" }) }
        </button>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::wasm_bindgen_test;

    #[wasm_bindgen_test]
    fn a_selection_is_in_the_inbox_when_all_of_it_is() {
        let e = |episode_id, is_youtube| EpisodeRef { episode_id, is_youtube };
        let mut state = InboxState::default();
        assert_eq!(state.holds(&[e(1, false)]), None, "not looked up");
        state.note(&[e(1, false), e(2, false)], |e| e.episode_id == 1);
        assert_eq!(state.holds(&[e(1, false)]), Some(true));
        assert_eq!(state.holds(&[e(1, false), e(2, false)]), Some(false));
        assert_eq!(state.holds(&[e(1, true)]), None, "a video with the same id is another item");
    }
}
