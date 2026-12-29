//! Pages mounted in a real browser with the app's providers, the server's API answered by a
//! stand-in for `window.fetch`. Run with:
//! `wasm-pack test --headless --chrome -- --features server_build,browser_tests`

use gloo_timers::future::TimeoutFuture;
use crate::components::i18n::TranslationProvider;
use serde_json::{json, Value};
use wasm_bindgen::JsCast;
use wasm_bindgen_test::*;
use yew::prelude::*;
use yew_router::prelude::*;
use yewdux::prelude::*;

use crate::components::context::{AppState, NotificationState, UIState};
use crate::components::app_drawer::App_drawer;
use crate::components::ask::{AskSearchEntry, AskState, AskWatcher, EpisodeChapters, EpisodeSummary, PodcastAsk};
use crate::components::audio::AudioPlayerProps;
use crate::components::clips::ClipOverlays;
use crate::components::nav_pages::{NavState, TopbarShortcut};
use crate::components::listening_notes::{open_new, NoteEditorOverlay};
use crate::requests::notes_req::NoteTarget;
use crate::components::recap::{self, RecapCard, RecapSettings, RecapState};
use crate::components::setting_components::sponsorblock_settings::SponsorBlockSettings;
use crate::components::in_inbox::{InboxBulkButton, InboxButton, InboxState};
use crate::requests::inbox_req::EpisodeRef;
use crate::components::triage::{set_hidden, CompleteEpisodesModal, HiddenState};
use crate::components::setting_components::shared_links::SharedLinks;
use crate::components::setting_components::start_page_options::StartPageOptions;
use crate::components::setting_components::theme_options::ThemeOptions;
use crate::pages::ask::Ask;
use crate::pages::discover::Discover;
use crate::pages::downloads::Downloads;
use crate::pages::episode::Episode;
use crate::pages::feed::Feed;
use crate::pages::history::PodHistory;
use crate::pages::home::Home;
use crate::pages::login::Login;
use crate::pages::notes::Notes;
use crate::pages::not_found::NotFound;
use crate::pages::playlists::Playlists;
use crate::pages::podcasts::Podcasts;
use crate::pages::queue::Queue;
use crate::pages::saved::Saved;
use crate::pages::search_new::SearchNew;
use crate::pages::settings::Settings;
use crate::components::setting_components::keep_latest_settings::KeepLatestDownloads;
use crate::components::setting_components::navigation_settings::NavigationSettings;
use crate::components::setting_components::new_podcast_settings::NewPodcastSettings;
use crate::components::setting_components::plugins::{PluginAdminSection, PluginsSection};
use crate::pages::user_stats::UserStats;
use crate::requests::login_requests::{GetUserDetails, LoginServerRequest};

const SERVER: &str = "http://pinepods.test";

#[derive(Clone, PartialEq)]
enum Page {
    Ask,
    AskEntries,
    Discover,
    Downloads,
    Episode,
    Feed,
    History,
    Home,
    KeepLatest,
    Login,
    Navigation,
    NewPodcasts,
    NotFound,
    Notes,
    Playlists,
    PluginAdmin,
    Plugins,
    Podcasts,
    Queue,
    Recap,
    Saved,
    Search,
    Settings,
    SponsorBlock,
    SettingsCards,
    Stats,
    CompleteEpisodes,
}

#[derive(Properties, PartialEq)]
struct HarnessProps {
    page: Page,
}

#[function_component(Harness)]
fn harness(props: &HarnessProps) -> Html {
    let page = match props.page {
        Page::Ask => html! { <><AskWatcher /><Ask /><NoteEditorOverlay /><ClipOverlays /></> },
        Page::AskEntries => html! {
            <>
                <AskWatcher />
                <App_drawer />
                <AskSearchEntry query="who bakes?" />
                <EpisodeSummary episode_id={11} on_seek={Callback::noop()} />
                <EpisodeChapters episode_id={11} />
                <PodcastAsk podcast_id={3} />
            </>
        },
        Page::Discover => html! { <Discover /> },
        Page::Downloads => html! { <Downloads /> },
        Page::Episode => html! { <><AskWatcher /><Episode /></> },
        Page::Feed => html! { <Feed /> },
        Page::History => html! { <PodHistory /> },
        Page::Home => html! { <Home /> },
        Page::KeepLatest => html! { <KeepLatestDownloads podcast_id={Some(3)} /> },
        Page::Login => html! { <Login /> },
        Page::Navigation => html! { <><App_drawer /><TopbarShortcut /><NavigationSettings /></> },
        Page::Notes => html! { <><Notes /><NoteEditorOverlay /><ClipOverlays /></> },
        Page::NewPodcasts => html! { <NewPodcastSettings /> },
        Page::NotFound => html! { <NotFound /> },
        Page::Playlists => html! { <Playlists /> },
        Page::PluginAdmin => html! { <PluginAdminSection /> },
        Page::Plugins => html! { <PluginsSection /> },
        Page::Podcasts => html! { <Podcasts /> },
        Page::Queue => html! { <Queue /> },
        Page::Saved => html! { <Saved /> },
        Page::Search => html! { <SearchNew /> },
        Page::Settings => html! { <Settings /> },
        Page::SponsorBlock => html! { <SponsorBlockSettings /> },
        Page::Recap => html! { <><AskWatcher /><RecapCard /><RecapSettings /></> },
        Page::SettingsCards => html! {
            <>
                <StartPageOptions />
                <ThemeOptions refresh_trigger={0} />
                <SharedLinks />
            </>
        },
        Page::Stats => html! { <UserStats /> },
        Page::CompleteEpisodes => html! {
            <CompleteEpisodesModal podcast_id=9 on_close={Callback::noop()} on_done={Callback::noop()} />
        },
    };
    html! {
        <TranslationProvider>
            <BrowserRouter>{ page }</BrowserRouter>
        </TranslationProvider>
    }
}

#[path = "plugins.rs"]
mod plugins;

/// Answer `fetch` from `routes` (pathname to JSON); anything else is a 404. "PUT /path" answers
/// one method only, and `__status` in an answer is its status.
fn answer_api_with(routes: Value) {
    let script = format!(
        r#"window.__api = {routes};
           window.__apiCalls = [];
           window.__apiSent = [];
           window.fetch = async (input, init) => {{
             const url = new URL(typeof input === 'string' ? input : input.url, location.href);
             window.__apiCalls.push(url.href);
             const method = (init && init.method) || input.method || 'GET';
             const body = input.clone ? await input.clone().text() : (init && init.body);
             window.__apiSent.push({{ method, path: url.pathname, body: body || null }});
             const key = [method + ' ' + url.pathname, url.pathname].find(k => Object.prototype.hasOwnProperty.call(window.__api, k));
             const answer = key ? window.__api[key] : {{}};
             return new Response(JSON.stringify(answer),
               {{ status: answer?.__status ?? (key ? 200 : 404), headers: {{ 'Content-Type': 'application/json' }} }});
           }};"#
    );
    js_sys::eval(&script).expect("install fetch stand-in");
}

fn sign_in() {
    Dispatch::<AppState>::global().reduce_mut(|state| {
        state.auth_details = Some(LoginServerRequest {
            server_name: SERVER.to_string(),
            username: Some("listener".to_string()),
            password: None,
            api_key: Some("test-key".to_string()),
        });
        state.user_details = Some(GetUserDetails {
            UserID: 2,
            Fullname: Some("Test Listener".to_string()),
            Username: Some("listener".to_string()),
            Email: Some("listener@example.test".to_string()),
            Hashed_PW: None,
            Salt: None,
            UseGravatar: false,
        });
    });
}

fn sign_out() {
    Dispatch::<AppState>::global().reduce_mut(|state| {
        state.auth_details = None;
        state.user_details = None;
    });
}

/// Mount a page, let its effects and requests settle, and return the text it shows.
async fn render(page: Page) -> (web_sys::Element, yew::AppHandle<Harness>) {
    web_sys::window().unwrap().local_storage().unwrap().unwrap().clear().unwrap();
    crate::requests::cache::invalidate_prefix("");
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    document.body().unwrap().append_child(&root).unwrap();
    let app = yew::Renderer::<Harness>::with_root_and_props(root.clone(), HarnessProps { page }).render();
    TimeoutFuture::new(300).await;
    (root, app)
}

fn text(root: &web_sys::Element) -> String {
    root.clone().dyn_into::<web_sys::HtmlElement>().unwrap().inner_text()
}

fn close(root: web_sys::Element, app: yew::AppHandle<Harness>) {
    app.destroy();
    root.remove();
}

/// What the page shows once every string in `expected` is on it, or after five seconds.
/// Pages fill in as their requests answer, and a slow runner can take longer than `render`
/// waits, so a test reads the page when it is ready rather than at a fixed time.
async fn text_once_shown(root: &web_sys::Element, expected: &[&str]) -> String {
    for _ in 0..50 {
        let shown = text(root);
        if expected.iter().all(|e| shown.contains(e)) {
            return shown;
        }
        TimeoutFuture::new(100).await;
    }
    text(root)
}

/// Mount `page` signed in with an API that knows `routes`, check that it shows everything in
/// `expected`, and return what it shows.
async fn shows_when_signed_in(page: Page, routes: Value, expected: &[&str]) -> String {
    answer_api_with(routes);
    sign_in();
    let (root, app) = render(page).await;
    let shown = text_once_shown(&root, expected).await;
    close(root, app);
    sign_out();
    for e in expected {
        assert_shows(&shown, e);
    }
    shown
}

fn assert_shows(shown: &str, expected: &str) {
    assert!(shown.contains(expected), "expected {expected:?} on the page, got: {shown}");
}

// Each page, signed in with nothing to show yet.

#[wasm_bindgen_test]
async fn the_home_page_welcomes_a_new_listener() {
    shows_when_signed_in(Page::Home, json!({}), &["Welcome to Pinepods"]).await;
}

#[wasm_bindgen_test]
async fn the_feed_page_explains_how_to_add_podcasts() {
    shows_when_signed_in(Page::Feed, json!({}), &["No Recent Episodes Found"]).await;
}

#[wasm_bindgen_test]
async fn the_saved_page_offers_its_sort_options() {
    shows_when_signed_in(Page::Saved, json!({}), &["Newest First"]).await;
}

#[wasm_bindgen_test]
async fn the_history_page_has_an_empty_state() {
    shows_when_signed_in(Page::History, json!({}), &["No Episode History Found"]).await;
}

#[wasm_bindgen_test]
async fn the_downloads_page_has_an_empty_state() {
    shows_when_signed_in(Page::Downloads, json!({}), &["No Episode Downloads Found"]).await;
}

#[wasm_bindgen_test]
async fn the_queue_page_has_an_empty_state() {
    shows_when_signed_in(Page::Queue, json!({ "/api/data/get_queued_episodes": { "data": [] } }), &["No Queued Episodes Found"]).await;
}

#[wasm_bindgen_test]
async fn the_podcasts_page_has_an_empty_state() {
    shows_when_signed_in(Page::Podcasts, json!({}), &["No Podcasts Fo"]).await;
}

#[wasm_bindgen_test]
async fn the_search_page_renders() {
    shows_when_signed_in(Page::Search, json!({}), &["Search"]).await;
}

#[wasm_bindgen_test]
async fn the_playlists_page_offers_creating_one() {
    shows_when_signed_in(Page::Playlists, json!({}), &["New playlist"]).await;
}

#[wasm_bindgen_test]
async fn playlist_cards_spell_out_rules_totals_and_whats_next() {
    let playlist = json!({
        "playlist_id": 7, "user_id": 2, "name": "Quick Listens", "description": "Short ones",
        "is_system_playlist": true, "podcast_ids": null, "include_unplayed": true,
        "include_partially_played": true, "include_played": false, "min_duration": null,
        "max_duration": 900, "sort_order": "date_desc", "group_by_podcast": false,
        "max_episodes": null, "last_updated": "", "created": "", "episode_count": 5,
        "preview_episodes": [], "icon_name": "ph-lightning", "label_ids": [], "podcast_order": "alternate"
    });
    let episode = json!({
        "podcastid": 1, "podcastname": "Hard Fork", "episodetitle": "Inbox agents",
        "episodeduration": 780, "listenduration": 0, "episodeid": 11
    });
    answer_api_with(json!({
        "/api/data/get_playlists": { "playlists": [playlist] },
        "/api/data/get_playlist_episodes": {
            "episodes": [episode],
            "playlist_info": { "name": "Quick Listens", "max_duration": 15, "time_filter_hours": 48 },
            "total": 5,
            "stats": { "total_seconds": 9000, "remaining_seconds": 8640, "podcast_count": 3, "in_progress": 1 }
        }
    }));
    sign_in();
    let (root, app) = render(Page::Playlists).await;
    let expected = [
        "Quick Listens", "5 episodes", "2h 24m left", "3 podcasts", "1 started",
        "Unplayed + In progress", "Under 15 min", "Last 2 days", "Newest First", "Take turns",
        "Up next", "Inbox agents", "Hard Fork", "+4 more",
    ];
    let shown = text_once_shown(&root, &expected).await;
    close(root, app);
    sign_out();
    for expected in expected {
        assert_shows(&shown, expected);
    }
}

#[wasm_bindgen_test]
async fn the_discover_page_has_its_sections() {
    shows_when_signed_in(Page::Discover, json!({}), &["Discover", "For You", "Browse by category"]).await;
}

#[wasm_bindgen_test]
async fn discover_spotlights_trending_shows_and_their_fresh_episodes() {
    let feed = |id: i64, title: &str| json!({
        "id": id, "title": title, "url": format!("https://feeds.example/{id}.xml"),
        "description": "<p>Deep <b>reporting</b>, every week.</p>", "author": "Studio",
        "image": "", "artwork": "", "categories": { "1": "News" }
    });
    let mut feeds = vec![feed(1, "Morning Brief"), feed(2, "Tech Weekly")];
    feeds.extend((3..=8).map(|i| feed(i, &format!("Show {i}"))));
    answer_api_with(json!({
        "/api/data/proxy_trending": { "feeds": feeds },
        "/api/data/proxy_episodes": { "items": [{
            "id": 9, "title": "Inside the newsroom", "datePublished": 1_700_000_000,
            "enclosureUrl": "https://audio.example/9.mp3", "duration": 1500, "feedId": 2
        }] },
        "/api/data/recommendations": []
    }));
    sign_in();
    let (root, app) = render(Page::Discover).await;
    let expected = [
        "Morning Brief", "Deep reporting, every week.", "Play latest", "Follow",
        "Fresh episodes", "Inside the newsroom", "Tech Weekly", "25m",
        "Top charts", "Show 6",
    ];
    let shown = text_once_shown(&root, &expected).await;
    close(root, app);
    sign_out();
    for expected in expected {
        assert_shows(&shown, expected);
    }
}

fn button(label: &str) -> web_sys::HtmlElement {
    let all = web_sys::window().unwrap().document().unwrap().query_selector_all("button").unwrap();
    (0..all.length())
        .filter_map(|i| all.item(i)?.dyn_into::<web_sys::HtmlElement>().ok())
        .find(|b| b.inner_text().trim() == label)
        .unwrap_or_else(|| panic!("no button {label:?}"))
}

#[wasm_bindgen_test]
async fn an_episode_can_be_added_from_a_link() {
    answer_api_with(json!({
        "/api/data/find_linked_episode": { "kind": "episode", "problem": null, "episodes": [{
            "title": "One <img src=x onerror=alert(1)>", "podcast_title": "The Show", "description": "About <b>one</b>",
            "audio_url": "https://audio.example/1.mp3", "duration": 1500, "pub_date": "2026-03-01T00:00:00+00:00", "is_video": false
        }] },
        "/api/data/add_single_episode": { "episode_id": 7, "podcast_id": 3 },
        "/api/data/save_episode": { "detail": "Episode saved" },
        "/api/data/inbox/contains": { "episodes": [] },
        "/api/data/inbox/add": { "changed": 1 }
    }));
    sign_in();
    let (root, app) = render(Page::Discover).await;
    let body: web_sys::Element = web_sys::window().unwrap().document().unwrap().body().unwrap().into();

    button("Add from a link").click();
    TimeoutFuture::new(50).await;
    let input = body.query_selector("#link-episode-url").unwrap().unwrap().dyn_into::<web_sys::HtmlInputElement>().unwrap();
    input.set_value("https://show.example/one");
    let options = web_sys::InputEventInit::new();
    options.set_bubbles(true);
    input.dispatch_event(&web_sys::InputEvent::new_with_event_init_dict("input", &options).unwrap()).unwrap();
    TimeoutFuture::new(50).await;
    button("Find").click();
    let expected = ["One <img src=x onerror=alert(1)>", "The Show", "About <b>one</b>", "2026-03-01", "Single episodes"];
    let shown = text_once_shown(&body, &expected).await;
    for expected in expected {
        assert_shows(&shown, expected);
    }
    button("Save").click();
    let shown = text_once_shown(&body, &["Saved"]).await;
    assert_shows(&shown, "Saved");
    button("Inbox").click();
    let shown = text_once_shown(&body, &["Added to Inbox"]).await;
    assert_shows(&shown, "Added to Inbox");
    let calls = js_sys::eval("window.__apiCalls.join(' ')").unwrap().as_string().unwrap();
    assert!(calls.contains("/api/data/add_single_episode") && calls.contains("/api/data/save_episode"), "{calls}");
    assert!(calls.contains("/api/data/inbox/add"), "{calls}");

    close(root, app);
    sign_out();
    Dispatch::<InboxState>::global().set(InboxState::default());
}

#[function_component(InboxHarness)]
fn inbox_harness() -> Html {
    let episode = crate::requests::episode::Episode { episodeid: 7, ..Default::default() };
    let selection = [7, 8].map(|episode_id| EpisodeRef { episode_id, is_youtube: false }).to_vec();
    html! {
        <TranslationProvider>
            <InboxButton {episode} class="one" active_class="is-active" status={[false; 4]} />
            <div class="several"><InboxBulkButton episodes={selection} on_done={Callback::noop()} /></div>
        </TranslationProvider>
    }
}

async fn inbox_buttons(routes: Value) -> (web_sys::Element, yew::AppHandle<InboxHarness>) {
    Dispatch::<InboxState>::global().set(InboxState::default());
    answer_api_with(routes);
    sign_in();
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    document.body().unwrap().append_child(&root).unwrap();
    let app = yew::Renderer::<InboxHarness>::with_root(root.clone()).render();
    TimeoutFuture::new(300).await;
    (root, app)
}

#[wasm_bindgen_test]
async fn an_episode_can_be_put_in_the_inbox_and_taken_out() {
    let (root, app) = inbox_buttons(json!({
        "/api/data/inbox/contains": { "episodes": [{ "episode_id": 8, "is_youtube": false }] },
        "/api/data/inbox/add": { "changed": 1 },
        "/api/data/inbox/dismiss": { "changed": 1 },
        "/api/data/inbox/count": { "count": 2 },
    }))
    .await;
    let label = |selector: &str| text(&root.query_selector(selector).unwrap().expect(selector)).trim().to_string();
    assert_eq!(label(".one"), "Add to Inbox");
    assert_eq!(label(".several"), "Add to Inbox", "only one of the two is there");

    root.query_selector(".one").unwrap().unwrap().unchecked_into::<web_sys::HtmlElement>().click();
    TimeoutFuture::new(300).await;
    let sent = js_sys::eval("window.__apiSent.find(c => c.path === '/api/data/inbox/add').body").unwrap().as_string().unwrap();
    assert_eq!(serde_json::from_str::<Value>(&sent).unwrap(), json!({ "episodes": [{ "episode_id": 7, "is_youtube": false }] }));
    assert_eq!(label(".one"), "Remove from Inbox");
    assert_eq!(label(".several"), "Remove from Inbox", "now both are");

    root.query_selector(".one").unwrap().unwrap().unchecked_into::<web_sys::HtmlElement>().click();
    TimeoutFuture::new(300).await;
    assert_eq!(api_calls("/api/data/inbox/dismiss"), 1);
    assert_eq!(label(".one"), "Add to Inbox");
    app.destroy();
    root.remove();
    sign_out();
}

#[wasm_bindgen_test]
async fn an_older_server_offers_no_adding_to_the_inbox() {
    let (root, app) = inbox_buttons(json!({})).await;
    let shown = text(&root);
    app.destroy();
    root.remove();
    sign_out();
    assert_eq!(shown.trim(), "");
}

#[wasm_bindgen_test]
async fn the_settings_page_tells_you_when_the_server_cannot_be_reached() {
    shows_when_signed_in(Page::Settings, json!({}), &["Is the server reachable?"]).await;
}

#[wasm_bindgen_test]
async fn the_stats_page_has_its_heading() {
    shows_when_signed_in(Page::Stats, json!({}), &["User Statistics"]).await;
}

#[wasm_bindgen_test]
async fn the_not_found_page_links_home() {
    shows_when_signed_in(Page::NotFound, json!({}), &["404", "Head back home"]).await;
}

// SponsorBlock settings.

const SPONSORBLOCK: &str = "/api/data/sponsorblock_settings";
const SPONSORBLOCK_TITLE: &str = "Skip segments in YouTube videos (SponsorBlock)";

fn switches(root: &web_sys::Element) -> Vec<web_sys::HtmlInputElement> {
    let found = root.query_selector_all("input[type=checkbox]").unwrap();
    (0..found.length()).map(|i| found.item(i).unwrap().dyn_into().unwrap()).collect()
}

#[wasm_bindgen_test]
async fn sponsorblock_categories_show_once_it_is_on() {
    let on = json!({ "available": true, "enabled": true, "categories": ["sponsor", "intro"] });
    let off = json!({ "available": true, "enabled": false, "categories": ["sponsor", "intro"] });
    answer_api_with(json!({ SPONSORBLOCK: off, "/api/data/update_sponsorblock_settings": on }));
    sign_in();
    let (root, app) = render(Page::SponsorBlock).await;
    let shown = text_once_shown(&root, &[SPONSORBLOCK_TITLE]).await;
    assert_shows(&shown, SPONSORBLOCK_TITLE);
    assert!(!shown.contains("Self-promotion"), "{shown}");

    switches(&root)[0].click();
    let shown = text_once_shown(&root, &["Self-promotion"]).await;
    assert_shows(&shown, "Self-promotion");
    let checked: Vec<bool> = switches(&root).iter().map(|s| s.checked()).collect();
    assert_eq!(checked, vec![true, true, false, false, true, false, false, false, false, false]);
    close(root, app);
    sign_out();
}

#[wasm_bindgen_test]
async fn sponsorblock_says_when_the_admin_turned_it_off() {
    answer_api_with(json!({ SPONSORBLOCK: { "available": false, "enabled": true, "categories": ["sponsor"] } }));
    sign_in();
    let (root, app) = render(Page::SponsorBlock).await;
    let shown = text_once_shown(&root, &["turned off on this server"]).await;
    let states: Vec<(bool, bool)> = switches(&root).iter().map(|s| (s.checked(), s.disabled())).collect();
    close(root, app);
    sign_out();
    assert_shows(&shown, "turned off on this server");
    assert_eq!(states, vec![(false, true)]);
}

#[wasm_bindgen_test]
async fn an_older_server_shows_no_sponsorblock_setting() {
    answer_api_with(json!({}));
    sign_in();
    let (root, app) = render(Page::SponsorBlock).await;
    let shown = text(&root);
    close(root, app);
    sign_out();
    assert_eq!(shown.trim(), "");
}

// Plugins.

fn plugins_are(on: bool) {
    let details = serde_json::from_value(json!({ "plugins_enabled": on })).unwrap();
    Dispatch::<AppState>::global().reduce_mut(|state| state.server_details = Some(details));
}

fn api_calls(part: &str) -> usize {
    js_sys::eval(&format!("window.__apiCalls.filter(u => u.includes('{part}')).length")).unwrap().as_f64().unwrap() as usize
}

#[wasm_bindgen_test]
async fn settings_say_nothing_of_plugins_while_they_are_off() {
    let api = || json!({ "/api/data/user_admin_check/2": { "is_admin": false }, "/api/data/plugins": { "plugins": [], "limit": 20 } });
    answer_api_with(api());
    sign_in();
    plugins_are(false);
    let (root, app) = render(Page::Settings).await;
    let shown = text_once_shown(&root, &["Account"]).await;
    let calls = api_calls("plugins");
    close(root, app);
    assert_shows(&shown, "Account");
    assert!(!shown.contains("Plugin"), "{shown}");
    assert_eq!(calls, 0);

    answer_api_with(api());
    plugins_are(true);
    let (root, app) = render(Page::Settings).await;
    let shown = text_once_shown(&root, &["Plugins"]).await;
    let calls = api_calls("plugins");
    close(root, app);
    sign_out();
    Dispatch::<AppState>::global().reduce_mut(|state| state.server_details = None);
    assert_shows(&shown, "Plugins");
    assert!(!shown.contains("Plugin access"), "{shown}");
    assert_eq!(calls, 0, "nothing is asked before the page is opened");
}

#[wasm_bindgen_test]
async fn a_new_plugins_token_is_shown_once() {
    let plugin = json!({ "id": 4, "name": "Kitchen bridge", "scopes": ["queue"], "created": "2026-03-01T10:00:00.5Z",
        "last_seen": null, "user_id": 2, "username": "listener" });
    let token = "ppl_0123";
    answer_api_with(json!({ "/api/data/plugins": { "plugins": [plugin], "limit": 20, "plugin": plugin, "token": token } }));
    sign_in();
    let (root, app) = render(Page::Plugins).await;
    let body: web_sys::Element = web_sys::window().unwrap().document().unwrap().body().unwrap().into();
    let shown = text_once_shown(&body, &["Kitchen bridge", "See what's next", "Never used"]).await;
    assert_shows(&shown, "Never used");
    assert!(!shown.contains(token));

    button("Create plugin").click();
    TimeoutFuture::new(100).await;
    let send = body.query_selector(".pm-btn--primary").unwrap().unwrap().unchecked_into::<web_sys::HtmlElement>();
    assert!(send.has_attribute("disabled"), "it needs a name and a scope");
    let input = body.query_selector("#plugin-create .pm-input").unwrap().unwrap().unchecked_into::<web_sys::HtmlInputElement>();
    input.set_value("Kitchen bridge");
    let options = web_sys::InputEventInit::new();
    options.set_bubbles(true);
    input.dispatch_event(&web_sys::InputEvent::new_with_event_init_dict("input", &options).unwrap()).unwrap();
    let boxes = switches(&body.query_selector("#plugin-create").unwrap().unwrap());
    assert_eq!(boxes.len(), 5);
    boxes[3].click();
    TimeoutFuture::new(100).await;
    assert!(!send.has_attribute("disabled"));
    send.click();
    let shown = text_once_shown(&body, &[token]).await;
    assert_shows(&shown, token);
    assert_shows(&shown, "It won't be shown again");
    button("Done").click();
    TimeoutFuture::new(100).await;
    let after = text(&body);
    close(root, app);
    sign_out();
    assert!(!after.contains(token), "{after}");
}

#[wasm_bindgen_test]
async fn admins_see_whose_plugins_there_are() {
    answer_api_with(json!({ "/api/data/plugins/admin": { "enabled": true, "plugins": [
        { "id": 4, "name": "Kitchen bridge", "scopes": ["devices", "queue"], "created": "2026-03-01T10:00:00Z",
          "last_seen": "2026-03-02T10:00:00Z", "user_id": 3, "username": "someone-else" }
    ] } }));
    sign_in();
    let (root, app) = render(Page::PluginAdmin).await;
    let expected = ["Allow plugins", "Kitchen bridge", "someone-else", "Add devices · See what's next", "Last used"];
    let shown = text_once_shown(&root, &expected).await;
    let on = switches(&root)[0].checked();
    close(root, app);
    sign_out();
    for e in expected {
        assert_shows(&shown, e);
    }
    assert!(on);
}

// Data from the server reaches the screen.

#[wasm_bindgen_test]
async fn queued_episodes_are_listed() {
    shows_when_signed_in(
        Page::Queue,
        json!({ "/api/data/get_queued_episodes": { "data": [{
            "episodeid": 11,
            "podcastid": 3,
            "podcastname": "Queued Show",
            "episodetitle": "An Episode In The Queue",
            "episodeurl": "https://example.test/ep.mp3",
            "episodepubdate": "2026-01-02T03:04:05",
            "episodeduration": 1800,
        }] } }),
        &["An Episode In The Queue"],
    )
    .await;
}

#[wasm_bindgen_test]
async fn the_queue_is_reordered_as_the_server_says() {
    use wasm_bindgen::JsCast;
    let episode = |id: i32, title: &str| {
        json!({ "episodeid": id, "podcastid": 3, "podcastname": "Show", "episodetitle": title,
                "episodepubdate": "2026-01-02T03:04:05", "episodeduration": 3600, "listenduration": 600 })
    };
    let (one, two) = (episode(11, "First In Line"), episode(12, "Second In Line"));
    answer_api_with(json!({
        "/api/data/get_queued_episodes": { "data": [one, two] },
        "/api/data/sort_queue": { "data": [two, one] },
        "/api/data/reorder_queue": { "message": "ok" },
    }));
    sign_in();
    let (root, app) = render(Page::Queue).await;
    let click = |selector: &str| {
        let el = root.query_selector(selector).unwrap().unwrap_or_else(|| panic!("no {selector}"));
        el.unchecked_into::<web_sys::HtmlElement>().click();
        TimeoutFuture::new(100)
    };
    assert_eq!(root.query_selector(".queue-page-head .queue-sub").unwrap().unwrap().text_content().unwrap(),
        "2 episodes \u{00B7} 1h 40m left");

    click(".queue-page-head button").await;
    let select: web_sys::HtmlSelectElement =
        root.query_selector(".queue-manage-sort select").unwrap().unwrap().unchecked_into();
    select.set_value("smart_shuffle");
    let init = web_sys::EventInit::new();
    init.set_bubbles(true);
    select.dispatch_event(&web_sys::Event::new_with_event_init_dict("change", &init).unwrap()).unwrap();
    TimeoutFuture::new(200).await;
    let shown = root.query_selector(".queue-manage-preview").unwrap().unwrap().text_content().unwrap();
    assert!(shown.find("Second In Line").unwrap() < shown.find("First In Line").unwrap(), "{shown}");

    click(".queue-manage-btn-primary").await;
    click(".queue-manage-confirm .queue-manage-btn-danger").await;
    TimeoutFuture::new(200).await;
    assert!(root.query_selector(".queue-manage-modal").unwrap().is_none(), "closes when saved");
    let page = root.text_content().unwrap();
    assert!(page.find("Second In Line").unwrap() < page.find("First In Line").unwrap(), "{page}");
    app.destroy();
    root.remove();
    sign_out();
}

#[wasm_bindgen_test]
async fn the_stats_page_shows_the_servers_numbers() {
    shows_when_signed_in(
        Page::Stats,
        json!({ "/api/data/get_stats": {
            "UserCreated": "2026-01-02T03:04:05",
            "PodcastsPlayed": 321,
            "TimeListened": 654,
            "PodcastsAdded": 987,
            "EpisodesSaved": 12,
            "EpisodesDownloaded": 34,
            "GpodderUrl": "",
            "Pod_Sync_Type": "None",
        } }),
        &["321", "987"],
    )
    .await;
}

#[wasm_bindgen_test]
async fn a_hidden_episode_leaves_the_feed_and_undo_brings_it_back() {
    let episode = |id: i32, title: &str| json!({
        "episodeid": id, "podcastid": 3, "podcastname": "Daily Show", "episodetitle": title,
        "episodeurl": "https://example.test/ep.mp3", "episodepubdate": "2026-12-20T03:04:05",
        "episodeduration": 1800,
    });
    answer_api_with(json!({
        "/api/data/return_episodes/2": { "episodes": [episode(71, "Keep This One"), episode(72, "Not For Me")], "total": 2 },
        "/api/data/episodes/hide": { "changed": 1 },
        "/api/data/episodes/unhide": { "changed": 1 },
    }));
    sign_in();
    let (root, app) = render(Page::Feed).await;
    let shown = text_once_shown(&root, &["Keep This One", "Not For Me"]).await;
    assert_shows(&shown, "Not For Me");

    let hide = vec![crate::requests::inbox_req::EpisodeRef { episode_id: 72, is_youtube: false }];
    set_hidden(hide.clone(), true, "Hidden".to_string());
    TimeoutFuture::new(300).await;
    let shown = text(&root);
    assert_shows(&shown, "Keep This One");
    assert!(!shown.contains("Not For Me"), "still in the feed: {shown}");

    set_hidden(hide, false, String::new());
    let shown = text_once_shown(&root, &["Not For Me"]).await;
    close(root, app);
    sign_out();
    Dispatch::<HiddenState>::global().set(HiddenState::default());
    assert_shows(&shown, "Not For Me");
}

#[wasm_bindgen_test]
async fn completing_a_podcast_says_how_many_downloads_go_with_it() {
    for (deleted, warns) in [(3, true), (0, false)] {
        answer_api_with(json!({ "/api/data/podcast/9/complete": { "changed": 412, "downloads_deleted": deleted } }));
        sign_in();
        let (root, app) = render(Page::CompleteEpisodes).await;
        let body: web_sys::Element = web_sys::window().unwrap().document().unwrap().body().unwrap().into();
        let shown = text_once_shown(&body, &["412 episodes"]).await;
        close(root, app);
        sign_out();
        assert_eq!(shown.contains("deletes server downloads about an hour later: 3"), warns, "{shown}");
        assert_eq!(shown.contains("deletes server downloads"), warns, "{shown}");
    }
}

/// An older server doesn't mention downloads.
#[wasm_bindgen_test]
async fn completing_a_podcast_says_how_many_episodes_first() {
    answer_api_with(json!({ "/api/data/podcast/9/complete": { "changed": 412 } }));
    sign_in();
    let (root, app) = render(Page::CompleteEpisodes).await;
    let document = web_sys::window().unwrap().document().unwrap();
    let body: web_sys::Element = document.body().unwrap().into();
    let shown = text_once_shown(&body, &["412 episodes"]).await;
    let confirm = document.get_element_by_id("complete_episodes_confirm").expect("the confirm button");
    let enabled = !confirm.has_attribute("disabled");
    close(root, app);
    sign_out();
    assert_shows(&shown, "412 episodes will be marked as completed");
    assert!(!shown.contains("deletes server downloads"), "{shown}");
    assert!(enabled, "can confirm once counted");
}

fn podcast_with_counts() -> Value {
    json!({ "pods": [{
        "podcastid": 5,
        "podcastname": "Counted Show",
        "artworkurl": null,
        "description": "A show",
        "episodecount": 742,
        "websiteurl": "",
        "feedurl": "https://example.test/feed.xml",
        "author": "Someone",
        "categories": null,
        "explicit": false,
        "podcastindexid": 0,
        "unplayed_count": 19,
    }] })
}

#[wasm_bindgen_test]
async fn the_podcasts_page_counts_every_episode_by_default() {
    let shown = shows_when_signed_in(
        Page::Podcasts,
        json!({ "/api/data/return_pods/2": podcast_with_counts() }),
        &["742"],
    )
    .await;
    assert!(!shown.contains("19"), "unplayed count shown without the setting: {shown}");
}

#[wasm_bindgen_test]
async fn the_podcasts_page_counts_unplayed_episodes_when_chosen() {
    let shown = shows_when_signed_in(
        Page::Podcasts,
        json!({
            "/api/data/return_pods/2": podcast_with_counts(),
            "/api/data/get_podcast_count_display/2": { "user_id": 2, "display": "unplayed" },
        }),
        &["19"],
    )
    .await;
    assert!(!shown.contains("742"), "total shown instead of unplayed: {shown}");
}

/// Click the first button under `selector` whose text contains `label` ("" for any).
async fn click(root: &web_sys::Element, selector: &str, label: &str) {
    let found = root.query_selector_all(selector).unwrap();
    let button = (0..found.length())
        .filter_map(|i| found.item(i)?.dyn_into::<web_sys::HtmlElement>().ok())
        .find(|b| b.inner_text().contains(label))
        .unwrap_or_else(|| panic!("no {selector} saying {label:?}"));
    button.click();
    TimeoutFuture::new(50).await;
}

#[wasm_bindgen_test]
async fn podcasts_can_be_ticked_and_unsubscribed_together() {
    let mut pods = podcast_with_counts();
    let mut other = pods["pods"][0].clone();
    other["podcastid"] = json!(6);
    other["podcastname"] = json!("Kept Show");
    pods["pods"].as_array_mut().unwrap().push(other);
    answer_api_with(json!({
        "/api/data/return_pods/2": pods,
        "/api/data/podcasts/bulk_remove": { "podcast_ids": [5] },
    }));
    sign_in();
    let (root, app) = render(Page::Podcasts).await;
    text_once_shown(&root, &["Counted Show", "Kept Show"]).await;

    click(&root, ".sp-chip", "Select").await;
    assert_shows(&text(&root), "0 selected");
    click(&root, ".podcast-bulk-bar button", "Select all").await;
    assert_shows(&text(&root), "2 selected");
    click(&root, ".podcast-bulk-bar button", "Select none").await;
    click(&root, ".podcast-tick-btn[aria-label='Counted Show']", "").await;
    assert_shows(&text(&root), "1 selected");

    click(&root, ".podcast-bulk-bar button", "Unsubscribe").await;
    let body: web_sys::Element = web_sys::window().unwrap().document().unwrap().body().unwrap().into();
    assert_shows(&text(&body), "Unsubscribe from the selected podcasts (1)?");
    click(&body, "[role=dialog] button, [role=alertdialog] button", "Unsubscribe").await;
    TimeoutFuture::new(300).await;
    let shown = text(&root);
    close(root, app);
    sign_out();
    assert_shows(&shown, "Kept Show");
    assert!(!shown.contains("Counted Show"), "still listed: {shown}");
}

// Signing in.

async fn set_input(input: &web_sys::HtmlInputElement, value: &str) {
    input.set_value(value);
    let event = web_sys::InputEvent::new("input").unwrap();
    input.dispatch_event(&event).unwrap();
    TimeoutFuture::new(20).await;
}

#[wasm_bindgen_test]
async fn the_login_page_asks_for_credentials() {
    answer_api_with(json!({}));
    sign_out();
    let (root, app) = render(Page::Login).await;
    assert_shows(&text(&root), "A Forest of Podcasts");
    assert!(root.query_selector("input[type=password]").unwrap().is_some(), "a password field");
    assert!(root.query_selector("input[type=text]").unwrap().is_some(), "a username field");
    close(root, app);
}

#[wasm_bindgen_test]
async fn a_rejected_login_stays_on_the_page_and_says_so() {
    answer_api_with(json!({ "/api/pinepods_check": { "status_code": 200, "pinepods_instance": true } }));
    sign_out();
    let (root, app) = render(Page::Login).await;
    let username: web_sys::HtmlInputElement =
        root.query_selector("input[type=text]").unwrap().unwrap().dyn_into().unwrap();
    let password: web_sys::HtmlInputElement =
        root.query_selector("input[type=password]").unwrap().unwrap().dyn_into().unwrap();
    set_input(&username, "listener").await;
    set_input(&password, "wrong-password").await;

    let buttons = root.query_selector_all("button").unwrap();
    let login = (0..buttons.length())
        .filter_map(|i| buttons.item(i))
        .filter_map(|b| b.dyn_into::<web_sys::HtmlElement>().ok())
        .find(|b| b.inner_text().trim() == "Login")
        .expect("a Login button");
    login.click();
    TimeoutFuture::new(300).await;

    let calls = js_sys::eval("window.__apiCalls.join(' ')").unwrap().as_string().unwrap();
    assert!(calls.contains("/api/pinepods_check"), "the server was checked: {calls}");
    let origin = web_sys::window().unwrap().location().origin().unwrap();
    assert!(
        calls.contains(&format!("{origin}/api/data/get_key")),
        "whatever follows the address in the page's URL stays out of the server address: {calls}"
    );
    assert!(Dispatch::<AppState>::global().get().auth_details.is_none(), "still signed out");
    assert!(root.query_selector("input[type=password]").unwrap().is_some(), "still on the login page");
    close(root, app);
}

#[wasm_bindgen_test]
async fn forgot_password_opens_in_the_card_and_back_returns_to_sign_in() {
    answer_api_with(json!({}));
    sign_out();
    let (root, app) = render(Page::Login).await;
    let forgot: web_sys::HtmlElement =
        root.query_selector(".lp-row .lp-link").unwrap().unwrap().dyn_into().unwrap();
    forgot.click();
    TimeoutFuture::new(50).await;
    assert!(root.query_selector("input[type=email]").unwrap().is_some(), "an email field");
    assert!(root.query_selector("input[type=password]").unwrap().is_none(), "the sign-in form is replaced");

    let back: web_sys::HtmlElement =
        root.query_selector(".lp-back").unwrap().unwrap().dyn_into().unwrap();
    back.click();
    TimeoutFuture::new(50).await;
    assert!(root.query_selector("input[type=password]").unwrap().is_some(), "back on sign-in");
    close(root, app);
}

// Helpers that need a DOM.

#[wasm_bindgen_test]
fn opml_files_list_their_podcasts() {
    use crate::components::gen_funcs::parse_opml;
    let podcasts = parse_opml(
        r#"<?xml version="1.0"?><opml version="2.0"><body>
           <outline title="With Title" xmlUrl="https://a.test/feed"/>
           <outline text="Only Text" xmlUrl="https://b.test/feed"/>
           </body></opml>"#,
    );
    assert_eq!(
        podcasts,
        [
            ("With Title".to_string(), "https://a.test/feed".to_string()),
            ("Only Text".to_string(), "https://b.test/feed".to_string()),
        ]
    );
}

#[function_component(ImportHarness)]
fn import_harness() -> Html {
    use crate::components::setting_components::import_options::ImportOptions;
    html! { <TranslationProvider><ImportOptions /></TranslationProvider> }
}

/// Clicking a label makes the browser click its checkbox too, and the app re-renders between
/// the two. A scripted `click()` leaves no room for that render, so send them one at a time.
async fn click_label(label: &web_sys::Element) {
    // A plain `Event` reaches click handlers without activating the label.
    let init = web_sys::EventInit::new();
    init.set_bubbles(true);
    let event = web_sys::Event::new_with_event_init_dict("click", &init).unwrap();
    label.dispatch_event(&event).unwrap();
    TimeoutFuture::new(50).await;
    label
        .query_selector("input")
        .unwrap()
        .unwrap()
        .dyn_into::<web_sys::HtmlInputElement>()
        .unwrap()
        .click();
    TimeoutFuture::new(50).await;
}

#[wasm_bindgen_test]
async fn podcasts_in_an_opml_file_can_be_deselected_and_reselected() {
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    document.body().unwrap().append_child(&root).unwrap();
    Dispatch::<crate::desktop::DesktopState>::global().reduce_mut(|s| {
        s.opml = Some(
            r#"<?xml version="1.0"?><opml version="2.0"><body>
               <outline title="First" xmlUrl="https://a.test/feed"/>
               <outline title="Second" xmlUrl="https://b.test/feed"/>
               </body></opml>"#
                .to_string(),
        )
    });
    let app = yew::Renderer::<ImportHarness>::with_root(root.clone()).render();
    TimeoutFuture::new(300).await;

    let selected = || {
        let boxes = root.query_selector_all(".import-list input").unwrap();
        (0..boxes.length())
            .map(|i| boxes.get(i).unwrap().unchecked_into::<web_sys::HtmlInputElement>().checked())
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(), [true, true]);

    let first = root.query_selector(".import-list label").unwrap().unwrap();
    click_label(&first).await;
    assert_eq!(selected(), [false, true]);
    click_label(&first).await;
    assert_eq!(selected(), [true, true]);

    app.destroy();
    root.remove();
}

/// The mini player window mounts its own root (no app shell around it), so it must bring its
/// own translations.
#[wasm_bindgen_test]
async fn mini_player_window_renders_on_its_own() {
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    document.body().unwrap().append_child(&root).unwrap();
    let app = yew::Renderer::<crate::desktop_player::MiniPlayerRoot>::with_root(root.clone()).render();
    TimeoutFuture::new(100).await;
    assert_shows(&text(&root), "Nothing playing");
    app.destroy();
    root.remove();
}

/// The server's script policy blocks eval and inline handlers, so timecodes can use neither.
#[wasm_bindgen_test]
async fn a_timecode_in_a_description_can_be_clicked_without_eval() {
    use crate::components::context::NotificationState;
    use crate::components::safehtml::SafeHtml;

    #[function_component(Description)]
    fn description() -> Html {
        html! { <TranslationProvider><SafeHtml html={"Intro (1:02:03) then 12:34 end".to_string()} episode_id={Some(77)} /></TranslationProvider> }
    }

    sign_in();
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    document.body().unwrap().append_child(&root).unwrap();
    let app = yew::Renderer::<Description>::with_root(root.clone()).render();
    gloo_timers::future::TimeoutFuture::new(200).await;

    let spans = root.query_selector_all("[data-timecode]").unwrap();
    assert_eq!(spans.length(), 2, "{}", root.inner_html());
    let span: web_sys::HtmlElement = spans.get(1).unwrap().unchecked_into();
    assert_eq!(span.get_attribute("data-timecode").as_deref(), Some("754"));
    assert!(span.get_attribute("onclick").is_none());

    // Nothing to play without the episode's address: the click asks to start it.
    Dispatch::<NotificationState>::global().reduce_mut(|n| n.info_message = None);
    span.click();
    assert!(Dispatch::<NotificationState>::global().get().info_message.is_some());
    app.destroy();
    root.remove();
    sign_out();
}

/// Stand in for the system's light/dark setting; `__systemDark(bool)` flips it.
fn fake_system_mode() {
    js_sys::eval(
        r#"const real = window.matchMedia.bind(window);
           const query = Object.assign(new EventTarget(), { matches: false });
           window.matchMedia = (q) => (q.includes('prefers-color-scheme') ? query : real(q));
           window.__systemDark = (dark) => { query.matches = dark; query.dispatchEvent(new Event('change')); };"#,
    )
    .unwrap();
}

fn drawn(var: &str) -> String {
    let root = web_sys::window().unwrap().document().unwrap().document_element().unwrap();
    root.unchecked_into::<web_sys::HtmlElement>().style().get_property_value(var).unwrap()
}

#[wasm_bindgen_test]
async fn matching_the_system_switches_live_without_changing_the_choice() {
    use crate::components::setting_components::theme_options::ThemeOptions;
    use crate::components::theme;

    #[function_component(Options)]
    fn options() -> Html {
        html! { <TranslationProvider><ThemeOptions /></TranslationProvider> }
    }

    fake_system_mode();
    answer_api_with(json!({
        "/api/data/get_theme/2": { "theme": "Dracula", "match_system": false, "light_theme": null, "dark_theme": null },
        "/api/data/user/custom_themes/2": { "themes": [] },
        "/api/data/user/theme_settings": {},
    }));
    sign_in();
    let storage = web_sys::window().unwrap().local_storage().unwrap().unwrap();
    storage.clear().unwrap();
    theme::sync(SERVER.to_string(), "test-key".to_string(), 2).await;
    theme::start();
    assert_eq!(drawn("--background-color"), "#282A36", "Dracula, whatever the system says");

    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    document.body().unwrap().append_child(&root).unwrap();
    let app = yew::Renderer::<Options>::with_root(root.clone()).render();
    TimeoutFuture::new(200).await;
    assert!(!text(&root).contains("Light theme"));
    let toggle = root.query_selector("input[type=checkbox]").unwrap().unwrap();
    toggle.unchecked_into::<web_sys::HtmlElement>().click();
    TimeoutFuture::new(100).await;
    assert_shows(&text(&root), "Light theme");
    assert_shows(&text(&root), "Dark theme");
    // Three of each are shown; each picker has only its own kind.
    let light = crate::components::theme_palettes::THEMES.iter().filter(|t| !t.dark).count();
    let dark = crate::components::theme_palettes::THEMES.len() - light;
    assert_shows(&text(&root), &format!("Show {} more", light - 3));
    assert_shows(&text(&root), &format!("Show {} more", dark - 3));

    // The system is light: the default light theme, then Dracula once it turns dark.
    assert_eq!(drawn("--background-color"), "#eceff4");
    js_sys::eval("window.__apiCalls = []; window.__systemDark(true)").unwrap();
    assert_eq!(drawn("--background-color"), "#282A36");
    js_sys::eval("window.__systemDark(false)").unwrap();
    assert_eq!(drawn("--background-color"), "#eceff4");
    assert_eq!(js_sys::eval("window.__apiCalls.length").unwrap().as_f64(), Some(0.0), "a switch isn't a choice");
    assert_eq!(storage.get_item("selected_theme").unwrap().as_deref(), Some("Dracula"));

    // Sign-out keeps the look for the sign-in page.
    theme::keep_through(|| storage.clear()).unwrap();
    assert!(theme::cached().unwrap().settings.matches_system());

    // The boot script draws the same thing on the next load, before the app is there.
    js_sys::eval("document.documentElement.removeAttribute('style')").unwrap();
    js_sys::eval(include_str!("../../static/theme_boot.js")).unwrap();
    assert_eq!(drawn("--background-color"), "#eceff4");
    assert_eq!(drawn("--success-color"), "#0b6e2b");

    app.destroy();
    root.remove();
    storage.clear().unwrap();
    sign_out();
}

#[wasm_bindgen_test]
async fn a_podcasts_own_keep_latest_number_is_marked_custom() {
    answer_api_with(json!({ "/api/data/get_keep_latest_downloads": { "count": 7, "customized": true } }));
    sign_in();
    let (root, app) = render(Page::KeepLatest).await;
    text_once_shown(&root, &["Custom"]).await;
    let value = root.query_selector("#keep-latest").unwrap().unwrap().unchecked_into::<web_sys::HtmlInputElement>().value();
    let shown = text(&root);
    close(root, app);
    sign_out();
    assert_eq!(value, "7");
    assert_shows(&shown, "Custom");
}

#[wasm_bindgen_test]
async fn changing_a_new_podcast_default_leaves_podcasts_alone_until_apply_to_all_is_confirmed() {
    let on = json!({ "auto_download": true });
    answer_api_with(json!({
        "/api/data/new_podcast_defaults/2": { "auto_download": false },
        "/api/data/new_podcast_defaults": on,
        "/api/data/apply_option_to_podcasts": { "updated": 3 },
    }));
    sign_in();
    let (root, app) = render(Page::NewPodcasts).await;
    let applied = || {
        js_sys::eval("window.__apiCalls.filter(u => u.includes('apply_option')).length").unwrap().as_f64().unwrap() as i32
    };
    let toggle = root.query_selector("#new-podcast-auto_download").unwrap().unwrap().unchecked_into::<web_sys::HtmlInputElement>();
    toggle.click();
    TimeoutFuture::new(300).await;
    let (checked, after_toggle) = (toggle.checked(), applied());

    root.query_selector(".settings-row button").unwrap().unwrap().unchecked_into::<web_sys::HtmlElement>().click();
    TimeoutFuture::new(300).await;
    let body = web_sys::window().unwrap().document().unwrap().body().unwrap();
    let (asked, before_confirm) = (body.inner_text(), applied());
    let confirm = body.query_selector(".pm-btn--primary").unwrap().expect("a confirm button");
    confirm.unchecked_into::<web_sys::HtmlElement>().click();
    TimeoutFuture::new(300).await;
    let after_confirm = applied();
    close(root, app);
    sign_out();

    assert!(checked);
    assert_eq!((after_toggle, before_confirm, after_confirm), (0, 0, 1));
    assert_shows(&asked, "Only episodes that come out from now on are affected");
}
/// What `script` returns about `body`, laid out with the app's stylesheet in a frame `width`
/// pixels wide.
fn measured(width: u32, body: &str, script: &str) -> Value {
    let page = format!("<style>{}</style>{body}", include_str!("../../static/styles.css"));
    let page = serde_json::to_string(&page).unwrap();
    let found = js_sys::eval(&format!(
        r#"(() => {{
             const frame = document.createElement('iframe');
             frame.style.cssText = 'width:{width}px;height:800px;border:0';
             document.body.append(frame);
             const doc = frame.contentDocument;
             doc.body.innerHTML = {page};
             const el = (id) => doc.getElementById(id);
             const found = (() => {{ {script} }})();
             frame.remove();
             return JSON.stringify(found);
           }})()"#
    ));
    serde_json::from_str(&found.unwrap().as_string().unwrap()).unwrap()
}

#[wasm_bindgen_test]
fn only_open_side_panels_cast_a_shadow() {
    for panel in ["queue-panel", "nc-panel nc-form-drawer"] {
        let shadows = measured(
            1200,
            &format!(r#"<aside class="{panel}" id="closed"></aside><aside class="{panel} is-open" id="open"></aside>"#),
            "return ['closed', 'open'].map((id) => getComputedStyle(el(id)).boxShadow);",
        );
        assert_eq!(shadows[0], "none", "{panel}");
        assert_ne!(shadows[1], "none", "{panel}");
    }
}

#[wasm_bindgen_test]
fn settings_text_gets_the_full_width_on_phones() {
    let row = r#"<div class="settings-row" id="row">
        <div id="text"><div class="settings-row-label">Download location</div></div>
        <div class="settings-row-control" id="control"><input style="width:280px"><button>Save</button></div>
    </div>"#;
    let script = "const [row, text, control] = ['row', 'text', 'control'].map((id) => el(id).getBoundingClientRect());
        return { below: control.top >= text.bottom, full: text.width >= row.width - 41, inside: control.right <= row.right };";
    assert_eq!(measured(375, row, script), json!({ "below": true, "full": true, "inside": true }));
    assert_eq!(measured(1200, row, script), json!({ "below": false, "full": false, "inside": true }));
}

/// On a page opened directly, the sign-in is restored after the settings are on it.
#[wasm_bindgen_test]
async fn settings_load_once_the_sign_in_is_restored() {
    answer_api_with(json!({
        "/api/data/startpage": { "StartPage": "queue" },
        "/api/data/get_podcast_count_display/2": { "user_id": 2, "display": "unplayed" },
        "/api/data/user/get_podcast_cover_preference": { "use_podcast_covers": true },
        "/api/data/collection_add_ui": { "collection_add_ui": "submenu" },
        "/api/data/get_theme/2": { "theme": "Nordic" },
    }));
    sign_out();
    let (root, app) = render(Page::SettingsCards).await;
    let count = |selector: &str| root.query_selector_all(selector).unwrap().length();
    let waiting = count(".ph-spinner, .animate-spin");
    sign_in();
    for _ in 0..50 {
        if count(".ph-spinner, .animate-spin") == 0 {
            break;
        }
        TimeoutFuture::new(100).await;
    }
    let left = count(".ph-spinner, .animate-spin");
    let chosen: Vec<String> = ["queue", "unplayed", "submenu"]
        .iter()
        .filter(|v| root.query_selector(&format!("option[value={v}]:checked")).unwrap().is_some())
        .map(|v| v.to_string())
        .collect();
    let calls = js_sys::eval("window.__apiCalls.join(' ')").unwrap().as_string().unwrap();
    close(root, app);
    sign_out();
    assert!(waiting > 0, "nothing to load before the sign-in");
    assert_eq!(left, 0, "still loading: {calls}");
    assert_eq!(chosen, ["queue", "unplayed", "submenu"]);
    assert!(calls.contains("shared"), "the shared links are asked for: {calls}");
}

/// An uploaded transcript is somebody's file: whatever is in it is shown as text.
#[wasm_bindgen_test]
async fn an_uploaded_transcript_shows_as_text_and_can_be_replaced() {
    use crate::pages::episode::TranscriptTab;

    #[function_component(Tab)]
    fn tab() -> Html {
        html! {
            <TranslationProvider>
                <BrowserRouter>
                    <TranscriptTab episode_id=7 feed_transcripts={vec![]} server_name={SERVER} api_key="test-key"
                        ai_available=false can_upload=true />
                </BrowserRouter>
            </TranslationProvider>
        }
    }

    let hostile = "Hello <img src=x onerror=\"window.__pwned = true\"> <b>there</b>";
    answer_api_with(json!({
        "/api/data/episode_transcript": {
            "transcript": null,
            "uploaded": {"source": "upload", "status": "complete", "full_text": hostile, "segments": null},
        },
        "/api/data/fetch_transcript": {"success": true, "content": hostile, "content_type": "text/plain"},
    }));
    sign_in();
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    document.body().unwrap().append_child(&root).unwrap();
    let app = yew::Renderer::<Tab>::with_root(root.clone()).render();
    let shown = text_once_shown(&root, &["onerror"]).await;
    assert_shows(&shown, "<img src=x onerror=\"window.__pwned = true\"> <b>there</b>");
    root.query_selector(".tt-more-btn").unwrap().unwrap().dyn_into::<web_sys::HtmlElement>().unwrap().click();
    let shown = text_once_shown(&root, &["Replace uploaded transcript"]).await;
    assert_shows(&shown, "Replace uploaded transcript");
    assert_shows(&shown, "Remove uploaded transcript");
    assert!(root.query_selector("img").unwrap().is_none(), "{}", root.inner_html());
    app.destroy();
    root.remove();
    sign_out();
}

/// A job's state shows while it runs, and what it made shows when it ends, without a reload. The
/// server's last update leaves out which episode it was about.
#[wasm_bindgen_test]
async fn a_finished_transcription_shows_by_itself() {
    use crate::components::notification_center::TaskProgress;
    use crate::pages::episode::TranscriptTab;
    use crate::requests::task_reqs::upsert_task;

    #[function_component(Tab)]
    fn tab() -> Html {
        html! {
            <TranslationProvider>
                <BrowserRouter>
                    <TranscriptTab episode_id=7 feed_transcripts={vec![]} server_name={SERVER} api_key="test-key"
                        ai_available=true ads_available=true can_upload=true />
                </BrowserRouter>
            </TranslationProvider>
        }
    }
    let update = |id: &str, kind: &str, status: &str, progress: f64, item: Option<&str>, message: &str| {
        let task: TaskProgress = serde_json::from_value(json!({
            "task_id": id, "user_id": 2, "item_id": item, "type": kind, "progress": progress, "status": status,
            "started_at": "2026-12-26T10:00:00Z", "completed_at": null, "details": { "status_text": message },
            "detail": (status == "FAILED").then_some(message),
        }))
        .unwrap();
        Dispatch::<NotificationState>::global().reduce_mut(|s| {
            let mut tasks = s.active_tasks.clone().unwrap_or_default();
            upsert_task(&mut tasks, task);
            s.active_tasks = Some(tasks);
        });
    };

    answer_api_with(json!({
        "/api/data/episode_transcript": { "transcript": null, "uploaded": null },
        "/api/data/transcribe_episode": { "task_id": "t1" },
    }));
    sign_in();
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    document.body().unwrap().append_child(&root).unwrap();
    let app = yew::Renderer::<Tab>::with_root(root.clone()).render();
    let shown = text_once_shown(&root, &["no transcript yet", "Upload a transcript", "Detect ads with AI"]).await;
    assert_shows(&shown, "This episode has no transcript yet.");

    root.query_selector(".tt-primary").unwrap().unwrap().dyn_into::<web_sys::HtmlElement>().unwrap().click();
    assert_shows(&text_once_shown(&root, &["Transcribing…"]).await, "Transcribing…");
    update("t1", "transcribe_episode", "DOWNLOADING", 42.0, Some("7"), "Transcribing…");
    assert_shows(&text_once_shown(&root, &["42%"]).await, "42%");

    answer_api_with(json!({
        "/api/data/episode_transcript": {
            "transcript": { "source": "generated", "status": "complete", "full_text": "Hello again", "segments": "[]" },
            "uploaded": null,
        },
        "/api/data/fetch_transcript": { "success": true, "content": "Hello again", "content_type": "text/plain" },
        "/api/data/episode_skip_segments": { "segments": [], "ad_audio": null },
        "/api/data/detect_ads": { "task_id": "t2" },
    }));
    update("t1", "transcribe_episode", "SUCCESS", 100.0, None, "Completed");
    let shown = text_once_shown(&root, &["Hello again"]).await;
    assert_shows(&shown, "Hello again");
    assert!(!shown.contains("Transcribing…"), "{shown}");

    // Looking for ads: failed with its reason, then done with nothing found.
    let detect = || {
        let buttons = root.query_selector_all(".tt-actions > button").unwrap();
        (0..buttons.length())
            .map(|i| buttons.item(i).unwrap().dyn_into::<web_sys::HtmlElement>().unwrap())
            .find(|b| b.inner_text().contains("Detect ads"))
            .unwrap()
            .click()
    };
    detect();
    update("t2", "detect_ads", "DOWNLOADING", 1.0, Some("7"), "Detecting ads…");
    assert_shows(&text_once_shown(&root, &["Looking for ads…"]).await, "Looking for ads…");
    update("t2", "detect_ads", "FAILED", 1.0, None, "The model ran out of memory");
    let shown = text_once_shown(&root, &["The model ran out of memory", "Try again"]).await;
    assert_shows(&shown, "The model ran out of memory");
    detect();
    update("t3", "detect_ads", "DOWNLOADING", 50.0, Some("7"), "Detecting ads…");
    Dispatch::<NotificationState>::global().reduce_mut(|s| {
        s.active_tasks.as_mut().unwrap().retain(|t| t.task_id != "t2");
    });
    assert_shows(&text_once_shown(&root, &["50%"]).await, "50%");
    update("t3", "detect_ads", "SUCCESS", 100.0, None, "Completed");
    assert_shows(&text_once_shown(&root, &["No ads found"]).await, "No ads found in this episode.");

    // One that ended while the connection was down is just gone from the list.
    update("t4", "detect_ads", "DOWNLOADING", 60.0, Some("7"), "Detecting ads…");
    assert_shows(&text_once_shown(&root, &["60%"]).await, "60%");
    answer_api_with(json!({
        "/api/data/episode_skip_segments": {
            "segments": [{ "kind": "ad", "start_time": 5.0, "end_time": 9.0, "source": "ai" }], "ad_audio": null,
        },
    }));
    Dispatch::<NotificationState>::global().reduce_mut(|s| s.active_tasks = Some(vec![]));
    assert_shows(&text_once_shown(&root, &["Detected ads"]).await, "Detected ads");

    // Without live updates the server's list says how it ended.
    answer_api_with(json!({ "/api/data/detect_ads": { "task_id": "t5" } }));
    detect();
    assert_shows(&text_once_shown(&root, &["Looking for ads…"]).await, "Looking for ads…");
    answer_api_with(json!({
        "/api/tasks/user/2": [{
            "id": "t5", "user_id": 2, "item_id": 7, "task_type": "detect_ads", "progress": 0.0, "status": "FAILED",
            "message": null, "created_at": "2026-12-26T11:00:00Z", "updated_at": "2026-12-26T11:00:01Z", "result": null,
            "detail": "No space left",
        }],
    }));
    TimeoutFuture::new(6_000).await;
    assert_shows(&text_once_shown(&root, &["No space left"]).await, "No space left");

    app.destroy();
    root.remove();
    Dispatch::<NotificationState>::global().reduce_mut(|s| s.active_tasks = None);
    sign_out();
}

#[wasm_bindgen_test]
async fn a_video_lists_ads_from_ai_and_sponsorblock() {
    use crate::components::notification_center::TaskProgress;
    use crate::pages::episode::TranscriptTab;

    #[function_component(Tab)]
    fn tab() -> Html {
        html! {
            <TranslationProvider>
                <BrowserRouter>
                    <TranscriptTab episode_id=7 is_youtube=true feed_transcripts={vec![]} server_name={SERVER} api_key="test-key"
                        ai_available=true ads_available=true />
                </BrowserRouter>
            </TranslationProvider>
        }
    }
    answer_api_with(json!({
        "/api/data/episode_transcript": { "transcript": null, "uploaded": null, "is_youtube": true },
        "/api/data/episode_skip_segments": { "is_youtube": true, "ad_audio": null, "segments": [
            { "segment_id": 1, "kind": "ad", "start_time": 5.0, "end_time": 9.0, "source": "auto-ad", "status": "active" },
            { "segment_id": 2, "kind": "ad", "start_time": 60.0, "end_time": 75.0, "source": "sponsorblock", "status": "active", "category": "sponsor" },
        ] },
        "/api/data/detect_ads": { "task_id": "v1" },
    }));
    sign_in();
    // Something running for the episode with the same number.
    let other: TaskProgress = serde_json::from_value(json!({
        "task_id": "e1", "user_id": 2, "item_id": "7", "type": "transcribe_episode", "progress": 33.0, "status": "DOWNLOADING",
        "started_at": "2026-12-26T10:00:00Z", "completed_at": null, "details": null,
    }))
    .unwrap();
    Dispatch::<NotificationState>::global().reduce_mut(|s| s.active_tasks = Some(vec![other]));
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    document.body().unwrap().append_child(&root).unwrap();
    let app = yew::Renderer::<Tab>::with_root(root.clone()).render();
    let shown = text_once_shown(&root, &["Detected ads", "no transcript yet"]).await;
    assert!(!shown.contains("33%"), "{shown}");
    assert_eq!(root.query_selector_all(".ep-ad-review-row").unwrap().length(), 2);
    assert_eq!(root.query_selector_all(".ep-ad-btn").unwrap().length(), 2, "only AI's is reviewed");
    assert_eq!(root.query_selector(".ep-ad-source").unwrap().unwrap().text_content().unwrap(), "SponsorBlock");

    // Every copy of a video is the same, so nothing is asked about downloading it.
    let buttons = root.query_selector_all(".tt-actions > button").unwrap();
    (0..buttons.length())
        .map(|i| buttons.item(i).unwrap().dyn_into::<web_sys::HtmlElement>().unwrap())
        .find(|b| b.inner_text().contains("Detect ads"))
        .unwrap()
        .click();
    assert_shows(&text_once_shown(&root, &["Looking for ads…"]).await, "Looking for ads…");

    app.destroy();
    root.remove();
    Dispatch::<NotificationState>::global().reduce_mut(|s| s.active_tasks = None);
    sign_out();
}

/// A pressed row is scaled, which would move a menu inside it, so the menu isn't inside it.
#[wasm_bindgen_test]
async fn an_episodes_menu_opens_at_its_button_whatever_the_row_does() {
    use crate::components::context_menu_button::{ContextMenuButton, PageType};
    use crate::requests::episode::Episode;

    #[function_component(Row)]
    fn row() -> Html {
        html! {
            <TranslationProvider>
                <div style="margin-top: 150px; height: 60px; transform: scale(.99);">
                    <ContextMenuButton episode={Episode { episodeid: 7, ..Default::default() }} page_type={PageType::Default} />
                </div>
            </TranslationProvider>
        }
    }
    answer_api_with(json!({}));
    sign_in();
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    document.body().unwrap().append_child(&root).unwrap();
    let app = yew::Renderer::<Row>::with_root(root.clone()).render();
    TimeoutFuture::new(100).await;
    let button = root.query_selector(".context-button-wrapper button").unwrap().unwrap();
    button.clone().dyn_into::<web_sys::HtmlElement>().unwrap().click();
    TimeoutFuture::new(100).await;
    let menu = document.query_selector(".ep-context-menu").unwrap().expect("the menu opens");
    assert!(!root.contains(Some(&menu)));
    let (at, below) = (menu.get_bounding_client_rect().top(), button.get_bounding_client_rect().bottom());
    assert!((at - below - 4.0).abs() < 2.0, "menu at {at}, button ends at {below}");
    root.clone().dyn_into::<web_sys::HtmlElement>().unwrap().click();
    TimeoutFuture::new(100).await;
    assert!(document.query_selector(".ep-context-menu").unwrap().is_none(), "a press elsewhere closes it");
    app.destroy();
    root.remove();
    sign_out();
}

// Listening notes.

#[wasm_bindgen_test]
async fn the_notes_page_explains_how_to_make_one() {
    shows_when_signed_in(
        Page::Notes,
        json!({ "/api/data/notes": { "notes": [], "total": 0 } }),
        &["No notes yet", "Export Markdown"],
    )
    .await;
}

#[wasm_bindgen_test]
async fn notes_are_listed_under_their_episode_with_the_words_said() {
    let note = |id: i32, start: Option<f64>, end: Option<f64>, text: &str| json!({
        "note_id": id, "client_id": format!("c{id}"), "item": "episode", "episode_id": 11, "podcast_id": 3,
        "start": start, "end": end, "text": text, "episode_title": "An Episode With Notes",
        "podcast_name": "Noted Show", "artwork": null, "pub_date": null, "created_at": 1, "updated_at": 1,
        "available": true, "transcript": end.map(|_| "the words that were said")
    });
    let gone = json!({
        "note_id": 9, "client_id": "c9", "item": "video", "episode_id": 4, "podcast_id": 8,
        "start": 5.0, "end": null, "text": "", "episode_title": "A Lost Video", "podcast_name": "Old Channel",
        "artwork": null, "pub_date": null, "created_at": 1, "updated_at": 1, "available": false, "transcript": null
    });
    let shown = shows_when_signed_in(
        Page::Notes,
        json!({ "/api/data/notes": { "notes": [
            note(1, None, None, "All of it"),
            note(2, Some(65.0), None, "A moment"),
            note(3, Some(3700.0), Some(3725.5), ""),
            gone
        ], "total": 4 } }),
        &["An Episode With Notes", "Noted Show", "Whole episode", "All of it", "1:05", "1:01:40 – 1:02:05",
          "the words that were said", "A Lost Video", "No longer on this server"],
    )
    .await;
    assert_eq!(shown.matches("An Episode With Notes").count(), 1, "one heading for the episode: {shown}");
}

fn clip_answer(private: bool) -> serde_json::Value {
    json!({ "/api/data/notes": { "clips": true, "total": 1, "notes": [{
        "note_id": 1, "client_id": "c1", "item": "episode", "episode_id": 11, "podcast_id": 3,
        "start": 65.0, "end": 95.0, "text": "", "episode_title": "A Clipped Episode", "podcast_name": "Clipped Show",
        "artwork": null, "pub_date": null, "created_at": 1, "updated_at": 1, "available": true, "transcript": null,
        "title": "The best bit", "share": null, "private_feed": private
    }] } })
}

#[wasm_bindgen_test]
async fn clips_have_a_tab_of_their_own() {
    answer_api_with(clip_answer(false));
    sign_in();
    let (root, app) = render(Page::Notes).await;
    text_once_shown(&root, &["All notes", "Clips"]).await;
    let tab = root.query_selector(".cl-tabs .cl-chip:nth-child(2)").unwrap().expect("a clips tab");
    tab.dyn_into::<web_sys::HtmlElement>().unwrap().click();
    let shown = text_once_shown(&root, &["The best bit", "A Clipped Episode · Clipped Show"]).await;
    close(root, app);
    sign_out();
    assert_shows(&shown, "The best bit");
    assert_shows(&shown, "1:05 – 1:35");
}

/// Links of clips are managed next to those of whole episodes.
#[wasm_bindgen_test]
async fn settings_list_the_links_of_clips() {
    let mut answer = clip_answer(false);
    let notes = answer["/api/data/notes"]["notes"].as_array_mut().unwrap();
    let with = |id: i32, title: &str, share: serde_json::Value, available: bool| {
        let mut note = notes[0].clone();
        note["note_id"] = json!(id);
        note["title"] = json!(title);
        note["share"] = share;
        note["available"] = json!(available);
        note
    };
    let key = |expires: serde_json::Value| json!({ "key": "k", "path": "/clip/k", "url": null, "expires_at": expires });
    *notes = vec![
        with(1, "Forever", key(json!(null)), true),
        with(2, "Unsubscribed", key(json!(4102444800i64)), false),
        with(3, "Ended", key(json!(1000)), true),
        with(4, "Never shared", json!(null), true),
    ];
    answer_api_with(answer);
    sign_in();
    let (root, app) = render(Page::SettingsCards).await;
    let shown = text_once_shown(&root, &["Forever", "Unsubscribed"]).await;
    let press = |label: &str| {
        let buttons = root.query_selector_all("button").unwrap();
        (0..buttons.length())
            .filter_map(|i| buttons.item(i)?.dyn_into::<web_sys::HtmlElement>().ok())
            .find(|b| {
                b.get_attribute("aria-label").as_deref() == Some(label)
                    || b.text_content().is_some_and(|t| t.trim() == label)
            })
            .expect("the button")
            .click()
    };
    let renewable = root.query_selector_all("[aria-label='Change expiry']").unwrap().length();
    press("Change expiry");
    let dialog = text_once_shown(&root, &["From today, the link works for"]).await;
    press("Save");
    TimeoutFuture::new(300).await;
    let calls = js_sys::eval("window.__apiCalls.join(' ')").unwrap().as_string().unwrap();
    close(root, app);
    sign_out();
    for text in ["No end date", "A Clipped Episode", "Clipped Show"] {
        assert_shows(&shown, text);
    }
    assert!(!shown.contains("Ended") && !shown.contains("Never shared"), "{shown}");
    assert_eq!(renewable, 1, "only where the server can renew it: {shown}");
    assert_shows(&dialog, "From today, the link works for");
    assert!(calls.contains("/notes/share/1"), "{calls}");
}

#[wasm_bindgen_test]
async fn a_server_without_clips_shows_no_tab() {
    let shown = shows_when_signed_in(
        Page::Notes,
        json!({ "/api/data/notes": { "notes": [], "total": 0 } }),
        &["No notes yet"],
    )
    .await;
    assert!(!shown.contains("Clips"), "{shown}");
}

#[wasm_bindgen_test]
async fn sharing_a_clip_of_a_private_feed_has_to_be_confirmed() {
    answer_api_with(clip_answer(true));
    sign_in();
    let (root, app) = render(Page::Notes).await;
    text_once_shown(&root, &["The best bit"]).await;
    let note: crate::requests::notes_req::Note =
        serde_json::from_value(clip_answer(true)["/api/data/notes"]["notes"][0].clone()).unwrap();
    crate::components::clips::share(note);
    let shown = text_once_shown(&root, &["Create link"]).await;
    let confirm = root.query_selector(".cl-warning input").unwrap().is_some();
    close(root, app);
    sign_out();
    assert_shows(&shown, "Create link");
    assert!(confirm, "nothing to confirm: {shown}");
}

#[wasm_bindgen_test]
async fn a_note_on_a_whole_podcast_needs_words() {
    answer_api_with(json!({ "/api/data/notes": { "notes": [], "total": 0 } }));
    sign_in();
    let (root, app) = render(Page::Notes).await;
    open_new(NoteTarget::Podcast(3), None, None);
    text_once_shown(&root, &["Note on this podcast"]).await;
    let save = root.query_selector(".ln-editor .pm-btn--primary").unwrap().expect("a save button");
    save.dyn_into::<web_sys::HtmlElement>().unwrap().click();
    let shown = text_once_shown(&root, &["Write something first"]).await;
    close(root, app);
    sign_out();
    assert_shows(&shown, "Write something first");
}

// Asking about transcripts: there only while AI is on with a language model that answers.

/// What the server says in each state the feature must be invisible in.
fn ask_off_states() -> Vec<(&'static str, Value)> {
    vec![
        ("an older server", json!({ "available": true, "transcription_ready": true })),
        ("AI turned off", json!({ "available": false, "enabled": false, "connected": true, "ask_ready": false })),
        ("no AI container", json!({ "available": false, "enabled": true, "connected": false, "ask_ready": false })),
        ("only transcription", json!({ "available": true, "enabled": true, "connected": true, "transcription_ready": true, "ask_ready": false })),
    ]
}

fn ask_calls() -> Vec<String> {
    let calls = js_sys::eval("window.__apiCalls.filter(u => u.includes('/api/data/ask')).join(' ')").unwrap().as_string().unwrap();
    calls.split_whitespace().map(str::to_string).collect()
}

fn ask_ready(more: Value) -> Value {
    let mut routes = json!({
        "/api/data/ai_status": { "available": true, "enabled": true, "connected": true, "ask_ready": true, "ask_remote": true },
        "/api/data/ask/threads": { "threads": [] },
        "/api/data/ask/summary": { "episode_id": 11, "status": "none" },
        "/api/data/ask/chapters": { "episode_id": 11, "status": "none" },
    });
    routes.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    routes
}

const ASK_WORDS: [&str; 6] = ["Make chapters", "Ask your library", "Ask about this", "Catch me up", "Summar", "external AI service"];

#[wasm_bindgen_test]
async fn without_a_language_model_nothing_hints_at_asking() {
    for (state, status) in ask_off_states() {
        answer_api_with(json!({ "/api/data/ai_status": status }));
        sign_in();
        let (root, app) = render(Page::AskEntries).await;
        let known = Dispatch::<AskState>::global().get().known_for.is_some();
        let shown = root.inner_html();
        close(root, app);
        sign_out();
        assert!(known, "{state}: the status was read");
        for word in ASK_WORDS {
            assert!(!shown.contains(word), "{state}: {word:?} in {shown}");
        }
        assert_eq!(ask_calls(), Vec::<String>::new(), "{state}");
    }
}

#[wasm_bindgen_test]
async fn without_a_language_model_the_ask_address_is_unknown() {
    for (state, status) in ask_off_states() {
        answer_api_with(json!({ "/api/data/ai_status": status }));
        sign_in();
        let (root, app) = render(Page::Ask).await;
        let shown = text_once_shown(&root, &["404"]).await;
        close(root, app);
        sign_out();
        assert!(shown.contains("404"), "{state}: {shown}");
        assert!(!shown.contains("Ask"), "{state}: {shown}");
        assert_eq!(ask_calls(), Vec::<String>::new(), "{state}");
    }
}

#[wasm_bindgen_test]
async fn with_a_language_model_every_entry_shows() {
    let shown = shows_when_signed_in(
        Page::AskEntries,
        ask_ready(json!({})),
        &["Ask your library", "“who bakes?”", "Ask about this episode", "Summarise", "Make chapters", "Ask about this podcast", "Catch me up", "external AI service"],
    )
    .await;
    assert_eq!(shown.matches("Ask your library").count(), 2, "search entry and drawer: {shown}");
}

#[wasm_bindgen_test]
async fn episodes_without_a_transcript_offer_no_summary() {
    let routes = ask_ready(json!({
        "/api/data/ask/summary": { "episode_id": 11, "status": "no_transcript" },
        "/api/data/ask/chapters": { "episode_id": 11, "status": "no_transcript" },
    }));
    let shown = shows_when_signed_in(Page::AskEntries, routes, &["Ask your library"]).await;
    assert!(!shown.contains("Summar") && !shown.contains("Ask about this episode"), "{shown}");
}

#[wasm_bindgen_test]
async fn chapters_show_on_the_page_once_they_are_made() {
    answer_api_with(ask_ready(json!({
        "/api/data/fetch_podcasting_2_data": {
            "chapters": [{ "startTime": 0, "title": "Hello" }, { "startTime": 200, "title": "Bread" }],
            "transcripts": [], "people": [], "chapters_source": "generated", "chapters_approximate": true
        },
    })));
    sign_in();
    let (root, app) = render(Page::AskEntries).await;
    text_once_shown(&root, &["Make chapters"]).await;
    js_sys::eval("window.__api['/api/data/ask/chapters'] = { episode_id: 11, status: 'running', progress: 0.5, stage: 'reading' }").unwrap();
    click(&root, "button", "Make chapters").await;
    let working = text_once_shown(&root, &["Reading what was said"]).await;
    js_sys::eval("window.__api['/api/data/ask/chapters'] = { episode_id: 11, status: 'ready', progress: 1 }").unwrap();
    let state = Dispatch::<UIState>::global();
    for _ in 0..40 {
        if state.get().episode_page_chapters.is_some() {
            break;
        }
        gloo_timers::future::TimeoutFuture::new(100).await;
    }
    let made = state.get();
    close(root, app);
    sign_out();
    state.reduce_mut(|s| s.episode_page_chapters = None);
    assert_shows(&working, "Reading what was said");
    let titles: Vec<&str> = made.episode_page_chapters.iter().flatten().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, ["Hello", "Bread"]);
    assert_eq!((made.episode_page_chapters_from.as_deref(), made.episode_page_chapters_approximate), (Some("generated"), true));
}

fn plays(episode_id: i32) {
    let props = AudioPlayerProps {
        episode: crate::requests::episode::Episode { episodeid: episode_id, ..Default::default() },
        src: String::new(),
        title: "Loaves".to_string(),
        description: String::new(),
        release_date: String::new(),
        artwork_url: String::new(),
        duration: "3600".to_string(),
        episode_id,
        duration_sec: 3600.0,
        start_pos_sec: 754.0,
        end_pos_sec: 0.0,
        offline: false,
        is_youtube: false,
        is_video: false,
    };
    Dispatch::<UIState>::global().reduce_mut(|s| s.currently_playing = Some(props));
}

/// Leave nothing playing for the tests after this one.
fn recap_over(root: web_sys::Element, app: yew::AppHandle<Harness>) {
    close(root, app);
    sign_out();
    Dispatch::<UIState>::global().reduce_mut(|s| s.currently_playing = None);
    Dispatch::<RecapState>::global().set(RecapState::default());
    Dispatch::<AskState>::global().set(AskState::default());
}

/// How often `path` was requested.
fn requests_to(path: &str) -> f64 {
    js_sys::eval(&format!("window.__apiCalls.filter(u => new URL(u).pathname === '{path}').length")).unwrap().as_f64().unwrap()
}

fn recap_routes(mode: &str) -> Value {
    ask_ready(json!({
        "/api/data/ask/recap_offer": { "offer": true, "mode": mode, "days": 4 },
        "/api/data/ask/recap_settings": { "mode": mode, "after_days": 3 },
        "/api/data/ask/recap": { "episode_id": 11, "position": 754, "status": "running", "stage": "reading" },
    }))
}

const RECAP_DONE: &str = "window.__api['/api/data/ask/recap'] = { episode_id: 11, position: 754, status: 'ready', earlier: 'It was about bread.', \
    recent: 'They compared ovens.', moments: [{ text: 'Rye takes longer', start: 700 }] }";

// The menu and the top bar's shortcut.

/// The links of the menu, without settings and sign out.
fn menu_links(root: &web_sys::Element) -> Vec<String> {
    let links = root.query_selector_all(".sb-nav .sb-item > span:not(.sb-badge)").unwrap();
    (0..links.length()).filter_map(|i| links.item(i)?.text_content()).collect()
}

fn forget_navigation() {
    Dispatch::<NavState>::global().set(NavState::default());
}

#[wasm_bindgen_test]
async fn the_menu_is_as_ever_until_it_is_changed() {
    forget_navigation();
    answer_api_with(json!({ "/api/data/navigation": { "menu": [], "shortcut": null } }));
    sign_in();
    let (root, app) = render(Page::Navigation).await;
    assert_eq!(menu_links(&root), [
        "Home", "Feed", "Inbox", "Collections", "Playlists", "Notes & clips", "History", "Server Downloads",
        "Podcasts", "People You Follow", "Search", "Discover",
    ]);
    assert_eq!(root.query_selector_all(".sb-section").unwrap().length(), 3);
    let shortcut = root.query_selector(".topbar-queue-btn").unwrap().expect("the queue button");
    let panel_open = || Dispatch::<UIState>::global().get().queue_panel_open;
    let before = panel_open();
    shortcut.unchecked_into::<web_sys::HtmlElement>().click();
    assert_ne!(panel_open(), before, "it opens the queue panel");
    Dispatch::<UIState>::global().reduce_mut(|s| s.queue_panel_open = before);
    close(root, app);
    sign_out();
    forget_navigation();
}

#[wasm_bindgen_test]
async fn the_menu_and_shortcut_follow_the_settings() {
    forget_navigation();
    answer_api_with(json!({
        "GET /api/data/navigation": { "menu": [{ "page": "queue", "shown": true }, { "page": "feed", "shown": false }], "shortcut": "inbox" },
        "PUT /api/data/navigation": { "menu": [{ "page": "podcasts", "shown": true }, { "page": "queue", "shown": true }], "shortcut": "user_stats" },
        "/api/data/inbox/count": { "count": 4 },
    }));
    sign_in();
    let (root, app) = render(Page::Navigation).await;
    let links = menu_links(&root);
    assert!(links.contains(&"Queue".to_string()) && !links.contains(&"Feed".to_string()), "{links:?}");
    let link = |root: &web_sys::Element| root.query_selector(".topbar-shortcut a").unwrap().expect("a link").get_attribute("href").unwrap();
    assert!(link(&root).ends_with("/inbox"));
    assert!(root.query_selector(".topbar-queue-btn").unwrap().is_none());

    // Queue is first, so it only goes down. Feed is brought back.
    let row = |id: &str, part: &str| {
        let found = root.query_selector(&format!("[data-page={id}] {part}")).unwrap();
        found.unwrap_or_else(|| panic!("no {part} for {id}")).unchecked_into::<web_sys::HtmlElement>()
    };
    let first = root.query_selector("[data-page]").unwrap().unwrap().get_attribute("data-page").unwrap();
    assert!(row(&first, "button").has_attribute("disabled"));
    assert!(root.query_selector(".st-savebar").unwrap().is_none(), "nothing to save yet");
    row("queue", "button:nth-of-type(2)").click();
    TimeoutFuture::new(50).await;
    row("feed", "input").click();
    TimeoutFuture::new(50).await;
    let drag = |id: &str, event: &str| {
        let event = js_sys::eval(&format!("new DragEvent('{event}', {{ bubbles: true, cancelable: true }})")).unwrap();
        row(id, ".st-lead").dispatch_event(event.unchecked_ref()).unwrap();
        TimeoutFuture::new(50)
    };
    drag("search", "dragstart").await;
    drag("history", "dragover").await;
    drag("history", "drop").await;
    assert!(root.query_selector(".is-dragging, .is-before, .is-after").unwrap().is_none());
    assert_eq!(menu_links(&root), links, "the menu waits for saving");

    click(&root, ".st-savebar button", "Save").await;
    TimeoutFuture::new(200).await;
    let sent = js_sys::eval("window.__apiSent.filter(r => r.method === 'PUT').pop().body").unwrap().as_string().unwrap();
    let sent: Value = serde_json::from_str(&sent).unwrap();
    let order: Vec<&str> = sent["menu"].as_array().unwrap().iter().map(|p| p["page"].as_str().unwrap()).collect();
    let at = |id: &str| order.iter().position(|p| *p == id).unwrap();
    assert!(at("queue") > 0, "{order:?}");
    assert_eq!(at("search") + 1, at("history"), "{order:?}");
    assert_eq!(sent["menu"][at("feed")]["shown"], true);
    assert_eq!(sent["shortcut"], "inbox");

    // What the server stored is what shows.
    let links = menu_links(&root);
    let at = |name: &str| links.iter().position(|l| l == name).unwrap();
    assert!(at("Podcasts") < at("Queue"), "{links:?}");
    assert!(link(&root).ends_with("/user_stats"));
    assert!(root.query_selector(".st-savebar").unwrap().is_none());
    close(root, app);
    sign_out();
    forget_navigation();
}

#[wasm_bindgen_test]
async fn an_older_server_has_the_default_menu() {
    forget_navigation();
    answer_api_with(json!({}));
    sign_in();
    let (root, app) = render(Page::Navigation).await;
    assert_eq!(menu_links(&root)[..3], ["Home", "Feed", "Inbox"]);
    assert!(root.query_selector(".topbar-queue-btn").unwrap().is_some());
    close(root, app);
    sign_out();
    forget_navigation();
}

#[wasm_bindgen_test]
async fn a_queued_episode_can_be_dragged_by_any_part_of_its_card() {
    let episode = |id: i32, title: &str| {
        json!({ "episodeid": id, "podcastid": 3, "podcastname": "Show", "episodetitle": title,
                "episodepubdate": "2026-01-02T03:04:05", "episodeduration": 3600, "listenduration": 0 })
    };
    answer_api_with(json!({
        "/api/data/get_queued_episodes": { "data": [episode(21, "Number One"), episode(22, "Number Two"), episode(23, "Number Three")] },
        "/api/data/reorder_queue": { "message": "ok" },
    }));
    sign_in();
    let (root, app) = render(Page::Queue).await;
    let shown = text_once_shown(&root, &["Number Three"]).await;
    assert_shows(&shown, "Number Three");
    let drag = |id: i32, part: &str, event: &str| {
        let event = js_sys::eval(&format!("new DragEvent('{event}', {{ bubbles: true, cancelable: true }})")).unwrap();
        root.query_selector(&format!("[data-id='{id}'] {part}")).unwrap().unwrap().dispatch_event(event.unchecked_ref()).unwrap();
        TimeoutFuture::new(50)
    };
    drag(21, ".ep-title", "dragstart").await;
    drag(23, "img", "dragover").await;
    drag(23, "img", "drop").await;
    let rows = root.query_selector_all("[data-id] .ep-title").unwrap();
    let titles: Vec<String> = (0..rows.length()).map(|i| rows.item(i).unwrap().text_content().unwrap().trim().to_string()).collect();
    assert_eq!(titles, ["Number Two", "Number Three", "Number One"]);
    assert_eq!(api_calls("reorder_queue"), 1);
    close(root, app);
    sign_out();
}

#[wasm_bindgen_test]
async fn a_recap_is_made_only_when_asked_for() {
    answer_api_with(recap_routes("ask"));
    sign_in();
    let (root, app) = render(Page::Recap).await;
    text_once_shown(&root, &["Offer a recap after"]).await;
    plays(11);
    recap::started(11, false, 754.0, true);
    let offered = text_once_shown(&root, &["4 days ago", "external AI service"]).await;
    let made_before = requests_to("/api/data/ask/recap");
    click(&root, ".recap-card .ask-tool", "Recap").await;
    let working = text_once_shown(&root, &["Reading what was said"]).await;
    js_sys::eval(RECAP_DONE).unwrap();
    let done = text_once_shown(&root, &["They compared ovens.", "Rye takes longer"]).await;
    click(&root, ".recap-off", "").await;
    TimeoutFuture::new(100).await;
    let after = text(&root);
    recap_over(root, app);
    assert_shows(&offered, "Want a short recap");
    assert_eq!(made_before, 0.0, "nothing is sent before it's asked for");
    assert_shows(&working, "Reading what was said");
    for part in ["It was about bread.", "11:40", "Back to 12:34", "Don't offer recaps"] {
        assert_shows(&done, part);
    }
    assert!(!after.contains("They compared ovens."), "turning recaps off closes the card: {after}");
}

#[wasm_bindgen_test]
async fn a_recap_can_come_by_itself_and_be_dismissed() {
    answer_api_with(recap_routes("auto"));
    js_sys::eval(RECAP_DONE).unwrap();
    sign_in();
    let (root, app) = render(Page::Recap).await;
    text_once_shown(&root, &["Offer a recap after"]).await;
    plays(11);
    recap::started(11, false, 754.0, true);
    let shown = text_once_shown(&root, &["They compared ovens."]).await;
    plays(12);
    TimeoutFuture::new(50).await;
    let other = text(&root);
    plays(11);
    TimeoutFuture::new(50).await;
    click(&root, ".recap-card header button", "").await;
    let dismissed = text(&root);
    recap_over(root, app);
    assert_shows(&shown, "They compared ovens.");
    assert!(!other.contains("They compared ovens."), "another episode plays: {other}");
    assert!(!dismissed.contains("They compared ovens."), "{dismissed}");
}

#[wasm_bindgen_test]
async fn a_recap_is_offered_only_when_going_on_where_one_left_off() {
    answer_api_with(recap_routes("ask"));
    sign_in();
    let (root, app) = render(Page::Recap).await;
    text_once_shown(&root, &["Offer a recap after"]).await;
    plays(11);
    recap::started(11, false, 754.0, false);
    recap::started(11, true, 754.0, true);
    recap::started(0, false, 754.0, true);
    recap::started(11, false, 0.0, true);
    TimeoutFuture::new(200).await;
    let asked = requests_to("/api/data/ask/recap_offer");
    // The feature going away takes a card that's showing with it.
    recap::started(11, false, 754.0, true);
    let offered = text_once_shown(&root, &["4 days ago"]).await;
    Dispatch::<AskState>::global().set(AskState::default());
    TimeoutFuture::new(50).await;
    let gone = text(&root);
    recap_over(root, app);
    assert_eq!(asked, 0.0, "a picked moment, a video, an unknown episode and a fresh start");
    assert_shows(&offered, "4 days ago");
    assert!(gone.trim().is_empty(), "{gone}");
}

#[wasm_bindgen_test]
async fn catching_up_forgets_a_failed_look_once_the_next_one_works() {
    let running = json!({ "episodes": [{
        "episode": { "episode_id": 11, "podcast_id": 3, "title": "Loaves", "podcast": "Bread Show" },
        "summary": { "episode_id": 11, "status": "running", "progress": 0.5, "stage": "reading" }
    }] });
    answer_api_with(ask_ready(json!({ "/api/data/ask/catch_up": running.clone() })));
    sign_in();
    let (root, app) = render(Page::AskEntries).await;
    text_once_shown(&root, &["Catch me up"]).await;
    click(&root, "button", "Catch me up").await;
    let body: web_sys::Element = web_sys::window().unwrap().document().unwrap().body().unwrap().into();
    let working = text_once_shown(&body, &["Loaves"]).await;
    js_sys::eval("delete window.__api['/api/data/ask/catch_up']").unwrap();
    let failed = text_once_shown(&body, &["That didn't work"]).await;
    js_sys::eval(&format!("window.__api['/api/data/ask/catch_up'] = {running}")).unwrap();
    TimeoutFuture::new(3500).await;
    let after = text(&body);
    close(root, app);
    sign_out();
    assert_shows(&working, "Loaves");
    assert_shows(&failed, "That didn't work");
    assert_shows(&after, "Loaves");
    assert!(!after.contains("That didn't work"), "{after}");
}

#[wasm_bindgen_test]
async fn turning_ai_off_closes_the_open_page() {
    answer_api_with(ask_ready(json!({})));
    sign_in();
    let (root, app) = render(Page::Ask).await;
    assert_shows(&text_once_shown(&root, &["Ask your library"]).await, "Ask your library");
    js_sys::eval("window.__api['/api/data/ai_status'] = { enabled: false, ask_ready: false }").unwrap();
    crate::components::ask::refresh();
    let shown = text_once_shown(&root, &["404"]).await;
    close(root, app);
    sign_out();
    assert_shows(&shown, "404");
    assert!(!shown.contains("Ask your library"), "{shown}");
}

#[wasm_bindgen_test]
async fn a_refused_request_hides_everything_at_once() {
    answer_api_with(ask_ready(json!({})));
    sign_in();
    let (root, app) = render(Page::Ask).await;
    assert_shows(&text_once_shown(&root, &["Ask your library"]).await, "Ask your library");
    // The status hasn't been looked up again, but the server already refuses.
    js_sys::eval(
        "const known = window.fetch;
         window.fetch = async (input, init) => (typeof input === 'string' ? input : input.url).includes('/api/data/ask')
             ? new Response('{}', { status: 503 }) : known(input, init);",
    )
    .unwrap();
    let _ = crate::requests::ask_req::call_get_threads().await;
    let shown = text_once_shown(&root, &["404"]).await;
    close(root, app);
    sign_out();
    assert_shows(&shown, "404");
}

#[wasm_bindgen_test]
async fn an_answer_is_plain_text_with_the_moments_it_rests_on() {
    let thread = json!({ "thread_id": 5, "questions": [{
        "ask_id": 5, "thread_id": 5, "question": "Who bakes?", "status": "done",
        "answer": {
            "claims": [{ "text": "Ann does <img src=x onerror=alert(1)>.", "sources": [1, 2] }],
            "sources": [
                { "episode_id": 11, "start": 754.0, "text": "I bake <b>bread</b>" },
                { "episode_id": 12, "start": 5.0, "text": "" }
            ],
            "episodes": [{ "episode_id": 11, "podcast_id": 3, "title": "Loaves", "podcast": "Bread Show", "artwork": "", "audio_url": "https://a.test/1.mp3" }],
            "nothing": null, "searched": 4
        }
    }, { "ask_id": 6, "thread_id": 5, "question": "And cakes?", "status": "done",
        "answer": { "claims": [], "sources": [], "episodes": [], "nothing": "no_answer", "searched": 4 } }] });
    let history = web_sys::window().unwrap().history().unwrap();
    let before = web_sys::window().unwrap().location().href().unwrap();
    history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/ask?thread=5")).unwrap();
    answer_api_with(ask_ready(json!({ "/api/data/ask/threads/5": thread })));
    sign_in();
    let (root, app) = render(Page::Ask).await;
    let expected = [
        "Who bakes?", "Ann does <img src=x onerror=alert(1)>.", "12:34", "Loaves", "I bake <b>bread</b>",
        "This episode isn't in your library anymore.", "And cakes?", "Nothing found on that", "4 transcripts",
    ];
    let shown = text_once_shown(&root, &expected).await;
    let injected = root.query_selector("img[src='x']").unwrap().is_some();
    close(root, app);
    sign_out();
    history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&before)).unwrap();
    for e in expected {
        assert_shows(&shown, e);
    }
    assert!(!injected);
}

#[wasm_bindgen_test]
async fn what_an_answer_rests_on_can_be_clipped_noted_and_opened() {
    let source = |start: Value, end: Value, text: &str| json!({ "episode_id": 11, "start": start, "end": end, "text": text });
    let thread = json!({ "thread_id": 5, "questions": [{
        "ask_id": 5, "thread_id": 5, "question": "Who bakes?", "status": "done",
        "answer": {
            "claims": [{ "text": "Ann does.", "sources": [1] }],
            "sources": [
                source(json!(754.0), json!(766.0), "I bake bread"),
                source(json!(60.0), json!(70.0), "Already clipped"),
                source(json!(null), json!(null), "Said without a time")
            ],
            "episodes": [{ "episode_id": 11, "podcast_id": 3, "title": "Loaves", "podcast": "Bread Show", "artwork": "", "audio_url": "https://a.test/1.mp3" }],
            "nothing": null, "searched": 4
        }
    }] });
    let mut routes = ask_ready(json!({ "/api/data/ask/threads/5": thread }));
    routes["/api/data/notes"] = clip_answer(false)["/api/data/notes"].clone();
    let history = web_sys::window().unwrap().history().unwrap();
    let before = web_sys::window().unwrap().location().href().unwrap();
    history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/ask?thread=5")).unwrap();
    answer_api_with(routes);
    sign_in();
    let (root, app) = render(Page::Ask).await;
    text_once_shown(&root, &["I bake bread", "Said without a time"]).await;
    let labels = || {
        let found = root.query_selector_all(".ask-moment-tools button").unwrap();
        (0..found.length())
            .map(|i| found.item(i).unwrap().dyn_into::<web_sys::Element>().unwrap().get_attribute("aria-label").unwrap())
            .collect::<Vec<_>>()
    };
    for _ in 0..30 {
        if labels().len() == 5 {
            break;
        }
        TimeoutFuture::new(100).await;
    }
    let offered = labels();
    let podcast = root.query_selector("button.ln-group-podcast").unwrap().map(|b| b.text_content().unwrap());
    let body: web_sys::Element = web_sys::window().unwrap().document().unwrap().body().unwrap().into();
    let press = |i: u32| {
        let found = root.query_selector_all(".ask-moment-tools button").unwrap();
        found.item(i).unwrap().dyn_into::<web_sys::HtmlElement>().unwrap().click();
    };
    let values = |selector: &str| {
        let found = body.query_selector_all(selector).unwrap();
        (0..found.length()).map(|i| found.item(i).unwrap().dyn_into::<web_sys::HtmlInputElement>().unwrap().value()).collect::<Vec<_>>()
    };
    // Sources are listed by time, the one without a time first.
    press(0);
    TimeoutFuture::new(200).await;
    let quote = body.query_selector(".ln-editor textarea").unwrap().unwrap().dyn_into::<web_sys::HtmlTextAreaElement>().unwrap().value();
    click(&body, ".ln-editor .pm-btn--ghost", "Close").await;
    press(4);
    TimeoutFuture::new(200).await;
    let times = values(".ln-editor .ln-time input");
    click(&body, ".ln-editor .pm-btn--ghost", "Close").await;
    close(root, app);
    sign_out();
    history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&before)).unwrap();
    assert_eq!(offered, ["Add note", "Edit clip", "Add note", "Make clip", "Add note"]);
    assert_eq!(podcast.as_deref(), Some("Bread Show"));
    assert!(quote.starts_with("“Said without a time”"), "{quote}");
    assert_eq!(times, ["12:34", "12:46"]);
}

fn named_podcasts(names: &[(&str, &str)]) -> Value {
    let pods: Vec<Value> = names
        .iter()
        .enumerate()
        .map(|(i, (name, author))| {
            let mut pod = podcast_with_counts()["pods"][0].clone();
            pod["podcastid"] = json!(i + 1);
            pod["podcastname"] = json!(name);
            pod["author"] = json!(author);
            pod
        })
        .collect();
    json!({ "pods": pods })
}

#[wasm_bindgen_test]
async fn a_podcast_to_ask_about_is_found_by_typing() {
    let pods = named_podcasts(&[("All About Bread", "Ann"), ("Bread Show", "Bob"), ("Car Talk", "Tom")]);
    answer_api_with(ask_ready(json!({ "/api/data/return_pods/2": pods })));
    sign_in();
    let (root, app) = render(Page::Ask).await;
    text_once_shown(&root, &["All podcasts"]).await;
    click(&root, ".pp-button", "All podcasts").await;
    let everything = text_once_shown(&root, &["All About Bread", "Bread Show", "Car Talk"]).await;
    let rows = || {
        let found = root.query_selector_all(".pp-row strong").unwrap();
        (0..found.length()).map(|i| found.item(i).unwrap().text_content().unwrap()).collect::<Vec<_>>()
    };
    let input: web_sys::HtmlInputElement = root.query_selector(".pp-search input").unwrap().unwrap().unchecked_into();
    let focused = web_sys::window().unwrap().document().unwrap().active_element().is_some_and(|e| e.is_same_node(Some(&input)));
    let search = async |typed: &str| {
        input.set_value(typed);
        let init = web_sys::EventInit::new();
        init.set_bubbles(true);
        input.dispatch_event(&web_sys::Event::new_with_event_init_dict("input", &init).unwrap()).unwrap();
        TimeoutFuture::new(50).await;
        rows()
    };
    let bread = search("bread").await;
    let author = search("tom").await;
    let none = search("zzz").await;
    let said = text(&root);
    search("bread").await;
    // Enter picks the first match, and doesn't send the question.
    let stopped = js_sys::eval(
        "!document.querySelector('.pp-search input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))",
    )
    .unwrap();
    TimeoutFuture::new(50).await;
    let button = root.query_selector(".pp-button").unwrap().unwrap().text_content().unwrap();
    let closed = root.query_selector(".pp-panel").unwrap().is_none();
    close(root, app);
    sign_out();
    assert_shows(&everything, "Car Talk");
    assert!(focused, "typing works at once");
    assert_eq!(bread, ["Bread Show", "All About Bread"], "names starting with it first");
    assert_eq!(author, ["Car Talk"]);
    assert_eq!(none, Vec::<String>::new());
    assert_shows(&said, "No podcasts match");
    assert_eq!(stopped, true);
    assert_eq!(button, "Bread Show");
    assert!(closed);
}

#[wasm_bindgen_test]
async fn matches_show_while_the_answer_is_written() {
    let found = json!({
        "claims": [],
        "sources": [{ "episode_id": 11, "start": 754.0, "text": "I bake bread" }],
        "episodes": [{ "episode_id": 11, "podcast_id": 3, "title": "Loaves", "podcast": "Bread Show", "artwork": "", "audio_url": "https://a.test/1.mp3" }],
        "nothing": null, "searched": 4
    });
    let mut draft = found.clone();
    draft["claims"] = json!([{ "text": "Ann does.", "sources": [1] }]);
    let question = |status: &str, stage: &str, so_far: Value, answer: Value| {
        json!({ "ask_id": 5, "thread_id": 5, "question": "Who bakes?", "status": status, "stage": stage, "so_far": so_far, "answer": answer })
    };
    let history = web_sys::window().unwrap().history().unwrap();
    let before = web_sys::window().unwrap().location().href().unwrap();
    history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/ask?thread=5")).unwrap();
    let running = question("running", "searching", found, Value::Null);
    answer_api_with(ask_ready(json!({
        "/api/data/ask/threads/5": { "thread_id": 5, "questions": [running.clone()] },
        "/api/data/ask/5": running
    })));
    sign_in();
    let (root, app) = render(Page::Ask).await;
    let first = text_once_shown(&root, &["Matches so far", "Loaves", "12:34", "I bake bread"]).await;
    let next = |q: Value| js_sys::eval(&format!("window.__api['/api/data/ask/5'] = {q}")).unwrap();
    next(question("running", "checking", draft.clone(), Value::Null));
    let second = text_once_shown(&root, &["Ann does.", "Checking"]).await;
    next(question("done", "", Value::Null, draft));
    let mut last = String::new();
    for _ in 0..50 {
        last = text(&root);
        if !last.contains("Checking") {
            break;
        }
        TimeoutFuture::new(100).await;
    }
    close(root, app);
    sign_out();
    history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&before)).unwrap();
    for e in ["Matches so far", "Searching transcripts", "Loaves", "12:34", "I bake bread"] {
        assert_shows(&first, e);
    }
    assert_shows(&second, "Ann does.");
    assert!(!second.contains("Matches so far"), "{second}");
    assert_shows(&last, "Ann does.");
    assert!(!last.contains("Checking"), "{last}");
}

/// Mount the auto-queue filter form of podcast 4 against an auto-queue status.
async fn auto_queue_filter_form(status: Value) -> (web_sys::Element, impl FnOnce()) {
    use crate::components::auto_queue_filter::AutoQueueFilterSettings;

    #[function_component(Form)]
    fn form() -> Html {
        html! { <TranslationProvider><AutoQueueFilterSettings podcast_id={4} /></TranslationProvider> }
    }

    answer_api_with(json!({
        "/api/data/get_auto_queue_status": status,
        "/api/data/set_auto_queue_filter": { "skip_phrases": ["best of"], "min_minutes": 5, "max_minutes": null }
    }));
    sign_in();
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    document.body().unwrap().append_child(&root).unwrap();
    let app = yew::Renderer::<Form>::with_root(root.clone()).render();
    TimeoutFuture::new(300).await;
    let mounted = root.clone();
    (root, move || {
        app.destroy();
        mounted.remove();
        sign_out();
    })
}

#[wasm_bindgen_test]
async fn the_auto_queue_filter_shows_what_is_stored_and_saves() {
    let stored = json!({ "skip_phrases": ["best of", "rerun"], "min_minutes": 5, "max_minutes": null });
    let (root, close) = auto_queue_filter_form(json!({ "auto_queue": true, "priority": 0, "filter": stored })).await;
    let phrases = || {
        let field = root.query_selector("#auto-queue-skip").unwrap().expect("the phrases field");
        field.unchecked_into::<web_sys::HtmlTextAreaElement>().value()
    };
    let minutes = |id: &str| root.query_selector(id).unwrap().unwrap().unchecked_into::<web_sys::HtmlInputElement>().value();
    assert_eq!(phrases(), "best of\nrerun");
    assert_eq!((minutes("#auto-queue-min").as_str(), minutes("#auto-queue-max").as_str()), ("5", ""));

    root.query_selector("button").unwrap().unwrap().unchecked_into::<web_sys::HtmlElement>().click();
    TimeoutFuture::new(200).await;
    let calls = js_sys::eval("window.__apiCalls.join(' ')").unwrap().as_string().unwrap();
    assert!(calls.contains("/api/data/set_auto_queue_filter"), "{calls}");
    assert_eq!(phrases(), "best of", "the form shows what the server kept");
    close();
}

#[wasm_bindgen_test]
async fn a_server_without_the_auto_queue_filter_gets_no_form() {
    let (root, close) = auto_queue_filter_form(json!({ "auto_queue": true, "priority": 0 })).await;
    assert_eq!(text(&root).trim(), "");
    close();
}

/// After a reload the page is there before the sign-in is restored.
#[wasm_bindgen_test]
async fn a_reloaded_episode_page_waits_for_the_sign_in() {
    let history = web_sys::window().unwrap().history().unwrap();
    let before = web_sys::window().unwrap().location().href().unwrap();
    history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/episode?episode_id=11")).unwrap();
    answer_api_with(json!({
        "/api/data/get_episode_metadata": { "episode": {
            "episodeid": 11, "podcastid": 3, "podcastname": "Bread Weekly", "episodetitle": "Rye at last",
            "episodedescription": "All about rye", "episodepubdate": "2026-12-01T08:00:00",
            "episodeurl": "https://cdn.example.invalid/rye.mp3", "episodeduration": 1800
        } }
    }));
    sign_out();
    let (root, app) = render(Page::Episode).await;
    sign_in();
    let shown = text_once_shown(&root, &["Rye at last"]).await;
    close(root, app);
    sign_out();
    history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&before)).unwrap();
    assert_shows(&shown, "Rye at last");
}

/// The page of an episode with a description, that can have a summary and chapters made.
async fn episode_page(phone: bool, podcasting_2: Value) -> (web_sys::Element, impl FnOnce()) {
    let history = web_sys::window().unwrap().history().unwrap();
    let before = web_sys::window().unwrap().location().href().unwrap();
    history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/episode?episode_id=11")).unwrap();
    answer_api_with(ask_ready(json!({
        "/api/data/get_episode_metadata": { "episode": {
            "episodeid": 11, "podcastid": 3, "podcastname": "Bread Weekly", "episodetitle": "Rye at last",
            "episodedescription": "All about rye", "episodepubdate": "2026-12-01T08:00:00",
            "episodeurl": "https://cdn.example.invalid/rye.mp3", "episodeduration": 1800
        } },
        "/api/data/check_episode_in_db/2": { "episode_in_db": true },
        "/api/data/people/episode/11": [],
        "/api/data/fetch_podcasting_2_data": podcasting_2,
    })));
    sign_in();
    let width = if phone { 390 } else { 1280 };
    let own_width = js_sys::eval("Object.getOwnPropertyDescriptor(window, 'innerWidth')").unwrap();
    js_sys::eval(&format!("Object.defineProperty(window, 'innerWidth', {{ configurable: true, value: {width} }})")).unwrap();
    let (root, app) = render(Page::Episode).await;
    let mounted = root.clone();
    (root, move || {
        close(mounted, app);
        sign_out();
        let window = web_sys::window().unwrap();
        js_sys::Object::define_property(&window, &"innerWidth".into(), own_width.unchecked_ref());
        Dispatch::<UIState>::global().reduce_mut(|s| {
            s.is_mobile = None;
            s.episode_page_chapters = None;
            s.episode_page_transcript = None;
            s.episode_page_people = None;
        });
        history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&before)).unwrap();
    })
}

#[wasm_bindgen_test]
async fn on_a_phone_the_description_comes_first_and_the_rest_is_in_tabs() {
    let chapters = json!([{ "startTime": 0, "title": "Hello" }, { "startTime": 200, "title": "Sourdough" }]);
    let (root, close) = episode_page(true, json!({ "chapters": chapters, "transcripts": [], "people": [] })).await;
    let first = text_once_shown(&root, &["All about rye", "Chapters", "Summary", "Transcript"]).await;
    click(&root, ".ep-tab", "Chapters").await;
    let listed = text_once_shown(&root, &["Sourdough"]).await;
    click(&root, ".ep-tab", "Summary").await;
    let summary = text_once_shown(&root, &["Summarise"]).await;
    click(&root, ".ep-tab", "In This Episode").await;
    click(&root, ".ep-pane button", "Add people").await;
    let people = root.owner_document().unwrap().body().unwrap().inner_text();
    close();
    for tab in ["All about rye", "Chapters", "Summary", "Transcript"] {
        assert_shows(&first, tab);
    }
    assert!(!first.contains("Summarise") && !first.contains("Sourdough"), "{first}");
    assert_shows(&listed, "Sourdough");
    assert!(!listed.contains("All about rye"), "{listed}");
    assert_shows(&summary, "Summarise");
    assert_shows(&people, "on this episode?");
}

#[wasm_bindgen_test]
async fn on_a_phone_chapters_can_be_made_from_their_tab() {
    let (root, close) = episode_page(true, json!({ "chapters": [], "transcripts": [], "people": [] })).await;
    let first = text_once_shown(&root, &["All about rye", "Chapters"]).await;
    click(&root, ".ep-tab", "Chapters").await;
    let chapters = text_once_shown(&root, &["Make chapters"]).await;
    close();
    assert!(!first.contains("Make chapters"), "{first}");
    assert_shows(&chapters, "Make chapters");
}

#[wasm_bindgen_test]
async fn on_a_wide_screen_the_summary_stays_above_the_tabs() {
    let (root, close) = episode_page(false, json!({ "chapters": [], "transcripts": [], "people": [] })).await;
    let shown = text_once_shown(&root, &["All about rye", "Summarise", "Make chapters"]).await;
    let tabs = text(&root.query_selector(".ep-tabs").unwrap().expect("tabs"));
    close();
    for part in ["All about rye", "Summarise", "Make chapters"] {
        assert_shows(&shown, part);
    }
    assert!(!tabs.contains("Summary") && !tabs.contains("Chapters"), "{tabs}");
}

/// Load `src` in the player as a click on play does, starting at `position`.
fn start_playing(src: &str, position: f64) -> web_sys::HtmlMediaElement {
    let ui = Dispatch::<UIState>::global();
    plays(11);
    crate::components::progress::count_play_once_started();
    ui.reduce_mut(|s| {
        s.audio_playing = Some(true);
        s.loading_episode_id = Some(11);
        s.set_media_source(src.to_string(), false, Dispatch::<UIState>::global());
    });
    let element = ui.get().media_element.as_ref().unwrap().as_media_element().clone();
    element.set_current_time(position);
    let _ = element.play().map(|playing| {
        wasm_bindgen_futures::spawn_local(async move {
            let _ = wasm_bindgen_futures::JsFuture::from(playing).await;
        })
    });
    element
}

fn plays_counted() -> f64 {
    js_sys::eval("window.__apiSent.filter(r => r.path.includes('increment_played')).length").unwrap().as_f64().unwrap()
}

#[wasm_bindgen_test]
async fn an_episode_that_cannot_be_played_says_so_and_counts_for_nothing() {
    answer_api_with(json!({}));
    sign_in();
    let ui = Dispatch::<UIState>::global();
    let notices = Dispatch::<NotificationState>::global();
    // From the start, and where the user left off.
    for position in [0.0, 754.0] {
        notices.reduce_mut(|n| n.error_message = None);
        let element = start_playing("/no-such-episode.mp3", position);
        assert!(!crate::components::progress::is_playing(&element), "nothing has loaded yet");
        for _ in 0..50 {
            if notices.get().error_message.is_some() {
                break;
            }
            gloo_timers::future::TimeoutFuture::new(100).await;
        }
        assert_shows(notices.get().error_message.as_deref().unwrap_or_default(), "couldn't be played");
        assert_eq!((ui.get().audio_playing, ui.get().loading_episode_id), (Some(false), None));
        assert!(element.paused());
    }
    // The next thing to play doesn't count for the one that failed.
    crate::components::progress::play_started();
    gloo_timers::future::TimeoutFuture::new(50).await;
    assert_eq!(plays_counted(), 0.0);

    crate::components::progress::count_play_once_started();
    crate::components::progress::play_started();
    crate::components::progress::play_started();
    gloo_timers::future::TimeoutFuture::new(50).await;
    let counted = plays_counted();
    notices.reduce_mut(|n| n.error_message = None);
    ui.reduce_mut(|s| {
        s.currently_playing = None;
        s.media_element = None;
    });
    sign_out();
    assert_eq!(counted, 1.0, "once, however often it's paused and resumed");
}
