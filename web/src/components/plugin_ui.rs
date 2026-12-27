//! What plugins add to the app: their actions in the episode and podcast menus. A plugin only
//! describes them; everything is drawn here, as plain text and under the plugin's name.

use crate::components::context::{use_server_features, AppState};
use crate::components::i18n::{use_translation, I18n, Translations};
use crate::components::modal::ConfirmModal;
use crate::requests::notify::{toast_error, toast_info};
use crate::requests::plugin_req::{
    call_get_plugin_interfaces, call_plugin_action, ActionOutcome, ActionTarget, PluginAction, PluginInterface,
};
use gloo_events::{EventListener, EventListenerOptions};
use gloo_timers::callback::Timeout;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{window, Element, HtmlElement, KeyboardEvent, Node};
use yew::prelude::*;
use yewdux::prelude::*;

/// How long what's loaded is good for (ms), and how soon to ask again after a failure.
const MAX_AGE: f64 = 300_000.0;
const RETRY_AFTER: f64 = 30_000.0;

/// An action and what it's done to.
#[derive(Clone, PartialEq)]
pub struct Requested {
    pub plugin_id: i32,
    pub plugin: String,
    pub action: PluginAction,
    pub target: ActionTarget,
}

/// The plugins' descriptions, shared by everything that draws them.
#[derive(Default, Clone, PartialEq, Store)]
pub struct PluginInterfaces {
    /// The server and API key they were asked for with.
    owner: Option<(String, String)>,
    list: Rc<Vec<PluginInterface>>,
    asked_at: f64,
    /// Waits for a yes.
    asking: Option<Requested>,
    /// Being done: the plugin and the action.
    running: Vec<(i32, String)>,
}

/// The signed-in user's server and key, while plugins are on.
fn owner() -> Option<(String, String)> {
    let state = Dispatch::<AppState>::global().get();
    if !state.server_details.as_ref().is_some_and(|d| d.plugins_enabled) {
        return None;
    }
    state.auth_details.as_ref().and_then(|a| Some((a.server_name.clone(), a.api_key.clone()?)))
}

/// Loads what plugins describe, unless that was done a moment ago. Does nothing while plugins
/// are off.
pub fn load_interfaces(anyway: bool) {
    let Some(owner) = owner() else { return };
    let dispatch = Dispatch::<PluginInterfaces>::global();
    let (known, now) = (dispatch.get(), js_sys::Date::now());
    let same = known.owner.as_ref() == Some(&owner);
    if !anyway && same && now - known.asked_at < MAX_AGE {
        return;
    }
    dispatch.reduce_mut(|s| {
        if !same {
            s.list = Rc::default();
        }
        s.owner = Some(owner.clone());
        s.asked_at = now;
    });
    spawn_local(async move {
        let found = call_get_plugin_interfaces(&owner.0, &owner.1).await;
        dispatch.reduce_mut(|s| {
            if s.owner.as_ref() != Some(&owner) {
                return;
            }
            match found {
                Ok(list) => s.list = Rc::new(list),
                Err(_) => s.asked_at = now - MAX_AGE + RETRY_AFTER,
            }
        });
    });
}

/// What is known of the plugins right now; empty while they are off.
#[hook]
pub fn use_interfaces() -> Rc<Vec<PluginInterface>> {
    let on = use_server_features().plugins;
    let mine = use_selector(|s: &AppState| s.auth_details.as_ref().and_then(|a| Some((a.server_name.clone(), a.api_key.clone()?))));
    let known = use_selector(|s: &PluginInterfaces| (s.owner.clone(), s.list.clone()));
    if on && known.0.is_some() && known.0 == *mine { known.1.clone() } else { Rc::default() }
}

/// Whether `action` is being done.
#[hook]
pub fn use_running(plugin_id: i32) -> Vec<String> {
    let running = use_selector_with_deps(
        |s: &PluginInterfaces, id: &i32| s.running.iter().filter(|(p, _)| p == id).map(|(_, a)| a.clone()).collect::<Vec<_>>(),
        plugin_id,
    );
    (*running).clone()
}

/// The app's icon for one of the names a plugin can choose from.
pub fn icon_class(name: Option<&str>) -> &'static str {
    match name.unwrap_or_default() {
        "speaker" => "ph-speaker-hifi",
        "tv" => "ph-television",
        "play" => "ph-play",
        "queue" => "ph-queue",
        "send" => "ph-paper-plane-tilt",
        "download" => "ph-download-simple",
        "upload" => "ph-upload-simple",
        "link" => "ph-link",
        "refresh" => "ph-arrows-clockwise",
        "check" => "ph-check",
        "star" => "ph-star",
        "heart" => "ph-heart",
        "bookmark" => "ph-bookmark-simple",
        "bell" => "ph-bell",
        "home" => "ph-house",
        "lightbulb" => "ph-lightbulb",
        "note" => "ph-note",
        "gear" => "ph-gear",
        "trash" => "ph-trash",
        _ => "ph-plug",
    }
}

/// How an action went, under the plugin's name.
pub(crate) fn outcome_text(i18n: &I18n, plugin: &str, outcome: &ActionOutcome) -> String {
    let said = outcome.message.as_deref().map(str::trim).filter(|m| !m.is_empty());
    let text = said.map(str::to_string).unwrap_or_else(|| {
        i18n.t(match (outcome.ok, outcome.reason.as_deref()) {
            (true, _) => "plugins.action_done",
            (_, Some("offline")) => "plugins.action_offline",
            (_, Some("timeout")) => "plugins.action_timeout",
            (_, Some("refused")) => "plugins.action_refused",
            (_, Some("gone")) => "plugins.action_gone",
            (_, Some("too_many")) => "plugins.action_too_many",
            _ => "plugins.action_failed",
        })
    });
    format!("{plugin}: {text}")
}

/// Does the action, after asking if the plugin wants that. A toast says how it went.
pub fn request_action(i18n: &Translations, requested: Requested) {
    if requested.action.confirm.as_deref().is_some_and(|c| !c.trim().is_empty()) {
        Dispatch::<PluginInterfaces>::global().reduce_mut(|s| s.asking = Some(requested));
    } else {
        perform(i18n.clone(), requested);
    }
}

fn perform(i18n: Translations, requested: Requested) {
    let Some((server, key)) = owner() else { return };
    let dispatch = Dispatch::<PluginInterfaces>::global();
    let Requested { plugin_id, plugin, action, target } = requested;
    let this = (plugin_id, action.id.clone());
    if dispatch.get().running.contains(&this) {
        return;
    }
    dispatch.reduce_mut(|s| s.running.push(this.clone()));
    // The plugin can take a while: say that it's being done.
    let waiting = format!("{plugin}: {}…", action.label);
    let slow = Timeout::new(1_000, move || toast_info(&Dispatch::global(), waiting));
    spawn_local(async move {
        let outcome = call_plugin_action(&server, &key, plugin_id, &action.id, target).await;
        drop(slow);
        let text = outcome_text(&i18n, &plugin, &outcome);
        if outcome.ok {
            toast_info(&Dispatch::global(), text);
        } else {
            toast_error(&Dispatch::global(), text);
        }
        dispatch.reduce_mut(|s| s.running.retain(|r| r != &this));
        // What it was asked there usually changes its status line.
        if target == ActionTarget::Settings {
            load_interfaces(true);
        }
    });
}

/// Asks before an action whose plugin wants that. Mounted once, over everything.
#[function_component(PluginConfirm)]
pub fn plugin_confirm() -> Html {
    let (i18n, _) = use_translation();
    let asking = use_selector(|s: &PluginInterfaces| s.asking.clone());
    let Some(requested) = (*asking).clone() else { return html! {} };
    let close = Callback::from(|_: ()| Dispatch::<PluginInterfaces>::global().reduce_mut(|s| s.asking = None));
    let on_confirm = {
        let (close, requested) = (close.clone(), requested.clone());
        Callback::from(move |_: ()| {
            close.emit(());
            perform(i18n.clone(), requested.clone());
        })
    };
    html! {
        <ConfirmModal
            title={requested.plugin}
            message={requested.action.confirm.map(AttrValue::from)}
            confirm_label={requested.action.label}
            icon={Some(AttrValue::Static(icon_class(requested.action.icon.as_deref())))}
            {on_confirm}
            on_close={close}
        />
    }
}

#[derive(Properties, PartialEq)]
pub struct PluginMenuItemsProps {
    pub target: ActionTarget,
    /// One was chosen: the menu can close.
    pub on_done: Callback<()>,
    /// Items came or went, so the menu has another height.
    #[prop_or_default]
    pub on_resize: Callback<usize>,
}

/// The plugins' actions at the end of an open menu, each plugin's under its name. The menu
/// doesn't wait for them.
#[function_component(PluginMenuItems)]
pub fn plugin_menu_items(props: &PluginMenuItemsProps) -> Html {
    let (i18n, _) = use_translation();
    let interfaces = use_interfaces();
    let on = use_server_features().plugins;
    use_effect_with(on, |_| load_interfaces(false));
    let count: usize = interfaces.iter().map(|p| p.actions_for(props.target.place()).count()).sum();
    use_effect_with((count, props.on_resize.clone()), |(count, on_resize)| on_resize.emit(*count));

    let item = |plugin: &PluginInterface, action: &PluginAction| {
        let requested = Requested { plugin_id: plugin.id, plugin: plugin.name.clone(), action: action.clone(), target: props.target };
        let (i18n, on_done) = (i18n.clone(), props.on_done.clone());
        let onclick = Callback::from(move |e: MouseEvent| {
            e.stop_propagation();
            request_action(&i18n, requested.clone());
            on_done.emit(());
        });
        html! {
            <li key={action.id.clone()}>
                <button type="button" class="dropdown-option plugin-menu-item" title={action.label.clone()} {onclick}>
                    <i class={classes!("ph", icon_class(action.icon.as_deref()))} aria-hidden="true"></i>
                    <span>{ &action.label }</span>
                </button>
            </li>
        }
    };
    html! {
        { for interfaces.iter().filter(|p| p.actions_for(props.target.place()).next().is_some()).map(|plugin| html! {
            <li class="plugin-menu-group" key={plugin.id}>
                <div class="plugin-menu-head">{ &plugin.name }</div>
                <ul aria-label={plugin.name.clone()}>{ for plugin.actions_for(props.target.place()).map(|a| item(plugin, a)) }</ul>
            </li>
        }) }
    }
}

#[derive(Properties, PartialEq)]
pub struct PluginMenuButtonProps {
    pub target: ActionTarget,
    pub class: AttrValue,
    /// Show the word next to the icon.
    #[prop_or_default]
    pub labelled: bool,
}

/// Where a page has a row of buttons instead of a menu: one that opens the plugins' actions.
/// Not there while there are none.
#[function_component(PluginMenuButton)]
pub fn plugin_menu_button(props: &PluginMenuButtonProps) -> Html {
    let (i18n, _) = use_translation();
    let interfaces = use_interfaces();
    let on = use_server_features().plugins;
    let open = use_state(|| None::<String>);
    let (button, menu) = (use_node_ref(), use_node_ref());
    use_effect_with(on, |_| load_interfaces(false));
    {
        let (is_open, open, button, menu) = (open.is_some(), open.clone(), button.clone(), menu.clone());
        use_effect_with(is_open, move |is_open| {
            let mut listeners = Vec::new();
            if let Some((window, document)) = is_open.then(window).flatten().and_then(|w| w.document().map(|d| (w, d))) {
                let capture = EventListenerOptions::run_in_capture_phase();
                let inside = move |e: &web_sys::Event| {
                    let at = e.target().and_then(|t| t.dyn_into::<Node>().ok());
                    [&button, &menu].iter().any(|r| r.get().is_some_and(|n| n.contains(at.as_ref())))
                };
                for event in ["pointerdown", "scroll"] {
                    let (open, inside) = (open.clone(), inside.clone());
                    listeners.push(EventListener::new_with_options(&window, event, capture, move |e| {
                        if !inside(e) {
                            open.set(None);
                        }
                    }));
                }
                listeners.push(EventListener::new(&document, "keydown", move |e| {
                    if e.dyn_ref::<KeyboardEvent>().is_some_and(|e| e.key() == "Escape") {
                        open.set(None);
                    }
                }));
            }
            move || drop(listeners)
        });
    }
    if !interfaces.iter().any(|p| p.actions_for(props.target.place()).next().is_some()) {
        return html! {};
    }

    let onclick = {
        let (open, button) = (open.clone(), button.clone());
        Callback::from(move |e: MouseEvent| {
            e.stop_propagation();
            open.set(if open.is_some() { None } else { button.cast::<HtmlElement>().and_then(|b| menu_place(&b)) });
        })
    };
    let title = i18n.t("plugins.title");
    let body = window().and_then(|w| w.document()).and_then(|d| d.body()).map(Element::from);
    html! {
        <>
            <button ref={button} type="button" class={props.class.clone()} title={title.clone()} aria-label={title.clone()}
                aria-haspopup="true" aria-expanded={open.is_some().to_string()} {onclick}>
                <i class="ph ph-plugs-connected"></i>
                if props.labelled { <span>{ title }</span> }
            </button>
            if let (Some(style), Some(body)) = ((*open).clone(), body) {
                { create_portal(html! {
                    <div ref={menu} class="ep-context-menu plugin-menu" {style}>
                        <ul class="ep-context-menu-list">
                            <PluginMenuItems target={props.target} on_done={let open = open.clone(); Callback::from(move |_: ()| open.set(None))} />
                        </ul>
                    </div>
                }, body) }
            }
        </>
    }
}

/// Under the button, or over it when it's low on the screen, and never past the sides.
fn menu_place(button: &HtmlElement) -> Option<String> {
    let at = button.get_bounding_client_rect();
    let height = window()?.inner_height().ok()?.as_f64()?;
    let (below, above) = (height - at.bottom(), at.top());
    let side = if below < 260.0 && above > below {
        format!("bottom: {:.0}px; max-height: {:.0}px;", height - above + 4.0, above - 12.0)
    } else {
        format!("top: {:.0}px; max-height: {:.0}px;", at.bottom() + 4.0, below - 12.0)
    };
    Some(format!("left: clamp(8px, {:.0}px, calc(100vw - 268px)); {side}", at.left()))
}
