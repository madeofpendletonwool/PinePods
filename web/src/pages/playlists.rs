use crate::components::loading::Loading;
use crate::components::page_cache;
use crate::components::playlist_overview::{PlaylistOverviewCard, PREVIEW_LEN};
use std::collections::HashMap;
use crate::components::app_drawer::App_drawer;
use crate::components::gen_components::{empty_message, FallbackImage, Search_nav, UseScrollToTop};
use crate::components::audio::AudioPlayer;
use crate::components::context::{AppState, NotificationState, PlaylistDataState, UIState};
use crate::components::gen_funcs::format_error_message;
use crate::requests::pod_req::{self, CreatePlaylistRequest, PlaylistFeedPage, Podcast};
use gloo_events::EventListener;
use crate::components::i18n::use_translation;
use std::collections::HashSet;
use wasm_bindgen::JsCast;
use web_sys::{HtmlElement, HtmlInputElement};
use yew::prelude::*;
use crate::components::modal::{ConfirmModal, Modal};
use yew_router::history::{BrowserHistory, History};
use yewdux::prelude::*;

// Enum to track which modal should be shown
#[derive(PartialEq)]
#[allow(dead_code)]
enum ModalState {
    Hidden,
    Create,
    Delete,
    BulkDelete,
}

#[derive(Properties, PartialEq)]
pub struct IconSelectorProps {
    pub selected_icon: String,
    pub on_select: Callback<String>,
}

#[function_component(IconSelector)]
pub fn icon_selector(props: &IconSelectorProps) -> Html {
    let is_open = use_state(|| false);
    // Common playlist/audio icons from Phosphor
    let icons = vec![
        "ph-playlist",
        "ph-music-notes",
        "ph-play-circle",
        "ph-headphones",
        "ph-star",
        "ph-heart",
        "ph-bookmark",
        "ph-clock",
        "ph-calendar",
        "ph-timer",
        "ph-music-note",
        "ph-shuffle",
        "ph-repeat",
        "ph-microphone-stage",
        "ph-radio",
        "ph-speaker-high",
        "ph-broadcast",
        "ph-waveform",
        "ph-ear",
        "ph-file-audio",
        "ph-speaker-hifi",
        "ph-wave-sawtooth",
        "ph-soundcloud-logo",
        "ph-globe-stand",
        "ph-vinyl-record",
        "ph-microphone",
        "ph-queue",
        "ph-list-plus",
        "ph-list-checks",
        "ph-airplane-landing",
        "ph-air-traffic-control",
        "ph-alien",
        "ph-music-notes-plus",
        "ph-music-notes-simple",
        "ph-speaker-simple-high",
        "ph-speaker-simple-low",
        "ph-speaker-simple-x",
        "ph-wave-sine",
        "ph-wave-triangle",
        "ph-wave-square",
        "ph-acorn",
        "ph-spotify-logo",
        "ph-airplay",
        "ph-note",
        "ph-equalizer",
        "ph-anchor",
        "ph-android-logo",
        "ph-aperture",
        "ph-armchair",
        "ph-app-window",
        "ph-asclepius",
        "ph-axe",
        "ph-baby",
        "ph-avocado",
        "ph-backpack",
        "ph-bank",
        "ph-barn",
        "ph-barcode",
        "ph-baseball",
        "ph-barbell",
        "ph-bathtub",
        "ph-battery-charging",
        "ph-basketball",
        "ph-beer-stein",
        "ph-beanie",
        "ph-bell",
        "ph-bicycle",
        "ph-biohazard",
        "ph-binoculars",
        "ph-bird",
        "ph-boat",
        "ph-bone",
        "ph-bowl-food",
        "ph-boot",
        "ph-bowling-ball",
        "ph-brain",
        "ph-broom",
        "ph-bridge",
        "ph-cactus",
        "ph-cake",
        "ph-campfire",
        "ph-car-profile",
        "ph-cat",
        "ph-cell-tower",
        "ph-cheese",
        "ph-circuitry",
        "ph-city",
        "ph-clipboard",
        "ph-cloud",
        "ph-clover",
        "ph-club",
        "ph-coffee",
        "ph-code",
        "ph-coffee-bean",
        "ph-compass",
        "ph-cow",
        "ph-cross",
        "ph-crown",
        "ph-dna",
        "ph-dress",
        "ph-drop",
        "ph-engine",
        "ph-envelope",
        "ph-eye",
        "ph-eyeglasses",
        "ph-eyes",
        "ph-feather",
        "ph-film-slate",
        "ph-film-reel",
        "ph-fire",
        "ph-fish",
        "ph-flashlight",
        "ph-floppy-disk",
        "ph-flying-saucer",
        "ph-football",
        "ph-game-controller",
        "ph-gavel",
        "ph-ghost",
        "ph-gift",
        "ph-goggles",
        "ph-golf",
        "ph-graphics-card",
        "ph-guitar",
        "ph-hamburger",
        "ph-hammer",
        "ph-hand-eye",
        "ph-gear",
        "ph-hand-peace",
        "ph-hand-waving",
        "ph-hard-hat",
        "ph-heart",
        "ph-heart-break",
        "ph-highlighter",
        "ph-hockey",
        "ph-hoodie",
        "ph-horse",
        "ph-hospital",
        "ph-hourglass-medium",
        "ph-house-line",
        "ph-hurricane",
        "ph-ice-cream",
        "ph-image",
        "ph-infinity",
        "ph-info",
        "ph-island",
        "ph-jeep",
        "ph-joystick",
        "ph-key",
        "ph-keyhole",
        "ph-ladder",
        "ph-knife",
        "ph-lamp",
        "ph-leaf",
        "ph-lego",
        "ph-lego-smiley",
        "ph-lightbulb",
        "ph-lighthouse",
        "ph-link",
        "ph-linux-logo",
        "ph-log",
        "ph-magic-wand",
        "ph-magnet",
        "ph-mailbox",
        "ph-map-pin",
        "ph-meteor",
        "ph-microscope",
        "ph-moon",
        "ph-moped",
        "ph-mouse",
        "ph-mosque",
        "ph-mountains",
        "ph-motorcycle",
        "ph-onigiri",
        "ph-office-chair",
        "ph-paint-brush",
        "ph-oven",
        "ph-orange-slice",
        "ph-package",
        "ph-palette",
        "ph-paint-bucket",
        "ph-pants",
        "ph-paper-plane",
        "ph-paperclip",
        "ph-parachute",
        "ph-paw-print",
        "ph-peace",
        "ph-pen",
        "ph-pencil",
        "ph-pentagram",
        "ph-pepper",
        "ph-person",
        "ph-person-simple-hike",
        "ph-phone",
        "ph-pi",
        "ph-piano-keys",
        "ph-ping-pong",
        "ph-pizza",
        "ph-plant",
        "ph-push-pin",
        "ph-question-mark",
        "ph-rabbit",
        "ph-puzzle-piece",
        "ph-rainbow",
        "ph-ranking",
        "ph-recycle",
        "ph-repeat",
        "ph-scales",
        "ph-sailboat",
        "ph-scissors",
        "ph-scribble",
        "ph-security-camera",
        "ph-shooting-star",
        "ph-shrimp",
        "ph-shovel",
        "ph-shuffle",
        "ph-skull",
        "ph-signature",
        "ph-smiley",
        "ph-sneaker",
        "ph-snowflake",
        "ph-sock",
        "ph-student",
        "ph-sword",
        "ph-target",
        "ph-terminal-window",
        "ph-thermometer",
        "ph-thumbs-down",
        "ph-thumbs-up",
        "ph-ticket",
        "ph-tire",
        "ph-toilet",
        "ph-tooth",
        "ph-toolbox",
        "ph-tractor",
        "ph-train",
        "ph-tram",
        "ph-trash",
        "ph-tree",
        "ph-treasure-chest",
        "ph-umbrella",
        "ph-user",
        "ph-watch",
        "ph-washing-machine",
        "ph-windmill",
        "ph-wrench",
        "ph-yin-yang",
    ];

    let toggle_dropdown = {
        let is_open = is_open.clone();
        Callback::from(move |_| {
            is_open.set(!*is_open);
        })
    };

    let close_dropdown = {
        let is_open = is_open.clone();
        Callback::from(move |_| {
            is_open.set(false);
        })
    };

    let selected_name = props.selected_icon.replace("ph-", "");

    html! {
        <div class="relative">
            <button
                type="button"
                onclick={toggle_dropdown}
                class="search-bar-input border text-sm rounded-lg w-full p-2.5 flex items-center justify-between"
            >
                <div class="flex items-center">
                    <i class={classes!("ph", props.selected_icon.clone(), "text-2xl", "mr-2")}></i>
                    <span class="item_container-text">{selected_name}</span>
                </div>
                <i class={classes!("ph", "ph-caret-down", "ml-2")}></i>
            </button>

            if *is_open {
                <div
                    class="absolute z-50 mt-1 w-full rounded-lg shadow-lg modal-container max-h-[400px] overflow-y-auto"
                    onclick={close_dropdown.clone()}
                >
                    <div class="grid grid-cols-5 gap-2 p-3">
                        {
                            icons.iter().map(|icon| {
                                let icon_name = icon.replace("ph-", "");
                                let on_select = props.on_select.clone();
                                let is_selected = &props.selected_icon == icon;
                                let onclick = {
                                    let icon = icon.to_string();
                                    Callback::from(move |_| on_select.emit(icon.clone()))
                                };
                                html! {
                                    <button
                                        type="button"
                                        {onclick}
                                        class={classes!(
                                            "flex", "flex-col", "items-center", "justify-center",
                                            "p-3", "rounded-lg", "hover:bg-gray-700", "transition-colors",
                                            "border", "border-gray-700",
                                            if is_selected { "bg-gray-700 ring-2 ring-blue-500" } else { "" }
                                        )}
                                        title={icon_name}
                                    >
                                        <i class={classes!("ph", icon.to_string(), "text-3xl")}></i>
                                    </button>
                                }
                            }).collect::<Html>()
                        }
                    </div>
                </div>
            }
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct PodcastSelectorProps {
    pub selected_podcasts: Vec<i32>,
    pub on_select: Callback<Vec<i32>>,
    pub available_podcasts: Vec<Podcast>,
}

#[derive(Properties, PartialEq)]
pub struct LabelSelectorProps {
    pub selected: Vec<i32>,
    pub on_change: Callback<Vec<i32>>,
}

/// Limit a smart playlist to episodes with any of the chosen labels.
#[function_component(LabelSelector)]
pub fn label_selector(props: &LabelSelectorProps) -> Html {
    let (i18n, _) = use_translation();
    let labels = yewdux::use_selector(|s: &crate::components::labels::LabelState| s.labels.clone());
    let signed_in = crate::components::labels::use_signed_in();
    use_effect_with(signed_in, |_| {
        crate::components::labels::ensure_loaded();
        || ()
    });
    if labels.is_empty() {
        return html! { <p class="text-xs item_container-text opacity-75">{ i18n.t("labels.playlist_none") }</p> };
    }
    html! {
        <div class="inbox-filters">
            { for labels.iter().map(|l| {
                let id = l.label_id;
                let on = props.selected.contains(&id);
                let selected = props.selected.clone();
                let on_change = props.on_change.clone();
                let onclick = Callback::from(move |e: MouseEvent| {
                    e.prevent_default();
                    let mut next = selected.clone();
                    if on { next.retain(|x| *x != id) } else { next.push(id) }
                    on_change.emit(next);
                });
                html! {
                    <button type="button" class={classes!("inbox-chip", on.then_some("is-active"))} {onclick}>
                        <span class={classes!("ep-label-dot", crate::components::labels::color_class(&l.color))}></span>
                        { l.name.clone() }
                    </button>
                }
            }) }
        </div>
    }
}

#[function_component(PodcastSelector)]
pub fn podcast_selector(props: &PodcastSelectorProps) -> Html {
    let (i18n, _) = use_translation();
    let is_open = use_state(|| false);
    let dropdown_ref = use_node_ref();

    // Handle clicking outside to close dropdown
    {
        let is_open = is_open.clone();
        let dropdown_ref = dropdown_ref.clone();

        use_effect_with(dropdown_ref.clone(), move |dropdown_ref| {
            let document = web_sys::window().unwrap().document().unwrap();
            let dropdown_element = dropdown_ref.cast::<HtmlElement>();

            let listener = EventListener::new(&document, "click", move |event| {
                if let Some(target) = event.target() {
                    if let Some(dropdown) = &dropdown_element {
                        if let Ok(node) = target.dyn_into::<web_sys::Node>() {
                            if !dropdown.contains(Some(&node)) {
                                is_open.set(false);
                            }
                        }
                    }
                }
            });

            || drop(listener)
        });
    }

    let toggle_dropdown = {
        let is_open = is_open.clone();
        Callback::from(move |e: MouseEvent| {
            e.stop_propagation();
            is_open.set(!*is_open);
        })
    };

    let toggle_podcast_selection = {
        let selected = props.selected_podcasts.clone();
        let on_select = props.on_select.clone();

        Callback::from(move |podcast_id: i32| {
            let mut new_selection = selected.clone();
            if let Some(pos) = new_selection.iter().position(|&id| id == podcast_id) {
                new_selection.remove(pos);
            } else {
                new_selection.push(podcast_id);
            }
            on_select.emit(new_selection);
        })
    };

    let stop_propagation = Callback::from(|e: MouseEvent| {
        e.stop_propagation();
    });

    html! {
        <div class="relative" ref={dropdown_ref}>
            <button
                type="button"
                onclick={toggle_dropdown.clone()}
                class="search-bar-input border text-sm rounded-lg block w-full p-2.5 flex items-center"
            >
                <div class="flex items-center flex-grow">
                    if props.selected_podcasts.is_empty() {
                        <span class="flex-grow text-left">{&i18n.t("playlists.filter_by_podcasts_optional")}</span>
                    } else {
                        <span class="flex-grow text-left">
                            {format!("{} {} {}",
                                props.selected_podcasts.len(),
                                if props.selected_podcasts.len() == 1 { i18n.t("playlists.podcast") } else { i18n.t("playlists.podcasts") },
                                i18n.t("playlists.selected")
                            )}
                        </span>
                    }
                    <i class={classes!(
                        "ph",
                        "ph-caret-down",
                        "transition-transform",
                        "duration-200",
                        if *is_open { "rotate-180" } else { "" }
                    )}></i>
                </div>
            </button>

            if *is_open {
                <div
                    class="absolute z-50 mt-1 w-full rounded-lg shadow-lg modal-container"
                    onclick={stop_propagation}
                >
                    <div class="max-h-[400px] overflow-y-auto p-2 space-y-1">
                        {
                            props.available_podcasts.iter().map(|podcast| {
                                let is_selected = props.selected_podcasts.contains(&podcast.podcastid);
                                let onclick = {
                                    let toggle = toggle_podcast_selection.clone();
                                    let id = podcast.podcastid;
                                    Callback::from(move |_| toggle.emit(id))
                                };

                                html! {
                                    <div
                                        key={podcast.podcastid}
                                        {onclick}
                                        class={classes!(
                                            "flex",
                                            "items-center",
                                            "p-2",
                                            "rounded-lg",
                                            "cursor-pointer",
                                            "hover:bg-gray-700",
                                            "transition-colors",
                                            if is_selected { "bg-gray-700" } else { "" }
                                        )}
                                    >
                                        <FallbackImage size={Some(128)}
                                            src={podcast.artworkurl.clone().unwrap_or_else(|| "/static/assets/favicon.png".to_string())}
                                            alt={format!("Cover for {}", podcast.podcastname)}
                                            class="w-12 h-12 rounded object-cover"
                                        />
                                        <span class="ml-3 flex-grow truncate">
                                            {&podcast.podcastname}
                                        </span>
                                        if is_selected {
                                            <i class="ph ph-check text-blue-500 text-xl"></i>
                                        }
                                    </div>
                                }
                            }).collect::<Html>()
                        }
                    </div>
                </div>
            }
        </div>
    }
}

#[function_component(Playlists)]
pub fn playlists() -> Html {
    let (i18n, _) = use_translation();
    let (state, dispatch) = use_store::<AppState>();
    let (playlist_state, _) = use_store::<PlaylistDataState>();
    let (audio_state, _) = use_store::<UIState>();
    let modal_state = use_state(|| ModalState::Hidden);
    let selected_playlist_id = use_state(|| None::<i32>);
    let is_selection_mode = use_state(|| false);
    let selected_playlists = use_state(|| HashSet::<i32>::new());
    let is_loading_delete = use_state(|| false);

    // Form states for creating playlists
    let name = use_state(String::new);
    let description = use_state(String::new);
    let include_unplayed = use_state(|| true);
    let include_partially_played = use_state(|| true);
    let include_played = use_state(|| false);
    let min_duration = use_state(String::new);
    let max_duration = use_state(String::new);
    let sort_order = use_state(|| "date_desc".to_string());
    let group_by_podcast = use_state(|| false);
    let max_episodes = use_state(String::new);
    let icon_name = use_state(|| "ph-playlist".to_string());
    let play_progress_min = use_state(|| "".to_string());
    let play_progress_max = use_state(|| "".to_string());
    let time_filter_hours = use_state(|| "".to_string());

    // Loading state
    let loading = use_state(|| false);

    // Pre-capture translation strings for async blocks
    let delete_success_msg = i18n.t("playlists.delete_success");
    let delete_failed_msg = i18n.t("playlists.delete_failed");
    let create_success_msg = i18n.t("playlists.create_success");
    let create_failed_msg = i18n.t("playlists.create_failed");
    let bulk_delete_failed_msg = i18n.t("playlists.bulk_delete_failed");
    let deleted_successfully_msg = i18n.t("playlists.deleted_successfully");
    let playlist_singular = i18n.t("playlists.playlist");
    let playlists_plural = i18n.t("playlists.playlists");
    let deleted_msg = i18n.t("playlists.deleted");
    let failed_msg = i18n.t("playlists.failed");

    // Effect to load playlists
    {
        let api_key = state.auth_details.as_ref().map(|ud| ud.api_key.clone());
        let user_id = state.user_details.as_ref().map(|ud| ud.UserID.clone());
        let server_name = state.auth_details.as_ref().map(|ud| ud.server_name.clone());

        use_effect_with(
            (api_key.clone(), user_id.clone(), server_name.clone()),
            move |_| {
                if let (Some(api_key), Some(user_id), Some(server_name)) =
                    (api_key.clone(), user_id.clone(), server_name.clone())
                {
                    wasm_bindgen_futures::spawn_local(async move {
                        match pod_req::call_get_playlists(&server_name, &api_key.unwrap(), user_id)
                            .await
                        {
                            Ok(playlist_response) => {
                                Dispatch::<PlaylistDataState>::global().reduce_mut(move |state| {
                                    state.playlists = Some(playlist_response.playlists);
                                });
                            }
                            Err(e) => {
                                web_sys::console::log_1(
                                    &format!("Error fetching playlists: {:?}", e).into(),
                                );
                            }
                        }
                    });
                }
                || ()
            },
        );
    }

    // The first few episodes and the totals of each playlist, for the cards.
    let previews = use_state(HashMap::<i32, PlaylistFeedPage>::new);
    {
        let previews = previews.clone();
        let ids: Vec<i32> = playlist_state
            .playlists
            .as_ref()
            .map(|list| list.iter().map(|p| p.playlist_id).collect())
            .unwrap_or_default();
        let auth = (
            state.auth_details.as_ref().map(|a| a.server_name.clone()),
            state.auth_details.as_ref().and_then(|a| a.api_key.clone()),
            state.user_details.as_ref().map(|u| u.UserID),
        );
        use_effect_with((ids, auth), move |(ids, auth)| {
            if let (Some(server), Some(api_key), Some(user_id)) = auth.clone() {
                let cache_key = page_cache::key("playlist_previews", &server, user_id);
                if let Some(cached) = page_cache::memory::<HashMap<i32, PlaylistFeedPage>>(&cache_key) {
                    previews.set(cached);
                }
                let ids = ids.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    let pages = futures::future::join_all(ids.iter().map(|id| {
                        let (server, api_key) = (server.clone(), api_key.clone());
                        let id = *id;
                        async move {
                            let page = pod_req::call_get_playlist_episodes_paged(&server, &api_key, &user_id, id, PREVIEW_LEN, 0).await;
                            (id, page)
                        }
                    }))
                    .await;
                    let fresh: HashMap<i32, PlaylistFeedPage> = pages
                        .into_iter()
                        .filter_map(|(id, page)| page.ok().map(|p| (id, p)))
                        .collect();
                    page_cache::put(&cache_key, &fresh);
                    previews.set(fresh);
                });
            }
            || ()
        });
    }

    let selected_podcasts = use_state(|| Vec::new());
    let selected_labels = use_state(|| Vec::<i32>::new());
    let available_podcasts = use_state(|| Vec::<Podcast>::new());
    let loading_podcasts = use_state(|| false);

    // Load podcasts when creating a playlist
    {
        let available_podcasts = available_podcasts.clone();
        let loading_podcasts = loading_podcasts.clone();
        let api_key = state.auth_details.as_ref().map(|ud| ud.api_key.clone());
        let user_id = state.user_details.as_ref().map(|ud| ud.UserID.clone());
        let server_name = state.auth_details.as_ref().map(|ud| ud.server_name.clone());

        use_effect_with(modal_state.clone(), move |modal_state| {
            if let ModalState::Create = **modal_state {
                if let (Some(server_name), Some(api_key), Some(user_id)) =
                    (server_name, api_key, user_id)
                {
                    loading_podcasts.set(true);
                    wasm_bindgen_futures::spawn_local(async move {
                        match pod_req::call_get_podcasts(&server_name, &api_key, &user_id).await {
                            Ok(podcasts) => {
                                available_podcasts.set(podcasts);
                                loading_podcasts.set(false);
                            }
                            Err(e) => {
                                web_sys::console::log_1(
                                    &format!("Error fetching podcasts: {:?}", e).into(),
                                );
                                loading_podcasts.set(false);
                            }
                        }
                    });
                }
            }
            || ()
        });
    }

    let on_create_click = {
        let modal_state = modal_state.clone();
        Callback::from(move |_| {
            modal_state.set(ModalState::Create);
        })
    };

    let toggle_selection_mode = {
        let is_selection_mode = is_selection_mode.clone();
        let selected_playlists = selected_playlists.clone();

        Callback::from(move |_| {
            is_selection_mode.set(!*is_selection_mode);
            if *is_selection_mode {
                selected_playlists.set(HashSet::new());
            }
        })
    };

    let on_toggle_select_playlist = {
        let selected_playlists = selected_playlists.clone();
        let playlists = playlist_state.playlists.clone();

        Callback::from(move |playlist_id: i32| {
            // Only toggle selection for non-system playlists
            if let Some(playlists_vec) = &playlists {
                if let Some(playlist) = playlists_vec.iter().find(|p| p.playlist_id == playlist_id)
                {
                    if playlist.is_system_playlist {
                        return; // Don't allow selection of system playlists
                    }
                }
            }

            selected_playlists.set({
                let mut set = (*selected_playlists).clone();
                if set.contains(&playlist_id) {
                    set.remove(&playlist_id);
                } else {
                    set.insert(playlist_id);
                }
                set
            });
        })
    };

    let on_delete_selected = {
        let selected_playlists = selected_playlists.clone();
        let modal_state = modal_state.clone();

        Callback::from(move |_| {
            if !selected_playlists.is_empty() {
                modal_state.set(ModalState::BulkDelete);
            }
        })
    };

    let on_modal_close = {
        let modal_state = modal_state.clone();
        Callback::from(move |_| {
            modal_state.set(ModalState::Hidden);
        })
    };

    // Single playlist delete handler
    let on_delete_confirm = {
        let selected_playlist_id = selected_playlist_id.clone();
        let modal_state = modal_state.clone();
        let dispatch = dispatch.clone();
        let delete_success_msg = delete_success_msg.clone();
        let delete_failed_msg = delete_failed_msg.clone();

        let api_key = state.auth_details.as_ref().map(|ud| ud.api_key.clone());
        let user_id = state.user_details.as_ref().map(|ud| ud.UserID.clone());
        let server_name = state.auth_details.as_ref().map(|ud| ud.server_name.clone());

        Callback::from(move |_| {
            if let (Some(playlist_id), Some(api_key), Some(user_id), Some(server_name)) = (
                *selected_playlist_id,
                api_key.clone(),
                user_id.clone(),
                server_name.clone(),
            ) {
                let _dispatch = dispatch.clone();
                let modal_state = modal_state.clone();
                let delete_success_msg = delete_success_msg.clone();
                let delete_failed_msg = delete_failed_msg.clone();

                wasm_bindgen_futures::spawn_local(async move {
                    match pod_req::call_delete_playlist(
                        &server_name,
                        &api_key.clone().unwrap(),
                        user_id,
                        playlist_id,
                    )
                    .await
                    {
                        Ok(_) => {
                            // Refresh playlist list
                            if let Ok(playlists) = pod_req::call_get_playlists(
                                &server_name,
                                &api_key.unwrap(),
                                user_id,
                            )
                            .await
                            {
                                Dispatch::<PlaylistDataState>::global().reduce_mut(move |state| {
                                    state.playlists = Some(playlists.playlists);
                                });
                            }
                            Dispatch::<NotificationState>::global().reduce_mut(|state| {
                                state.info_message = Some(delete_success_msg);
                            });
                            modal_state.set(ModalState::Hidden);
                        }
                        Err(e) => {
                            let formatted_error = format_error_message(&e.to_string());
                            Dispatch::<NotificationState>::global().reduce_mut(|state| {
                                state.error_message =
                                    Some(format!("{}: {}", delete_failed_msg, formatted_error));
                            });
                        }
                    }
                });
            }
        })
    };

    // Bulk delete selected playlists handler
    let on_bulk_delete_confirm = {
        let selected_playlists = selected_playlists.clone();
        let modal_state = modal_state.clone();
        let dispatch = dispatch.clone();
        let is_loading_delete = is_loading_delete.clone();
        let is_selection_mode = is_selection_mode.clone();
        let bulk_delete_failed_msg = bulk_delete_failed_msg.clone();
        let deleted_successfully_msg = deleted_successfully_msg.clone();
        let playlist_singular = playlist_singular.clone();
        let playlists_plural = playlists_plural.clone();
        let deleted_msg = deleted_msg.clone();
        let failed_msg = failed_msg.clone();

        let api_key = state.auth_details.as_ref().map(|ud| ud.api_key.clone());
        let user_id = state.user_details.as_ref().map(|ud| ud.UserID.clone());
        let server_name = state.auth_details.as_ref().map(|ud| ud.server_name.clone());

        Callback::from(move |_| {
            if let (Some(api_key), Some(user_id), Some(server_name)) =
                (api_key.clone(), user_id.clone(), server_name.clone())
            {
                let selected_playlists_vec: Vec<i32> =
                    (*selected_playlists).iter().cloned().collect();
                if selected_playlists_vec.is_empty() {
                    return;
                }

                let _dispatch = dispatch.clone();
                let modal_state = modal_state.clone();
                let is_loading_delete = is_loading_delete.clone();
                let is_selection_mode = is_selection_mode.clone();
                let bulk_delete_failed_msg = bulk_delete_failed_msg.clone();
                let deleted_successfully_msg = deleted_successfully_msg.clone();
                let playlist_singular = playlist_singular.clone();
                let playlists_plural = playlists_plural.clone();
                let deleted_msg = deleted_msg.clone();
                let failed_msg = failed_msg.clone();
                is_loading_delete.set(true);

                wasm_bindgen_futures::spawn_local(async move {
                    let mut success_count = 0;
                    let mut error_count = 0;

                    for playlist_id in &selected_playlists_vec {
                        match pod_req::call_delete_playlist(
                            &server_name,
                            &api_key.clone().unwrap(),
                            user_id,
                            *playlist_id,
                        )
                        .await
                        {
                            Ok(_) => {
                                success_count += 1;
                            }
                            Err(_) => {
                                error_count += 1;
                            }
                        }
                    }

                    // Refresh playlist list
                    if let Ok(playlists) =
                        pod_req::call_get_playlists(&server_name, &api_key.unwrap(), user_id).await
                    {
                        Dispatch::<PlaylistDataState>::global().reduce_mut(move |state| {
                            state.playlists = Some(playlists.playlists);
                        });
                    }

                    // Show result message
                    if error_count == 0 {
                        Dispatch::<NotificationState>::global().reduce_mut(|state| {
                            state.info_message = Some(format!(
                                "{} {} {}",
                                success_count,
                                if success_count == 1 {
                                    playlist_singular.clone()
                                } else {
                                    playlists_plural.clone()
                                },
                                deleted_successfully_msg
                            ));
                        });
                    } else if success_count == 0 {
                        Dispatch::<NotificationState>::global().reduce_mut(|state| {
                            state.error_message = Some(bulk_delete_failed_msg);
                        });
                    } else {
                        Dispatch::<NotificationState>::global().reduce_mut(|state| {
                            state.info_message = Some(format!(
                                "{} {} {}, {} {}",
                                success_count,
                                if success_count == 1 {
                                    playlist_singular.clone()
                                } else {
                                    playlists_plural.clone()
                                },
                                deleted_msg,
                                error_count,
                                failed_msg
                            ));
                        });

                    }

                    modal_state.set(ModalState::Hidden);
                    is_loading_delete.set(false);
                    is_selection_mode.set(false);
                });
            }
        })
    };

    // Create playlist handler
    let on_create_submit = {
        let name = name.clone();
        let description = description.clone();
        let include_unplayed = include_unplayed.clone();
        let include_partially_played = include_partially_played.clone();
        let include_played = include_played.clone();
        let min_duration = min_duration.clone();
        let max_duration = max_duration.clone();
        let sort_order = sort_order.clone();
        let group_by_podcast = group_by_podcast.clone();
        let max_episodes = max_episodes.clone();
        let icon_name = icon_name.clone();
        let modal_state = modal_state.clone();
        let loading = loading.clone();
        let dispatch = dispatch.clone();
        let play_progress_min = play_progress_min.clone();
        let play_progress_max = play_progress_max.clone();
        let time_filter_hours = time_filter_hours.clone();
        let selected_pods_create = selected_podcasts.clone();
        let selected_labels_create = selected_labels.clone();
        let create_success_msg = create_success_msg.clone();
        let create_failed_msg = create_failed_msg.clone();

        let api_key = state.auth_details.as_ref().map(|ud| ud.api_key.clone());
        let user_id = state.user_details.as_ref().map(|ud| ud.UserID.clone());
        let server_name = state.auth_details.as_ref().map(|ud| ud.server_name.clone());

        Callback::from(move |e: MouseEvent| {
            e.prevent_default();
            let selected_pods_call = selected_pods_create.clone();
            let play_progress_min_call = play_progress_min.clone();
            let play_progress_max_call = play_progress_max.clone();
            let time_filter_call = time_filter_hours.clone();
            let loading_clone = loading.clone();
            let create_success_msg = create_success_msg.clone();
            let create_failed_msg = create_failed_msg.clone();
            if let (Some(api_key), Some(user_id), Some(server_name)) =
                (api_key.clone(), user_id.clone(), server_name.clone())
            {
                loading.set(true);
                let playlist_request = CreatePlaylistRequest {
                    user_id,
                    name: (*name).clone(),
                    description: Some((*description).clone()),
                    podcast_ids: if selected_pods_call.is_empty() {
                        None
                    } else {
                        Some((*selected_pods_call).clone())
                    },
                    include_unplayed: *include_unplayed,
                    include_partially_played: *include_partially_played,
                    include_played: *include_played,
                    min_duration: min_duration.parse().ok(),
                    max_duration: max_duration.parse().ok(),
                    sort_order: (*sort_order).clone(),
                    group_by_podcast: *group_by_podcast,
                    max_episodes: max_episodes.parse().ok(),
                    icon_name: (*icon_name).clone(),
                    play_progress_min: play_progress_min_call.parse().ok(),
                    play_progress_max: play_progress_max_call.parse().ok(),
                    time_filter_hours: time_filter_call.parse().ok(),
                    label_ids: (!selected_labels_create.is_empty()).then(|| (*selected_labels_create).clone()),
                };

                let _dispatch = dispatch.clone();
                let modal_state = modal_state.clone();

                wasm_bindgen_futures::spawn_local(async move {
                    match pod_req::call_create_playlist(
                        &server_name,
                        &api_key.clone().unwrap(),
                        playlist_request,
                    )
                    .await
                    {
                        Ok(_) => {
                            // Refresh playlist list
                            if let Ok(playlists) = pod_req::call_get_playlists(
                                &server_name,
                                &api_key.unwrap(),
                                user_id,
                            )
                            .await
                            {
                                Dispatch::<PlaylistDataState>::global().reduce_mut(move |state| {
                                    state.playlists = Some(playlists.playlists);
                                });
                            }
                            Dispatch::<NotificationState>::global().reduce_mut(|state| {
                                state.info_message = Some(create_success_msg);
                            });
                            modal_state.set(ModalState::Hidden);
                        }
                        Err(e) => {
                            let formatted_error = format_error_message(&e.to_string());
                            Dispatch::<NotificationState>::global().reduce_mut(|state| {
                                state.error_message =
                                    Some(format!("{}: {}", create_failed_msg, formatted_error));
                            });
                        }
                    }
                    loading_clone.set(false);
                });
            }
        })
    };

    let create_modal = html! {
        <Modal
            title={i18n.t("playlists.create_new_playlist")}
            icon={Some(AttrValue::Static("ph-playlist"))}
            on_close={on_modal_close.reform(|_: ()| MouseEvent::new("click").unwrap())}
            footer={html! {
                <>
                    <button type="button" class="pm-btn pm-btn--ghost" onclick={on_modal_close.clone()}>{&i18n.t("playlists.cancel")}</button>
                    <button type="submit" form="create-playlist-form" onclick={on_create_submit} class="pm-btn pm-btn--primary" disabled={*loading}>
                        if *loading {
                            <span class="pm-spinner"></span>
                            {&i18n.t("playlists.creating")}
                        } else {
                            <i class="ph ph-plus"></i>
                            {&i18n.t("playlists.create_playlist")}
                        }
                    </button>
                </>
            }}
        >
            <form id="create-playlist-form" class="pm-body-form" action="#">
                            <div class="pm-field">
                                <label class="pm-label">{&i18n.t("playlists.name")}</label>
                                <input
                                    type="text"
                                    class="input"
                                    value={(*name).clone()}
                                    oninput={let name = name.clone(); Callback::from(move |e: InputEvent| {
                                        let input: HtmlInputElement = e.target_unchecked_into();
                                        name.set(input.value());
                                    })}
                                />
                            </div>

                            <div class="pm-field">
                                <label class="pm-label">{&i18n.t("playlists.description")}</label>
                                <textarea
                                    class="input"
                                    value={(*description).clone()}
                                    oninput={let description = description.clone(); Callback::from(move |e: InputEvent| {
                                        let input: HtmlInputElement = e.target_unchecked_into();
                                        description.set(input.value());
                                    })}
                                />
                            </div>

                            <div class="pm-field">
                                <label class="pm-label">{&i18n.t("playlists.icon")}</label>
                                <IconSelector
                                    selected_icon={(*icon_name).clone()}
                                    on_select={let icon_name = icon_name.clone(); Callback::from(move |new_icon| {
                                        icon_name.set(new_icon);
                                    })}
                                />
                            </div>

                            <div class="pm-field">
                                <label class="pm-label">{&i18n.t("labels.playlist_filter")}</label>
                                <LabelSelector
                                    selected={(*selected_labels).clone()}
                                    on_change={let selected_labels = selected_labels.clone(); Callback::from(move |v| selected_labels.set(v))}
                                />
                            </div>

                            <div class="pm-field">
                                <label class="pm-label">{&i18n.t("playlists.filter_by_podcasts")}</label>
                                {
                                    if *loading_podcasts {
                                        html! { <Loading/> }
                                    } else {
                                        html! {
                                            <PodcastSelector
                                                selected_podcasts={(*selected_podcasts).clone()}
                                                on_select={
                                                    let selected_podcasts = selected_podcasts.clone();
                                                    Callback::from(move |new_selection| {
                                                        selected_podcasts.set(new_selection);
                                                    })
                                                }
                                                available_podcasts={(*available_podcasts).clone()}
                                            />
                                        }
                                    }
                                }
                            </div>

                            // Episode Filters
                            // Fix the Episode Filters section
                            <div class="pm-field">
                                <label class="pm-label">{&i18n.t("playlists.episode_filters")}</label>
                                <div class="pm-stack pm-stack--tight">
                                    <label class="pm-check">
                                        <input
                                            type="checkbox"
                                            
                                            checked={*include_unplayed}
                                            onchange={let include_unplayed = include_unplayed.clone(); Callback::from(move |e: Event| {
                                                if let Some(input) = e.target_dyn_into::<web_sys::HtmlInputElement>() {
                                                    include_unplayed.set(input.checked());
                                                }
                                            })}
                                            onclick={Callback::from(move |e: MouseEvent| {
                                                e.stop_propagation(); // Explicitly stop propagation for this input
                                            })}
                                        />
                                        <span>{&i18n.t("playlists.include_unplayed")}</span>
                                    </label>
                                    <label class="pm-check">
                                        <input
                                            type="checkbox"
                                            
                                            checked={*include_partially_played}
                                            onchange={let include_partially_played = include_partially_played.clone(); Callback::from(move |e: Event| {
                                                if let Some(input) = e.target_dyn_into::<web_sys::HtmlInputElement>() {
                                                    include_partially_played.set(input.checked());
                                                }
                                            })}
                                            onclick={Callback::from(move |e: MouseEvent| {
                                                e.stop_propagation(); // Explicitly stop propagation for this input
                                            })}
                                        />
                                        <span>{&i18n.t("playlists.include_partially_played")}</span>
                                    </label>
                                    <label class="pm-check">
                                        <input
                                            type="checkbox"
                                            
                                            checked={*include_played}
                                            onchange={let include_played = include_played.clone(); Callback::from(move |e: Event| {
                                                if let Some(input) = e.target_dyn_into::<web_sys::HtmlInputElement>() {
                                                    include_played.set(input.checked());
                                                }
                                            })}
                                            onclick={Callback::from(move |e: MouseEvent| {
                                                e.stop_propagation(); // Explicitly stop propagation for this input
                                            })}
                                        />
                                        <span>{&i18n.t("playlists.include_played")}</span>
                                    </label>
                                </div>
                            </div>

                            // Duration Range
                            <div class="pm-field">
                                <label class="pm-label">{&i18n.t("playlists.duration_range_minutes")}</label>
                                <div class="pm-form-grid">
                                    <input
                                        type="number"
                                        placeholder={i18n.t("playlists.min")}
                                        class="input"
                                        value={(*min_duration).clone()}
                                        oninput={let min_duration = min_duration.clone(); Callback::from(move |e: InputEvent| {
                                            let input: HtmlInputElement = e.target_unchecked_into();
                                            min_duration.set(input.value());
                                        })}
                                    />
                                    <input
                                        type="number"
                                        placeholder={i18n.t("playlists.max")}
                                        class="input"
                                        value={(*max_duration).clone()}
                                        oninput={let max_duration = max_duration.clone(); Callback::from(move |e: InputEvent| {
                                            let input: HtmlInputElement = e.target_unchecked_into();
                                            max_duration.set(input.value());
                                        })}
                                    />
                                </div>
                            </div>


                            <div class="pm-field">
                                <label class="pm-label">{&i18n.t("playlists.play_progress_range_percent")}</label>
                                <div class="pm-form-grid">
                                    <input
                                        type="number"
                                        min="0"
                                        max="100"
                                        placeholder={i18n.t("playlists.min_percent")}
                                        disabled={!*include_partially_played}
                                        class={classes!(
                                            "input",
                                            if !*include_partially_played { "opacity-50 cursor-not-allowed" } else { "" }
                                        )}
                                        value={(*play_progress_min).clone()}
                                        oninput={let play_progress_min = play_progress_min.clone();
                                            Callback::from(move |e: InputEvent| {
                                                let input: HtmlInputElement = e.target_unchecked_into();
                                                play_progress_min.set(input.value());
                                            })
                                        }
                                    />
                                    <input
                                        type="number"
                                        min="0"
                                        max="100"
                                        placeholder={i18n.t("playlists.max_percent")}
                                        disabled={!*include_partially_played}
                                        class={classes!(
                                            "input",
                                            if !*include_partially_played { "opacity-50 cursor-not-allowed" } else { "" }
                                        )}
                                        value={(*play_progress_max).clone()}
                                        oninput={let play_progress_max = play_progress_max.clone(); Callback::from(move |e: InputEvent| {
                                            let input: HtmlInputElement = e.target_unchecked_into();
                                            play_progress_max.set(input.value());
                                        })}
                                    />
                                </div>
                            </div>

                            <div class="pm-field">
                                <label class="pm-label">{&i18n.t("playlists.time_filter_hours")}</label>
                                <input
                                    type="number"
                                    min="0"
                                    placeholder={i18n.t("playlists.hours")}
                                    class="input"
                                    value={(*time_filter_hours).clone()}
                                    oninput={let time_filter_hours = time_filter_hours.clone(); Callback::from(move |e: InputEvent| {
                                        let input: HtmlInputElement = e.target_unchecked_into();
                                        time_filter_hours.set(input.value());
                                    })}
                                />
                            </div>

                            // Sort Order
                            <div class="pm-field">
                                <label class="pm-label">{&i18n.t("playlists.sort_order")}</label>
                                <select
                                    class="input"
                                    onchange={let sort_order = sort_order.clone(); Callback::from(move |e: Event| {
                                        let select: HtmlInputElement = e.target_unchecked_into();
                                        sort_order.set(select.value());
                                    })}
                                >
                                    <option value="date_desc">{&i18n.t("playlists.newest_first")}</option>
                                    <option value="date_asc">{&i18n.t("playlists.oldest_first")}</option>
                                    <option value="duration_desc">{&i18n.t("playlists.longest_first")}</option>
                                    <option value="duration_asc">{&i18n.t("playlists.shortest_first")}</option>
                                </select>
                            </div>

                            // Max Episodes
                            <div class="pm-field">
                                <label class="pm-label">{&i18n.t("playlists.max_episodes")}</label>
                                <input
                                    type="number"
                                    class="input"
                                    value={(*max_episodes).clone()}
                                    oninput={let max_episodes = max_episodes.clone(); Callback::from(move |e: InputEvent| {
                                        let input: HtmlInputElement = e.target_unchecked_into();
                                        max_episodes.set(input.value());
                                    })}
                                />
                            </div>

                            <label class="pm-check">
                                <input
                                    type="checkbox"
                                    
                                    checked={*group_by_podcast}
                                    onchange={let group_by_podcast = group_by_podcast.clone(); Callback::from(move |e: Event| {
                                        if let Some(input) = e.target_dyn_into::<web_sys::HtmlInputElement>() {
                                            group_by_podcast.set(input.checked());
                                        }
                                    })}
                                    onclick={Callback::from(move |e: MouseEvent| {
                                        e.stop_propagation(); // Explicitly stop propagation for this input
                                    })}
                                />
                                <span>{&i18n.t("playlists.group_by_podcast")}</span>
                            </label>

            </form>
        </Modal>
    };

    // Define modals
    let delete_modal = html! {
        <ConfirmModal
            title={i18n.t("playlists.delete_playlist")}
            message={Some(AttrValue::from(i18n.t("playlists.delete_confirmation")))}
            confirm_label={i18n.t("playlists.delete")}
            cancel_label={Some(AttrValue::from(i18n.t("playlists.cancel")))}
            icon={Some(AttrValue::Static("ph-trash"))}
            danger=true
            on_confirm={on_delete_confirm.reform(|_: ()| MouseEvent::new("click").unwrap())}
            on_close={on_modal_close.reform(|_: ()| MouseEvent::new("click").unwrap())}
        />
    };

    let bulk_delete_modal = html! {
        <ConfirmModal
            title={i18n.t("playlists.delete_playlists")}
            message={Some(AttrValue::from(format!("{} {} {} {}?",
                &i18n.t("playlists.are_you_sure_delete"),
                selected_playlists.len(),
                &i18n.t("playlists.selected"),
                if selected_playlists.len() == 1 { i18n.t("playlists.playlist") } else { i18n.t("playlists.playlists") }
            )))}
            confirm_label={if *is_loading_delete { i18n.t("playlists.deleting") } else { i18n.t("playlists.delete") }}
            cancel_label={Some(AttrValue::from(i18n.t("playlists.cancel")))}
            icon={Some(AttrValue::Static("ph-trash"))}
            danger=true
            busy={*is_loading_delete}
            on_confirm={on_bulk_delete_confirm.reform(|_: ()| MouseEvent::new("click").unwrap())}
            on_close={on_modal_close.reform(|_: ()| MouseEvent::new("click").unwrap())}
        />
    };

    let history = BrowserHistory::new();
    html! {
        <>
            <div class="main-container">
                <Search_nav />
                <UseScrollToTop />

                <header class="spl-page-head">
                    <div>
                        <h1 class="spl-page-title">{ i18n.t("playlists.smart_playlists") }</h1>
                        <p class="spl-page-sub">
                            {
                                match &playlist_state.playlists {
                                    Some(list) if !list.is_empty() => format!(
                                        "{} {} · {}",
                                        list.len(),
                                        if list.len() == 1 { i18n.t("playlists.playlist") } else { i18n.t("playlists.playlists") },
                                        i18n.t("playlists.page_subtitle"),
                                    ),
                                    _ => i18n.t("playlists.page_subtitle"),
                                }
                            }
                        </p>
                    </div>
                    <div class="spl-page-actions">
                        if *is_selection_mode {
                            <button class="spl-btn" onclick={toggle_selection_mode.clone()}>
                                <i class="ph ph-x"></i>{ i18n.t("playlists.cancel") }
                            </button>
                            <button class="spl-btn is-danger" onclick={on_delete_selected.clone()} disabled={selected_playlists.is_empty()}>
                                <i class="ph ph-trash"></i>{ format!("{} ({})", i18n.t("playlists.delete"), selected_playlists.len()) }
                            </button>
                        } else {
                            <button class="spl-btn" onclick={toggle_selection_mode.clone()}>
                                <i class="ph ph-selection-plus"></i>{ i18n.t("playlists.select") }
                            </button>
                            <button class="spl-btn is-primary" onclick={on_create_click}>
                                <i class="ph ph-plus"></i>{ i18n.t("playlists.new_playlist") }
                            </button>
                        }
                    </div>
                </header>

                {
                    if let Some(playlists) = &playlist_state.playlists {
                        if playlists.is_empty() {
                            empty_message(
                                &i18n.t("playlists.no_playlists"),
                                &i18n.t("playlists.create_new_playlist_to_start")
                            )
                        } else {
                            html! {
                                <div class="spl-grid">
                                    { for playlists.iter().map(|playlist| {
                                        let playlist_id = playlist.playlist_id;
                                        let on_delete = {
                                            let selected_playlist_id = selected_playlist_id.clone();
                                            let modal_state = modal_state.clone();
                                            Callback::from(move |e: MouseEvent| {
                                                e.stop_propagation();
                                                selected_playlist_id.set(Some(playlist_id));
                                                modal_state.set(ModalState::Delete);
                                            })
                                        };
                                        let on_open = {
                                            let history = history.clone();
                                            let selecting = *is_selection_mode;
                                            let on_toggle = on_toggle_select_playlist.clone();
                                            Callback::from(move |_: MouseEvent| {
                                                if selecting {
                                                    on_toggle.emit(playlist_id);
                                                } else {
                                                    history.push(format!("/playlist/{}", playlist_id));
                                                }
                                            })
                                        };
                                        html! {
                                            <PlaylistOverviewCard
                                                key={playlist_id}
                                                playlist={playlist.clone()}
                                                page={previews.get(&playlist_id).cloned()}
                                                {on_open}
                                                {on_delete}
                                                selectable={*is_selection_mode}
                                                selected={selected_playlists.contains(&playlist_id)}
                                            />
                                        }
                                    }) }
                                </div>
                            }
                        }
                    } else {
                        html! { <Loading/> }
                    }
                }

                // Modals
                {
                    match *modal_state {
                        ModalState::Create => create_modal,
                        ModalState::Delete => delete_modal,
                        ModalState::BulkDelete => bulk_delete_modal,
                        ModalState::Hidden => html! {},
                    }
                }

                // Audio player if something is playing
                if let Some(audio_props) = &audio_state.currently_playing {
                    <AudioPlayer
                        episode={audio_props.episode.clone()}
                        src={audio_props.src.clone()}
                        title={audio_props.title.clone()}
                        description={audio_props.description.clone()}
                        release_date={audio_props.release_date.clone()}
                        artwork_url={audio_props.artwork_url.clone()}
                        duration={audio_props.duration.clone()}
                        episode_id={audio_props.episode_id.clone()}
                        duration_sec={audio_props.duration_sec.clone()}
                        start_pos_sec={audio_props.start_pos_sec.clone()}
                        end_pos_sec={audio_props.end_pos_sec.clone()}
                        offline={audio_props.offline.clone()}
                        is_youtube={audio_props.is_youtube.clone()}
                        is_video={audio_props.is_video.clone()}
                    />
                }
            </div>
            <App_drawer />
        </>
    }
}
