use crate::components::app_drawer::App_drawer;
use crate::components::context_menu_button::PageType;
use crate::components::gen_components::{
    empty_message, Search_nav, UseScrollToTop,
};
use crate::components::loading::Loading;
use crate::components::queue_manage_modal::{QueueManageModal, QueueSummary};
use crate::components::queue_panel::{clear_queue, dragged_over, move_in_queue, start_drag};
use crate::components::setting_components::ui::{use_question, Question};

use crate::components::audio_player_bar::AudioPlayerBar;
use crate::components::context::{AppState, EpisodeStatusState, FilterState, PodcastFeedState};
use crate::components::episode_list_item::{DragCallbacks, EpisodeListItem};
use crate::requests::episode::Episode;

use crate::requests::pod_req::{self, PodcastResponseExtra, QueuedEpisodesResponse};
use crate::components::i18n::use_translation;
use web_sys::DragEvent;
use yew::prelude::*;
use yew::{function_component, html, Html};
use yewdux::prelude::*;

#[function_component(Queue)]
pub fn queue() -> Html {
    let (i18n, _) = use_translation();
    let (_state, dispatch) = use_store::<AppState>();
    let (podcast_state, _podcast_dispatch) = use_store::<PodcastFeedState>();
    let (ep_status, _ep_dispatch) = use_store::<EpisodeStatusState>();
    let (filter_state, _filter_dispatch) = use_store::<FilterState>();

    let error = use_state(|| None);
    let (post_state, _post_dispatch) = use_store::<AppState>();
    let loading = use_state(|| true);
    let manage_open = use_state(|| false);

    // Fetch episodes on component mount
    let loading_ep = loading.clone();
    {
        // let episodes = episodes.clone();
        let error = error.clone();
        let api_key = post_state
            .auth_details
            .as_ref()
            .map(|ud| ud.api_key.clone());
        let user_id = post_state.user_details.as_ref().map(|ud| ud.UserID.clone());
        let server_name = post_state
            .auth_details
            .as_ref()
            .map(|ud| ud.server_name.clone());
        let effect_dispatch = dispatch.clone();

        // fetch_episodes(api_key.flatten(), user_id, server_name, dispatch, error, pod_req::call_get_recent_eps);

        use_effect_with(
            (api_key.clone(), user_id.clone(), server_name.clone()),
            move |_| {
                let error_clone = error.clone();
                if let (Some(api_key), Some(user_id), Some(server_name)) =
                    (api_key.clone(), user_id.clone(), server_name.clone())
                {
                    let dispatch = effect_dispatch.clone();

                    {
                        let _dispatch_pods = dispatch.clone();
                        let server_name_pods = server_name.clone();
                        let api_key_pods = api_key.clone();
                        let user_id_pods = user_id.clone();
                        wasm_bindgen_futures::spawn_local(async move {
                            if let Ok(fetched_pods) = pod_req::call_get_podcasts_extra(&server_name_pods, &api_key_pods, &user_id_pods).await {
                                Dispatch::<PodcastFeedState>::global().reduce_mut(move |state| {
                                    state.podcast_feed_return_extra = Some(PodcastResponseExtra {
                                        pods: Some(fetched_pods),
                                    });
                                });
                            }
                        });
                    }

                    wasm_bindgen_futures::spawn_local(async move {
                        match pod_req::call_get_queued_episodes(&server_name, &api_key, &user_id)
                            .await
                        {
                            Ok(mut fetched_episodes) => {
                                fetched_episodes
                                    .sort_by_key(|ep| ep.queueposition.unwrap_or(i32::MAX));

                                let completed_episode_ids: std::collections::HashSet<i32> = fetched_episodes
                                    .iter()
                                    .filter(|ep| ep.completed)
                                    .map(|ep| ep.episodeid)
                                    .collect();

                                Dispatch::<EpisodeStatusState>::global().reduce_mut(move |state| {
                                    state.queued_episodes = Some(QueuedEpisodesResponse {
                                        episodes: fetched_episodes,
                                    });
                                    state.completed_episodes = completed_episode_ids;
                                });

                                loading_ep.set(false);
                                // web_sys::console::log_1(&format!("State after update: {:?}", state).into()); // Log state after update
                            }
                            Err(e) => {
                                error_clone.set(Some(e.to_string()));
                                loading_ep.set(false);
                            }
                        }
                    });
                }
                || ()
            },
        );
    }

    let queued = ep_status.queued_episodes.as_ref().map(|q| q.episodes.clone()).unwrap_or_default();
    let favorites: std::collections::HashSet<i32> = podcast_state
        .podcast_feed_return_extra
        .as_ref()
        .and_then(|r| r.pods.as_ref())
        .map(|pods| pods.iter().filter(|p| p.is_favorite).map(|p| p.podcastid).collect())
        .unwrap_or_default();
    let shown: Vec<Episode> = queued
        .iter()
        .filter(|e| !filter_state.favorites_only || favorites.contains(&e.podcastid))
        .cloned()
        .collect();

    let (ask, question) = use_question();
    let on_clear = {
        let question = Question {
            message: i18n.t("queue.clear_question"),
            action: i18n.t("queue.clear"),
            run: Callback::from(|_: ()| clear_queue()),
        };
        Callback::from(move |_: MouseEvent| ask.emit(question.clone()))
    };
    let open_manage = {
        let manage_open = manage_open.clone();
        Callback::from(move |_: MouseEvent| manage_open.set(true))
    };

    html! {
        <>
        <div class="main-container">
            <Search_nav />
            <UseScrollToTop />
            if *loading {
                <Loading/>
            } else {
                <div class="inbox-header queue-page-head">
                    <div class="inbox-title-row">
                        <div>
                            <h1 class="inbox-title">{ i18n.t("queue.queue") }</h1>
                            if !shown.is_empty() { <QueueSummary episodes={shown.clone()} /> }
                        </div>
                        if !queued.is_empty() {
                            <div class="inbox-actions">
                                <button type="button" class="inbox-tool" onclick={open_manage} title={i18n.t("queue_panel.manage_queue")}>
                                    <i class="ph ph-sliders-horizontal"></i>
                                    <span>{ i18n.t("queue_panel.manage_queue") }</span>
                                </button>
                                <button type="button" class="inbox-tool" onclick={on_clear} title={i18n.t("queue.clear")}>
                                    <i class="ph ph-broom"></i>
                                    <span>{ i18n.t("queue.clear") }</span>
                                </button>
                            </div>
                        }
                    </div>
                </div>
                if let Some(error) = (*error).clone() {
                    { empty_message(&i18n.t("queue.load_failed"), &error) }
                } else if shown.is_empty() {
                    { empty_message(&i18n.t("queue.no_queued_episodes_found"), &i18n.t("queue.queue_episodes_instructions")) }
                } else {
                    <QueueList episodes={shown} />
                }
            }
            <AudioPlayerBar />
        </div>
        <App_drawer />
        if *manage_open {
            <QueueManageModal on_close={
                let manage_open = manage_open.clone();
                Callback::from(move |_| manage_open.set(false))
            } />
        }
        { question }
        </>
    }
}

#[derive(Properties, PartialEq)]
struct QueueListProps {
    episodes: Vec<Episode>,
}

/// The queue's episodes, which can be dragged into another order.
#[function_component(QueueList)]
fn queue_list(props: &QueueListProps) -> Html {
    let dragging = use_state(|| None::<i32>);
    let list = use_node_ref();

    let ondragover = {
        let list = list.clone();
        Callback::from(move |e: DragEvent| {
            e.prevent_default();
            // Dragging near an edge scrolls the list.
            if let Some(list) = list.cast::<web_sys::Element>() {
                let (edges, y) = (list.get_bounding_client_rect(), e.client_y() as f64);
                if y < edges.top() + 50.0 {
                    list.set_scroll_top(list.scroll_top() - 20.0);
                } else if y > edges.bottom() - 50.0 {
                    list.set_scroll_top(list.scroll_top() + 20.0);
                }
            }
        })
    };
    let drag_callbacks = DragCallbacks {
        ondragstart: Some({
            let dragging = dragging.clone();
            Callback::from(move |e: DragEvent| dragging.set(start_drag(&e)))
        }),
        ondragenter: Some(Callback::from(|e: DragEvent| e.prevent_default())),
        ondragover: Some(ondragover),
        ondrop: Some(Callback::from(move |e: DragEvent| {
            e.prevent_default();
            if let (Some(dragged), Some(target)) = (*dragging, dragged_over(&e)) {
                move_in_queue(dragged, target);
            }
            dragging.set(None);
        })),
    };

    html! {
        <div class="queue-list-container flex-grow overflow-y-auto" ref={list}>
            { for props.episodes.iter().map(|ep| html! {
                <EpisodeListItem
                    key={ep.episodeid}
                    episode={ep.clone()}
                    page_type={PageType::Queue}
                    drag_callbacks={drag_callbacks.clone()}
                />
            }) }
        </div>
    }
}
