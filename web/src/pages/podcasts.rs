use crate::components::app_drawer::App_drawer;
use crate::components::audio::AudioPlayer;
use crate::components::click_events::create_on_title_click;
use crate::components::context::{AppState, ExpandedDescriptions, FilterState, NotificationState, PodcastFeedState, UIState, UserPreferencesState};
use crate::components::gen_components::{empty_message, FallbackImage, Search_nav, UseScrollToTop};
use crate::components::gen_funcs::{category_from_query, category_url, format_error_message};
use crate::components::podcast_bulk_bar::PodcastBulkBar;
use crate::components::safehtml::SafeHtml;
use crate::requests::pod_req;
use crate::requests::pod_req::PodcastExtra;
use crate::requests::pod_req::{
    call_remove_podcasts, call_toggle_podcast_favorite, PodcastResponseExtra, RemovePodcastValues,
};
use crate::requests::setting_reqs::{call_add_custom_feed, call_get_podcast_count_display};
use crate::components::i18n::use_translation;
use serde::Deserialize;
use std::collections::HashSet;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use web_sys::HtmlInputElement;
use yew::prelude::*;
use crate::components::link_episode::LinkEpisodeButton;
use crate::components::modal::{ConfirmModal, Modal};
use yew::{function_component, html, Html};
use yew_router::history::{BrowserHistory, History};
use yew_router::hooks::use_location;
use yewdux::prelude::*;

// Add this enum to define the layout options
#[derive(Clone, PartialEq, Debug, Deserialize, Default)]
pub enum PodcastLayout {
    #[default]
    Grid,
    List,
}

#[allow(dead_code)]
enum AppStateMsg {
    // ... other messages ...
    RemovePodcast(i32), // Add this line
}

impl Reducer<PodcastFeedState> for AppStateMsg {
    fn apply(self, mut state: Rc<PodcastFeedState>) -> Rc<PodcastFeedState> {
        let state_mut = Rc::make_mut(&mut state);

        match self {
            // ... other cases ...
            AppStateMsg::RemovePodcast(podcast_id) => {
                if let Some(podcasts) = &mut state_mut.podcast_feed_return_extra {
                    podcasts.pods = Some(
                        podcasts
                            .pods
                            .as_ref()
                            .unwrap_or(&vec![])
                            .iter()
                            .filter(|p| p.podcastid != podcast_id)
                            .cloned()
                            .collect(),
                    );
                }
            }
        }

        state
    }
}

#[allow(dead_code)]
fn render_layout_toggle(
    dispatch: Dispatch<UserPreferencesState>,
    current_layout: Option<PodcastLayout>,
    i18n: &crate::components::i18n::I18n,
) -> Html {
    let onclick = dispatch.reduce_mut_callback(|state| {
        state.podcast_layout = match state.podcast_layout {
            Some(PodcastLayout::List) => Some(PodcastLayout::Grid),
            Some(PodcastLayout::Grid) => Some(PodcastLayout::List),
            None => Some(PodcastLayout::Grid),
        };
    });

    let (icon, text) = match current_layout {
        Some(PodcastLayout::List) => ("ph ph-squares-four", &i18n.t("podcasts.grid_view")),
        Some(PodcastLayout::Grid) => ("ph ph-list-dashes", &i18n.t("podcasts.list_view")),
        None => ("ph ph-list-dashes", &i18n.t("podcasts.list_view")),
    };

    html! {
        <button class="sp-chip" {onclick}>
            <i class={icon}></i>
            <span class="pfb-chip-text">{text}</span>
        </button>
    }
}

#[allow(dead_code)]
fn render_podcasts(
    podcasts: &[PodcastExtra],
    layout: Option<PodcastLayout>,
    dispatch: Dispatch<AppState>,
    history: &BrowserHistory,
    api_key: Option<Option<String>>,
    server_name: Option<String>,
    user_id: Option<i32>,
    desc_state: Rc<ExpandedDescriptions>,
    desc_dispatch: Dispatch<ExpandedDescriptions>,
    toggle_delete: Callback<(i32, std::string::String)>,
    i18n: &crate::components::i18n::I18n,
    on_toggle_favorite: Callback<(i32, bool)>,
    show_unplayed: bool,
    selection: Option<(HashSet<i32>, Callback<i32>)>,
) -> Html {
    // While selecting, a click anywhere on a podcast ticks it.
    let select = |podcast_id: i32, normal: Callback<MouseEvent>| -> (Callback<MouseEvent>, Option<bool>) {
        match &selection {
            Some((selected, toggle)) => {
                let toggle = toggle.clone();
                (Callback::from(move |_: MouseEvent| toggle.emit(podcast_id)), Some(selected.contains(&podcast_id)))
            }
            None => (normal, None),
        }
    };
    let tick = |ticked: bool| html! {
        <i class={classes!("ph", "podcast-tick", if ticked { "ph-check-circle" } else { "ph-circle" }, ticked.then_some("is-ticked"))}></i>
    };
    let count_label = if show_unplayed { i18n.t("podcasts.unplayed_count") } else { i18n.t("podcasts.episode_count") };
    let count_title = if show_unplayed { i18n.t("podcasts.unplayed_episodes") } else { i18n.t("podcasts.total_episodes") };
    // Add a debug log at the start of render function
    web_sys::console::log_1(&format!("Rendering {} podcasts", podcasts.len()).into());

    match layout {
        None | Some(PodcastLayout::List) => {
            html! {
                <div>
                    {podcasts.iter().enumerate().map(|(index, podcast)| {
                        // Log each podcast for debugging
                        web_sys::console::log_1(&format!("Rendering podcast #{}: {} with artwork: {:?}",
                                                       index,
                                                       podcast.podcastname,
                                                       podcast.artworkurl).into());

                        let api_key_iter = api_key.clone();
                        let server_name_iter = server_name.clone().unwrap();
                        let history_clone = history.clone();

                        let _dispatch_clone = dispatch.clone();
                        let podcast_id_loop = podcast.podcastid.clone();
                        let podcast_feed_loop = podcast.feedurl.clone();
                        let podcast_description_clone = podcast.description.clone();
                        let episode_count = podcast.episodecount.clone().unwrap_or_else(|| 0);

                        // Always use the specific podcast's artwork URL directly from this podcast object
                        let podcast_artwork = podcast.artworkurl.clone()
                            .unwrap_or_else(|| String::from("/static/assets/favicon.png"));

                        // Create a key for this podcast to help React properly track it
                        let podcast_key = format!("podcast-{}-{}", podcast.podcastid, podcast.podcastname);

                        let on_title_click = create_on_title_click(
                            server_name_iter,
                            api_key_iter,
                            &history_clone,
                            podcast.podcastid,
                            podcast.podcastindexid.clone(),
                            podcast.podcastname.clone(),
                            podcast.feedurl.clone(),
                            podcast.description.clone().unwrap_or_else(|| i18n.t("podcasts.no_description_provided").to_string()),
                            podcast.author.clone().unwrap_or_else(|| i18n.t("podcasts.unknown_author").to_string()),
                            podcast_artwork.clone(), // Use the saved artwork URL directly
                            podcast.explicit.clone(),
                            episode_count,
                            podcast.categories.as_ref().map(|cats| cats.values().cloned().collect::<Vec<_>>().join(", ")),
                            podcast.websiteurl.clone().unwrap_or_else(|| i18n.t("podcasts.no_website_provided").to_string()),
                            user_id.unwrap(),
                            podcast.is_youtube,
                        );

                        let (on_title_click, ticked) = select(podcast.podcastid, on_title_click);

                        let id_string = &podcast.podcastid.clone().to_string();
                        let desc_expanded = desc_state.expanded_descriptions.contains(id_string);
                        #[wasm_bindgen]
                        extern "C" {
                            #[wasm_bindgen(js_namespace = window)]
                            fn toggleDescription(guid: &str, expanded: bool);
                        }
                        let podcast_feed_call = podcast_feed_loop.clone();
                        let toggle_expanded = {
                            let desc_dispatch = desc_dispatch.clone();
                            let episode_guid = podcast.podcastid.clone().to_string();
                            Callback::from(move |_: MouseEvent| {
                                let guid = episode_guid.clone();

                                desc_dispatch.reduce_mut(move |state| {
                                    if state.expanded_descriptions.contains(&guid) {
                                        state.expanded_descriptions.remove(&guid);
                                        toggleDescription(&guid, false);
                                    } else {
                                        state.expanded_descriptions.insert(guid.clone());
                                        toggleDescription(&guid, true);
                                    }
                                });
                            })
                        };

                        let description_class = if desc_expanded {
                            "desc-expanded".to_string()
                        } else {
                            "desc-collapsed".to_string()
                        };

                        html! {
                            <div key={podcast_key} class={classes!("ep-row", (ticked == Some(true)).then_some("is-ticked"))}>
                                if let Some(ticked) = ticked {
                                    <button
                                        class="podcast-tick-btn"
                                        role="checkbox"
                                        aria-checked={ticked.to_string()}
                                        aria-label={podcast.podcastname.clone()}
                                        onclick={on_title_click.clone()}
                                    >{ tick(ticked) }</button>
                                }
                                <div class="ep-art-wrap" onclick={on_title_click.clone()}>
                                    <FallbackImage size={Some(192)}
                                        src={podcast_artwork}
                                        alt={format!("{}{}", i18n.t("podcasts.cover_alt_text"), podcast.podcastname.clone())}
                                        class={"ep-art-img"}
                                    />
                                </div>
                                <div class="ep-body">
                                    <div class="ep-title cursor-pointer" onclick={on_title_click}>
                                        { &podcast.podcastname }
                                    </div>
                                    <hr class="ep-divider" />
                                    <div
                                        class={format!("ep-desc {}", description_class)}
                                        onclick={toggle_expanded}
                                        id={format!("desc-{}", podcast.podcastid)}
                                    >
                                        <SafeHtml html={podcast_description_clone.unwrap_or_default()} />
                                    </div>
                                    <div class="ep-meta">
                                        <i class={if podcast.is_video { "ph ph-television" } else { "ph ph-broadcast" }}></i>
                                        <span>{ format!("{}{}", count_label, podcast.shown_count(show_unplayed)) }</span>
                                    </div>
                                </div>
                                <div class="ep-actions">
                                    <button
                                        class="ico"
                                        onclick={toggle_delete.reform(move |_| (podcast_id_loop, podcast_feed_call.clone()))}
                                    >
                                        <i class="ph ph-trash"></i>
                                    </button>
                                </div>
                            </div>
                        }
                    }).collect::<Html>()}
                </div>
            }
        }
        Some(PodcastLayout::Grid) => {
            html! {
                <div class="podcast-grid">
                    {podcasts.iter().enumerate().map(|(_index, podcast)| {
                        // Log each grid podcast for debugging

                        // Create a key for this podcast
                        let podcast_key = format!("grid-podcast-{}-{}", podcast.podcastid, podcast.podcastname);

                        // Always use the specific podcast's artwork URL directly
                        let podcast_artwork = podcast.artworkurl.clone()
                            .unwrap_or_else(|| String::from("/static/assets/favicon.png"));

                        let on_click = create_on_title_click(
                            server_name.clone().unwrap(),
                            api_key.clone(),
                            history,
                            podcast.podcastid,
                            podcast.podcastindexid.clone(),
                            podcast.podcastname.clone(),
                            podcast.feedurl.clone(),
                            podcast.description.clone().unwrap_or_else(|| i18n.t("podcasts.no_description_provided").to_string()),
                            podcast.author.clone().unwrap_or_else(|| i18n.t("podcasts.unknown_author").to_string()),
                            podcast_artwork.clone(), // Use the saved artwork URL directly
                            podcast.explicit.clone(),
                            podcast.episodecount.clone().unwrap_or_else(|| 0),
                            podcast.categories.as_ref().map(|cats| cats.values().cloned().collect::<Vec<_>>().join(", ")),
                            podcast.websiteurl.clone().unwrap_or_else(|| i18n.t("podcasts.no_website_provided").to_string()),
                            user_id.unwrap(),
                            podcast.is_youtube,
                        );

                        let (on_click, ticked) = select(podcast.podcastid, on_click);

                        let episode_count = podcast.shown_count(show_unplayed);

                        {
                            let is_fav = podcast.is_favorite;
                            let podcast_id_fav = podcast.podcastid;
                            let toggle_fav = on_toggle_favorite.clone();
                            html! {
                            <div
                                key={podcast_key}
                                class={classes!("podcast-grid-item", "relative", (ticked == Some(true)).then_some("is-ticked"))}
                                onclick={on_click}
                            >
                                // Episode count badge (top-right); icon switches to TV for video podcasts
                                <div class="absolute top-1 right-1 z-10 bg-opacity-80 bg-gray-800 text-white rounded-full px-2 py-1 text-xs font-bold" title={count_title.clone()}>
                                    <i class={format!("ph {} inline-block mr-1", if podcast.is_video { "ph-television" } else { "ph-broadcast" })}></i>
                                    {episode_count}
                                </div>

                                // Favorite star badge (top-left); the tick takes its place while selecting
                                if let Some(ticked) = ticked {
                                    <button
                                        class="podcast-tick-btn podcast-tick-btn--cover"
                                        role="checkbox"
                                        aria-checked={ticked.to_string()}
                                        aria-label={podcast.podcastname.clone()}
                                    >{ tick(ticked) }</button>
                                } else {
                                <div
                                    class="absolute top-1 left-1 z-10 cursor-pointer bg-opacity-80 bg-gray-800 text-white rounded-full px-2 py-1 text-xs font-bold"
                                    onclick={Callback::from(move |e: MouseEvent| {
                                        e.stop_propagation();
                                        toggle_fav.emit((podcast_id_fav, !is_fav));
                                    })}
                                >
                                    <i class={classes!(
                                        "ph",
                                        "ph-star",
                                        "text-xl",
                                        if is_fav { "text-yellow-400" } else { "text-white" }
                                    )}></i>
                                </div>
                                }

                                <div class="podcast-image-container">
                                    <FallbackImage size={Some(384)}
                                        src={podcast_artwork}
                                        alt={format!("{}{}", i18n.t("podcasts.cover_alt_text"), podcast.podcastname.clone())}
                                        class={"podcast-image"}
                                    />
                                </div>
                                <div class="podcast-info">
                                    <h3 class="podcast-title-grid">{&podcast.podcastname}</h3>
                                </div>
                            </div>
                        }}
                    }).collect::<Html>()}
                </div>
            }
        }
    }
}

#[function_component(Podcasts)]
pub fn podcasts() -> Html {
    let (i18n, _) = use_translation();
    let (state, dispatch) = use_store::<AppState>();
    let (podcast_state, _podcast_dispatch) = use_store::<PodcastFeedState>();
    let (prefs_state, prefs_dispatch) = use_store::<UserPreferencesState>();
    let (audio_state, _audio_dispatch) = use_store::<UIState>();
    let (desc_state, desc_dispatch) = use_store::<ExpandedDescriptions>();
    let (filter_state, filter_dispatch) = use_store::<FilterState>();
    let history = BrowserHistory::new();
    let is_loading = use_state(|| false);
    let feed_url = use_state(|| "".to_string());
    let youtube_url = use_state(|| "".to_string());
    let pod_user = use_state(|| "".to_string());
    let pod_pass = use_state(|| "".to_string());
    let search_term = use_state(|| String::new());
    // The ticked podcasts while selecting; None otherwise.
    let selected = use_state(|| None::<HashSet<i32>>);

    #[derive(Clone, PartialEq)]
    enum SortDirection {
        AlphaAsc,
        AlphaDesc,
        EpisodeCountHigh,
        EpisodeCountLow,
        OldestFirst,
        NewestFirst,
        MostPlayed,
        LeastPlayed,
    }
    impl SortDirection {
        const ALL: [(SortDirection, &'static str); 8] = [
            (SortDirection::AlphaAsc, "alpha_asc"),
            (SortDirection::AlphaDesc, "alpha_desc"),
            (SortDirection::EpisodeCountHigh, "episodes_high"),
            (SortDirection::EpisodeCountLow, "episodes_low"),
            (SortDirection::OldestFirst, "oldest"),
            (SortDirection::NewestFirst, "newest"),
            (SortDirection::MostPlayed, "most_played"),
            (SortDirection::LeastPlayed, "least_played"),
        ];
        fn from_value(value: &str) -> Option<Self> {
            Self::ALL.iter().find(|(_, v)| *v == value).map(|(d, _)| d.clone())
        }
        fn value(&self) -> &'static str {
            Self::ALL.iter().find(|(d, _)| d == self).map(|(_, v)| *v).unwrap_or("alpha_asc")
        }
    }
    const SORT_STORAGE_KEY: &str = "podcasts_sort";
    // The chosen sort survives leaving the page.
    let sort_direction = use_state(|| {
        let stored = web_sys::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .and_then(|s| s.get_item(SORT_STORAGE_KEY).ok().flatten());
        Some(stored.as_deref().and_then(SortDirection::from_value).unwrap_or(SortDirection::AlphaAsc))
    });
    let current_sort = (*sort_direction).as_ref().map_or("alpha_asc", |d| d.value());

    // Capture all i18n strings at function start to avoid borrow checker issues
    let i18n_delete_podcast = i18n.t("podcasts.delete_podcast").to_string();
    let i18n_yes_delete_podcast = i18n.t("podcasts.yes_delete_podcast").to_string();
    let i18n_no_take_me_back = i18n.t("podcasts.no_take_me_back").to_string();
    let i18n_add_custom_podcast = i18n.t("podcasts.add_custom_podcast").to_string();
    let i18n_add_feed = i18n.t("podcasts.add_feed").to_string();
    let i18n_custom_feed = i18n.t("podcasts.custom_feed").to_string();
    let i18n_search_podcasts_placeholder =
        i18n.t("podcasts.search_podcasts_placeholder").to_string();
    let i18n_youtube_channel_removed = i18n.t("podcasts.youtube_channel_removed").to_string();
    let i18n_podcast_successfully_added = i18n.t("podcasts.podcast_successfully_added").to_string();
    let i18n_podcast_removed = i18n.t("podcasts.podcast_removed").to_string();
    let i18n_youtube_channel_remove_failed =
        i18n.t("podcasts.youtube_channel_remove_failed").to_string();
    let i18n_podcast_remove_failed = i18n.t("podcasts.podcast_remove_failed").to_string();
    let i18n_error_removing_content = i18n.t("podcasts.error_removing_content").to_string();
    let i18n_failed_to_add_podcast = i18n.t("podcasts.failed_to_add_podcast").to_string();
    let i18n_feed_url_placeholder = i18n.t("podcasts.feed_url_placeholder").to_string();

    // filter selections
    let selected_category = use_location().and_then(|l| category_from_query(l.query_str()));
    let discover_on = crate::components::context::use_server_features().search;

    let dispatch_layout = prefs_dispatch.clone();
    use_effect_with((), move |_| {
        dispatch_layout.reduce_mut(|state| {
            if state.podcast_layout.is_none() {
                state.podcast_layout = Some(PodcastLayout::Grid);
            }
        });
        || ()
    });

    let api_key = state.auth_details.as_ref().map(|ud| ud.api_key.clone());
    let user_id = state.user_details.as_ref().map(|ud| ud.UserID.clone());
    let server_name = state.auth_details.as_ref().map(|ud| ud.server_name.clone());

    // Whether the count on each podcast is its unplayed episodes rather than all of them.
    let show_unplayed = use_state(|| false);
    {
        let show_unplayed = show_unplayed.clone();
        use_effect_with(
            (api_key.clone(), user_id, server_name.clone()),
            move |(api_key, user_id, server_name)| {
                if let (Some(Some(api_key)), Some(user_id), Some(server_name)) =
                    (api_key.clone(), *user_id, server_name.clone())
                {
                    wasm_bindgen_futures::spawn_local(async move {
                        if let Ok(display) = call_get_podcast_count_display(server_name, api_key, user_id).await {
                            show_unplayed.set(display == "unplayed");
                        }
                    });
                }
                || ()
            },
        );
    }

    // Fetch podcasts on component mount
    let filter_effect = filter_dispatch.clone();
    {
        let api_key = api_key.clone();
        let user_id = user_id.clone();
        let server_name = server_name.clone();
        // let episodes = episodes.clone();

        let server_name_effect = server_name.clone();
        let user_id_effect = user_id.clone();
        let api_key_effect = api_key.clone();
        let effect_dispatch = dispatch.clone();

        use_effect_with(
            (api_key_effect, user_id_effect, server_name_effect),
            move |_| {
                // let episodes_clone = episodes.clone();
                // let error_clone = error.clone();

                if let (Some(api_key), Some(user_id), Some(server_name)) =
                    (api_key.clone(), user_id.clone(), server_name.clone())
                {
                    let _dispatch = effect_dispatch.clone();
                    let cache_key = crate::components::page_cache::key("podcasts", &server_name, user_id);
                    let network_done = std::rc::Rc::new(std::cell::Cell::new(false));
                    if Dispatch::<PodcastFeedState>::global().get().podcast_feed_return_extra.is_none() {
                        let cache_key = cache_key.clone();
                        let network_done = network_done.clone();
                        wasm_bindgen_futures::spawn_local(async move {
                            let cached = crate::components::page_cache::stored::<Vec<PodcastExtra>>(&cache_key).await;
                            if let Some(pods) = cached {
                                let dispatch = Dispatch::<PodcastFeedState>::global();
                                if !network_done.get() && dispatch.get().podcast_feed_return_extra.is_none() {
                                    dispatch.reduce_mut(move |state| {
                                        state.podcast_feed_return_extra =
                                            Some(PodcastResponseExtra { pods: Some(pods) });
                                    });
                                }
                            }
                        });
                    }

                    wasm_bindgen_futures::spawn_local(async move {
                        match pod_req::call_get_podcasts_extra(&server_name, &api_key, &user_id)
                            .await
                        {
                            Ok(fetched_podcasts) => {
                                network_done.set(true);
                                crate::components::page_cache::put(&cache_key, &fetched_podcasts);
                                let fetch_casts = fetched_podcasts.clone();
                                Dispatch::<PodcastFeedState>::global().reduce_mut(move |state| {
                                    state.podcast_feed_return_extra = Some(PodcastResponseExtra {
                                        pods: Some(fetch_casts),
                                    });
                                });
                                // Extract unique categories
                                let mut categories = HashSet::new();
                                for podcast in &fetched_podcasts {
                                    if let Some(ref podcast_categories) = podcast.categories {
                                        if !podcast_categories.is_empty() {
                                            for category in podcast_categories.values() {
                                                categories.insert(category.trim().to_string());
                                            }
                                        }
                                    }
                                }

                                let category_list: Vec<String> = categories.into_iter().collect();

                                // Update the FilterState with the list of categories
                                filter_effect.reduce_mut(|filter_state| {
                                    filter_state.category_filter_list = Some(category_list);
                                });
                            }
                            Err(e) => web_sys::console::log_1(
                                &format!("Unable to parse Podcasts: {:?}", &e).into(),
                            ),
                        }
                    });
                }
                || ()
            },
        );
    }

    // Define the state of the application
    #[derive(Clone, PartialEq)]
    enum PageState {
        Hidden,
        Delete,
        CustomPod,
    }

    let page_state = use_state(|| PageState::Hidden);
    let podcast_to_delete = use_state(|| None::<i32>);
    let podcast_to_delete_feed = use_state(|| None::<String>);

    let on_close_modal = {
        let page_state = page_state.clone();
        Callback::from(move |_| {
            page_state.set(PageState::Hidden);
        })
    };

    let on_remove_click = {
        let dispatch_remove = dispatch.clone();
        let podcast_to_delete = podcast_to_delete.clone();
        let podcast_to_delete_feed = podcast_to_delete_feed.clone();
        let user_id = user_id.clone();
        let api_key_rm = api_key.clone();
        let server_name = server_name.clone();
        let on_close_remove = on_close_modal.clone();

        Callback::from(move |_: MouseEvent| {
            let podcast_id = *podcast_to_delete;
            let feed_url = (*podcast_to_delete_feed).clone();

            if let (Some(pid), Some(url)) = (podcast_id, feed_url) {
                let _dispatch_call = dispatch_remove.clone();
                let api_key_call = api_key_rm.clone();
                let server_name_call = server_name.clone();
                let user_id_call = user_id.unwrap();

                // Capture translated messages before async block
                let youtube_success_msg = i18n_youtube_channel_removed.clone();
                let podcast_success_msg = i18n_podcast_removed.clone();
                let youtube_error_msg = i18n_youtube_channel_remove_failed.clone();
                let podcast_error_msg = i18n_podcast_remove_failed.clone();
                let error_prefix = i18n_error_removing_content.clone();

                let remove_values = RemovePodcastValues {
                    podcast_id: pid,
                    user_id: user_id_call,
                    is_youtube: url.starts_with("https://www.youtube.com"),
                };

                wasm_bindgen_futures::spawn_local(async move {
                    let result = if url.starts_with("https://www.youtube.com") {
                        call_remove_podcasts(
                            &server_name_call.unwrap(),
                            &api_key_call.unwrap(),
                            &remove_values,
                        )
                        .await
                    } else {
                        call_remove_podcasts(
                            &server_name_call.unwrap(),
                            &api_key_call.unwrap(),
                            &remove_values,
                        )
                        .await
                    };

                    match result {
                        Ok(success) => {
                            if success {
                                Dispatch::<PodcastFeedState>::global().apply(AppStateMsg::RemovePodcast(pid));
                                Dispatch::<NotificationState>::global().reduce_mut(|state| {
                                    state.info_message =
                                        Some(if url.starts_with("https://www.youtube.com") {
                                            youtube_success_msg.clone()
                                        } else {
                                            podcast_success_msg.clone()
                                        })
                                });
                            } else {
                                Dispatch::<NotificationState>::global().reduce_mut(|state| {
                                    state.error_message =
                                        Some(if url.starts_with("https://www.youtube.com") {
                                            youtube_error_msg.clone()
                                        } else {
                                            podcast_error_msg.clone()
                                        })
                                });
                            }
                        }
                        Err(e) => {
                            let formatted_error = format_error_message(&e.to_string());
                            Dispatch::<NotificationState>::global().reduce_mut(|state| {
                                state.error_message =
                                    Some(format!("{}{:?}", error_prefix, formatted_error))
                            });
                        }
                    }
                });
            }
            on_close_remove.emit(MouseEvent::new("click").unwrap());
        })
    };

    // Define the modal components
    let delete_pod_model = html! {
        <ConfirmModal
            title={i18n_delete_podcast.clone()}
            message={Some(AttrValue::from(i18n.t("podcasts.delete_confirmation_text")))}
            confirm_label={i18n_yes_delete_podcast.clone()}
            cancel_label={Some(AttrValue::from(i18n_no_take_me_back.clone()))}
            icon={Some(AttrValue::Static("ph-trash"))}
            danger=true
            on_confirm={on_remove_click.reform(|_: ()| MouseEvent::new("click").unwrap())}
            on_close={on_close_modal.reform(|_: ()| MouseEvent::new("click").unwrap())}
        />
    };

    let toggle_delete = {
        let page_state = page_state.clone();
        let podcast_to_delete = podcast_to_delete.clone();
        let podcast_to_delete_feed = podcast_to_delete_feed.clone();
        Callback::from(move |(podcast_id, feed_url): (i32, String)| {
            podcast_to_delete.set(Some(podcast_id));
            podcast_to_delete_feed.set(Some(feed_url));
            page_state.set(PageState::Delete);
        })
    };

    let on_toggle_favorite = {
        let server_name = server_name.clone();
        let api_key = api_key.clone();
        let user_id = user_id;
        let dispatch = dispatch.clone();
        Callback::from(move |(podcast_id, is_favorite): (i32, bool)| {
            let server_name = server_name.clone();
            let api_key = api_key.clone();
            let user_id = user_id;
            let _dispatch = dispatch.clone();
            wasm_bindgen_futures::spawn_local(async move {
                if let (Some(server_name), Some(Some(api_key)), Some(user_id)) =
                    (server_name, api_key, user_id)
                {
                    match call_toggle_podcast_favorite(
                        server_name,
                        api_key,
                        user_id,
                        podcast_id,
                        is_favorite,
                    )
                    .await
                    {
                        Ok(_) => {
                            Dispatch::<PodcastFeedState>::global().reduce_mut(|state| {
                                if let Some(ref mut extra) = state.podcast_feed_return_extra {
                                    if let Some(ref mut pods) = extra.pods {
                                        for pod in pods.iter_mut() {
                                            if pod.podcastid == podcast_id {
                                                pod.is_favorite = is_favorite;
                                            }
                                        }
                                    }
                                }
                            });
                        }
                        Err(e) => {
                            web_sys::console::log_1(
                                &format!("Error toggling favorite: {}", e).into(),
                            );
                        }
                    }
                }
            });
        })
    };

    // Correct setup for `on_password_change`
    let update_feed = {
        let feed_url = feed_url.clone();
        Callback::from(move |e: InputEvent| {
            let input: HtmlInputElement = e.target_dyn_into().unwrap();
            feed_url.set(input.value());
        })
    };
    let update_pod_user = {
        let pod_user = pod_user.clone();
        Callback::from(move |e: InputEvent| {
            let input: HtmlInputElement = e.target_dyn_into().unwrap();
            pod_user.set(input.value());
        })
    };
    let update_pod_pass = {
        let pod_pass = pod_pass.clone();
        Callback::from(move |e: InputEvent| {
            let input: HtmlInputElement = e.target_dyn_into().unwrap();
            pod_pass.set(input.value());
        })
    };

    let update_youtube_url = {
        let youtube_url = youtube_url.clone();
        Callback::from(move |e: InputEvent| {
            let input: HtmlInputElement = e.target_dyn_into().unwrap();
            youtube_url.set(input.value());
        })
    };

    // Podcast feed addition callback
    let custom_loading = is_loading.clone();
    let add_custom_feed = {
        let dispatch_remove = dispatch.clone();
        let api_key = api_key.clone().unwrap_or_default();
        let server_name = server_name.clone().unwrap_or_default();
        let user_id = user_id;
        let feed_url = (*feed_url).clone();
        let is_loading_call = custom_loading.clone();
        // Clone i18n messages before move
        let success_msg = i18n_podcast_successfully_added.clone();
        let error_prefix = i18n_failed_to_add_podcast.clone();
        Callback::from(move |e: MouseEvent| {
            e.prevent_default();
            let _dispatch_call = dispatch_remove.clone();
            let server_name = server_name.clone();
            let api_key = api_key.clone();
            let feed_url = feed_url.clone();
            is_loading_call.set(true);
            let is_loading_wasm = is_loading_call.clone();
            let unstate_pod_user = (*pod_user).clone();
            let unstate_pod_pass = (*pod_pass).clone();

            // Clone again for async block
            let success_msg = success_msg.clone();
            let error_prefix = error_prefix.clone();
            wasm_bindgen_futures::spawn_local(async move {
                match call_add_custom_feed(
                    &server_name,
                    &feed_url,
                    &user_id.unwrap(),
                    &api_key.unwrap(),
                    Some(unstate_pod_user),
                    Some(unstate_pod_pass),
                    Some(false), // Not a YouTube channel
                    Some(30),
                )
                .await
                {
                    Ok(new_podcast) => {
                        Dispatch::<NotificationState>::global().reduce_mut(|state| {
                            state.info_message = Some(success_msg);
                        });
                        Dispatch::<PodcastFeedState>::global().reduce_mut(move |state| {
                            if let Some(ref mut podcast_response) = state.podcast_feed_return_extra
                            {
                                if let Some(ref mut pods) = podcast_response.pods {
                                    pods.push(PodcastExtra::from(new_podcast.clone()));
                                } else {
                                    podcast_response.pods =
                                        Some(vec![PodcastExtra::from(new_podcast.clone())]);
                                }
                            } else {
                                state.podcast_feed_return_extra = Some(PodcastResponseExtra {
                                    pods: Some(vec![PodcastExtra::from(new_podcast)]),
                                });
                            }
                        });
                    }
                    Err(e) => {
                        Dispatch::<NotificationState>::global().reduce_mut(|state| {
                            state.error_message = Some(format!("{}{}", error_prefix, e));
                        });
                    }
                }
                is_loading_wasm.set(false);
            });
        })
    };

    // YouTube channel addition callback
    let youtube_loading = is_loading.clone();
    let add_youtube_channel = {
        let dispatch_remove = dispatch.clone();
        let api_key = api_key.clone().unwrap_or_default();
        let server_name = server_name.clone().unwrap_or_default();
        let user_id = user_id;
        let youtube_url = (*youtube_url).clone();
        let is_loading_call = youtube_loading.clone();
        // Clone i18n messages before move
        let success_msg = i18n_podcast_successfully_added.clone();
        let error_prefix = i18n_failed_to_add_podcast.clone();
        Callback::from(move |e: MouseEvent| {
            e.prevent_default();
            let _dispatch_call = dispatch_remove.clone();
            let server_name = server_name.clone();
            let api_key = api_key.clone();
            let youtube_url = youtube_url.clone();
            is_loading_call.set(true);
            let is_loading_wasm = is_loading_call.clone();

            // Clone again for async block
            let success_msg = success_msg.clone();
            let error_prefix = error_prefix.clone();
            wasm_bindgen_futures::spawn_local(async move {
                match call_add_custom_feed(
                    &server_name,
                    &youtube_url,
                    &user_id.unwrap(),
                    &api_key.unwrap(),
                    None, // No username for YouTube
                    None, // No password for YouTube
                    Some(true), // IS a YouTube channel
                    Some(30),
                )
                .await
                {
                    Ok(new_podcast) => {
                        Dispatch::<NotificationState>::global().reduce_mut(|state| {
                            state.info_message = Some(success_msg);
                        });
                        Dispatch::<PodcastFeedState>::global().reduce_mut(move |state| {
                            if let Some(ref mut podcast_response) = state.podcast_feed_return_extra
                            {
                                if let Some(ref mut pods) = podcast_response.pods {
                                    pods.push(PodcastExtra::from(new_podcast.clone()));
                                } else {
                                    podcast_response.pods =
                                        Some(vec![PodcastExtra::from(new_podcast.clone())]);
                                }
                            } else {
                                state.podcast_feed_return_extra = Some(PodcastResponseExtra {
                                    pods: Some(vec![PodcastExtra::from(new_podcast)]),
                                });
                            }
                        });
                    }
                    Err(e) => {
                        Dispatch::<NotificationState>::global().reduce_mut(|state| {
                            state.error_message = Some(format!("{}{}", error_prefix, e));
                        });
                    }
                }
                is_loading_wasm.set(false);
            });
        })
    };

    // Define the modal components
    let custom_pod_modal = html! {
        <Modal
            title={i18n_add_custom_podcast.clone()}
            icon={Some(AttrValue::Static("ph-plus-circle"))}
            on_close={on_close_modal.reform(|_: ()| MouseEvent::new("click").unwrap())}
            dismissible={!*is_loading}
        >
            <section class="pm-card pm-stack">
                <p class="pm-section-head"><i class="ph ph-rss"></i>{"RSS"}</p>
                <p class="pm-text">{&i18n.t("podcasts.custom_podcast_instructions")}</p>
                <input id="feed_url" oninput={update_feed.clone()} class="input" placeholder={i18n_feed_url_placeholder.clone()} />
                <div class="pm-form-grid">
                    <input id="username" oninput={update_pod_user.clone()} class="input" autocomplete="off" placeholder={i18n.t("podcasts.username_optional")} />
                    <input id="password" type="password" oninput={update_pod_pass.clone()} class="input" autocomplete="new-password" placeholder={i18n.t("podcasts.password_optional")} />
                </div>
                <button onclick={add_custom_feed} class="pm-btn pm-btn--primary pm-self-end" disabled={*is_loading}>
                    if *is_loading { <span class="pm-spinner"></span> } else { <i class="ph ph-plus"></i> }
                    {&i18n_add_feed}
                </button>
            </section>
            <section class="pm-card pm-stack">
                <p class="pm-section-head"><i class="ph ph-youtube-logo"></i>{"YouTube"}</p>
                <p class="pm-text">{&i18n.t("podcasts.youtube_channel_instructions")}</p>
                <input id="youtube_url" oninput={update_youtube_url.clone()} class="input" placeholder={i18n.t("podcasts.youtube_channel_url_placeholder")} />
                <button onclick={add_youtube_channel} class="pm-btn pm-btn--primary pm-self-end" disabled={*is_loading}>
                    if *is_loading { <span class="pm-spinner"></span> } else { <i class="ph ph-plus"></i> }
                    {&i18n.t("podcasts.add_channel")}
                </button>
            </section>
        </Modal>
    };

    let toggle_custom_modal = {
        let page_state = page_state.clone();
        Callback::from(move |_: MouseEvent| {
            page_state.set(PageState::CustomPod);
        })
    };

    // Replace the existing filtered_pods use_memo block with this improved version
    // Modify your filtered_pods use_memo with this version that adds logging
    // and ensures proper image consistency

    let filtered_pods = use_memo(
        (
            podcast_state.podcast_feed_return_extra.clone(),
            selected_category.clone(),
            search_term.clone(),
            sort_direction.clone(),
            filter_state.favorites_only,
            *show_unplayed,
        ),
        |(podcasts, selected_cat, search, sort_dir, fav_only, show_unplayed)| {
            // Log for debugging
            web_sys::console::log_1(&"Filtering podcasts...".into());

            if let Some(pods) = podcasts.as_ref().and_then(|p| p.pods.as_ref()) {
                // Log the original podcasts
                web_sys::console::log_1(&format!("Original podcasts count: {}", pods.len()).into());

                // Create a deep clone of all podcasts first to ensure we have independent copies
                let all_podcasts = pods.clone();

                // Apply filtering while ensuring artwork URLs are preserved
                let mut filtered = all_podcasts
                    .into_iter()
                    .filter(|podcast| {
                        // Apply search term filter
                        let matches_search = if !search.is_empty() {
                            podcast
                                .podcastname
                                .to_lowercase()
                                .contains(&search.to_lowercase())
                        } else {
                            true
                        };

                        // Apply category filter
                        let matches_category = if let Some(cat) = selected_cat.as_ref() {
                            if let Some(ref categories) = podcast.categories {
                                categories.values().any(|c| c.trim().eq_ignore_ascii_case(cat))
                            } else {
                                false
                            }
                        } else {
                            true
                        };

                        // Favorites filter
                        let matches_favorites = !*fav_only || podcast.is_favorite;

                        matches_search && matches_category && matches_favorites
                    })
                    .collect::<Vec<_>>();

                // Log filtered podcasts
                if !search.is_empty() {
                    web_sys::console::log_1(
                        &format!(
                            "Filtered by search '{:?}': {} podcasts",
                            search,
                            filtered.len()
                        )
                        .into(),
                    );
                    // Log each podcast name and artwork URL for debugging
                    for pod in &filtered {
                        web_sys::console::log_1(
                            &format!(
                                "Podcast: {}, Artwork: {:?}",
                                pod.podcastname, pod.artworkurl
                            )
                            .into(),
                        );
                    }
                }

                // Make sure each podcast has its artwork URL properly set
                for podcast in &mut filtered {
                    if podcast.artworkurl.is_none() {
                        podcast.artworkurl = Some("/static/assets/favicon.png".to_string());
                    }
                }

                // Apply sorting to our filtered list
                if let Some(direction) = (*sort_dir).as_ref() {
                    filtered.sort_by(|a, b| match direction {
                        SortDirection::AlphaAsc => a
                            .podcastname
                            .to_lowercase()
                            .cmp(&b.podcastname.to_lowercase()),
                        SortDirection::AlphaDesc => b
                            .podcastname
                            .to_lowercase()
                            .cmp(&a.podcastname.to_lowercase()),
                        SortDirection::EpisodeCountHigh => b.shown_count(*show_unplayed).cmp(&a.shown_count(*show_unplayed)),
                        SortDirection::EpisodeCountLow => a.shown_count(*show_unplayed).cmp(&b.shown_count(*show_unplayed)),
                        // By each podcast's latest episode; podcasts with no episodes go last.
                        SortDirection::OldestFirst => match (&a.newest_episode_date, &b.newest_episode_date) {
                            (Some(x), Some(y)) => x.cmp(y),
                            (x, y) => x.is_none().cmp(&y.is_none()),
                        },
                        SortDirection::NewestFirst => match (&a.newest_episode_date, &b.newest_episode_date) {
                            (Some(x), Some(y)) => y.cmp(x),
                            (x, y) => x.is_none().cmp(&y.is_none()),
                        },
                        SortDirection::MostPlayed => b.play_count.cmp(&a.play_count),
                        SortDirection::LeastPlayed => a.play_count.cmp(&b.play_count),
                    });
                }

                filtered
            } else {
                vec![]
            }
        },
    );

    let on_filter_click = {
        let history = history.clone();
        Callback::from(move |category: Option<String>| {
            history.replace(category_url("/podcasts", category.as_deref()));
        })
    };

    // Add this function to clear filters and force a complete re-render
    let reset_filter = {
        let history = history.clone();
        let search_term = search_term.clone();
        let sort_direction = sort_direction.clone();
        let force_update = use_state(|| 0); // Add this state to force re-rendering

        Callback::from(move |_| {
            web_sys::console::log_1(&"Clearing all filters and resetting podcast list...".into());

            // Clear all filters
            history.replace("/podcasts");
            search_term.set(String::new());
            sort_direction.set(Some(SortDirection::AlphaAsc)); // Reset to default sort

            // Force re-render by incrementing counter
            force_update.set(*force_update + 1);
        })
    };

    html! {
        <>
        <div class="main-container">
            <Search_nav />
            <UseScrollToTop />
            {
                match *page_state {
                PageState::Delete => delete_pod_model,
                PageState::CustomPod => custom_pod_modal,
                _ => html! {},
                }
            }
            {
                html! {
                    <div>
                        <div class="pfb-section">
                            <div class="pfb-bar">
                                <div class="sp-input">
                                    <i class="ph ph-microphone sp-search-ico"></i>
                                    <input
                                        type="text"
                                        placeholder={i18n_search_podcasts_placeholder.clone()}
                                        value={(*search_term).clone()}
                                        oninput={let search_term = search_term.clone();
                                            Callback::from(move |e: InputEvent| {
                                                if let Some(input) = e.target_dyn_into::<web_sys::HtmlInputElement>() {
                                                    search_term.set(input.value());
                                                }
                                            })
                                        }
                                    />
                                </div>
                                <div class="pfb-sort">
                                    <i class="ph ph-funnel pfb-sort-icon-mobile"></i>
                                    <select
                                        class="pfb-sort-select"
                                        onchange={
                                            let sort_direction = sort_direction.clone();
                                            Callback::from(move |e: Event| {
                                                let target = e.target_dyn_into::<web_sys::HtmlSelectElement>().unwrap();
                                                let value = target.value();
                                                if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
                                                    let _ = storage.set_item(SORT_STORAGE_KEY, &value);
                                                }
                                                sort_direction.set(SortDirection::from_value(&value));
                                            })
                                        }
                                    >
                                        <option value="alpha_asc" selected={current_sort == "alpha_asc"}>{&i18n.t("podcasts.sort_a_to_z_up")}</option>
                                        <option value="alpha_desc" selected={current_sort == "alpha_desc"}>{&i18n.t("podcasts.sort_z_to_a_down")}</option>
                                        <option value="episodes_high" selected={current_sort == "episodes_high"}>{&i18n.t("podcasts.sort_most_episodes")}</option>
                                        <option value="episodes_low" selected={current_sort == "episodes_low"}>{&i18n.t("podcasts.sort_least_episodes")}</option>
                                        <option value="oldest" selected={current_sort == "oldest"}>{&i18n.t("podcasts.sort_oldest_first")}</option>
                                        <option value="newest" selected={current_sort == "newest"}>{&i18n.t("podcasts.sort_newest_first")}</option>
                                        <option value="most_played" selected={current_sort == "most_played"}>{&i18n.t("podcasts.sort_most_played")}</option>
                                        <option value="least_played" selected={current_sort == "least_played"}>{&i18n.t("podcasts.sort_least_played")}</option>
                                    </select>
                                    <i class="ph ph-caret-down pfb-sort-arrow"></i>
                                </div>
                                <div class="flex gap-2 items-center flex-shrink-0">
                                    <button class="sp-chip" onclick={toggle_custom_modal}>
                                        <i class="ph ph-plus-circle"></i>
                                        <span class="pfb-chip-text">{&i18n_custom_feed}</span>
                                    </button>
                                    <LinkEpisodeButton class="sp-chip" text_class="pfb-chip-text" />
                                    <button
                                        class={classes!("sp-chip", selected.is_some().then_some("is-active"))}
                                        onclick={
                                            let selected = selected.clone();
                                            Callback::from(move |_: MouseEvent| selected.set(if selected.is_some() { None } else { Some(HashSet::new()) }))
                                        }
                                    >
                                        <i class="ph ph-check-square"></i>
                                        <span class="pfb-chip-text">{ i18n.t("podcast_bulk.select") }</span>
                                    </button>
                                    {render_layout_toggle(prefs_dispatch.clone(), prefs_state.podcast_layout.clone(), &i18n)}
                                </div>
                            </div>
                            <div class="sp-chips pfb-chips">
                                <button onclick={reset_filter} class="sp-chip">
                                    <i class="ph ph-broom"></i>
                                    <span>{&i18n.t("podcasts.clear_all")}</span>
                                </button>
                                {
                                    if let Some(categories) = &filter_state.category_filter_list {
                                        let mut categories = categories.clone();
                                        categories.sort_by_key(|c| c.to_lowercase());
                                        categories.iter().map(|category| {
                                            let category_clone = category.clone();
                                            let is_selected = selected_category.as_ref().map_or(false, |selected| selected.eq_ignore_ascii_case(category));
                                            let on_filter_click_clone = on_filter_click.clone();
                                            html! {
                                                <button
                                                    onclick={Callback::from(move |_| {
                                                        on_filter_click_clone.emit((!is_selected).then(|| category_clone.clone()));
                                                    })}
                                                    class={classes!("sp-chip", if is_selected { "is-active" } else { "" })}
                                                >
                                                    <span>{category}</span>
                                                </button>
                                            }
                                        }).collect::<Html>()
                                    } else {
                                        html! {}
                                    }
                                }
                            </div>
                            if let Some(category) = selected_category.as_ref().filter(|_| discover_on) {
                                <div class="pfb-discover">
                                    <button
                                        class="sp-chip"
                                        onclick={
                                            let history = history.clone();
                                            let url = category_url("/discover", Some(category));
                                            Callback::from(move |_: MouseEvent| history.push(url.clone()))
                                        }
                                    >
                                        <i class="ph ph-compass"></i>
                                        <span>{ i18n.t("podcasts.discover_category").replace("{category}", category) }</span>
                                    </button>
                                </div>
                            }
                        </div>
                    </div>
                }
            }



            {
                if let Some(ticked) = &*selected {
                    // Only what's listed: a search or filter leaves the rest out of the action.
                    let shown: Vec<i32> = filtered_pods.iter().map(|p| p.podcastid).collect();
                    html! {
                        <PodcastBulkBar
                            selected={shown.iter().copied().filter(|id| ticked.contains(id)).collect::<Vec<_>>()}
                            shown={shown}
                            on_select={let selected = selected.clone(); move |ids: HashSet<i32>| selected.set(Some(ids))}
                            on_done={let selected = selected.clone(); move |_| selected.set(None)}
                        />
                    }
                } else { html! {} }
            }
            {
                if let Some(podcasts) = podcast_state.podcast_feed_return_extra.clone() {
                    let int_podcasts = podcasts.clone();
                    if let Some(_pods) = int_podcasts.pods.clone() {
                        if filtered_pods.is_empty() {
                            empty_message(
                                &i18n.t("podcasts.no_podcasts_found"),
                                &i18n.t("podcasts.no_podcasts_found_description")
                            )
                        } else {
                            // render_podcasts(&filtered_pods, prefs_state.podcast_layout.clone(), dispatch.clone(), &history)
                            render_podcasts(
                                &filtered_pods,
                                prefs_state.podcast_layout.clone(),
                                dispatch.clone(),
                                &history,
                                api_key.clone(),
                                server_name.clone(),
                                user_id,
                                desc_state,
                                desc_dispatch.clone(),
                                toggle_delete.clone(),
                                &i18n,
                                on_toggle_favorite.clone(),
                                *show_unplayed,
                                selected.as_ref().map(|ticked| {
                                    let (selected, ticked) = (selected.clone(), ticked.clone());
                                    let toggle = {
                                        let ticked = ticked.clone();
                                        Callback::from(move |id: i32| {
                                            let mut next = ticked.clone();
                                            if !next.remove(&id) {
                                                next.insert(id);
                                            }
                                            selected.set(Some(next));
                                        })
                                    };
                                    (ticked, toggle)
                                }),
                            )
                        }


                    } else {
                        empty_message(
                            &i18n.t("podcasts.no_podcasts_found"),
                            &i18n.t("podcasts.no_podcasts_found_description")
                        )
                    }
                } else {
                    empty_message(
                        &i18n.t("podcasts.no_podcasts_found"),
                        &i18n.t("podcasts.no_podcasts_found_description")
                    )
                }
            }
        </div>
        {
            if let Some(audio_props) = &audio_state.currently_playing {
                html! {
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
            } else {
                html! {}
            }
        }
        <App_drawer />
        </>
    }
}
