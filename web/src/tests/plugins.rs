//! What plugins add to the app: settings, menu actions and device controls.

use super::*;
use crate::components::context_menu_button::{ContextMenuButton, PageType};
use crate::components::plugin_ui::{load_interfaces, outcome_text, PluginConfirm, PluginInterfaces, PluginMenuButton};
use crate::components::remote_devices::RemoteDevicesPanel;
use crate::requests::episode::Episode as EpisodeData;
use crate::requests::now_playing::{handle_inbound, NowPlayingState, SENT};
use crate::requests::plugin_req::{ActionOutcome, ActionTarget};
use web_sys::{Element, HtmlElement, HtmlInputElement, HtmlSelectElement};

fn body() -> Element {
    web_sys::window().unwrap().document().unwrap().body().unwrap().into()
}

fn find<T: JsCast>(root: &Element, selector: &str) -> T {
    root.query_selector(selector).unwrap().unwrap_or_else(|| panic!("no {selector}")).dyn_into().ok().unwrap()
}

async fn fire(target: &web_sys::EventTarget, event: &str) {
    let init = web_sys::EventInit::new();
    init.set_bubbles(true);
    target.dispatch_event(&web_sys::Event::new_with_event_init_dict(event, &init).unwrap()).unwrap();
    TimeoutFuture::new(50).await;
}

async fn type_in(root: &Element, selector: &str, value: &str) {
    let input: HtmlInputElement = find(root, selector);
    input.set_value(value);
    let init = web_sys::InputEventInit::new();
    init.set_bubbles(true);
    input.dispatch_event(&web_sys::InputEvent::new_with_event_init_dict("input", &init).unwrap()).unwrap();
    TimeoutFuture::new(50).await;
}

/// The bodies sent to `path` with `method`.
fn sent(method: &str, path: &str) -> Vec<Value> {
    let json = js_sys::eval("JSON.stringify(window.__apiSent)").unwrap().as_string().unwrap();
    let all: Vec<Value> = serde_json::from_str(&json).unwrap();
    all.iter()
        .filter(|r| r["method"] == method && r["path"] == path)
        .map(|r| r["body"].as_str().map_or(Value::Null, |b| serde_json::from_str(b).unwrap()))
        .collect()
}

fn toasts() -> (Option<String>, Option<String>) {
    let state = Dispatch::<NotificationState>::global().get();
    (state.info_message.clone(), state.error_message.clone())
}

fn clear_toasts() {
    Dispatch::<NotificationState>::global().reduce_mut(|s| (s.info_message, s.error_message) = (None, None));
}

/// Signed in with an API that knows `routes`, and nothing remembered from other tests.
fn start(routes: Value, plugins_on: bool) {
    answer_api_with(routes);
    sign_in();
    plugins_are(plugins_on);
    clear_toasts();
    Dispatch::<PluginInterfaces>::global().set(PluginInterfaces::default());
}

fn end(root: Element, app: yew::AppHandle<impl BaseComponent>) {
    app.destroy();
    root.remove();
    sign_out();
    clear_toasts();
    Dispatch::<AppState>::global().reduce_mut(|state| state.server_details = None);
}

async fn mount<C: BaseComponent>() -> (Element, yew::AppHandle<C>)
where
    C::Properties: Default,
{
    let document = web_sys::window().unwrap().document().unwrap();
    let root = document.create_element("div").unwrap();
    document.body().unwrap().append_child(&root).unwrap();
    let app = yew::Renderer::<C>::with_root(root.clone()).render();
    TimeoutFuture::new(100).await;
    (root, app)
}

const INTERFACES: &str = "/api/data/plugins/interfaces";

fn music_assistant() -> Value {
    json!({
        "id": 3, "name": "Music Assistant", "description": "Plays on your speakers", "connected": true,
        "status": { "state": "ok", "text": "Connected, 6 speakers" }, "has_settings": true,
        "actions": [
            { "id": "test", "label": "Test connection", "icon": "check", "places": ["settings"], "confirm": null },
            { "id": "send", "label": "Send to kitchen", "icon": "speaker", "places": ["episode", "podcast"], "confirm": null },
            { "id": "wipe", "label": "Start over", "icon": "sparkles", "places": ["episode", "sidebar"], "confirm": "Stop what's playing?" },
            { "id": "odd" }
        ]
    })
}

#[function_component(Menus)]
fn menus() -> Html {
    html! {
        <TranslationProvider>
            <ContextMenuButton episode={EpisodeData { episodeid: 7, ..Default::default() }} page_type={PageType::Default} />
            <PluginMenuButton target={ActionTarget::Podcast { podcast_id: 9 }} class="pd-icon-btn" />
            <PluginConfirm />
        </TranslationProvider>
    }
}

#[wasm_bindgen_test]
async fn menus_have_nothing_of_plugins_while_they_are_off() {
    start(json!({ INTERFACES: { "plugins": [music_assistant()] } }), false);
    let (root, app) = mount::<Menus>().await;
    click(&root, ".context-button-wrapper button", "").await;
    TimeoutFuture::new(150).await;
    let menu: Element = find(&body(), ".ep-context-menu");
    let (shown, button, calls) = (text(&menu), root.query_selector(".pd-icon-btn").unwrap(), api_calls("plugins"));
    end(root, app);
    assert_shows(&shown, "Queue Episode");
    assert!(!shown.contains("Music Assistant"), "{shown}");
    assert!(button.is_none());
    assert_eq!(calls, 0);
}

#[wasm_bindgen_test]
async fn plugins_without_actions_add_nothing_to_menus() {
    let mut plugin = music_assistant();
    plugin["actions"] = json!([]);
    start(json!({ INTERFACES: { "plugins": [plugin] } }), true);
    let (root, app) = mount::<Menus>().await;
    click(&root, ".context-button-wrapper button", "").await;
    TimeoutFuture::new(150).await;
    let menu: Element = find(&body(), ".ep-context-menu");
    let (shown, group, button) = (text(&menu), menu.query_selector(".plugin-menu-group").unwrap(), root.query_selector(".pd-icon-btn").unwrap());
    end(root, app);
    assert!(!shown.contains("Music Assistant"), "{shown}");
    assert!(group.is_none() && button.is_none());
}

#[wasm_bindgen_test]
async fn an_episodes_menu_ends_with_what_plugins_can_do() {
    let send = "/api/data/plugins/3/actions/send";
    let wipe = "/api/data/plugins/3/actions/wipe";
    start(json!({
        INTERFACES: { "plugins": [music_assistant()] },
        send: { "ok": true, "message": "Playing in the kitchen" },
        wipe: { "ok": false, "reason": "offline", "message": null }
    }), true);
    let (root, app) = mount::<Menus>().await;
    let open = || async {
        click(&root, ".context-button-wrapper button", "").await;
        TimeoutFuture::new(100).await;
        find::<Element>(&body(), ".ep-context-menu")
    };

    let menu = open().await;
    let shown = text(&menu);
    let at = |what: &str| shown.find(what).unwrap_or_else(|| panic!("no {what:?} in {shown}"));
    assert!(at("Queue Episode") < at("Music Assistant") && at("Music Assistant") < at("Send to kitchen"));
    assert!(!shown.contains("Test connection"), "only what is meant for episodes: {shown}");
    let icon = |label: &str| menu.query_selector(&format!("button[title='{label}'] i")).unwrap().unwrap().class_name();
    assert!(icon("Send to kitchen").contains("ph-speaker-hifi"));
    assert!(icon("Start over").contains("ph-plug"), "an icon this app doesn't know");

    click(&menu, ".plugin-menu-item", "Send to kitchen").await;
    TimeoutFuture::new(200).await;
    assert!(body().query_selector(".ep-context-menu").unwrap().is_none(), "the menu closes");
    assert_eq!(sent("POST", send), [json!({ "target": { "kind": "episode", "episode_id": 7, "is_youtube": false } })]);
    assert_eq!(toasts().0.as_deref(), Some("Music Assistant: Playing in the kitchen"));

    // Asks first, under the plugin's name; no is no.
    clear_toasts();
    click(&open().await, ".plugin-menu-item", "Start over").await;
    let dialog: Element = find(&body(), ".pm-dialog");
    let asked = text(&dialog);
    assert!(asked.contains("Music Assistant") && asked.contains("Stop what's playing?"), "{asked}");
    click(&dialog, "button", "Cancel").await;
    assert!(sent("POST", wipe).is_empty());
    click(&open().await, ".plugin-menu-item", "Start over").await;
    click(&find(&body(), ".pm-dialog"), ".pm-foot button, button.pm-btn", "Start over").await;
    TimeoutFuture::new(200).await;
    let (count, said, asked_for) = (sent("POST", wipe).len(), toasts(), api_calls("interfaces"));
    end(root, app);
    assert_eq!(count, 1);
    assert_eq!(said.1.as_deref(), Some("Music Assistant: It isn't connected right now."));
    assert_eq!(asked_for, 1, "asked for once, whatever is opened");
}

#[wasm_bindgen_test]
async fn a_podcast_has_a_menu_of_what_plugins_can_do() {
    let send = "/api/data/plugins/3/actions/send";
    start(json!({ INTERFACES: { "plugins": [music_assistant()] }, send: { "ok": true, "message": null } }), true);
    let (root, app) = mount::<Menus>().await;
    let button: Element = find(&root, ".pd-icon-btn");
    assert_eq!(button.get_attribute("aria-label").as_deref(), Some("Plugins"));
    click(&root, ".pd-icon-btn", "").await;
    let menu: Element = find(&body(), ".plugin-menu");
    let shown = text(&menu);
    assert!(shown.contains("Music Assistant") && shown.contains("Send to kitchen") && !shown.contains("Start over"), "{shown}");
    click(&menu, ".plugin-menu-item", "Send to kitchen").await;
    TimeoutFuture::new(200).await;
    let (closed, sent, said) = (body().query_selector(".plugin-menu").unwrap().is_none(), sent("POST", send), toasts());
    end(root, app);
    assert!(closed);
    assert_eq!(sent, [json!({ "target": { "kind": "podcast", "podcast_id": 9 } })]);
    assert_eq!(said.0.as_deref(), Some("Music Assistant: Done"));
}

#[wasm_bindgen_test]
fn an_actions_outcome_is_said_under_the_plugins_name() {
    let i18n = crate::components::i18n::english_for_tests();
    let said = |ok: bool, message: Option<&str>, reason: Option<&str>| {
        outcome_text(&i18n, "Hue", &ActionOutcome { ok, message: message.map(Into::into), reason: reason.map(Into::into) })
    };
    assert_eq!(said(true, None, None), "Hue: Done");
    assert_eq!(said(true, Some("Lights on"), None), "Hue: Lights on");
    assert_eq!(said(false, Some("No lamp there"), Some("refused")), "Hue: No lamp there");
    assert_eq!(said(false, Some("  "), Some("refused")), "Hue: It couldn't do that.");
    assert_eq!(said(false, None, Some("timeout")), "Hue: It didn't answer in time.");
    assert_eq!(said(false, None, Some("something new")), "Hue: That didn't work.");
}

#[wasm_bindgen_test]
async fn a_failed_action_says_why() {
    let send = "/api/data/plugins/3/actions/send";
    start(json!({ INTERFACES: { "plugins": [music_assistant()] }, send: { "__status": 429 } }), true);
    let (root, app) = mount::<Menus>().await;
    click(&root, ".pd-icon-btn", "").await;
    click(&find(&body(), ".plugin-menu"), ".plugin-menu-item", "Send to kitchen").await;
    TimeoutFuture::new(200).await;
    let said = toasts();
    end(root, app);
    assert_eq!(said, (None, Some("Music Assistant: That's a lot at once. Try again in a moment.".into())));
}

#[wasm_bindgen_test]
async fn what_plugins_describe_is_asked_for_once_in_a_while() {
    start(json!({ INTERFACES: { "plugins": [music_assistant()] } }), true);
    load_interfaces(false);
    load_interfaces(false);
    TimeoutFuture::new(100).await;
    load_interfaces(false);
    assert_eq!(api_calls("interfaces"), 1);
    load_interfaces(true);
    TimeoutFuture::new(100).await;
    assert_eq!(api_calls("interfaces"), 2);
    sign_out();
    load_interfaces(true);
    assert_eq!(api_calls("interfaces"), 2);
    Dispatch::<AppState>::global().reduce_mut(|state| state.server_details = None);
}

fn described_settings() -> Value {
    json!({ "settings": [
        { "key": "url", "type": "text", "label": "Server address", "help": "Where it runs", "placeholder": "http://...", "required": true, "value": "http://ma.lan" },
        { "key": "token", "type": "secret", "label": "Access token", "required": true, "is_set": true, "value": "hunter2" },
        { "key": "pin", "type": "secret", "label": "Player PIN", "is_set": false },
        { "key": "volume", "type": "number", "label": "Start volume", "min": 0, "max": 100, "step": 5, "value": 30 },
        { "key": "announce", "type": "toggle", "label": "Announce episodes", "value": false },
        { "key": "quality", "type": "select", "label": "Quality", "options": [{ "value": "high", "label": "High" }, { "value": "low", "label": "Low" }], "value": "high" },
        { "key": "tint", "type": "color", "label": "Tint of the lamp", "value": "#fff" },
        { "nonsense": true }
    ] })
}

const SETTINGS: &str = "/api/data/plugins/3/settings";

async fn open_settings(more: Value) -> (Element, yew::AppHandle<Harness>, Element) {
    let mut routes = json!({
        "/api/data/plugins": { "plugins": [
            { "id": 3, "name": "Music Assistant", "scopes": ["devices", "interface"], "created": "2026-03-01T10:00:00Z", "last_seen": null, "username": "listener", "has_interface": true },
            { "id": 4, "name": "Kitchen bridge", "scopes": ["queue"], "created": "2026-03-01T10:00:00Z", "last_seen": null, "username": "listener" }
        ] },
        INTERFACES: { "plugins": [music_assistant()] },
        SETTINGS: described_settings(),
    });
    routes.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    start(routes, true);
    let (root, app) = render(Page::Plugins).await;
    let shown = text_once_shown(&root, &["Plays on your speakers", "Kitchen bridge"]).await;
    for expected in ["Plays on your speakers", "Connected, 6 speakers", "Show settings and actions", "Kitchen bridge"] {
        assert_shows(&shown, expected);
    }
    assert_eq!(root.query_selector_all(".ph-sliders-horizontal").unwrap().length(), 1, "only where there are some: {shown}");
    assert_eq!(sent("GET", SETTINGS).len(), 0, "not before it's opened");
    click(&root, "button", "Settings").await;
    TimeoutFuture::new(200).await;
    let dialog = find(&body(), ".pm-dialog");
    (root, app, dialog)
}

#[wasm_bindgen_test]
async fn a_plugins_settings_are_drawn_from_its_description() {
    let (root, app, dialog) = open_settings(json!({ format!("PUT {SETTINGS}"): described_settings() })).await;
    let shown = text(&dialog);
    let markup = dialog.inner_html();
    for expected in ["goes to Music Assistant", "Server address", "Where it runs", "Access token", "Player PIN (optional)", "Start volume", "Announce episodes", "Quality", "Test connection"] {
        assert_shows(&shown, expected);
    }
    assert!(!shown.contains("Tint of the lamp"), "a kind this app doesn't know: {shown}");
    assert!(!markup.contains("hunter2"), "even if a server were to send it");
    let id = |key: &str| format!("#plugin-setting-{key}");
    let field = |key: &str| find::<HtmlInputElement>(&dialog, &id(key));
    assert_eq!((field("url").value(), field("url").type_(), field("url").placeholder()), ("http://ma.lan".into(), "text".into(), "http://...".into()));
    assert_eq!((field("volume").value(), field("volume").type_(), field("volume").max()), ("30".into(), "number".into(), "100".into()));
    assert_eq!((field("announce").checked(), field("pin").type_()), (false, "password".into()));
    let quality: HtmlSelectElement = find(&dialog, &id("quality"));
    assert_eq!(quality.value(), "high");
    let save: HtmlElement = find(&dialog, "button[type=submit]");
    assert!(save.has_attribute("disabled"), "nothing to save yet");

    type_in(&dialog, &id("volume"), "45").await;
    field("announce").click();
    TimeoutFuture::new(50).await;
    quality.set_value("low");
    fire(&quality, "change").await;
    type_in(&dialog, &id("pin"), "1234").await;
    type_in(&dialog, &id("url"), "http://other").await;
    type_in(&dialog, &id("url"), "http://ma.lan").await;
    let test: HtmlElement = find(&dialog, ".plugin-action");
    assert!(test.has_attribute("disabled"), "it would run with what's saved");
    save.click();
    TimeoutFuture::new(200).await;
    let (values, said, clean, markup) = (sent("PUT", SETTINGS), toasts(), save.has_attribute("disabled"), dialog.inner_html());
    end(root, app);
    assert_eq!(values, [json!({ "values": { "volume": 45, "announce": true, "quality": "low", "pin": "1234" } })], "only what changed");
    assert_eq!(said.0.as_deref(), Some("Music Assistant: Settings saved"));
    assert!(clean);
    assert!(!markup.contains("1234"));
}

#[wasm_bindgen_test]
async fn a_stored_secret_can_be_replaced_or_cleared_but_not_read() {
    let (root, app, dialog) = open_settings(json!({ format!("PUT {SETTINGS}"): described_settings() })).await;
    assert!(dialog.query_selector("input#plugin-setting-token").unwrap().is_none());
    click(&dialog, ".plugin-secret button", "Replace").await;
    let input: HtmlInputElement = find(&dialog, "input#plugin-setting-token");
    assert_eq!((input.type_(), input.value()), ("password".into(), String::new()));
    type_in(&dialog, "input#plugin-setting-token", "new one").await;
    click(&dialog, ".plugin-secret-input button", "Keep").await;
    assert!(find::<HtmlElement>(&dialog, "button[type=submit]").has_attribute("disabled"), "nothing changes");

    click(&dialog, ".plugin-secret button", "Clear").await;
    assert_shows(&text(&dialog), "Cleared when you save");
    click(&dialog, "button[type=submit]", "Save").await;
    TimeoutFuture::new(200).await;
    let values = sent("PUT", SETTINGS);
    end(root, app);
    assert_eq!(values, [json!({ "values": { "token": null } })]);
}

#[wasm_bindgen_test]
async fn wrong_settings_are_marked_where_they_are() {
    let refused = json!({ "__status": 400, "error": "invalid_settings", "fields": { "volume": "out_of_range", "url": "required", "quality": "a new code" } });
    let (root, app, dialog) = open_settings(json!({ format!("PUT {SETTINGS}"): refused })).await;
    type_in(&dialog, "#plugin-setting-volume", "400").await;
    type_in(&dialog, "#plugin-setting-url", "").await;
    click(&dialog, "button[type=submit]", "Save").await;
    TimeoutFuture::new(200).await;
    let error = |key: &str| {
        let input: Element = find(&dialog, &format!("#plugin-setting-{key}"));
        assert_eq!(input.get_attribute("aria-invalid").as_deref(), Some("true"), "{key}");
        text(&find(&dialog, &format!("#plugin-setting-{key}-error")))
    };
    let errors = [error("volume"), error("url"), error("quality")];
    let (values, said) = (sent("PUT", SETTINGS), toasts());
    let kept = find::<HtmlInputElement>(&dialog, "#plugin-setting-volume").value();
    type_in(&dialog, "#plugin-setting-volume", "40").await;
    let left = dialog.query_selector("#plugin-setting-volume-error").unwrap().is_some();
    end(root, app);
    assert_eq!(errors.map(|e| e.trim().to_string()), ["Enter a number from 0 to 100.", "This is needed.", "This isn't valid."]);
    assert_eq!(values, [json!({ "values": { "volume": 400, "url": "" } })]);
    assert_eq!((kept.as_str(), said.0), ("400", None));
    assert!(!left, "gone once it's changed");
}

#[wasm_bindgen_test]
async fn a_plugins_settings_page_has_its_own_actions() {
    let test = "/api/data/plugins/3/actions/test";
    let (root, app, dialog) = open_settings(json!({ test: { "ok": false, "reason": "refused", "message": "Wrong token" } })).await;
    let before = api_calls("interfaces");
    click(&dialog, ".plugin-action", "Test connection").await;
    TimeoutFuture::new(200).await;
    let (body, said, after) = (sent("POST", test), toasts(), api_calls("interfaces"));
    end(root, app);
    assert_eq!(body, [json!({ "target": { "kind": "settings" } })]);
    assert_eq!(said.1.as_deref(), Some("Music Assistant: Wrong token"));
    assert_eq!(after, before + 1, "its status line may have changed");
}

#[function_component(Drawer)]
fn drawer() -> Html {
    html! { <TranslationProvider><RemoteDevicesPanel /></TranslationProvider> }
}

/// The commands sent since the last look.
fn commands() -> Vec<Value> {
    let sent = SENT.with(|s| std::mem::take(&mut *s.borrow_mut()));
    sent.iter().map(|s| serde_json::from_str::<Value>(s).unwrap()).filter(|m| m["type"] == "command").collect()
}

fn list_device(controls: Value) {
    let device = json!({ "device_id": "plugin:3:kitchen", "device_name": "Kitchen", "device_type": "Speaker", "capabilities": ["control"], "controls": controls });
    handle_inbound(&json!({ "type": "devices", "devices": [device] }).to_string());
}

async fn drawer_with(controls: Value) -> (Element, yew::AppHandle<Drawer>) {
    sign_out();
    commands();
    list_device(controls);
    mount::<Drawer>().await
}

fn close_drawer(root: Element, app: yew::AppHandle<Drawer>) {
    Dispatch::<NowPlayingState>::global().reduce_mut(|s| s.devices.clear());
    end(root, app);
}

fn fail(command: &Value) {
    let ack = json!({ "type": "ack", "ok": false, "detail": "", "cmd_id": command["cmd_id"], "target_device_id": "plugin:3:kitchen", "reason": "invalid" });
    handle_inbound(&ack.to_string());
}

/// Checks that `command` tells the kitchen speaker `args`.
fn assert_told(command: &[Value], args: Value) {
    assert_eq!(command.len(), 1, "{command:?}");
    assert_eq!((&command[0]["action"], &command[0]["target_device_id"], &command[0]["args"]), (&json!("control"), &json!("plugin:3:kitchen"), &args));
}

#[wasm_bindgen_test]
async fn a_devices_switch_goes_back_when_it_fails() {
    let (root, app) = drawer_with(json!([{ "id": "night", "type": "toggle", "label": "Night mode", "value": false }])).await;
    let switch: HtmlInputElement = find(&root, ".rd-own input[role=switch]");
    assert_eq!(switch.get_attribute("aria-label").as_deref(), Some("Night mode"));
    switch.click();
    TimeoutFuture::new(50).await;
    let command = commands();
    assert_told(&command, json!({ "id": "night", "value": true }));
    assert!(switch.checked(), "shown at once");
    fail(&command[0]);
    TimeoutFuture::new(50).await;
    let (on, said) = (switch.checked(), toasts());
    close_drawer(root, app);
    assert!(!on);
    assert_eq!(said.1.as_deref(), Some("Kitchen can't be set to that."));
}

#[wasm_bindgen_test]
async fn a_devices_select_sends_what_is_picked() {
    let options = json!([{ "value": "a", "label": "Radio" }, { "value": "b", "label": "Line in" }]);
    let (root, app) = drawer_with(json!([{ "id": "source", "type": "select", "label": "Source", "icon": "tv", "options": options, "value": "a" }])).await;
    let select: HtmlSelectElement = find(&root, ".rd-own select");
    assert_eq!(select.value(), "a");
    select.set_value("b");
    fire(&select, "change").await;
    let command = commands();
    assert_told(&command, json!({ "id": "source", "value": "b" }));
    assert_eq!(select.value(), "b");
    fail(&command[0]);
    TimeoutFuture::new(50).await;
    let back = select.value();
    close_drawer(root, app);
    assert_eq!(back, "a");
}

#[wasm_bindgen_test]
async fn a_devices_slider_sends_where_it_comes_to_rest() {
    let (root, app) = drawer_with(json!([{ "id": "bass", "type": "slider", "label": "Bass", "min": -10, "max": 10, "step": 1, "value": 3 }])).await;
    let slider: Element = find(&root, ".rd-own [role=slider]");
    assert_eq!(slider.get_attribute("aria-valuenow").as_deref(), Some("3"));
    for _ in 0..2 {
        js_sys::Function::new_with_args("el", "el.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }))")
            .call1(&wasm_bindgen::JsValue::NULL, &slider)
            .unwrap();
        TimeoutFuture::new(30).await;
    }
    assert_eq!(slider.get_attribute("aria-valuenow").as_deref(), Some("5"));
    TimeoutFuture::new(350).await;
    let command = commands();
    assert_told(&command, json!({ "id": "bass", "value": 5 }));
    fail(&command[0]);
    TimeoutFuture::new(50).await;
    let back = slider.get_attribute("aria-valuenow");
    close_drawer(root, app);
    assert_eq!(back.as_deref(), Some("3"));
}

#[wasm_bindgen_test]
async fn a_device_can_have_several_picked_at_once() {
    let options = json!([{ "value": "a", "label": "Bath" }, { "value": "b", "label": "Hall" }, { "value": "c", "label": "Attic" }]);
    let (root, app) = drawer_with(json!([{ "id": "group", "type": "multi_select", "label": "Play together with", "options": options, "value": ["c"] }])).await;
    click(&root, ".rd-choice", "Bath").await;
    click(&root, ".rd-choice", "Attic").await;
    let command = commands();
    assert_eq!(command.len(), 2);
    assert_eq!(command[0]["args"], json!({ "id": "group", "value": ["a", "c"] }));
    assert_eq!(command[1]["args"], json!({ "id": "group", "value": ["a"] }));
    let on = || -> Vec<String> {
        let found = root.query_selector_all(".rd-choice[aria-pressed=true]").unwrap();
        (0..found.length()).map(|i| found.item(i).unwrap().text_content().unwrap()).collect()
    };
    assert_eq!(on(), ["Bath"]);
    fail(&command[1]);
    TimeoutFuture::new(50).await;
    let back = on();
    close_drawer(root, app);
    assert_eq!(back, ["Attic"]);
}

#[wasm_bindgen_test]
async fn a_devices_button_is_only_pressed() {
    let (root, app) = drawer_with(json!([{ "id": "chime", "type": "button", "label": "Find speaker" }])).await;
    click(&root, ".rd-own-button", "Find speaker").await;
    let command = commands();
    close_drawer(root, app);
    assert_told(&command, json!({ "id": "chime" }));
}

#[wasm_bindgen_test]
async fn many_controls_are_folded_and_unknown_ones_left_out() {
    let toggle = |n: i32| json!({ "id": format!("t{n}"), "type": "toggle", "label": format!("Switch {n}") });
    let odd = json!({ "id": "x", "type": "wheel", "label": "Colour wheel" });
    let broken = json!({ "id": "y", "type": "slider", "label": "No range" });
    let (root, app) = drawer_with(json!([toggle(1), odd, broken, { "id": 5 }, toggle(2), toggle(3)])).await;
    let shown = text(&root);
    assert!(shown.contains("Switch 3") && !shown.contains("More controls"), "three fit: {shown}");
    assert!(!shown.contains("Colour wheel") && !shown.contains("No range"), "{shown}");

    list_device(json!([toggle(1), toggle(2), toggle(3), toggle(4)]));
    TimeoutFuture::new(50).await;
    let shown = text(&root);
    assert!(shown.contains("Switch 2") && !shown.contains("Switch 3") && shown.contains("More controls"), "{shown}");
    click(&root, ".rd-more", "").await;
    let shown = text(&root);
    assert!(shown.contains("Switch 4") && shown.contains("Fewer controls"), "{shown}");

    list_device(json!([]));
    TimeoutFuture::new(50).await;
    let none = root.query_selector(".rd-own").unwrap().is_none();
    close_drawer(root, app);
    assert!(none);
}

#[wasm_bindgen_test]
async fn the_store_is_only_linked_to() {
    let page = "https://www.pinepods.online/plugins";
    let empty = json!({ "plugins": [] });
    start(json!({ "/api/data/plugins": empty, INTERFACES: empty, "/api/data/plugins/admin": { "enabled": true, "plugins": [] } }), true);
    for shown in [Page::Plugins, Page::PluginAdmin] {
        let (root, app) = render(shown).await;
        text_once_shown(&root, &["Browse plugins"]).await;
        let link: Element = find(&root, &format!("a[href='{page}']"));
        let (target, rel) = (link.get_attribute("target"), link.get_attribute("rel"));
        close(root, app);
        assert_eq!((target.as_deref(), rel.as_deref()), (Some("_blank"), Some("noopener noreferrer")));
    }
    assert_eq!(api_calls("pinepods.online"), 0);
    sign_out();
    Dispatch::<AppState>::global().reduce_mut(|state| state.server_details = None);
}
