mod components;
mod desktop;
mod desktop_background;
mod desktop_player;
mod pages;
mod requests;

use crate::components::navigation::NavigationHandler;
use crate::components::oauth_callback::OAuthCallback;
use crate::components::restore_overlay::RestoreOverlay;
use crate::components::collection_picker_modal::CollectionPickerModal;
use crate::pages::downloads::Downloads;
use crate::pages::episode::Episode;
use crate::pages::episode_layout::EpisodeLayout;
use crate::pages::feed::Feed;
use crate::pages::history::PodHistory;
use crate::pages::home::Home;
use crate::pages::inbox::Inbox;
use crate::pages::ask::Ask;
use crate::pages::notes::Notes;
use crate::components::labels::LabelPickerModal;
use crate::pages::internal_error::InternalError;
use crate::pages::not_found::NotFound;
use crate::pages::person::Person;
use crate::pages::playlist_detail::PlaylistDetail;
use crate::pages::playlists::Playlists;
use crate::pages::podcast_layout::PodLayout;
use crate::pages::podcasts::Podcasts;
use crate::pages::queue::Queue;
use crate::pages::routes::Route;
use crate::pages::saved::Saved;
use crate::pages::search::Search;
use crate::pages::search_new::SearchNew;
use crate::pages::settings::Settings;
use crate::pages::shared_episode::SharedEpisode;
use crate::pages::subscribed_people::SubscribedPeople;
use crate::pages::discover::Discover;
use crate::pages::user_stats::UserStats;
use crate::pages::youtube_layout::YouTubeLayout;

use yew_router::history::BrowserHistory;
use yew_router::history::History;

use pages::local_downloads::LocalDownloads;
use pages::login::{ChangeServer, LogOut, Login};

// Yew Imports
use crate::components::context::AppState;
use crate::components::i18n::use_translation;
use crate::components::i18n::TranslationProvider;
use requests::setting_reqs::call_get_server_default_language;
use wasm_bindgen_futures::spawn_local;
use web_sys;
use yew::prelude::*;
use yew_router::prelude::*;
use yewdux::prelude::*;

fn switch(route: Route) -> Html {
    match route {
        Route::ChangeServer => html! { <ChangeServer /> },
        Route::Downloads => html! { <Downloads /> },
        Route::Episode => html! { <Episode /> },
        Route::EpisodeLayout => html! { <EpisodeLayout /> },
        Route::Feed => html! { <Feed /> },
        Route::Inbox => html! { <Inbox /> },
        Route::Notes => html! { <Notes /> },
        Route::Ask => html! { <Ask /> },
        Route::Home => html! { <Home /> },
        Route::Login => html! { <Login /> },
        Route::LogOut => html! { <LogOut /> },
        Route::NotFound => html! { <NotFound /> },
        Route::OAuthCallback => html! { <OAuthCallback /> },
        Route::Person { key } => html! { <Person person_key={key.clone()} /> },
        Route::PlaylistDetail { id } => html! { <PlaylistDetail {id} /> },
        Route::Playlists => html! { <Playlists /> },
        Route::Podcasts => html! { <Podcasts /> },
        Route::PodHistory => html! { <PodHistory /> },
        Route::PodLayout => html! { <PodLayout /> },
        Route::Queue => html! { <Queue /> },
        Route::Saved => html! { <Saved /> },
        Route::Collections => html! { <Saved /> },
        Route::Search => html! { <Search on_search={Callback::from(move |_| {})} /> },
        Route::SearchNew => html! { <SearchNew /> },
        Route::Settings => html! { <Settings /> },
        Route::SharedEpisode { url_key } => html! { <SharedEpisode url_key={url_key.clone()} /> },
        Route::SubscribedPeople => html! { <SubscribedPeople /> },
        Route::Discover => html! { <Discover /> },
        Route::DiscoverHosts => html! { <Discover /> },
        Route::UserStats => html! { <UserStats /> },
        Route::YoutubeLayout => html! { <YouTubeLayout /> },
        Route::LocalDownloads => html! { <LocalDownloads /> },
    }
}

#[function_component(LanguageHandler)]
fn language_handler() -> Html {
    html! {
        <TranslationProvider>
            <LanguageManager />
        </TranslationProvider>
    }
}

#[function_component(LanguageManager)]
fn language_manager() -> Html {
    let (_i18n, set_language) = use_translation();

    // Only subscribe to the auth fields that actually affect language selection.
    // This prevents the entire app tree from re-rendering on episode save/download/etc.
    let auth_sel = use_selector(|state: &AppState| {
        (state.auth_details.clone(), state.user_details.clone())
    });

    {
        let set_language = set_language.clone();

        use_effect_with(auth_sel, move |auth_sel| {
            let set_language = set_language.clone();
            let (auth_details, user_details) = (**auth_sel).clone();

            spawn_local(async move {
                if let (Some(auth_details), Some(user_details)) = (auth_details, user_details) {
                    if let Some(api_key) = &auth_details.api_key {
                        match crate::requests::setting_reqs::call_get_user_language(
                            auth_details.server_name.clone(),
                            api_key.clone(),
                            user_details.UserID,
                        )
                        .await
                        {
                            Ok(user_lang) => {
                                set_language.emit(user_lang);
                            }
                            Err(_) => {
                                if let Ok(server_lang) = call_get_server_default_language(
                                    auth_details.server_name.clone(),
                                )
                                .await
                                {
                                    set_language.emit(server_lang);
                                } else {
                                    set_language.emit("en".to_string());
                                }
                            }
                        }
                    }
                } else if !crate::desktop::is_desktop() {
                    // Signed out in a browser, the page is served by the server itself. The
                    // desktop app has no server yet and keeps the language it last used.
                    let server_name = web_sys::window()
                        .and_then(|w| w.location().origin().ok())
                        .unwrap_or_default();
                    if !server_name.is_empty() {
                        match call_get_server_default_language(server_name).await {
                            Ok(server_lang) => {
                                set_language.emit(server_lang);
                            }
                            Err(_) => {
                                set_language.emit("en".to_string());
                            }
                        }
                    } else {
                        set_language.emit("en".to_string());
                    }
                }
            });
            || {}
        });
    }

    html! {
        <BrowserRouter>
            <NavigationHandler>
                <Switch<Route> render={switch} />
            </NavigationHandler>
            <RestoreOverlay />
            <crate::components::demo_banner::DemoBanner />
            <DesktopBridge />
            <crate::components::ask::AskWatcher />
            <crate::components::recap::RecapCard />
            <CollectionPickerModal />
            <LabelPickerModal />
            <crate::components::listening_notes::NoteEditorOverlay />
            <crate::components::clips::ClipOverlays />
            <crate::components::plugin_ui::PluginConfirm />
            <crate::components::app_badge::AppBadge />
        </BrowserRouter>
    }
}

#[function_component(Main)]
fn main_component() -> Html {
    html! {
        <LanguageHandler />
    }
}

fn main() {
    // A panic stops the whole app (buttons stop responding); keep a record of it.
    // Through Yew, which otherwise installs its own hook when it first renders.
    yew::set_custom_panic_hook(Box::new(|info| {
        let message = format!("panic: {info}");
        web_sys::console::error_1(&message.clone().into());
        desktop::log_now(&message);
    }));
    crate::components::theme::start();
    wasm_bindgen_futures::spawn_local(async {
        futures::join!(
            crate::components::context::AppState::load_tauri_credentials(),
            crate::components::i18n::preload(),
        );
        // The desktop app's mini player window: a remote for the player in the main window.
        if desktop::is_mini_window() {
            yew::Renderer::<desktop_player::MiniPlayerRoot>::new().render();
            return;
        }
        yew::Renderer::<Main>::new().render();
        // Follows the player for the whole visit and sends progress saved by an earlier one.
        crate::components::progress::start();
    });
}

/// Desktop app only: connect to the native side once the translations are available.
#[function_component(DesktopBridge)]
fn desktop_bridge() -> Html {
    let (i18n, _) = use_translation();
    let messages = desktop::DownloadMessages {
        complete: i18n.t("desktop.download_complete").to_string(),
        failed: i18n.t("desktop.download_failed").to_string(),
    };
    use_effect_with((), move |_| {
        if desktop::is_desktop() {
            spawn_local(desktop::init(messages));
        }
        || ()
    });
    let texts = desktop::NativeTexts {
        show: i18n.t("desktop.tray_show").to_string(),
        play: i18n.t("desktop.play").to_string(),
        pause: i18n.t("desktop.pause").to_string(),
        back: i18n.t("desktop.back_15").to_string(),
        forward: i18n.t("desktop.forward_15").to_string(),
        mini_player: i18n.t("desktop.mini_player").to_string(),
        quit: i18n.t("desktop.tray_quit").to_string(),
        still_running: i18n.t("desktop.still_running").to_string(),
        still_running_body: i18n.t("desktop.still_running_body").to_string(),
    };
    use_effect_with(texts, |texts| {
        if desktop::is_desktop() {
            desktop::set_native_texts(texts.clone());
        }
        || ()
    });
    html! {
        if desktop::is_desktop() {
            <>
                <desktop_player::PlayerBridge />
                <desktop_background::Background />
            </>
        }
    }
}
