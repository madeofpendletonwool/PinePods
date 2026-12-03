// navigation.rs
use crate::components::context::{AppState, NotificationState, UserPreferencesState};
use crate::components::gen_funcs::generate_gravatar_url;
use crate::components::loading::Loading;
use crate::requests::login_requests::{
    call_get_time_info, call_verify_key, use_check_authentication,
};
use crate::requests::setting_reqs::{call_get_theme, call_get_unmatched_podcasts};
use crate::components::context::NotificationMessage;

const UNMATCHED_NOTICE_ID: &str = "local:unmatched-podcasts";
use crate::components::i18n::use_translation;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::window;
use yew::prelude::*;
use yew_router::history::{BrowserHistory, History};
use yewdux::prelude::*;

#[derive(Properties, PartialEq)]
pub struct NavigationHandlerProps {
    pub children: Children,
}

#[function_component(NavigationHandler)]
pub fn navigation_handler(props: &NavigationHandlerProps) -> Html {
    let (i18n, _) = use_translation();
    
    // Pre-capture translation strings for async blocks
    let i18n_unmatched_podcasts_notification = i18n.t("navigation.unmatched_podcasts_notification").to_string();
    
    let navigation_state = use_state(|| 0);
    let (state, dispatch) = use_store::<AppState>();
    let loading = use_state(|| true);

    // Handle initial auth check and auto-login
    {
        let dispatch = dispatch.clone();
        let state = state.clone();
        let effect_loading = loading.clone();
        let i18n_unmatched_podcasts_notification = i18n_unmatched_podcasts_notification.clone();

        use_effect_with((), move |_| {
            if let Some(window) = web_sys::window() {
                // Use the path (and query) only, not the full URL: in the desktop app the URL is
                // "tauri://localhost" (no trailing "/"), which is not a route.
                let location = window.location();
                let current_route = format!(
                    "{}{}",
                    location.pathname().unwrap_or_default(),
                    location.search().unwrap_or_default()
                );

                // First check local storage for saved state
                if let Ok(Some(local_storage)) = window.local_storage() {
                    if let Ok(Some(user_state)) = local_storage.get_item("userState") {
                        let app_state_result = AppState::deserialize(&user_state);

                        if let Ok(Some(auth_state)) = local_storage.get_item("userAuthState") {
                            if let Ok(auth_details) = AppState::deserialize(&auth_state) {
                                if let Ok(Some(server_state)) =
                                    local_storage.get_item("serverState")
                                {
                                    let server_details_result =
                                        AppState::deserialize(&server_state);

                                    if let (Ok(app_state), Ok(server_details)) =
                                        (app_state_result, server_details_result)
                                    {
                                        if app_state.user_details.is_some()
                                            && auth_details.auth_details.is_some()
                                            && server_details.server_details.is_some()
                                        {
                                            let auth_state_clone = auth_details.clone();
                                            if let Some(user_details) =
                                                app_state.user_details.clone()
                                            {
                                                let email = user_details.Email.clone();
                                                let user_id = user_details.UserID;

                                                if let Some(auth_details) =
                                                    auth_state_clone.auth_details
                                                {
                                                    let server_name =
                                                        auth_details.server_name.clone();
                                                    let api_key = auth_details
                                                        .api_key
                                                        .clone()
                                                        .unwrap_or_default();

                                                    let dispatch_clone = dispatch.clone();
                                                    let app_state = app_state.clone();
                                                    let server_details = server_details.clone();
                                                    let auth_details = auth_details.clone();

                                                    wasm_bindgen_futures::spawn_local(async move {
                                                        match call_verify_key(
                                                            &server_name,
                                                            &api_key,
                                                        )
                                                        .await
                                                        {
                                                            Ok(_) => {
                                                                let gravatar_url =
                                                                    generate_gravatar_url(
                                                                        &email.clone(),
                                                                        80,
                                                                    );

                                                                // Update app state
                                                                dispatch_clone.reduce_mut(
                                                                    move |state| {
                                                                        state.user_details =
                                                                            app_state.user_details;
                                                                        state.auth_details = Some(
                                                                            auth_details.clone(),
                                                                        );
                                                                        state.server_details =
                                                                            server_details
                                                                                .server_details;
                                                                    },
                                                                );
                                                                crate::requests::login_requests::refresh_server_details(
                                                                    server_name.clone(),
                                                                    api_key.clone(),
                                                                );
                                                                Dispatch::<UserPreferencesState>::global().reduce_mut(move |state| {
                                                                    state.gravatar_url = Some(gravatar_url);
                                                                });

                                                                if let Some(window) =
                                                                    web_sys::window()
                                                                {
                                                                    // Set session storage
                                                                    if let Ok(Some(
                                                                        session_storage,
                                                                    )) = window.session_storage()
                                                                    {
                                                                        session_storage
                                                                            .set_item(
                                                                                "isAuthenticated",
                                                                                "true",
                                                                            )
                                                                            .ok();
                                                                    }

                                                                    // Grab local storage handle for theme storage
                                                                    let local_storage_opt = window.local_storage().ok().flatten();

                                                                    // Run theme / timezone / unmatched-podcasts fetches in parallel
                                                                    let (theme_result, tz_result, unmatched_result) = futures::join!(
                                                                        call_get_theme(server_name.clone(), api_key.clone(), &user_id),
                                                                        call_get_time_info(server_name.clone(), api_key.clone(), &user_id),
                                                                        call_get_unmatched_podcasts(server_name, api_key, user_id),
                                                                    );

                                                                    if let Ok(theme) = theme_result {
                                                                        crate::components::setting_components::theme_options::changeTheme(&theme);
                                                                        if let Some(ref local_storage) = local_storage_opt {
                                                                            local_storage.set_item("selected_theme", &theme).ok();
                                                                        }
                                                                    }

                                                                    if let Ok(tz_response) = tz_result {
                                                                        Dispatch::<UserPreferencesState>::global().reduce_mut(move |state| {
                                                                            state.user_tz = Some(tz_response.timezone);
                                                                            state.hour_preference = Some(tz_response.hour_pref);
                                                                            state.date_format = Some(tz_response.date_format);
                                                                        });
                                                                    }

                                                                    if let Ok(unmatched_response) = unmatched_result {
                                                                        // A quiet Activity center notice, not a toast on every load.
                                                                        let count = unmatched_response.podcasts.len();
                                                                        Dispatch::<NotificationState>::global().reduce_mut(move |state| {
                                                                            if count == 0 {
                                                                                state.local_messages.retain(|m| m.id != UNMATCHED_NOTICE_ID);
                                                                                return;
                                                                            }
                                                                            state.show_local_notice(NotificationMessage {
                                                                                id: UNMATCHED_NOTICE_ID.to_string(),
                                                                                user_id,
                                                                                category: "podcast_index".to_string(),
                                                                                severity: "info".to_string(),
                                                                                title: i18n_unmatched_podcasts_notification.replace("{count}", &count.to_string()),
                                                                                body: None,
                                                                                episode_id: None,
                                                                                podcast_id: None,
                                                                                art_url: None,
                                                                                link: Some("/settings".to_string()),
                                                                                created_at: String::from(js_sys::Date::new_0().to_iso_string()),
                                                                                read: false,
                                                                                expires_at: None,
                                                                            });
                                                                        });
                                                                    }
                                                                }
                                                            }
                                                            Err(_) => {
                                                                // Failed to verify key, redirect to login
                                                                let history = BrowserHistory::new();
                                                                history.push("/");
                                                            }
                                                        }
                                                    });
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Check for page reload
                if !state.reload_occured.unwrap_or(false) {
                    let performance = window.performance().expect("should have performance");
                    let navigation_type = performance.navigation().type_();

                    if navigation_type == 1 {
                        if let Ok(Some(session_storage)) = window.session_storage() {
                            session_storage.set_item("isAuthenticated", "false").ok();
                        }
                    }

                    // The OAuth callback and public shared-episode links work without a login.
                    let pathname = window.location().pathname().unwrap_or_default();
                    if pathname != "/oauth/callback" && !pathname.starts_with("/shared_episode/") {
                        use_check_authentication(dispatch.clone(), &current_route);
                    } else {
                        web_sys::console::log_1(&"Skipping auth check for OAuth callback".into());
                    }

                    dispatch.reduce_mut(|state| {
                        state.reload_occured = Some(true);
                        state.clone()
                    });
                }
            }
            effect_loading.set(false);
            || ()
        });
    }

    // Handle browser navigation events
    {
        let navigation_state = navigation_state.clone();
        use_effect_with((), move |_| {
            let window = window().unwrap();
            let window_clone = window.clone();

            let onpopstate = Closure::wrap(Box::new(move |_: web_sys::Event| {
                if let Ok(Some(session_storage)) = window_clone.session_storage() {
                    // Check if we're already handling a double-back
                    let is_double_back = session_storage
                        .get_item("handling_double_back")
                        .unwrap_or(None);

                    if is_double_back == Some("true".to_string()) {
                        // Clear the flag and don't do another back
                        session_storage.remove_item("handling_double_back").ok();
                    } else {
                    }
                }
                navigation_state.set(*navigation_state + 1);
            }) as Box<dyn FnMut(_)>);

            window
                .add_event_listener_with_callback("popstate", onpopstate.as_ref().unchecked_ref())
                .unwrap();

            move || {
                window
                    .remove_event_listener_with_callback(
                        "popstate",
                        onpopstate.as_ref().unchecked_ref(),
                    )
                    .unwrap();
                onpopstate.forget();
            }
        });
    }

    html! {
        if *loading {
            { html! { <Loading /> } }
        } else {
            { props.children.clone() }
        }
    }
}

#[hook]
pub fn use_back_button() -> Callback<MouseEvent> {
    Callback::from(move |e: MouseEvent| {
        e.prevent_default();
        if let Some(window) = web_sys::window() {
            // First go back in history
            let history = BrowserHistory::new();
            history.back();

            // Then create and dispatch a PopStateEvent to ensure our handler runs
            let event = web_sys::PopStateEvent::new("popstate").unwrap();
            window.dispatch_event(&event.into()).unwrap();
        }
    })
}
