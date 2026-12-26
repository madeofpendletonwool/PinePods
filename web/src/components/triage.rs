//! Keeping unwanted episodes out of the way: hiding episodes and bringing them back, and the
//! dialog that marks a podcast's back catalogue as completed.

use crate::components::context::{EpisodeStatusState, NotificationState};
use crate::components::i18n::use_translation;
use crate::components::labels::{creds, refresh_inbox_count};
use crate::components::modal::Modal;
use crate::requests::episode::Episode;
use crate::requests::inbox_req::EpisodeRef;
use crate::requests::notify::{toast_error, toast_info};
use crate::requests::triage_req;
use std::collections::HashMap;
use std::rc::Rc;
use wasm_bindgen_futures::spawn_local;
use web_sys::HtmlInputElement;
use yew::prelude::*;
use yewdux::prelude::*;

/// Podcasts with at least this many episodes get an offer to complete the old ones when added.
pub const LONG_CATALOGUE: i64 = 50;

/// What was hidden (true) or brought back (false) since the page loaded, by
/// `(episode_id, is_youtube)`. Lists were fetched before that.
#[derive(Default, Clone, PartialEq, Store)]
pub struct HiddenState {
    pub changes: Rc<HashMap<(i32, bool), bool>>,
    /// The last toast about hiding and what its Undo button brings back.
    pub undo: Option<(String, Vec<EpisodeRef>)>,
}

/// What a list does with hidden episodes.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum HiddenRule {
    /// Somewhere the user put or looked for the episode: show it either way.
    #[default]
    Keep,
    /// Leave hidden episodes out.
    Leave,
    /// Only hidden episodes.
    Only,
}

impl HiddenState {
    pub fn is_hidden(&self, episode: &Episode) -> bool {
        self.changes.get(&(episode.episodeid, episode.is_youtube)).copied().unwrap_or(episode.hidden)
    }

    fn shows(&self, episode: &Episode, rule: HiddenRule) -> bool {
        match rule {
            HiddenRule::Keep => true,
            HiddenRule::Leave => !self.is_hidden(episode),
            HiddenRule::Only => self.is_hidden(episode),
        }
    }

    pub fn filter(&self, episodes: &Rc<Vec<Episode>>, rule: HiddenRule) -> Rc<Vec<Episode>> {
        if episodes.iter().all(|e| self.shows(e, rule)) {
            return episodes.clone();
        }
        Rc::new(episodes.iter().filter(|e| self.shows(e, rule)).cloned().collect())
    }
}

/// How many of the episodes loaded so far the server no longer lists. Take it off the offset of
/// the next page, and add it to that page's total.
pub fn no_longer_listed(episodes: &[Episode], rule: HiddenRule) -> i64 {
    let state = Dispatch::<HiddenState>::global().get();
    episodes.iter().filter(|e| !state.shows(e, rule)).count() as i64
}

/// Hide episodes or bring them back. `message` is the toast; hiding offers to undo it.
pub fn set_hidden(episodes: Vec<EpisodeRef>, hidden: bool, message: String) {
    let Some((server, api_key, _)) = creds() else { return };
    spawn_local(async move {
        if let Err(e) = triage_req::call_set_episodes_hidden(&server, &api_key, &episodes, hidden).await {
            toast_error(&Dispatch::<NotificationState>::global(), e.to_string());
            return;
        }
        if hidden {
            // Hiding takes episodes out of the queue.
            let gone: Vec<(i32, bool)> = episodes.iter().map(|e| (e.episode_id, e.is_youtube)).collect();
            Dispatch::<EpisodeStatusState>::global().reduce_mut(move |s| {
                if let Some(ids) = s.queued_episode_ids.as_mut() {
                    ids.retain(|id| !gone.iter().any(|(g, _)| g == id));
                }
                if let Some(queue) = s.queued_episodes.as_mut() {
                    queue.episodes.retain(|e| !gone.contains(&(e.episodeid, e.is_youtube)));
                }
            });
        }
        let toast = message.clone();
        Dispatch::<HiddenState>::global().reduce_mut(move |s| {
            let changes = Rc::make_mut(&mut s.changes);
            for e in &episodes {
                changes.insert((e.episode_id, e.is_youtube), hidden);
            }
            s.undo = hidden.then_some((message, episodes));
        });
        toast_info(&Dispatch::<NotificationState>::global(), toast);
        refresh_inbox_count();
    });
}

#[derive(Properties, PartialEq, Clone)]
pub struct HideEpisodeButtonProps {
    pub episode: Episode,
    pub class: AttrValue,
    /// Added to `class` while the episode is hidden.
    pub active_class: AttrValue,
    /// Only the icon.
    #[prop_or(false)]
    pub compact: bool,
}

#[function_component(HideEpisodeButton)]
pub fn hide_episode_button(props: &HideEpisodeButtonProps) -> Html {
    let (i18n, _) = use_translation();
    let hidden = use_selector_with_deps(|s: &HiddenState, episode: &Episode| s.is_hidden(episode), props.episode.clone());
    let label = i18n.t(if *hidden { "triage.unhide_episode" } else { "triage.hide_episode" }).to_string();
    let onclick = {
        let episode = props.episode.clone();
        let hide = !*hidden;
        let toast = i18n
            .t(if hide { "triage.episode_hidden" } else { "triage.episode_unhidden" })
            .replace("{title}", &episode.episodetitle);
        Callback::from(move |_: MouseEvent| set_hidden(vec![EpisodeRef::from(&episode)], hide, toast.clone()))
    };
    html! {
        <button {onclick} class={classes!(props.class.clone(), hidden.then(|| props.active_class.clone()))} title={label.clone()} aria-label={label.clone()}>
            <i class={classes!("ph", if *hidden { "ph-eye" } else { "ph-eye-slash" })}></i>
            if !props.compact {
                <span>{ label }</span>
            }
        </button>
    }
}

#[derive(Properties, PartialEq, Clone)]
pub struct CompleteEpisodesModalProps {
    pub podcast_id: i32,
    /// Start on "published before", for a podcast that was just added.
    #[prop_or(false)]
    pub before_date: bool,
    pub on_close: Callback<()>,
    pub on_done: Callback<()>,
}

#[function_component(CompleteEpisodesModal)]
pub fn complete_episodes_modal(props: &CompleteEpisodesModalProps) -> Html {
    let (i18n, _) = use_translation();
    let by_date = use_state(|| props.before_date);
    let date = use_state(|| {
        let now = js_sys::Date::new_0();
        format!("{:04}-{:02}-{:02}", now.get_full_year(), now.get_month() + 1, now.get_date())
    });
    // None while counting.
    let count = use_state(|| None::<triage_req::PodcastCompleted>);
    let error = use_state(|| None::<String>);
    let busy = use_state(|| false);
    let before = by_date.then(|| (*date).clone());

    {
        let (count, error) = (count.clone(), error.clone());
        use_effect_with((props.podcast_id, before.clone()), move |(podcast_id, before)| {
            let current = Rc::new(std::cell::Cell::new(true));
            let live = current.clone();
            count.set(None);
            error.set(None);
            if let Some((server, api_key, _)) = creds().filter(|_| before.as_deref() != Some("")) {
                let (podcast_id, before) = (*podcast_id, before.clone());
                spawn_local(async move {
                    let result = triage_req::call_complete_podcast(&server, &api_key, podcast_id, before.as_deref(), true).await;
                    if !live.get() {
                        return;
                    }
                    match result {
                        Ok(n) => count.set(Some(n)),
                        Err(e) => error.set(Some(e.to_string())),
                    }
                });
            }
            move || current.set(false)
        });
    }

    let confirm = {
        let (busy, error) = (busy.clone(), error.clone());
        let (on_close, on_done) = (props.on_close.clone(), props.on_done.clone());
        let (podcast_id, before) = (props.podcast_id, before.clone());
        let done = i18n.t("triage.completed_count").to_string();
        Callback::from(move |_: MouseEvent| {
            let Some((server, api_key, _)) = creds() else { return };
            let (busy, error, before) = (busy.clone(), error.clone(), before.clone());
            let (on_close, on_done, done) = (on_close.clone(), on_done.clone(), done.clone());
            busy.set(true);
            spawn_local(async move {
                match triage_req::call_complete_podcast(&server, &api_key, podcast_id, before.as_deref(), false).await {
                    Ok(n) => {
                        toast_info(&Dispatch::<NotificationState>::global(), done.replace("{count}", &n.changed.to_string()));
                        refresh_inbox_count();
                        on_done.emit(());
                        on_close.emit(());
                    }
                    Err(e) => {
                        error.set(Some(e.to_string()));
                        busy.set(false);
                    }
                }
            });
        })
    };

    let choice = |value: bool, label: String| {
        let by_date = by_date.clone();
        html! {
            <label class="pm-setting">
                <span class="pm-setting-text"><span class="pm-setting-title">{ label }</span></span>
                <input
                    type="radio"
                    name="complete_episodes"
                    checked={*by_date == value}
                    onchange={Callback::from(move |_: Event| by_date.set(value))}
                />
            </label>
        }
    };
    let on_date = {
        let date = date.clone();
        Callback::from(move |e: InputEvent| {
            if let Some(input) = e.target_dyn_into::<HtmlInputElement>() {
                date.set(input.value());
            }
        })
    };
    let summary = match (&*error, *count) {
        (Some(e), _) => html! { <p class="pm-error">{ e.clone() }</p> },
        (None, Some(n)) if n.changed == 0 => html! { <p class="pm-text">{ i18n.t("triage.nothing_to_complete") }</p> },
        (None, Some(n)) => html! {
            <>
                <p class="pm-text">{ i18n.t("triage.will_complete").replace("{count}", &n.changed.to_string()) }</p>
                if n.downloads_deleted > 0 {
                    <div class="pm-callout">
                        <i class="ph ph-trash"></i>
                        <span>{ i18n.t("triage.will_delete_downloads").replace("{count}", &n.downloads_deleted.to_string()) }</span>
                    </div>
                }
            </>
        },
        (None, None) => html! { <p class="pm-text">{ i18n.t("triage.counting") }</p> },
    };
    let disabled = *busy || !matches!(*count, Some(n) if n.changed > 0);
    let close = props.on_close.reform(|_: MouseEvent| ());

    html! {
        <Modal
            title={i18n.t("triage.complete_title").to_string()}
            subtitle={Some(AttrValue::from(i18n.t("triage.complete_description").to_string()))}
            icon={Some(AttrValue::Static("ph-check-circle"))}
            on_close={props.on_close.clone()}
            footer={html! {
                <>
                    <button type="button" class="pm-btn pm-btn--ghost" onclick={close}>{ i18n.t("triage.cancel") }</button>
                    <button type="button" id="complete_episodes_confirm" class="pm-btn pm-btn--primary" {disabled} onclick={confirm}>
                        if *busy { <span class="pm-spinner"></span> }
                        { i18n.t("triage.complete_confirm") }
                    </button>
                </>
            }}
        >
            <section class="pm-settings">
                { choice(false, i18n.t("triage.complete_all").to_string()) }
                { choice(true, i18n.t("triage.complete_before").to_string()) }
            </section>
            if *by_date {
                <input
                    type="date"
                    id="complete_before_date"
                    class="input"
                    aria-label={i18n.t("triage.complete_before").to_string()}
                    value={(*date).clone()}
                    oninput={on_date}
                />
            }
            { summary }
        </Modal>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::wasm_bindgen_test;

    fn episode(id: i32, hidden: bool) -> Episode {
        Episode { episodeid: id, hidden, ..Default::default() }
    }

    fn ids(list: &Rc<Vec<Episode>>) -> Vec<i32> {
        list.iter().map(|e| e.episodeid).collect()
    }

    #[wasm_bindgen_test]
    fn lists_follow_what_was_hidden_since_they_loaded() {
        let list = Rc::new(vec![episode(1, false), episode(2, true), episode(3, false)]);
        let mut state = HiddenState::default();
        assert_eq!(ids(&state.filter(&list, HiddenRule::Leave)), [1, 3]);
        Rc::make_mut(&mut state.changes).extend([((1, false), true), ((2, false), false), ((3, true), true)]);
        assert_eq!(ids(&state.filter(&list, HiddenRule::Leave)), [2, 3], "a video with the same id is another item");
        assert_eq!(ids(&state.filter(&list, HiddenRule::Only)), [1]);
        assert!(Rc::ptr_eq(&state.filter(&list, HiddenRule::Keep), &list));
    }

    /// An older server answers the `hidden` filter with every episode and doesn't flag any.
    #[wasm_bindgen_test]
    fn episodes_that_are_not_flagged_never_show_as_hidden() {
        let list = Rc::new(vec![episode(1, false), episode(2, false)]);
        assert!(HiddenState::default().filter(&list, HiddenRule::Only).is_empty());
    }
}
