use crate::components::art_accent::{accent_style, use_art_accent};
use crate::components::audio::on_play_click;
use crate::components::click_events::open_podcast_by_id;
use crate::components::context::{AppState, EpisodeStatusState, PodcastFeedState, UIState, UserPreferencesState};
use crate::components::gen_components::{on_shownotes_click, EpisodeModal, FallbackImage};

use crate::components::context_menu_button::{ContextMenuButton, PageType};
use crate::components::gen_funcs::{
    card_description, format_datetime, match_date_format, parse_date, use_long_press,
};
use crate::components::gen_funcs::format_time;
use crate::components::safehtml::RawHtml;
use crate::components::inbox_actions::{self, InboxAction};
use crate::components::labels::LabelChips;
use crate::components::ad_summary::AdSummaryBadge;
use crate::requests::episode::Episode;
use crate::components::i18n::use_translation;
use yew_router::history::BrowserHistory;
use web_sys::{DragEvent, MouseEvent};
use yew::prelude::*;
use yew::Callback;
use yewdux::prelude::*;

/// Drag interaction callbacks used by [`EpisodeListItem`] (currently only the queue page wires
/// these up for drag-to-reorder). All fields are optional; if none are set, the card is not
/// draggable.
#[derive(Properties, PartialEq, Clone, Default)]
pub struct DragCallbacks {
    pub ondragstart: Option<Callback<DragEvent>>,
    pub ondragenter: Option<Callback<DragEvent>>,
    pub ondragover: Option<Callback<DragEvent>>,
    pub ondrop: Option<Callback<DragEvent>>,
}

impl DragCallbacks {
    /// Item is draggable if any callback field is set
    pub fn draggable(&self) -> bool {
        self.ondragstart.is_some()
            || self.ondragenter.is_some()
            || self.ondragover.is_some()
            || self.ondrop.is_some()
    }
}

#[allow(dead_code)]
#[derive(Properties, PartialEq, Clone)]
pub struct EpisodeListItemProps {
    pub episode: Episode,
    // pub _is_expanded: bool,
    // pub toggle_expanded: Callback<MouseEvent>,
    #[prop_or(PageType::Default)]
    pub page_type: PageType,
    #[prop_or_default]
    pub on_checkbox_change: Callback<i32>,
    #[prop_or_default]
    pub drag_callbacks: DragCallbacks,
    #[prop_or_default]
    pub is_delete_mode: bool,
    #[prop_or_default]
    pub is_selected: Option<bool>,
    #[prop_or_default]
    pub on_select_above: Callback<i32>,
    #[prop_or_default]
    pub on_select_below: Callback<i32>,
    /// Forwarded to [`ContextMenuButton`]: emitted (with the episode id) when this episode is
    /// removed from the currently-shown list, so the parent page drops it from its local `Vec`.
    #[prop_or_default]
    pub on_episode_removed: Callback<i32>,
    /// Forwarded to [`ContextMenuButton`]: the collection currently being viewed (Saved page).
    #[prop_or(None)]
    pub active_collection_id: Option<i32>,
    /// Forwarded to [`ContextMenuButton`]: whether the active collection is the default Saved bucket.
    #[prop_or(false)]
    pub active_collection_is_default: bool,
    /// Show the podcast name above the title. Off on a podcast's own page.
    #[prop_or(true)]
    pub show_podcast: bool,
    /// Set by [`EpisodeListItem`] once an episode straight from a feed has its server id: open
    /// the actions menu right away (it was what the user asked for).
    #[prop_or(false)]
    pub open_menu: bool,
    /// Set by [`EpisodeListItem`]: an episode straight from a feed got its server id; the flag
    /// asks to open the actions menu.
    #[prop_or_default]
    pub on_resolved: Callback<(Episode, bool)>,
}

/// An episode row. An episode straight from the feed of a podcast the user doesn't subscribe to
/// is resolved to its server id when it's first played or its menu opened, and from then on
/// shown as that episode, so its progress is kept and every action works.
#[function_component(EpisodeListItem)]
pub fn episode_list_item(props: &EpisodeListItemProps) -> Html {
    let resolved = use_state(|| None::<(Episode, bool)>);
    {
        // The row being reused for another episode drops the old resolution.
        let resolved = resolved.clone();
        use_effect_with(props.episode.episodeurl.clone(), move |url| {
            if resolved.as_ref().is_some_and(|(e, _)| &e.episodeurl != url) {
                resolved.set(None);
            }
        });
    }
    let mut body = props.clone();
    if let Some((episode, open_menu)) = (*resolved).clone() {
        if episode.episodeurl == props.episode.episodeurl {
            body.episode = episode;
            body.open_menu = open_menu;
        }
    }
    body.on_resolved = {
        let resolved = resolved.clone();
        Callback::from(move |r: (Episode, bool)| resolved.set(Some(r)))
    };
    let key = body.episode.episodeid.to_string();
    html! { <EpisodeListItemBody {key} ..body /> }
}

#[function_component(EpisodeListItemBody)]
fn episode_list_item_body(props: &EpisodeListItemProps) -> Html {
    let (i18n, _) = use_translation();
    let i18n_completed = i18n.t("episode_list_item.completed").to_string();
    let inbox_busy = use_state(|| false);
    // Use selective subscriptions to only re-render when relevant state changes
    let episode_id = props.episode.episodeid;

    // Consolidate same-store reads into single selectors. Each use_selector adds yewdux
    // bookkeeping + an equality check on every store change, so collapsing 3 → 1 per store
    // halves mount cost across 50 cards.
    let episode_status = use_selector(move |state: &EpisodeStatusState| {
        (
            state.completed_episodes.contains(&episode_id),
            state.downloaded_episodes.is_server_download(episode_id),
            state.downloaded_episodes.is_local_download(episode_id),
            state.saved_episodes.iter().any(|e| e.episodeid == episode_id),
            state
                .queued_episode_ids
                .as_ref()
                .map_or(false, |ids| ids.contains(&episode_id)),
        )
    });
    let (is_completed, is_downloaded_server, is_downloaded_local, is_saved, is_queued) =
        *episode_status;

    let is_hidden = use_selector_with_deps(
        |s: &crate::components::triage::HiddenState, episode: &Episode| s.is_hidden(episode),
        props.episode.clone(),
    );

    let user_prefs = use_selector(|state: &UserPreferencesState| {
        (
            state.user_tz.clone(),
            state.date_format.clone(),
            state.hour_preference,
        )
    });
    let (user_tz, date_format, hour_preference) = (*user_prefs).clone();

    let auth_details = use_selector(|state: &AppState| state.auth_details.clone());
    let user_details = use_selector(|state: &AppState| state.user_details.clone());
    let selected_for_deletion = use_selector(move |state: &AppState| {
        state.selected_episodes_for_deletion.contains(&episode_id)
    });
    let podcast_added = use_selector(|state: &PodcastFeedState| state.podcast_added);

    // Selector returns (is_current, is_active_and_playing, is_loading) for THIS episode only.
    // Only this episode re-renders when its own play state changes; other episodes are unaffected.
    let play_state = use_selector(move |state: &UIState| {
        let is_current = state
            .currently_playing
            .as_ref()
            .map_or(false, |cp| cp.episode_id == episode_id);
        let is_loading = state.loading_episode_id == Some(episode_id);
        (is_current, is_current && state.audio_playing.unwrap_or(false), is_loading)
    });
    let (_is_current_episode, is_active_and_playing, is_loading) = *play_state;

    /*
    Item Shape
    */
    let is_narrow_viewport = *use_memo((), |_| {
        web_sys::window().expect("no global window exists")
            .inner_width().unwrap().as_f64().unwrap() < 500.0
    });

    // let desc_expanded = desc_state
    //     .expanded_descriptions
    //     .contains(&props.episode.episodeid.to_string());

    // #[wasm_bindgen]
    // extern "C" {
    //     #[wasm_bindgen(js_namespace = window)]
    //     fn toggleDescription(guid: &str, expanded: bool);
    // }
    // let toggle_expanded = {
    //     let desc_dispatch = desc_dispatch.clone();
    //     let episode_guid = props.episode.episodeid.clone().to_string();

    //     Callback::from(move |_: MouseEvent| {
    //         let guid = episode_guid.clone();
    //         desc_dispatch.reduce_mut(move |state| {
    //             if state.expanded_descriptions.contains(&guid) {
    //                 state.expanded_descriptions.remove(&guid);
    //                 toggleDescription(&guid, false);
    //             } else {
    //                 state.expanded_descriptions.insert(guid.clone());
    //                 toggleDescription(&guid, true);
    //             }
    //         });
    //     })
    // };

    /*
    Modal interactions
    */
    let show_modal = use_state(|| false);

    let on_modal_open = {
        let show_modal = show_modal.clone();
        Callback::from(move |_: i32| show_modal.set(true))
    };

    let on_modal_close: Callback<MouseEvent> = {
        let show_modal = show_modal.clone();
        Callback::from(move |_: MouseEvent| show_modal.set(false))
    };

    /*
    Audio Player
    */
    // is_current_episode and is_active_and_playing come from the play_state selector above

    let formatted_pub_date = use_memo(
        (
            props.episode.episodepubdate.clone(),
            user_tz.clone(),
            date_format.clone(),
            hour_preference,
        ),
        |(pubdate, tz, fmt, hour)| {
            let date_fmt = match_date_format(fmt.as_deref());
            let datetime = parse_date(pubdate, tz);
            format_datetime(&datetime, hour, date_fmt)
        },
    );

    // Empty when signed out, which the desktop app allows for listening to its downloads.
    let api_key = auth_details
        .as_ref()
        .as_ref()
        .and_then(|ud| ud.api_key.clone())
        .unwrap_or_default();
    let user_id = user_details
        .as_ref()
        .as_ref()
        .map(|ud| ud.UserID)
        .unwrap_or_default();
    let server_name = auth_details
        .as_ref()
        .as_ref()
        .map(|ud| ud.server_name.clone())
        .unwrap_or_default();

    // Compute is_local inline instead of passing it via app_state
    let is_local = if podcast_added.unwrap_or(false) && props.episode.episodeid != 0 {
        is_downloaded_server || is_downloaded_local
    } else {
        false
    };

    let on_play_pause = {
        let episode = props.episode.clone();
        let on_resolved = props.on_resolved.clone();
        let api_key = api_key.clone();
        let user_id = user_id.clone();
        let server_name = server_name.clone();
        let is_local = is_local;

        Callback::from(move |e: MouseEvent| {
            let audio_dispatch = Dispatch::<UIState>::global();
            let current_state = audio_dispatch.get();
            let is_current = current_state
                .currently_playing
                .as_ref()
                .map_or(false, |cp| cp.episode_id == episode.episodeid);
            if is_current {
                // Toggle the ACTIVE media element. The previous code only handled the legacy
                // `audio_element`, which is `None` for streamed playback; both RSS audio and
                // YouTube video play through `media_element`. As a result the click flipped
                // `audio_playing` without ever pausing/resuming the media, leaving the row's
                // play/pause button out of sync with playback (issue #449). `toggle_playback`
                // prefers `media_element` and falls back to `audio_element`, and the media
                // element's play/pause event listeners keep `audio_playing` in sync afterwards.
                audio_dispatch.reduce_mut(|state| {
                    state.toggle_playback();
                });
            } else if crate::requests::pod_req::is_resolvable_feed_episode(&episode) {
                let (episode, api_key, server_name) = (episode.clone(), api_key.clone(), server_name.clone());
                let on_resolved = on_resolved.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    let episode = match crate::requests::pod_req::resolve_feed_episode(&server_name, &api_key, user_id, &episode).await {
                        Ok(resolved) => {
                            on_resolved.emit((resolved.clone(), false));
                            resolved
                        }
                        Err(_) => episode,
                    };
                    let audio_dispatch = Dispatch::<UIState>::global();
                    let state = audio_dispatch.get();
                    on_play_click(episode, api_key, user_id, server_name, audio_dispatch, state, false, false, None).emit(e);
                });
            } else {
                let episode_id = episode.episodeid;
                audio_dispatch.reduce_mut(move |state| {
                    state.loading_episode_id = Some(episode_id);
                });
                on_play_click(
                    episode.clone(),
                    api_key.clone(),
                    user_id,
                    server_name.clone(),
                    audio_dispatch.clone(),
                    current_state.clone(),
                    is_local,
                    false,
                    None,
                )
                .emit(e);
            }
        })
    };

    /*
    Episode Information
    */

    // Sanitized once per description for the whole session (see `card_description`):
    // cards remount as the virtual list scrolls, so a per-mount memo isn't enough.
    let episode_description = use_memo(props.episode.episodedescription.clone(), |desc| {
        card_description(desc).to_string()
    });

    let (_listen_duration_str, listen_duration_percentage) = {
        let lds = format_time(props.episode.listenduration);
        let ldp = if props.episode.listenduration > 0 && props.episode.episodeduration > 0 {
            ((props.episode.listenduration * 100) / props.episode.episodeduration).min(100)
        } else {
            0
        };
        (lds, ldp)
    };

    let episode_duration_str = format_time(props.episode.episodeduration);
    let remaining_str = (props.episode.listenduration > 0
        && props.episode.episodeduration > props.episode.listenduration)
        .then(|| {
            i18n.t("episode_list_item.time_left")
                .replace("{time}", &format_time(props.episode.episodeduration - props.episode.listenduration))
        });

    let art_src = if props.episode.episodeartwork.is_empty() {
        props.episode.artworkurl.clone()
    } else {
        props.episode.episodeartwork.clone()
    };
    let accent = use_art_accent(&art_src);

    let show_podcast = props.show_podcast && !props.episode.podcastname.is_empty();
    let on_podcast_click = {
        let server_name = server_name.clone();
        let api_key = api_key.clone();
        let podcast_id = props.episode.podcastid;
        Callback::from(move |e: MouseEvent| {
            e.stop_propagation();
            open_podcast_by_id(
                server_name.clone(),
                api_key.clone(),
                user_id,
                podcast_id,
                BrowserHistory::new(),
                e,
            );
        })
    };

    // is_completed is already defined via use_selector above

    let checkbox_ep = props.episode.episodeid;

    // Handle context menu position
    // let context_menu_style = if props.show_context_menu {
    //     format!(
    //         "position: fixed; top: {}px; left: {}px; z-index: 1000;",
    //         props.context_menu_position.1, props.context_menu_position.0
    //     )
    // } else {
    //     String::new()
    // };

    /*
    Set up Context Menu
    */
    // Episodes with episodeid <= 0 come from external feeds (unsubscribed podcasts).
    // Only show the context menu for episodes the user can actually interact with.
    let can_use_context_menu = props.episode.episodeid > 0;
    // An episode straight from a feed gets its server id when its menu is first opened.
    let resolvable = crate::requests::pod_req::is_resolvable_feed_episode(&props.episode);
    let resolving = use_state(|| false);
    let resolve_for_menu = {
        let episode = props.episode.clone();
        let on_resolved = props.on_resolved.clone();
        let resolving = resolving.clone();
        let (server_name, api_key) = (server_name.clone(), api_key.clone());
        let failed = i18n.t("episode_list_item.resolve_failed").to_string();
        Callback::from(move |e: MouseEvent| {
            e.stop_propagation();
            if *resolving {
                return;
            }
            resolving.set(true);
            let (episode, on_resolved, resolving) = (episode.clone(), on_resolved.clone(), resolving.clone());
            let (server_name, api_key, failed) = (server_name.clone(), api_key.clone(), failed.clone());
            wasm_bindgen_futures::spawn_local(async move {
                match crate::requests::pod_req::resolve_feed_episode(&server_name, &api_key, user_id, &episode).await {
                    Ok(resolved) => on_resolved.emit((resolved, true)),
                    Err(_) => {
                        resolving.set(false);
                        Dispatch::<crate::components::context::NotificationState>::global()
                            .reduce_mut(|s| s.error_message = Some(failed));
                    }
                }
            });
        })
    };

    let show_context_menu = use_state(|| false);
    let context_menu_position = use_state(|| (0, 0));

    // Long press handler - simulate clicking the context button
    let context_button_ref = use_node_ref();
    {
        // Resolved from a feed episode because its menu was asked for: open it now.
        let context_button_ref = context_button_ref.clone();
        use_effect_with(props.open_menu, move |open| {
            if *open {
                if let Some(button) = context_button_ref
                    .cast::<web_sys::Element>()
                    .and_then(|div| div.query_selector("button").ok().flatten())
                    .and_then(|b| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(b).ok())
                {
                    button.click();
                }
            }
        });
    }
    let on_long_press = {
        let context_button_ref = context_button_ref.clone();
        let show_context_menu = show_context_menu.clone();
        let context_menu_position = context_menu_position.clone();

        let resolve_for_menu = resolve_for_menu.clone();
        Callback::from(move |event: TouchEvent| {
            if resolvable {
                event.prevent_default();
                if let Ok(click) = MouseEvent::new("click") {
                    resolve_for_menu.emit(click);
                }
                return;
            }
            if !can_use_context_menu { return; }
            if let Some(touch) = event.touches().get(0) {
                event.prevent_default();
                // Record position for the context menu
                context_menu_position.set((touch.client_x(), touch.client_y()));

                // Find and click the context button (if it exists)
                if let Some(button) = context_button_ref.cast::<web_sys::HtmlElement>() {
                    button.click();
                } else {
                    show_context_menu.set(true);
                }
            }
        })
    };

    // Close context menu callback
    let close_context_menu: Callback<()> = {
        let show_context_menu = show_context_menu.clone();
        Callback::from(move |_| {
            show_context_menu.set(false);
        })
    };

    // Setup long press detection
    let (on_touch_start, on_touch_end, on_touch_move, is_long_press_state, is_pressing_state) =
        use_long_press(on_long_press, Some(600)); // 600ms for long press

    // When long press is detected through the hook, update our state
    {
        let show_context_menu = show_context_menu.clone();
        use_effect_with(is_long_press_state, move |is_pressed| {
            if **is_pressed && can_use_context_menu {
                show_context_menu.set(true);
            }
            || ()
        });
    }

    /*
    Show-Notes
    */
    let browser_history = BrowserHistory::new();
    let on_shownotes_click = {
        let is_local_for_shownotes = is_downloaded_server;
        let src = if props.episode.episodeurl.contains("youtube.com") {
            format!(
                "{}/api/data/stream/{}?api_key={}&user_id={}&type=youtube",
                server_name, props.episode.episodeid, api_key, user_id
            )
        } else if is_local_for_shownotes
            || props.episode.downloaded
            || props.episode.episodeurl.starts_with("local://")
        {
            // Server-downloaded and local-media episodes stream through the backend.
            format!(
                "{}/api/data/stream/{}?api_key={}&user_id={}",
                server_name, props.episode.episodeid, api_key, user_id
            )
        } else {
            props.episode.episodeurl.clone()
        };

        on_shownotes_click(
            browser_history.clone(),
            Dispatch::<AppState>::global(),
            props.episode.episodeid.clone(),
            props.episode.feedurl.clone(),
            src,
            props.episode.episodetitle.clone(),
            true,
            false,
            props.episode.is_youtube,
        )
    };

    // A real link, so ctrl/cmd/middle-click opens the episode in a new tab; a plain click
    // stays in the app.
    let episode_href = (props.episode.episodeid > 0).then(|| {
        if props.episode.is_youtube {
            format!("/episode?episode_id={}&youtube=true", props.episode.episodeid)
        } else {
            format!("/episode?episode_id={}", props.episode.episodeid)
        }
    });
    let on_title_click = {
        let open = on_shownotes_click.clone();
        Callback::from(move |e: MouseEvent| {
            if e.ctrl_key() || e.meta_key() || e.shift_key() || e.alt_key() || e.button() != 0 {
                return;
            }
            e.prevent_default();
            open.emit(e);
        })
    };

    let pct = if is_completed { 100 } else { listen_duration_percentage };
    let row_style = format!(
        "user-select: {};{}",
        if *is_pressing_state { "none" } else { "auto" },
        accent_style(&accent),
    );
    let play_title = if is_active_and_playing {
        i18n.t("episode_list_item.pause").to_string()
    } else if props.episode.listenduration > 0 && !is_completed {
        i18n.t("episode_list_item.resume").to_string()
    } else {
        i18n.t("episode_list_item.play").to_string()
    };
    let has_media = !props.episode.episodeurl.is_empty();

    // One-tap triage on inbox cards. Queue, save and played take the card out through the shared
    // episode state; dismissing tells the page directly.
    let inbox_buttons = if props.page_type == PageType::Inbox {
        let busy = inbox_busy.clone();
        let button = |action: InboxAction, icon: &str, label: String| {
            let episode = props.episode.clone();
            let on_removed = props.on_episode_removed.clone();
            let disabled = *busy;
            let busy = busy.clone();
            let onclick = Callback::from(move |e: MouseEvent| {
                e.stop_propagation();
                if *busy {
                    return;
                }
                busy.set(true);
                let id = episode.episodeid;
                let on_removed = on_removed.clone();
                let busy_done = busy.clone();
                inbox_actions::run(action, episode.clone(), move || {
                    busy_done.set(false);
                    if action == InboxAction::Dismiss {
                        on_removed.emit(id);
                    }
                });
            });
            html! {
                <button class="ep-inbox-btn" title={label.clone()} aria-label={label.clone()} {disabled} {onclick}>
                    <i class={classes!("ph", icon.to_string())}></i>
                    <span>{ label }</span>
                </button>
            }
        };
        let label_click = {
            let episode = props.episode.clone();
            Callback::from(move |e: MouseEvent| {
                e.stop_propagation();
                crate::components::labels::open_picker(vec![crate::requests::inbox_req::EpisodeRef::from(&episode)]);
            })
        };
        let label_text = i18n.t("labels.labels").to_string();
        html! {
            <div class="ep-inbox-actions">
                { button(InboxAction::PlayNext, "ph-skip-forward", i18n.t("inbox.play_next").to_string()) }
                { button(InboxAction::Queue, "ph-queue", i18n.t("inbox.queue").to_string()) }
                { button(InboxAction::Save, "ph-bookmark-simple", i18n.t("inbox.save").to_string()) }
                { button(InboxAction::MarkPlayed, "ph-check", i18n.t("inbox.mark_played").to_string()) }
                <button class="ep-inbox-btn" title={label_text.clone()} aria-label={label_text.clone()} onclick={label_click}>
                    <i class="ph ph-tag"></i>
                    <span>{ label_text }</span>
                </button>
                { button(InboxAction::Dismiss, "ph-x", i18n.t("inbox.dismiss").to_string()) }
            </div>
        }
    } else {
        html! {}
    };

    html! {
        <div>
            <div
                class={classes!(
                    "ep-row",
                    accent.is_some().then_some("ep-row--art"),
                    _is_current_episode.then_some("ep-row--current"),
                    if *is_pressing_state { "ep-row--pressing" } else { "" },
                    if props.is_delete_mode || props.drag_callbacks.draggable() { "ep-row--select" } else { "" }
                )}
                style={row_style}
                ontouchstart={ on_touch_start.clone() }
                ontouchend={ on_touch_end.clone() }
                ontouchmove={ on_touch_move.clone() }

                draggable={ props.drag_callbacks.draggable().to_string() }
                ondragstart={ props.drag_callbacks.ondragstart.clone() }
                ondragenter={ props.drag_callbacks.ondragenter.clone() }
                ondragover={ props.drag_callbacks.ondragover.clone() }
                ondrop={ props.drag_callbacks.ondrop.clone() }

                data-id={ props.episode.episodeid.to_string() }
            >
                {
                    if props.drag_callbacks.draggable() {
                        html!{
                            <div class="drag-handle-wrapper flex items-center justify-center w-10 h-full touch-none">
                                <button class="drag-handle cursor-grab">
                                    <i class="ph ph-dots-six-vertical"></i>
                                </button>
                            </div>
                        }
                    } else {
                        html!{ }
                    }
                }

                {
                    if props.is_delete_mode {
                        let is_checked = props.is_selected.unwrap_or(*selected_for_deletion);
                        let ep_id = props.episode.episodeid;
                        let on_above = props.on_select_above.reform(move |_: MouseEvent| ep_id);
                        let on_below = props.on_select_below.reform(move |_: MouseEvent| ep_id);
                        html! {
                            <div class="ep-select-col">
                                <button class="ep-range-btn" onclick={on_above} title="Select all above">
                                    <i class="ph ph-caret-up"></i>
                                </button>
                                <input
                                    type="checkbox"
                                    checked={is_checked}
                                    class="podcast-dropdown-checkbox h-5 w-5 rounded border-2 cursor-pointer"
                                    onchange={props.on_checkbox_change.reform(move |_| checkbox_ep)}
                                />
                                <button class="ep-range-btn" onclick={on_below} title="Select all below">
                                    <i class="ph ph-caret-down"></i>
                                </button>
                            </div>
                        }
                    } else {
                        html! {}
                    }
                }

                <div
                    class={classes!("ep-art-wrap", has_media.then_some("ep-art-wrap--playable"))}
                    onclick={has_media.then(|| on_play_pause.clone())}
                    title={has_media.then(|| play_title.clone())}
                >
                    <FallbackImage size={Some(192)}
                        src={art_src.clone()}
                        fallback={crate::components::gen_components::DEFAULT_EPISODE_ART}
                        alt={format!("Cover for {}", props.episode.episodetitle)}
                        class="ep-art-img"
                    />
                    if _is_current_episode {
                        <div class="ep-art-overlay ep-art-overlay--current">
                            if is_active_and_playing {
                                <span class="ep-eq" aria-hidden="true"><span></span><span></span><span></span></span>
                            } else {
                                <i class="ph ph-pause"></i>
                            }
                        </div>
                    } else if has_media {
                        <div class="ep-art-overlay ep-art-overlay--hover">
                            <i class="ph ph-play"></i>
                        </div>
                    }
                    if is_completed && !_is_current_episode {
                        <div class="ep-art-badge"><i class="ph ph-check-circle"></i></div>
                    }
                </div>

                <div class="ep-body">
                    if show_podcast {
                        if props.episode.podcastid > 0 {
                            <button class="ep-podcast" onclick={on_podcast_click.clone()}>
                                { props.episode.podcastname.clone() }
                            </button>
                        } else {
                            <span class="ep-podcast">{ props.episode.podcastname.clone() }</span>
                        }
                    }
                    <a class="ep-title cursor-pointer" href={episode_href} onclick={on_title_click}>
                        { props.episode.episodetitle.clone() }
                    </a>
                    if !show_podcast {
                        <hr class="ep-divider" />
                    }
                    <div class="ep-desc cursor-pointer"
                        onclick={
                            let episode_id = props.episode.episodeid;
                            let omo = on_modal_open.clone();
                            Callback::from(move |e: MouseEvent| {
                                e.prevent_default();
                                omo.emit(episode_id);
                            })
                        }
                    >
                        <RawHtml html={(*episode_description).clone()} />
                    </div>
                    <div class="ep-meta">
                        <span>{ (*formatted_pub_date).clone() }</span>
                        <span class="ep-meta-sep">{ "\u{00B7}" }</span>
                        {
                            if is_completed {
                                if is_narrow_viewport {
                                    html! { <span class="ep-meta-played"><i class="ph ph-check"></i>{ " " }{ &i18n_completed }</span> }
                                } else {
                                    html! {
                                        <>
                                            <span>{ episode_duration_str.clone() }</span>
                                            <span class="ep-meta-played"><i class="ph ph-check"></i>{ " " }{ &i18n_completed }</span>
                                        </>
                                    }
                                }
                            } else if let Some(left) = remaining_str.clone() {
                                html! { <span class="ep-meta-left">{ left }</span> }
                            } else {
                                html! { <span>{ episode_duration_str.clone() }</span> }
                            }
                        }
                        <AdSummaryBadge episode={props.episode.clone()} />
                        <span class="ep-meta-icons">
                            if *is_hidden {
                                <i class="ph ph-eye-slash" title={i18n.t("triage.hidden").to_string()}></i>
                            }
                            if is_saved {
                                <i class="ph ph-bookmark-simple" title={i18n.t("episode_list_item.saved").to_string()}></i>
                            }
                            if is_queued {
                                <i class="ph ph-queue" title={i18n.t("episode_list_item.queued").to_string()}></i>
                            }
                            if is_downloaded_server {
                                <i class="ph ph-cloud-check" title={i18n.t("episode_list_item.downloaded").to_string()}></i>
                            }
                            if is_downloaded_local {
                                <i class="ph ph-laptop" title={i18n.t("desktop.on_this_computer").to_string()}></i>
                            }
                        </span>
                        <LabelChips episode_id={props.episode.episodeid} is_youtube={props.episode.is_youtube} editable={true} />
                    </div>
                    if props.page_type == PageType::Inbox {
                        { inbox_buttons }
                    }
                </div>

                if has_media {
                    <div class="ep-actions">
                        <button
                            class={classes!(
                                "ep-play",
                                is_active_and_playing.then_some("ep-play--playing"),
                                (is_completed && !_is_current_episode).then_some("ep-play--done"),
                            )}
                            onclick={on_play_pause.clone()}
                            title={play_title.clone()}
                            aria-label={play_title.clone()}
                        >
                            <svg class="ep-play-ring" viewBox="0 0 42 42" aria-hidden="true">
                                <circle class="ep-play-track" cx="21" cy="21" r="19.75" />
                                if pct > 0 {
                                    <circle
                                        class="ep-play-arc"
                                        cx="21" cy="21" r="19.75"
                                        pathLength="100"
                                        stroke-dasharray={format!("{} 100", pct)}
                                    />
                                }
                            </svg>
                            {
                                if is_loading {
                                    html! { <i class="ph ph-spinner" style="animation: spin 1s linear infinite;"></i> }
                                } else if is_active_and_playing {
                                    html! { <i class="ph ph-pause"></i> }
                                } else if is_completed && !_is_current_episode {
                                    html! {
                                        <>
                                            <i class="ph ph-check ep-play-done"></i>
                                            <i class="ph ph-play ep-play-replay"></i>
                                        </>
                                    }
                                } else {
                                    html! { <i class="ph ph-play"></i> }
                                }
                            }
                        </button>
                        if resolvable {
                            <div class="context-button-wrapper">
                                <button class="ico" onclick={resolve_for_menu.clone()} disabled={*resolving}>
                                    if *resolving {
                                        <i class="ph ph-spinner" style="animation: spin 1s linear infinite;"></i>
                                    } else {
                                        <i class="ph ph-dots-three"></i>
                                    }
                                </button>
                            </div>
                        }
                        if can_use_context_menu {
                            <div ref={context_button_ref.clone()}>
                                <ContextMenuButton
                                    episode={props.episode.clone()}
                                    page_type={props.page_type.clone()}
                                    on_episode_removed={props.on_episode_removed.clone()}
                                    active_collection_id={props.active_collection_id}
                                    active_collection_is_default={props.active_collection_is_default}
                                />
                            </div>
                        }
                    </div>
                }
            </div>

            {
                if *show_context_menu && can_use_context_menu {
                    html! {
                        <ContextMenuButton
                            episode={props.episode.clone()}
                            page_type={props.page_type.clone()}
                            show_menu_only={true}
                            position={Some(*context_menu_position)}
                            on_close={close_context_menu.clone()}
                            on_episode_removed={props.on_episode_removed.clone()}
                            active_collection_id={props.active_collection_id}
                            active_collection_is_default={props.active_collection_is_default}
                        />
                    }
                } else {
                    html! {}
                }
            }

            if *show_modal {
                <EpisodeModal
                    episode_id={props.episode.episodeid}
                    episode_url={props.episode.episodeurl.clone()}
                    episode_artwork={art_src.clone()}
                    episode_title={props.episode.episodetitle.clone()}
                    description={(*episode_description).clone()}
                    format_release={(*formatted_pub_date).clone()}
                    duration={props.episode.episodeduration}
                    on_close={on_modal_close.clone()}
                    on_show_notes={on_shownotes_click.clone()}
                    listen_duration_percentage={listen_duration_percentage}
                    is_youtube={props.episode.is_youtube}
                    is_video={props.episode.is_video}
                    podcast_name={(!props.episode.podcastname.is_empty()).then(|| props.episode.podcastname.clone())}
                    on_podcast_click={(props.episode.podcastid > 0).then(|| on_podcast_click.clone())}
                    on_play={has_media.then(|| on_play_pause.clone())}
                    is_playing={is_active_and_playing}
                    is_loading={is_loading}
                    remaining={remaining_str.clone()}
                    is_completed={is_completed}
                    accent={accent.clone()}
                    episode={can_use_context_menu.then(|| props.episode.clone())}
                    page_type={props.page_type.clone()}
                    on_episode_removed={props.on_episode_removed.clone()}
                />
            }
        </div>
    }
}
