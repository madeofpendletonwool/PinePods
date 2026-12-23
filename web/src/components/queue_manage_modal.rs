use crate::components::context::{AppState, EpisodeStatusState, NotificationState, UIState};
use crate::components::gen_components::FallbackImage;
use crate::components::gen_funcs::format_time;
use crate::requests::episode::Episode;
use crate::requests::pod_req::{
    call_get_queued_episodes, call_remove_queued_episode, call_reorder_queue, call_sort_queue,
    QueueOrder, QueuePodcastRequest, QueuedEpisodesResponse, ReorderQueueItem, SortQueueRequest,
};
use crate::components::i18n::use_translation;
use std::collections::HashSet;
use wasm_bindgen_futures::spawn_local;
use web_sys::{HtmlInputElement, HtmlSelectElement, MouseEvent};
use yew::prelude::*;
use yewdux::prelude::*;

/// The orders on offer, with the select's value and label key.
const ORDERS: [(QueueOrder, &str, &str); 8] = [
    (QueueOrder::Current, "current", "queue_panel.sort_none"),
    (QueueOrder::Shuffle, "shuffle", "queue_panel.shuffle"),
    (QueueOrder::SmartShuffle, "smart_shuffle", "queue_panel.smart_shuffle"),
    (QueueOrder::DateDesc, "date_desc", "queue_panel.date_newest_first"),
    (QueueOrder::DateAsc, "date_asc", "queue_panel.date_oldest_first"),
    (QueueOrder::DurationAsc, "duration_asc", "queue_panel.shortest_first"),
    (QueueOrder::DurationDesc, "duration_desc", "queue_panel.longest_first"),
    (QueueOrder::Priority, "priority", "queue_panel.priority_first"),
];

/// Which destructive action the inline confirmation step is guarding.
#[derive(Clone, Copy, PartialEq)]
enum ConfirmAction {
    Reorder,
    Remove,
}

/// Seconds of listening left in the queue at normal speed: finished episodes don't count and
/// started ones count what's left. `playing` is the loaded episode (id, is_youtube, position),
/// whose live position is newer than the server's.
pub fn queue_seconds_left(episodes: &[Episode], playing: Option<(i32, bool, f64)>) -> i64 {
    episodes
        .iter()
        .filter(|e| !e.completed)
        .map(|e| {
            let heard = match playing {
                Some((id, yt, position)) if id == e.episodeid && yt == e.is_youtube => position as i64,
                _ => e.listenduration as i64,
            };
            (e.episodeduration as i64 - heard).max(0)
        })
        .sum()
}

#[derive(Properties, PartialEq)]
pub struct QueueSummaryProps {
    pub episodes: Vec<Episode>,
}

/// "12 episodes · 5h 20m left".
#[function_component(QueueSummary)]
pub fn queue_summary(props: &QueueSummaryProps) -> Html {
    let (i18n, _) = use_translation();
    let playing = use_selector(|s: &UIState| {
        s.currently_playing.as_ref().map(|p| (p.episode_id, p.is_youtube, s.current_time_seconds.floor()))
    });
    let count = props.episodes.len();
    let episodes = match count {
        1 => i18n.t("queue_panel.one_episode"),
        _ => i18n.t("queue_panel.episode_count").replace("{count}", &count.to_string()),
    };
    let minutes = (queue_seconds_left(&props.episodes, *playing) + 59) / 60;
    let left = if minutes >= 60 {
        i18n.t("queue_panel.time_left_hours")
            .replace("{hours}", &(minutes / 60).to_string())
            .replace("{minutes}", &(minutes % 60).to_string())
    } else {
        i18n.t("queue_panel.time_left_minutes").replace("{minutes}", &minutes.to_string())
    };
    html! {
        <div class="queue-sub" title={i18n.t("queue_panel.time_left_hint")}>
            { format!("{episodes} \u{00B7} {left}") }
        </div>
    }
}

/// An episode and a video can share an id.
type QueueKey = (i32, bool);

fn key_of(e: &Episode) -> QueueKey {
    (e.episodeid, e.is_youtube)
}

#[derive(Properties, PartialEq)]
pub struct QueueManageModalProps {
    pub on_close: Callback<()>,
}

#[function_component(QueueManageModal)]
pub fn queue_manage_modal(props: &QueueManageModalProps) -> Html {
    let (i18n, _) = use_translation();
    let queue = use_selector(|s: &EpisodeStatusState| s.queued_episodes.clone());
    let queue: Vec<Episode> = queue.as_ref().as_ref().map(|r| r.episodes.clone()).unwrap_or_default();
    let session = use_selector(|s: &AppState| {
        s.auth_details.as_ref().zip(s.user_details.as_ref()).map(|(a, u)| (a.server_name.clone(), a.api_key.clone(), u.UserID))
    });
    let (server, api_key, user_id) = session.as_ref().clone().unwrap_or_default();

    let sort_order = use_state(|| QueueOrder::Current);
    let group_by_podcast = use_state(|| false);
    // Bumped to draw another shuffle.
    let shuffle_round = use_state(|| 0_u32);
    let search = use_state(String::new);
    let selected = use_state(HashSet::<QueueKey>::new);
    let confirm = use_state(|| Option::<ConfirmAction>::None);
    let applying = use_state(|| false);

    let grouping = *group_by_podcast && *sort_order != QueueOrder::SmartShuffle;
    let wants_new_order = *sort_order != QueueOrder::Current || grouping;

    // The server works the order out, so every app sorts alike. It comes back as a preview
    // here and is saved, exactly as shown, on Apply.
    let sorted = use_state(|| None::<Vec<Episode>>);
    let latest_request = use_mut_ref(|| 0_u32);
    {
        let sorted = sorted.clone();
        let sort_order = sort_order.clone();
        let (server, api_key) = (server.clone(), api_key.clone());
        let keys: Vec<QueueKey> = queue.iter().map(key_of).collect();
        use_effect_with((*sort_order, grouping, *shuffle_round, keys), move |&(order, group, _, _)| {
            *latest_request.borrow_mut() += 1;
            let this_request = *latest_request.borrow();
            sorted.set(None);
            if order != QueueOrder::Current || group {
                let ui = Dispatch::<UIState>::global().get();
                let playing = ui.currently_playing.as_ref();
                let request = SortQueueRequest {
                    user_id,
                    order,
                    group_by_podcast: group,
                    preview: true,
                    playing_episode_id: playing.map(|p| p.episode_id),
                    playing_is_youtube: playing.map(|p| p.is_youtube),
                };
                spawn_local(async move {
                    let result = call_sort_queue(&server, &api_key, &request).await;
                    if *latest_request.borrow() != this_request {
                        return;
                    }
                    match result {
                        Ok(episodes) => sorted.set(Some(episodes)),
                        Err(e) => {
                            sort_order.set(QueueOrder::Current);
                            Dispatch::<NotificationState>::global()
                                .reduce_mut(|s| s.error_message = Some(e.to_string()));
                        }
                    }
                });
            }
            || ()
        });
    }

    // Search only affects which rows are shown, never the order that gets saved.
    let ordered: Vec<Episode> = (*sorted).clone().unwrap_or_else(|| queue.clone());
    let has_order_change = wants_new_order && sorted.is_some();

    let search_term = (*search).to_lowercase();
    let displayed: Vec<Episode> = ordered
        .iter()
        .filter(|e| {
            search_term.is_empty()
                || e.episodetitle.to_lowercase().contains(&search_term)
                || e.podcastname.to_lowercase().contains(&search_term)
        })
        .cloned()
        .collect();

    // ── i18n strings ─────────────────────────────────────────────────────────────────────────
    let i18n_title = i18n.t("queue_panel.manage_queue_title").to_string();
    let i18n_sort = i18n.t("queue_panel.sort").to_string();
    let i18n_group = i18n.t("queue_panel.group_by_podcast").to_string();
    let i18n_search = i18n.t("queue_panel.search_episodes").to_string();
    let i18n_preview = i18n.t("queue_panel.preview_new_order").to_string();
    let i18n_no_matches = i18n.t("queue_panel.no_matches").to_string();
    let i18n_apply = i18n.t("queue_panel.apply_new_order").to_string();
    let i18n_warning = i18n.t("queue_panel.irreversible_warning").to_string();
    let i18n_confirm_apply = i18n.t("queue_panel.confirm_apply").to_string();
    let i18n_confirm_apply_msg = i18n.t("queue_panel.confirm_apply_order").to_string();
    let i18n_cancel = i18n.t("queue_panel.cancel").to_string();
    let i18n_close = i18n.t("queue_panel.close").to_string();
    let i18n_confirm_remove = i18n.t("queue_panel.confirm_remove").to_string();
    let i18n_applying = i18n.t("queue_panel.applying").to_string();
    let selected_count = selected.len();
    let i18n_remove_selected = i18n
        .t("queue_panel.remove_selected_count")
        .replace("{count}", &selected_count.to_string());
    let i18n_confirm_remove_msg = i18n
        .t("queue_panel.confirm_remove_selected")
        .replace("{count}", &selected_count.to_string());

    // ── Callbacks ────────────────────────────────────────────────────────────────────────────
    let close = {
        let on_close = props.on_close.clone();
        Callback::from(move |_: MouseEvent| on_close.emit(()))
    };
    let stop = Callback::from(|e: MouseEvent| e.stop_propagation());

    let on_search = {
        let search = search.clone();
        Callback::from(move |e: InputEvent| {
            let input: HtmlInputElement = e.target_unchecked_into();
            search.set(input.value());
        })
    };

    let on_order = {
        let sort_order = sort_order.clone();
        Callback::from(move |e: Event| {
            let value = e.target_unchecked_into::<HtmlSelectElement>().value();
            if let Some((order, _, _)) = ORDERS.iter().find(|(_, v, _)| *v == value) {
                sort_order.set(*order);
            }
        })
    };
    let shuffle_again = {
        let shuffle_round = shuffle_round.clone();
        Callback::from(move |_: MouseEvent| shuffle_round.set(*shuffle_round + 1))
    };

    let toggle_group = {
        let group_by_podcast = group_by_podcast.clone();
        Callback::from(move |_: MouseEvent| {
            group_by_podcast.set(!*group_by_podcast);
        })
    };

    let toggle_select = {
        let selected = selected.clone();
        move |key: QueueKey| {
            let selected = selected.clone();
            Callback::from(move |e: MouseEvent| {
                e.stop_propagation();
                let mut set = (*selected).clone();
                if !set.remove(&key) {
                    set.insert(key);
                }
                selected.set(set);
            })
        }
    };

    let ask_reorder = {
        let confirm = confirm.clone();
        Callback::from(move |_: MouseEvent| confirm.set(Some(ConfirmAction::Reorder)))
    };
    let ask_remove = {
        let confirm = confirm.clone();
        Callback::from(move |_: MouseEvent| confirm.set(Some(ConfirmAction::Remove)))
    };
    let cancel_confirm = {
        let confirm = confirm.clone();
        Callback::from(move |_: MouseEvent| confirm.set(None))
    };

    // Commit the reordered queue permanently, then close.
    let do_reorder = {
        let server = server.clone();
        let api_key = api_key.clone();
        let on_close = props.on_close.clone();
        let applying = applying.clone();
        let confirm = confirm.clone();
        let ordered = ordered.clone();
        Callback::from(move |_: MouseEvent| {
            let episode_ids: Vec<i32> = ordered.iter().map(|e| e.episodeid).collect();
            let reorder_items: Vec<ReorderQueueItem> = ordered
                .iter()
                .map(|e| ReorderQueueItem {
                    episode_id: e.episodeid,
                    is_youtube: e.is_youtube,
                })
                .collect();
            let ordered_snapshot = ordered.clone();
            let server = server.clone();
            let api_key = api_key.clone();
            let on_close = on_close.clone();
            let applying = applying.clone();
            let confirm = confirm.clone();
            applying.set(true);
            spawn_local(async move {
                match call_reorder_queue(&server, &api_key, &user_id, reorder_items).await {
                    Ok(_) => {
                        Dispatch::<EpisodeStatusState>::global().reduce_mut(move |s| {
                            s.queued_episodes = Some(QueuedEpisodesResponse {
                                episodes: ordered_snapshot,
                            });
                            s.queued_episode_ids = Some(episode_ids);
                        });
                        on_close.emit(());
                    }
                    Err(e) => {
                        Dispatch::<NotificationState>::global()
                            .reduce_mut(|s| s.error_message = Some(format!("{}", e)));
                        applying.set(false);
                        confirm.set(None);
                    }
                }
            });
        })
    };

    // Remove all selected episodes, refetch the queue, keep the modal open (parent re-feeds props).
    let do_remove = {
        let server = server.clone();
        let api_key = api_key.clone();
        let episodes = queue.clone();
        let selected = selected.clone();
        let applying = applying.clone();
        let confirm = confirm.clone();
        Callback::from(move |_: MouseEvent| {
            let targets: Vec<(i32, bool)> = episodes
                .iter()
                .filter(|e| selected.contains(&key_of(e)))
                .map(|e| (e.episodeid, e.is_youtube))
                .collect();
            if targets.is_empty() {
                confirm.set(None);
                return;
            }
            let server = server.clone();
            let api_key = api_key.clone();
            let selected = selected.clone();
            let applying = applying.clone();
            let confirm = confirm.clone();
            applying.set(true);
            spawn_local(async move {
                for (episode_id, is_youtube) in targets {
                    let req = QueuePodcastRequest {
                        episode_id,
                        user_id,
                        is_youtube,
                        playing_episode_id: None,
                        playing_is_youtube: None,
                        position: None,
                    };
                    let _ = call_remove_queued_episode(&server, &api_key, &req).await;
                }
                if let Ok(mut eps) = call_get_queued_episodes(&server, &api_key, &user_id).await {
                    eps.sort_by_key(|e| e.queueposition.unwrap_or(i32::MAX));
                    let ids: Vec<i32> = eps.iter().map(|e| e.episodeid).collect();
                    Dispatch::<EpisodeStatusState>::global().reduce_mut(move |s| {
                        s.queued_episodes = Some(QueuedEpisodesResponse { episodes: eps });
                        s.queued_episode_ids = Some(ids);
                    });
                }
                selected.set(HashSet::new());
                applying.set(false);
                confirm.set(None);
            });
        })
    };

    let is_applying = *applying;

    html! {
        <div class="queue-manage-overlay" onclick={close.clone()}>
            <div class="queue-manage-modal" onclick={stop}>
                <div class="queue-manage-head">
                    <div class="queue-manage-title">{ i18n_title }</div>
                    <button class="player-btn" onclick={close.clone()} title={i18n_close}>
                        <i class="ph ph-x"></i>
                    </button>
                </div>

                <div class="queue-manage-toolbar">
                    <div class="queue-manage-sort">
                        <span class="queue-manage-label">{ i18n_sort.clone() }</span>
                        <select class="select" onchange={on_order} aria-label={i18n_sort}>
                            { for ORDERS.iter().map(|(order, value, label)| html! {
                                <option value={*value} selected={*sort_order == *order}>{ i18n.t(label) }</option>
                            }) }
                        </select>
                        if *sort_order == QueueOrder::Shuffle {
                            <button class="player-btn" onclick={shuffle_again} title={i18n.t("queue_panel.shuffle_again")}>
                                <i class="ph ph-shuffle"></i>
                            </button>
                        }
                    </div>

                    <button
                        class={classes!("queue-manage-toggle", grouping.then_some("is-active"))}
                        onclick={toggle_group}
                        disabled={*sort_order == QueueOrder::SmartShuffle}
                    >
                        <i class={classes!("ph", if grouping { "ph-check-square" } else { "ph-square" })}></i>
                        { i18n_group }
                    </button>

                    <div class="queue-manage-search">
                        <i class="ph ph-magnifying-glass"></i>
                        <input
                            type="text"
                            value={(*search).clone()}
                            oninput={on_search}
                            placeholder={i18n_search}
                        />
                    </div>
                </div>

                if *sort_order == QueueOrder::SmartShuffle {
                    <div class="queue-manage-hint">{ i18n.t("queue_panel.smart_shuffle_hint") }</div>
                }

                if has_order_change {
                    <div class="queue-manage-warning">
                        <i class="ph ph-warning"></i>
                        <span>{ i18n_warning.clone() }</span>
                    </div>
                }

                <div class="queue-manage-preview-label">{ i18n_preview }</div>
                <div class="queue-manage-preview">
                    if displayed.is_empty() {
                        <div class="queue-manage-empty">{ i18n_no_matches }</div>
                    } else {
                        { for displayed.iter().enumerate().map(|(idx, ep)| {
                            let row_key = key_of(ep);
                            let is_sel = selected.contains(&row_key);
                            let on_row_select = toggle_select(row_key);
                            let date = crate::components::gen_funcs::format_date(&ep.episodepubdate);
                            let dur = format_time(ep.episodeduration);
                            html! {
                                <div
                                    class={classes!("queue-manage-row", is_sel.then_some("is-selected"))}
                                    key={format!("{row_key:?}")}
                                    onclick={on_row_select.clone()}
                                >
                                    <button class="queue-manage-check" onclick={on_row_select}>
                                        <i class={classes!("ph", if is_sel { "ph-check-square" } else { "ph-square" })}></i>
                                    </button>
                                    <span class="queue-manage-index">{ idx + 1 }</span>
                                    <FallbackImage size={Some(128)}
                                        src={ep.episodeartwork.clone()}
                                        fallback={crate::components::gen_components::DEFAULT_EPISODE_ART}
                                        alt="Episode art"
                                        class="queue-manage-art"
                                    />
                                    <div class="queue-manage-row-body">
                                        <div class="queue-manage-row-title">{ ep.episodetitle.clone() }</div>
                                        <div class="queue-manage-row-sub">
                                            { format!("{} \u{00B7} {} \u{00B7} {}", ep.podcastname.clone(), date, dur) }
                                        </div>
                                    </div>
                                </div>
                            }
                        }) }
                    }
                </div>

                <div class="queue-manage-actions">
                    <button
                        class="queue-manage-btn queue-manage-btn-danger"
                        onclick={ask_remove}
                        disabled={selected_count == 0 || is_applying}
                    >
                        <i class="ph ph-trash"></i>
                        { i18n_remove_selected }
                    </button>
                    <button
                        class="queue-manage-btn queue-manage-btn-primary"
                        onclick={ask_reorder}
                        disabled={!has_order_change || is_applying}
                    >
                        <i class="ph ph-check"></i>
                        { if is_applying { i18n_applying.clone() } else { i18n_apply.clone() } }
                    </button>
                </div>

                if let Some(action) = *confirm {
                    <div class="queue-manage-confirm-scrim">
                        <div class="queue-manage-confirm">
                            <i class="ph ph-warning-circle queue-manage-confirm-icon"></i>
                            <div class="queue-manage-confirm-msg">
                                { match action {
                                    ConfirmAction::Reorder => i18n_confirm_apply_msg.clone(),
                                    ConfirmAction::Remove => i18n_confirm_remove_msg.clone(),
                                } }
                            </div>
                            <div class="queue-manage-confirm-actions">
                                <button
                                    class="queue-manage-btn"
                                    onclick={cancel_confirm}
                                    disabled={is_applying}
                                >{ i18n_cancel }</button>
                                <button
                                    class="queue-manage-btn queue-manage-btn-danger"
                                    onclick={match action { ConfirmAction::Reorder => do_reorder, ConfirmAction::Remove => do_remove }}
                                    disabled={is_applying}
                                >
                                    { match action {
                                        ConfirmAction::Reorder => i18n_confirm_apply.clone(),
                                        ConfirmAction::Remove => i18n_confirm_remove.clone(),
                                    } }
                                </button>
                            </div>
                        </div>
                    </div>
                }
            </div>
        </div>
    }
}
