//! Settings: the page PinePods opens on, and how podcasts and avatars are shown.

use super::ui::{heading, say_failed, switch_row, use_account, use_saved};
use crate::components::context::AppState;
use crate::components::i18n::use_translation;
use crate::requests::pod_req::{call_get_collection_add_ui, call_set_collection_add_ui, call_set_use_gravatar};
use crate::requests::setting_reqs::{
    call_get_podcast_count_display, call_get_podcast_cover_preference, call_get_startpage,
    call_set_global_podcast_cover_preference, call_set_startpage, call_update_podcast_count_display,
};
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yewdux::prelude::*;

#[function_component(StartPageOptions)]
pub fn startpage() -> Html {
    let (i18n, _) = use_translation();
    let start_page = use_saved(
        |server, key, user_id| async move { call_get_startpage(&server, &key, &user_id).await },
        |server, key, user_id, page: String| async move {
            let saved = call_set_startpage(&server, &key, &user_id, &page).await?;
            // Read at sign-in, before the server is asked.
            if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
                let _ = storage.set_item("selected_startpage", &page);
            }
            Ok(saved)
        },
        None,
    );
    // Which episode count the Podcasts page shows
    let podcast_count = use_saved(call_get_podcast_count_display, call_update_podcast_count_display, None);
    let podcast_covers = use_saved(
        |server, key, user_id| async move { call_get_podcast_cover_preference(&server, &key, user_id, None).await },
        |server, key, user_id, on| async move {
            call_set_global_podcast_cover_preference(&server, &key, user_id, on, None).await
        },
        None,
    );
    let collection_mode = use_saved(
        |server, key, user_id| async move { call_get_collection_add_ui(&server, &key, user_id).await },
        |server, key, user_id, mode: String| async move {
            call_set_collection_add_ui(&server, &key, user_id, &mode).await
        },
        None,
    );

    let account = use_account();
    let gravatar = use_selector(|s: &AppState| s.user_details.as_ref().is_some_and(|d| d.UseGravatar));
    let on_gravatar = {
        let failed = i18n.t("settings_ui.save_failed");
        Callback::from(move |on: bool| {
            let Some((server, key, user_id)) = account.clone() else { return };
            let show = |on: bool| {
                Dispatch::<AppState>::global().reduce_mut(|state| {
                    if let Some(details) = state.user_details.as_mut() {
                        details.UseGravatar = on;
                    }
                    state.store_app_state();
                })
            };
            show(on);
            let failed = failed.clone();
            spawn_local(async move {
                if let Err(e) = call_set_use_gravatar(&server, &Some(key), user_id, on).await {
                    show(!on);
                    say_failed(&failed, e);
                }
            });
        })
    };

    let pages = [
        ("home", "home"),
        ("feed", "feed"),
        ("inbox", "inbox"),
        ("search", "search"),
        ("queue", "queue"),
        ("saved", "saved"),
        ("downloads", "downloads"),
        ("people_subs", "people_subscriptions"),
        ("podcasts", "podcasts"),
    ]
    .map(|(page, name)| (page, i18n.t(&format!("start_page_options.{name}"))));
    html! {
        <>
            { start_page.select_row(i18n.t("start_page_options.start_page"), Some(i18n.t("start_page_options.start_page_about")), &pages) }
            { podcast_count.select_row(i18n.t("start_page_options.podcast_count"),
                Some(i18n.t("start_page_options.podcast_count_description")),
                &[("total", i18n.t("start_page_options.podcast_count_total")),
                    ("unplayed", i18n.t("start_page_options.podcast_count_unplayed"))]) }
            { podcast_covers.switch_row(i18n.t("start_page_options.always_use_podcast_covers"), None) }
            { switch_row(i18n.t("start_page_options.gravatar"), Some(i18n.t("start_page_options.gravatar_about")), *gravatar, false,
                on_gravatar) }
            { heading(i18n.t("collections.collections"), None, html! {}) }
            { collection_mode.select_row(i18n.t("collections.add_mode"), Some(i18n.t("collections.add_mode_description")),
                &[("modal", i18n.t("collections.add_mode_modal")), ("submenu", i18n.t("collections.add_mode_submenu"))]) }
        </>
    }
}
