//! The inbox count on the icon of the installed web app, where the browser can show one. Off until
//! turned on in the inbox settings, for this browser only.

use crate::components::labels::{refresh_inbox_count, use_signed_in, LabelState};
use gloo_events::EventListener;
use js_sys::{Function, Promise, Reflect};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{spawn_local, JsFuture};
use yew::prelude::*;
use yewdux::prelude::*;

const KEY: &str = "inbox_badge";

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

pub fn enabled() -> bool {
    storage().and_then(|s| s.get_item(KEY).ok().flatten()).as_deref() == Some("on")
}

fn navigator_fn(name: &str) -> Option<(web_sys::Navigator, Function)> {
    let navigator = web_sys::window()?.navigator();
    let f = Reflect::get(&navigator, &name.into()).ok()?.dyn_into::<Function>().ok()?;
    Some((navigator, f))
}

/// Whether this is the installed app, in a browser that can badge its icon.
pub fn available() -> bool {
    let installed = web_sys::window()
        .and_then(|w| w.match_media("(display-mode: standalone)").ok().flatten())
        .is_some_and(|m| m.matches());
    installed && navigator_fn("setAppBadge").is_some()
}

fn show(count: i64) {
    let call = if count > 0 { navigator_fn("setAppBadge") } else { navigator_fn("clearAppBadge") };
    let Some((navigator, f)) = call else { return };
    let result = if count > 0 { f.call1(&navigator, &JsValue::from_f64(count as f64)) } else { f.call0(&navigator) };
    if let Some(promise) = result.ok().and_then(|p| p.dyn_into::<Promise>().ok()) {
        spawn_local(async move {
            let _ = JsFuture::from(promise).await;
        });
    }
}

/// iPhones only badge an app that may send notifications.
async fn allowed() -> bool {
    let Some(window) = web_sys::window() else { return false };
    let on_iphone = Reflect::has(&window.navigator(), &"standalone".into()).unwrap_or(false);
    if !on_iphone || !Reflect::has(&window, &"Notification".into()).unwrap_or(false) {
        return true;
    }
    let Ok(asked) = web_sys::Notification::request_permission() else { return false };
    JsFuture::from(asked).await.is_ok_and(|answer| answer.as_string().as_deref() == Some("granted"))
}

/// Turn the badge on or off; `done` gets what it is now.
pub fn set_enabled(on: bool, done: Callback<bool>) {
    spawn_local(async move {
        let on = on && allowed().await;
        if let Some(s) = storage() {
            let _ = if on { s.set_item(KEY, "on") } else { s.remove_item(KEY) };
        }
        if on {
            show(Dispatch::<LabelState>::global().get().inbox_count.unwrap_or(0));
            refresh_inbox_count();
        } else {
            show(0);
        }
        done.emit(on);
    });
}

/// Keeps the badge at the inbox count. Mounted once.
#[function_component(AppBadge)]
pub fn app_badge() -> Html {
    let signed_in = use_signed_in();
    let count = use_selector(|s: &LabelState| s.inbox_count);
    use_effect_with((signed_in.is_some(), *count), |(signed_in, count)| {
        if !*signed_in {
            show(0);
        } else if let Some(count) = count.filter(|_| enabled()) {
            show(count);
        }
    });
    use_effect_with(signed_in.is_some(), |signed_in| {
        let listener = web_sys::window().and_then(|w| w.document()).filter(|_| *signed_in && available()).map(|document| {
            if enabled() {
                refresh_inbox_count();
            }
            // Opening the app and leaving it: the count may have changed elsewhere meanwhile.
            EventListener::new(&document, "visibilitychange", |_| {
                if enabled() {
                    refresh_inbox_count();
                }
            })
        });
        move || drop(listener)
    });
    html! {}
}
