use crate::components::app_drawer::App_drawer;
use crate::components::audio_player_bar::AudioPlayerBar;
use crate::components::context::{AppState, EpisodeStatusState, NotificationState};
use crate::components::context_menu_button::PageType;
use crate::components::episode_list_view::EpisodeListView;
use crate::components::gen_components::{empty_message, FallbackImage, Search_nav, UseScrollToTop};
use crate::components::gen_funcs::{get_filter_preference, set_filter_preference};
use crate::components::i18n::use_translation;
use crate::components::loading::Loading;
use crate::components::virtual_list::ScrollSource;
use crate::requests::episode::Episode;
use crate::requests::pod_req::{
    call_bulk_delete_downloaded_episodes, call_get_podcast_download_summary,
    call_get_podcast_downloads_paged, BulkEpisodeActionRequest, PodcastDownloadSummary,
};
use std::collections::HashSet;
use std::rc::Rc;
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yew::{function_component, html, Html};
use yewdux::prelude::*;

const PAGE_SIZE: i64 = 100;
/// Largest page the server hands out; used when loading everything for "select all".
const MAX_PAGE: i64 = 200;

/// Sort menu value -> the server's `sort_by` / `sort_order`.
fn sort_params(sort: &str) -> (&'static str, &'static str) {
    match sort {
        "oldest" => ("date", "asc"),
        "recent_download" => ("downloaded", "desc"),
        "longest" => ("duration", "desc"),
        "shortest" => ("duration", "asc"),
        "title_az" => ("title", "asc"),
        _ => ("date", "desc"),
    }
}

fn format_size(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.0} MB", b / MB)
    } else {
        format!("{:.0} KB", b / 1024.0)
    }
}

fn group_digits(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

/// "1 episode" / "4,784 episodes".
fn count_label(i18n: &crate::components::i18n::Translations, noun: &str, n: i64) -> String {
    let key = if n == 1 { format!("downloads.stat_{noun}") } else { format!("downloads.stat_{noun}s") };
    i18n.t(&key).replace("{count}", &group_digits(n))
}

#[derive(Clone, PartialEq)]
enum Mode {
    Browse,
    Select,
    Confirm,
}

/// What the episode list is showing; a change means a fresh first page.
#[derive(Clone, PartialEq)]
struct Query {
    search: String,
    filter: String,
    sort: String,
    podcast: Option<i32>,
}

#[function_component(Downloads)]
pub fn downloads() -> Html {
    let (i18n, _) = use_translation();
    let (state, dispatch) = use_store::<AppState>();
    let api_key = state.auth_details.as_ref().map(|a| a.api_key.clone());
    let server_name = state.auth_details.as_ref().map(|a| a.server_name.clone());
    let user_id = state.user_details.as_ref().map(|u| u.UserID);

    let search_input = use_state(String::new);
    let search = use_state(String::new);
    let filter = use_state(|| get_filter_preference("downloads_filter").unwrap_or_else(|| "all".into()));
    let sort = use_state(|| get_filter_preference("downloads").unwrap_or_else(|| "newest".into()));
    let view = use_state(|| get_filter_preference("downloads_view").unwrap_or_else(|| "episodes".into()));
    let podcast = use_state(|| None::<i32>);
    let mode = use_state(|| Mode::Browse);

    let summaries = use_state(|| Rc::new(Vec::<PodcastDownloadSummary>::new()));
    let summaries_ref = use_mut_ref(|| Rc::new(Vec::<PodcastDownloadSummary>::new()));
    *summaries_ref.borrow_mut() = (*summaries).clone();
    let episodes = use_state(|| Rc::new(Vec::<Episode>::new()));
    let total = use_state(|| 0i64);
    let first_load = use_state(|| true);
    let list_loading = use_state(|| false);
    let loading_more = use_state(|| false);
    let selecting_all = use_state(|| false);
    // Bumped on every new query so late responses from an older one are dropped.
    let generation = use_mut_ref(|| 0u32);
    // Mirrors for callbacks that must stay stable but read current values.
    let episodes_ref = use_mut_ref(|| Rc::new(Vec::<Episode>::new()));
    let query_ref = use_mut_ref(|| None::<Query>);
    let total_ref = use_mut_ref(|| 0i64);
    let fetching_more = use_mut_ref(|| false);
    *episodes_ref.borrow_mut() = (*episodes).clone();
    *total_ref.borrow_mut() = *total;

    // Typing updates the box immediately; the query follows 300 ms later.
    {
        let search = search.clone();
        use_effect_with((*search_input).clone(), move |term| {
            let term = term.trim().to_string();
            let t = gloo_timers::callback::Timeout::new(300, move || search.set(term));
            move || drop(t)
        });
    }

    let query = Query {
        search: (*search).clone(),
        filter: (*filter).clone(),
        sort: (*sort).clone(),
        podcast: *podcast,
    };
    *query_ref.borrow_mut() = Some(query.clone());

    // Podcast summaries follow search + filter (they feed the stats, the picker and the grid).
    {
        let summaries = summaries.clone();
        let first_load = first_load.clone();
        use_effect_with(
            (api_key.clone(), server_name.clone(), user_id, query.search.clone(), query.filter.clone()),
            move |(api_key, server_name, user_id, search, filter)| {
                if let (Some(api_key), Some(server_name), Some(user_id)) =
                    (api_key.clone(), server_name.clone(), *user_id)
                {
                    let (search, filter) = (search.clone(), filter.clone());
                    spawn_local(async move {
                        if let Ok(resp) =
                            call_get_podcast_download_summary(&server_name, &api_key, &user_id, &search, &filter).await
                        {
                            summaries.set(Rc::new(resp.podcasts));
                        }
                        first_load.set(false);
                    });
                }
                || ()
            },
        );
    }

    // First page of episodes whenever the query changes.
    {
        let episodes = episodes.clone();
        let total = total.clone();
        let list_loading = list_loading.clone();
        let generation = generation.clone();
        use_effect_with(
            (api_key.clone(), server_name.clone(), user_id, query.clone()),
            move |(api_key, server_name, user_id, query)| {
                if let (Some(api_key), Some(server_name), Some(user_id)) =
                    (api_key.clone(), server_name.clone(), *user_id)
                {
                    let gen = {
                        let mut g = generation.borrow_mut();
                        *g += 1;
                        *g
                    };
                    let query = query.clone();
                    list_loading.set(true);
                    spawn_local(async move {
                        let (sort_by, sort_order) = sort_params(&query.sort);
                        let result = call_get_podcast_downloads_paged(
                            &server_name, &api_key, &user_id, query.podcast.unwrap_or(0), PAGE_SIZE, 0,
                            &query.search, &query.filter, sort_by, sort_order,
                        )
                        .await;
                        if *generation.borrow() != gen {
                            return;
                        }
                        match result {
                            Ok(page) => {
                                total.set(page.total);
                                episodes.set(Rc::new(page.episodes));
                            }
                            Err(e) => {
                                Dispatch::<NotificationState>::global().reduce_mut(|s| {
                                    s.error_message = Some(format!("Couldn't load downloads: {e}"));
                                });
                            }
                        }
                        list_loading.set(false);
                    });
                }
                || ()
            },
        );
    }

    // Next page, fired by the list's sentinel.
    let on_load_more = {
        let episodes = episodes.clone();
        let total = total.clone();
        let loading_more = loading_more.clone();
        let generation = generation.clone();
        let episodes_ref = episodes_ref.clone();
        let query_ref = query_ref.clone();
        let total_ref = total_ref.clone();
        let fetching_more = fetching_more.clone();
        let creds = (api_key.clone(), server_name.clone(), user_id);
        use_callback(creds, move |_: (), creds| {
            let (Some(api_key), Some(server_name), Some(user_id)) = creds.clone() else { return };
            let loaded = episodes_ref.borrow().len() as i64;
            if *fetching_more.borrow() || loaded >= *total_ref.borrow() {
                return;
            }
            let Some(query) = query_ref.borrow().clone() else { return };
            let gen = *generation.borrow();
            *fetching_more.borrow_mut() = true;
            loading_more.set(true);
            let (episodes, total, loading_more, generation, episodes_ref, fetching_more) = (
                episodes.clone(), total.clone(), loading_more.clone(), generation.clone(),
                episodes_ref.clone(), fetching_more.clone(),
            );
            spawn_local(async move {
                let (sort_by, sort_order) = sort_params(&query.sort);
                let result = call_get_podcast_downloads_paged(
                    &server_name, &api_key, &user_id, query.podcast.unwrap_or(0), PAGE_SIZE, loaded,
                    &query.search, &query.filter, sort_by, sort_order,
                )
                .await;
                if *generation.borrow() == gen {
                    if let Ok(page) = result {
                        let mut all = (**episodes_ref.borrow()).clone();
                        all.extend(page.episodes);
                        total.set(page.total);
                        episodes.set(Rc::new(all));
                    }
                }
                *fetching_more.borrow_mut() = false;
                loading_more.set(false);
            });
        })
    };

    // ----- selection -----
    let selected: Rc<HashSet<i32>> = Rc::new(state.selected_episodes_for_deletion.clone());
    let clear_selection = {
        let dispatch = dispatch.clone();
        move || dispatch.reduce_mut(|s| s.selected_episodes_for_deletion.clear())
    };
    let on_checkbox_change = {
        let dispatch = dispatch.clone();
        use_callback((), move |id: i32, _| {
            dispatch.reduce_mut(move |s| {
                if !s.selected_episodes_for_deletion.remove(&id) {
                    s.selected_episodes_for_deletion.insert(id);
                }
            });
        })
    };
    let on_select_above = {
        let dispatch = dispatch.clone();
        let episodes_ref = episodes_ref.clone();
        use_callback((), move |id: i32, _| {
            let list = episodes_ref.borrow().clone();
            let Some(at) = list.iter().position(|e| e.episodeid == id) else { return };
            let ids: Vec<i32> = list[..=at].iter().map(|e| e.episodeid).collect();
            dispatch.reduce_mut(move |s| s.selected_episodes_for_deletion.extend(ids));
        })
    };
    let on_select_below = {
        let dispatch = dispatch.clone();
        let episodes_ref = episodes_ref.clone();
        use_callback((), move |id: i32, _| {
            let list = episodes_ref.borrow().clone();
            let Some(at) = list.iter().position(|e| e.episodeid == id) else { return };
            let ids: Vec<i32> = list[at..].iter().map(|e| e.episodeid).collect();
            dispatch.reduce_mut(move |s| s.selected_episodes_for_deletion.extend(ids));
        })
    };

    let enter_select = {
        let mode = mode.clone();
        let clear_selection = clear_selection.clone();
        Callback::from(move |_: MouseEvent| {
            clear_selection();
            mode.set(Mode::Select);
        })
    };
    let exit_select = {
        let mode = mode.clone();
        let clear_selection = clear_selection.clone();
        Callback::from(move |_: MouseEvent| {
            clear_selection();
            mode.set(Mode::Browse);
        })
    };

    // Select every match: load the rest of the pages first, so what's selected is on screen.
    let select_all = {
        let dispatch = dispatch.clone();
        let episodes = episodes.clone();
        let total = total.clone();
        let selecting_all = selecting_all.clone();
        let generation = generation.clone();
        let episodes_ref = episodes_ref.clone();
        let query_ref = query_ref.clone();
        let creds = (api_key.clone(), server_name.clone(), user_id);
        Callback::from(move |_: MouseEvent| {
            let (Some(api_key), Some(server_name), Some(user_id)) = creds.clone() else { return };
            let Some(query) = query_ref.borrow().clone() else { return };
            if *selecting_all {
                return;
            }
            selecting_all.set(true);
            let gen = *generation.borrow();
            let (dispatch, episodes, total, selecting_all, generation, episodes_ref) = (
                dispatch.clone(), episodes.clone(), total.clone(), selecting_all.clone(),
                generation.clone(), episodes_ref.clone(),
            );
            spawn_local(async move {
                let mut all = (**episodes_ref.borrow()).clone();
                let mut expected = *total;
                let (sort_by, sort_order) = sort_params(&query.sort);
                while (all.len() as i64) < expected {
                    match call_get_podcast_downloads_paged(
                        &server_name, &api_key, &user_id, query.podcast.unwrap_or(0), MAX_PAGE,
                        all.len() as i64, &query.search, &query.filter, sort_by, sort_order,
                    )
                    .await
                    {
                        Ok(page) if !page.episodes.is_empty() => {
                            expected = page.total;
                            all.extend(page.episodes);
                        }
                        _ => break,
                    }
                    if *generation.borrow() != gen {
                        selecting_all.set(false);
                        return;
                    }
                }
                let ids: Vec<i32> = all.iter().map(|e| e.episodeid).collect();
                total.set(expected);
                episodes.set(Rc::new(all));
                dispatch.reduce_mut(move |s| s.selected_episodes_for_deletion.extend(ids));
                selecting_all.set(false);
            });
        })
    };

    // Drop removed episodes locally and fix the counts, instead of refetching.
    let forget_episodes = {
        let episodes = episodes.clone();
        let total = total.clone();
        let summaries = summaries.clone();
        let summaries_ref = summaries_ref.clone();
        let episodes_ref = episodes_ref.clone();
        let total_ref = total_ref.clone();
        move |ids: &HashSet<i32>| {
            let current = episodes_ref.borrow().clone();
            let mut per_podcast: std::collections::HashMap<i32, i64> = Default::default();
            for e in current.iter().filter(|e| ids.contains(&e.episodeid)) {
                *per_podcast.entry(e.podcastid).or_default() += 1;
            }
            let removed: i64 = per_podcast.values().sum();
            let kept: Vec<Episode> = current.iter().filter(|e| !ids.contains(&e.episodeid)).cloned().collect();
            *episodes_ref.borrow_mut() = Rc::new(kept.clone());
            episodes.set(Rc::new(kept));
            let new_total = (*total_ref.borrow() - removed).max(0);
            *total_ref.borrow_mut() = new_total;
            total.set(new_total);
            let mut sums = (*summaries_ref.borrow()).as_ref().clone();
            for s in sums.iter_mut() {
                if let Some(n) = per_podcast.get(&s.podcastid) {
                    // Sizes aren't per episode on the client; scale the podcast's total down.
                    if s.episode_count > 0 {
                        s.total_size -= s.total_size * n / s.episode_count;
                    }
                    s.episode_count -= n;
                }
            }
            sums.retain(|s| s.episode_count > 0);
            let sums = Rc::new(sums);
            *summaries_ref.borrow_mut() = sums.clone();
            summaries.set(sums);
        }
    };

    let on_episode_removed = {
        let forget_episodes = forget_episodes.clone();
        use_callback((), move |id: i32, _| {
            forget_episodes(&HashSet::from([id]));
        })
    };

    let delete_selected = {
        let dispatch = dispatch.clone();
        let mode = mode.clone();
        let episodes_ref = episodes_ref.clone();
        let forget_episodes = forget_episodes.clone();
        let creds = (api_key.clone(), server_name.clone(), user_id);
        Callback::from(move |_: MouseEvent| {
            let (Some(api_key), Some(server_name), Some(user_id)) = creds.clone() else { return };
            let ids: HashSet<i32> = dispatch.get().selected_episodes_for_deletion.clone();
            mode.set(Mode::Browse);
            if ids.is_empty() {
                return;
            }
            // One request per kind: the bulk endpoint takes a single is_youtube flag.
            let list = episodes_ref.borrow().clone();
            let youtube: HashSet<i32> = list
                .iter()
                .filter(|e| e.is_youtube && ids.contains(&e.episodeid))
                .map(|e| e.episodeid)
                .collect();
            let regular: Vec<i32> = ids.iter().filter(|id| !youtube.contains(id)).copied().collect();
            let youtube: Vec<i32> = youtube.into_iter().collect();
            dispatch.reduce_mut(|s| s.selected_episodes_for_deletion.clear());
            let forget_episodes = forget_episodes.clone();
            spawn_local(async move {
                let mut deleted: HashSet<i32> = HashSet::new();
                let mut message = None;
                let mut error = None;
                for (batch, is_youtube) in [(regular, false), (youtube, true)] {
                    if batch.is_empty() {
                        continue;
                    }
                    let req = BulkEpisodeActionRequest {
                        episode_ids: batch.clone(),
                        user_id,
                        is_youtube: Some(is_youtube),
                        position: None,
                    };
                    match call_bulk_delete_downloaded_episodes(&server_name, &api_key, &req).await {
                        Ok(msg) => {
                            deleted.extend(batch);
                            message = Some(msg);
                        }
                        Err(e) => error = Some(e.to_string()),
                    }
                }
                if !deleted.is_empty() {
                    let gone = deleted.clone();
                    Dispatch::<EpisodeStatusState>::global().reduce_mut(move |s| {
                        for id in &gone {
                            s.downloaded_episodes.remove_server(*id);
                        }
                    });
                    forget_episodes(&deleted);
                }
                Dispatch::<NotificationState>::global().reduce_mut(move |s| match error {
                    Some(e) => s.error_message = Some(format!("Failed to delete episodes: {e}")),
                    None => s.info_message = message,
                });
            });
        })
    };

    // ----- derived view data -----
    let all_summaries = (*summaries).clone();
    let total_episodes: i64 = all_summaries.iter().map(|s| s.episode_count).sum();
    let total_bytes: i64 = all_summaries.iter().map(|s| s.total_size).sum();
    let scoped = (*podcast).and_then(|id| all_summaries.iter().find(|s| s.podcastid == id).cloned());
    let is_select = matches!(*mode, Mode::Select | Mode::Confirm);
    let selected_count = selected.len();
    let has_query = !search.is_empty() || *filter != "all";

    let stats = {
        let mut parts = vec![
            count_label(&i18n, "episode", total_episodes),
            count_label(&i18n, "podcast", all_summaries.len() as i64),
        ];
        if total_bytes > 0 {
            parts.push(format_size(total_bytes));
        }
        parts.join(" · ")
    };

    let set_filter = |value: &'static str| {
        let filter = filter.clone();
        Callback::from(move |_: MouseEvent| {
            set_filter_preference("downloads_filter", value);
            filter.set(value.to_string());
        })
    };
    let set_view = |value: &'static str| {
        let view = view.clone();
        Callback::from(move |_: MouseEvent| {
            set_filter_preference("downloads_view", value);
            view.set(value.to_string());
        })
    };
    let pick_podcast = {
        let podcast = podcast.clone();
        let view = view.clone();
        Callback::from(move |id: Option<i32>| {
            podcast.set(id);
            if id.is_some() {
                set_filter_preference("downloads_view", "episodes");
                view.set("episodes".into());
            }
        })
    };
    let on_sort = {
        let sort = sort.clone();
        Callback::from(move |e: Event| {
            if let Some(sel) = e.target_dyn_into::<web_sys::HtmlSelectElement>() {
                set_filter_preference("downloads", &sel.value());
                sort.set(sel.value());
            }
        })
    };
    let on_podcast_select = {
        let pick_podcast = pick_podcast.clone();
        Callback::from(move |e: Event| {
            if let Some(sel) = e.target_dyn_into::<web_sys::HtmlSelectElement>() {
                pick_podcast.emit(sel.value().parse::<i32>().ok().filter(|id| *id > 0));
            }
        })
    };
    let clear_search = {
        let search_input = search_input.clone();
        let search = search.clone();
        Callback::from(move |_: MouseEvent| {
            search_input.set(String::new());
            search.set(String::new());
        })
    };

    let filter_chip = |value: &'static str, icon: &str, label: String| {
        html! {
            <button class={classes!("inbox-chip", (*filter == value).then_some("is-active"))}
                onclick={set_filter(value)}>
                <i class={classes!("ph", icon.to_string())}></i>
                <span>{ label }</span>
            </button>
        }
    };
    let sort_option = |value: &'static str, label: String| {
        html! { <option value={value} selected={*sort == value}>{ label }</option> }
    };

    let header = html! {
        <div class="inbox-header dl-header">
            <div class="inbox-title-row">
                <div class="dl-title-block">
                    <h1 class="inbox-title">{ i18n.t("navigation.downloads") }</h1>
                    <p class="dl-stats">{ stats }</p>
                </div>
                <div class="inbox-actions">
                    if is_select {
                        <span class="dl-selected-count">
                            { i18n.t("downloads.selected_count").replace("{count}", &group_digits(selected_count as i64)) }
                        </span>
                        <button class="inbox-tool" onclick={select_all} disabled={*selecting_all || *total == 0}>
                            <i class={classes!("ph", if *selecting_all { "ph-spinner dl-spin" } else { "ph-checks" })}></i>
                            <span>{ i18n.t("downloads.select_all").replace("{count}", &group_digits(*total)) }</span>
                        </button>
                        <button class="inbox-tool dl-danger" disabled={selected_count == 0}
                            onclick={{ let mode = mode.clone(); Callback::from(move |_: MouseEvent| mode.set(Mode::Confirm)) }}>
                            <i class="ph ph-trash"></i>
                            <span>{ i18n.t("common.delete") }</span>
                        </button>
                        <button class="inbox-tool" onclick={exit_select}>
                            <i class="ph ph-x"></i>
                            <span>{ i18n.t("common.cancel") }</span>
                        </button>
                    } else {
                        <button class="inbox-tool" onclick={enter_select} disabled={*view != "episodes" || *total == 0}>
                            <i class="ph ph-check-square"></i>
                            <span>{ i18n.t("downloads.select") }</span>
                        </button>
                    }
                </div>
            </div>

            <div class="pfb-bar dl-search-row">
                <div class="sp-input">
                    <i class="ph ph-magnifying-glass sp-search-ico"></i>
                    <input
                        type="search"
                        placeholder={i18n.t("downloads.search_downloaded_episodes")}
                        aria-label={i18n.t("downloads.search_downloaded_episodes")}
                        value={(*search_input).clone()}
                        oninput={{
                            let search_input = search_input.clone();
                            Callback::from(move |e: InputEvent| {
                                if let Some(input) = e.target_dyn_into::<web_sys::HtmlInputElement>() {
                                    search_input.set(input.value());
                                }
                            })
                        }}
                    />
                    if !search_input.is_empty() {
                        <button class="dl-clear" onclick={clear_search} aria-label={i18n.t("downloads.clear_all")}>
                            <i class="ph ph-x-circle"></i>
                        </button>
                    }
                </div>
                if *view == "episodes" {
                    <div class="pfb-sort">
                        <i class="ph ph-funnel pfb-sort-icon-mobile"></i>
                        <select class="pfb-sort-select" onchange={on_sort} aria-label={i18n.t("downloads.sort")}>
                            { sort_option("newest", i18n.t("common.newest_first")) }
                            { sort_option("oldest", i18n.t("common.oldest_first")) }
                            { sort_option("recent_download", i18n.t("downloads.recently_downloaded")) }
                            { sort_option("longest", i18n.t("common.longest_first")) }
                            { sort_option("shortest", i18n.t("common.shortest_first")) }
                            { sort_option("title_az", i18n.t("common.title_az")) }
                        </select>
                        <i class="ph ph-caret-down pfb-sort-arrow"></i>
                    </div>
                }
            </div>

            <div class="inbox-filters">
                <div class="pp-segmented dl-view-toggle" role="tablist">
                    <button role="tab" aria-selected={(*view == "episodes").to_string()}
                        class={classes!("pp-seg", (*view == "episodes").then_some("is-active"))}
                        onclick={set_view("episodes")}>
                        <i class="ph ph-list-bullets"></i>{ " " }{ i18n.t("downloads.view_episodes") }
                    </button>
                    <button role="tab" aria-selected={(*view == "podcasts").to_string()}
                        class={classes!("pp-seg", (*view == "podcasts").then_some("is-active"))}
                        onclick={set_view("podcasts")}>
                        <i class="ph ph-squares-four"></i>{ " " }{ i18n.t("downloads.view_podcasts") }
                    </button>
                </div>
                { filter_chip("all", "ph-tray", i18n.t("downloads.filter_all")) }
                { filter_chip("unplayed", "ph-circle", i18n.t("downloads.unplayed")) }
                { filter_chip("in_progress", "ph-hourglass-medium", i18n.t("downloads.in_progress")) }
                { filter_chip("completed", "ph-check-circle", i18n.t("downloads.completed")) }
                if *view == "episodes" && all_summaries.len() > 1 {
                    <select class="inbox-podcast-select" onchange={on_podcast_select} aria-label={i18n.t("downloads.all_podcasts")}>
                        <option value="0" selected={podcast.is_none()}>{ i18n.t("downloads.all_podcasts") }</option>
                        { for all_summaries.iter().map(|s| html! {
                            <option value={s.podcastid.to_string()} selected={*podcast == Some(s.podcastid)}>
                                { format!("{} ({})", s.podcastname, s.episode_count) }
                            </option>
                        }) }
                    </select>
                }
            </div>
        </div>
    };

    let scope_bar = match (&scoped, *view == "episodes") {
        (Some(s), true) => {
            let pick_podcast = pick_podcast.clone();
            html! {
                <div class="dl-scope">
                    <FallbackImage size={Some(96)} src={s.artworkurl.clone().unwrap_or_default()}
                        alt={s.podcastname.clone()} class="dl-scope-art" />
                    <div class="dl-scope-text">
                        <div class="dl-scope-name">{ &s.podcastname }</div>
                        <div class="dl-scope-meta">
                            { count_label(&i18n, "episode", s.episode_count) }
                            if s.total_size > 0 { { format!(" · {}", format_size(s.total_size)) } }
                        </div>
                    </div>
                    <button class="inbox-tool" onclick={Callback::from(move |_: MouseEvent| pick_podcast.emit(None))}>
                        <i class="ph ph-x"></i>
                        <span>{ i18n.t("downloads.all_podcasts") }</span>
                    </button>
                </div>
            }
        }
        _ => html! {},
    };

    let body = if *first_load {
        html! { <Loading/> }
    } else if *view == "podcasts" {
        if all_summaries.is_empty() {
            empty_state(&i18n, has_query)
        } else {
            html! {
                <div class="dl-grid">
                    { for all_summaries.iter().map(|s| {
                        let id = s.podcastid;
                        let pick_podcast = pick_podcast.clone();
                        html! {
                            <button key={id} class="dl-tile" onclick={Callback::from(move |_: MouseEvent| pick_podcast.emit(Some(id)))}>
                                <FallbackImage size={Some(256)} src={s.artworkurl.clone().unwrap_or_default()}
                                    alt={s.podcastname.clone()} class="dl-tile-art" />
                                <span class="dl-tile-name">{ &s.podcastname }</span>
                                <span class="dl-tile-meta">
                                    { count_label(&i18n, "episode", s.episode_count) }
                                    if s.total_size > 0 { { format!(" · {}", format_size(s.total_size)) } }
                                </span>
                            </button>
                        }
                    }) }
                </div>
            }
        }
    } else if episodes.is_empty() {
        if *list_loading {
            html! { <Loading/> }
        } else {
            empty_state(&i18n, has_query || podcast.is_some())
        }
    } else {
        html! {
            <div class={classes!("dl-list", list_loading.then_some("is-refreshing"))}>
                <EpisodeListView
                    episodes={(*episodes).clone()}
                    backend_can_load_more={(episodes.len() as i64) < *total}
                    loading_more={*loading_more}
                    on_load_more={on_load_more}
                    page_type={PageType::Downloads}
                    is_delete_mode={is_select}
                    on_checkbox_change={on_checkbox_change}
                    on_select_above={on_select_above}
                    on_select_below={on_select_below}
                    selected_episodes={selected.clone()}
                    on_episode_removed={on_episode_removed}
                    show_podcast={podcast.is_none()}
                />
            </div>
        }
    };

    let confirm = if *mode == Mode::Confirm {
        let cancel = {
            let mode = mode.clone();
            Callback::from(move |_: MouseEvent| mode.set(Mode::Select))
        };
        let message = i18n
            .t("downloads.confirm_delete_message")
            .replace("{count}", &group_digits(selected_count as i64))
            .replace("{plural}", if selected_count == 1 { "" } else { "s" });
        html! {
            <div class="fixed inset-0 z-50 flex justify-center items-center bg-black bg-opacity-25" onclick={cancel.clone()}>
                <div class="modal-container relative p-4 w-full max-w-md rounded-lg shadow"
                    onclick={Callback::from(|e: MouseEvent| e.stop_propagation())}>
                    <h3 class="text-xl font-semibold p-2">{ i18n.t("downloads.confirm_delete_title") }</h3>
                    <p class="p-2 text-sm font-medium">{ message }</p>
                    <div class="flex justify-end gap-2 p-2">
                        <button class="inbox-tool" onclick={cancel}>{ i18n.t("common.cancel") }</button>
                        <button class="inbox-tool dl-danger" onclick={delete_selected}>
                            <i class="ph ph-trash"></i>
                            <span>{ i18n.t("common.delete") }</span>
                        </button>
                    </div>
                </div>
            </div>
        }
    } else {
        html! {}
    };

    html! {
        <>
        <div class="main-container">
            <Search_nav />
            <UseScrollToTop />
            { header }
            { scope_bar }
            { body }
            { confirm }
            <AudioPlayerBar />
        </div>
        <App_drawer />
        </>
    }
}

fn empty_state(i18n: &crate::components::i18n::Translations, filtered: bool) -> Html {
    if filtered {
        empty_message(
            &i18n.t("downloads.no_matches"),
            &i18n.t("downloads.no_matches_description"),
        )
    } else {
        empty_message(
            &i18n.t("downloads.no_episode_downloads_found"),
            &i18n.t("downloads.no_downloaded_episodes_description"),
        )
    }
}

/// The expanded episode list for a single downloaded podcast.
///
/// Exists as its own component (rather than inline markup in
/// [`render_podcast_with_episodes`]) so it can own a `use_node_ref` for the
/// `.podcast-episodes-inner` scroll box. That box has `overflow-y: auto; max-height: 850px`,
/// so the list scrolls locally — `VirtualList` must read its `scrollTop`/`clientHeight` via
/// [`ScrollSource::Container`], not the window. Without this, window-based windowing math
/// only ever renders the first viewport of cards and the rest collapse into the bottom
/// spacer (blank screen after ~10 episodes).
#[derive(Properties, PartialEq)]
pub struct DownloadEpisodesProps {
    pub episodes: Rc<Vec<Episode>>,
    pub podcastid: i32,
    pub is_delete_mode: bool,
    pub on_checkbox_change: Callback<i32>,
    pub loading_more: bool,
    pub has_more: bool,
    pub load_more: Callback<MouseEvent>,
    pub load_more_label: String,
    pub on_episode_removed: Callback<i32>,
    pub page_type: PageType,
}

#[function_component(DownloadEpisodes)]
pub fn download_episodes(props: &DownloadEpisodesProps) -> Html {
    let container_ref = use_node_ref();
    html! {
        <div class="podcast-episodes-inner" ref={container_ref.clone()}>
            <EpisodeListView
                key={format!("downloads-{}", props.podcastid)}
                episodes={props.episodes.clone()}
                backend_can_load_more={false}
                loading_more={false}
                page_type={props.page_type.clone()}
                is_delete_mode={props.is_delete_mode}
                on_checkbox_change={props.on_checkbox_change.clone()}
                on_episode_removed={props.on_episode_removed.clone()}
                disable_sentinel={true}
                scroll_source={ScrollSource::Container(container_ref.clone())}
            />
            { if props.loading_more {
                html! {
                    <div class="flex justify-center py-4">
                        <div class="animate-spin rounded-full h-6 w-6 border-b-2 border-current"></div>
                    </div>
                }
            } else if props.has_more {
                html! {
                    <div class="flex justify-center py-4">
                        <button class="sp-chip" onclick={props.load_more.clone()}>
                            <i class="ph ph-arrow-down"></i>
                            <span>{ &props.load_more_label }</span>
                        </button>
                    </div>
                }
            } else {
                html! {}
            }}
        </div>
    }
}

pub fn render_podcast_with_episodes(
    summary: &PodcastDownloadSummary,
    episodes: Vec<Episode>,
    total: i64,
    is_expanded: bool,
    toggle_pod_expanded: Callback<MouseEvent>,
    dispatch: Dispatch<AppState>,
    is_delete_mode: bool,
    on_checkbox_change: Callback<i32>,
    loading_more: bool,
    has_more: bool,
    load_more: Callback<MouseEvent>,
    load_more_label: String,
    on_episode_removed: Callback<i32>,
    page_type: PageType,
) -> Html {
    let on_podcast_checkbox_change = {
        let on_checkbox_change = on_checkbox_change.clone();
        let dispatch_clone = dispatch.clone();
        let episode_ids: Vec<i32> = episodes.iter().map(|ep| ep.episodeid).collect();

        Callback::from(move |e: Event| {
            let is_checked = e
                .target_dyn_into::<web_sys::HtmlInputElement>()
                .map(|input| input.checked())
                .unwrap_or(false);

            let selected_episodes = &dispatch_clone.get().selected_episodes_for_deletion;

            for episode_id in &episode_ids {
                let is_episode_selected = selected_episodes.contains(episode_id);
                if is_checked && !is_episode_selected {
                    on_checkbox_change.emit(*episode_id);
                } else if !is_checked && is_episode_selected {
                    on_checkbox_change.emit(*episode_id);
                }
            }
        })
    };

    html! {
        <div key={summary.podcastid}>
            <div class="podcast-dropdown-header">
                <div class="podcast-dropdown-content" onclick={toggle_pod_expanded}>
                    {if is_delete_mode {
                        html! {
                            <div onclick={|e: MouseEvent| e.stop_propagation()}>
                                <input
                                    type="checkbox"
                                    class="podcast-dropdown-checkbox"
                                    onchange={on_podcast_checkbox_change}
                                />
                            </div>
                        }
                    } else {
                        html! {}
                    }}

                    <FallbackImage size={Some(192)}
                        src={summary.artworkurl.clone().unwrap_or_default()}
                        alt={format!("Cover for {}", summary.podcastname.clone())}
                        class="podcast-dropdown-image"
                    />

                    <div class="podcast-dropdown-info">
                        <p class="podcast-dropdown-title item_container-text">
                            { &summary.podcastname }
                        </p>
                        <p class="podcast-dropdown-count item_container-text">
                            { format!("{} Downloaded Episodes", total) }
                        </p>
                    </div>

                    <div class={classes!("podcast-dropdown-arrow", is_expanded.then(|| "expanded"))}>
                        <i class="ph ph-caret-down text-2xl"></i>
                    </div>
                </div>
            </div>

            { if is_expanded {
                // Wrap the per-podcast loaded episodes in EpisodeListView. The view is now
                // backed by VirtualList (true windowing), so even hundreds of locally-loaded
                // episodes mount at viewport-bound cost. `disable_sentinel=true` plus the
                // explicit "Load more" button below: the page is a list-of-podcasts, so a
                // sentinel inside one expanded podcast would auto-fetch more episodes for
                // THIS podcast every time the user scrolls past it toward the next podcast.
                let episodes_rc: Rc<Vec<Episode>> = Rc::new(episodes);
                html! {
                    <div class="podcast-episodes-container expanded">
                        <DownloadEpisodes
                            episodes={episodes_rc}
                            podcastid={summary.podcastid}
                            is_delete_mode={is_delete_mode}
                            on_checkbox_change={on_checkbox_change.clone()}
                            loading_more={loading_more}
                            has_more={has_more}
                            load_more={load_more.clone()}
                            load_more_label={load_more_label.clone()}
                            on_episode_removed={on_episode_removed.clone()}
                            page_type={page_type.clone()}
                        />
                    </div>
                }
            } else {
                html! {}
            }}
        </div>
    }
}
