//! Requests from views: run on the Tokio runtime, failures shown as a notification.

use std::future::Future;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use pinepods_core::api::{ApiResult, HttpApi};

use crate::i18n::t;
use crate::runtime;
use crate::session::Session;

/// The signed-in account's API client.
pub fn http(cx: &App) -> HttpApi {
    cx.global::<Session>().api().http().clone()
}

/// Runs `request` for anything that isn't a view of its own: `done` gets what it
/// answered, a failure becomes a notification.
pub fn ask<T: Send + 'static>(
    window: &mut Window,
    cx: &mut App,
    request: impl Future<Output = ApiResult<T>> + Send + 'static,
    done: impl FnOnce(T, &mut Window, &mut App) + 'static,
) {
    let request = runtime::spawn(request);
    window
        .spawn(cx, async move |cx| {
            let result = outcome(request.await);
            cx.update(|window, cx| match result {
                Ok(value) => done(value, window, cx),
                Err(e) => notify_error(e, window, cx),
            })
            .ok();
        })
        .detach();
}

pub fn notify_error(error: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification(
        Notification::error(error.into()).title(t(cx, "common.something_went_wrong")),
        cx,
    );
}

pub fn notify_done(key: &str, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::success(t(cx, key)), cx);
}

/// A request's outcome, with Tokio's join error folded in.
pub type Outcome<T> = Result<T, SharedString>;

pub fn outcome<T>(result: anyhow::Result<ApiResult<T>>) -> Outcome<T> {
    match result {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e)) => Err(e.to_string().into()),
        Err(e) => Err(e.to_string().into()),
    }
}

/// Runs `request` on Tokio and hands the outcome to `done` on this view; for loading
/// what a section shows.
pub fn load<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    request: impl Future<Output = ApiResult<T>> + Send + 'static,
    done: impl FnOnce(&mut V, Outcome<T>, &mut Context<V>) + 'static,
) -> Task<()> {
    let request = runtime::spawn(request);
    cx.spawn(async move |this, cx| {
        let result = outcome(request.await);
        this.update(cx, |view, cx| {
            done(view, result, cx);
            cx.notify();
        })
        .ok();
    })
}

/// Like [`load`], for changes: `done` gets the window, to show a notification.
pub fn send<V: 'static, T: Send + 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
    request: impl Future<Output = ApiResult<T>> + Send + 'static,
    done: impl FnOnce(&mut V, Outcome<T>, &mut Window, &mut Context<V>) + 'static,
) {
    let request = runtime::spawn(request);
    cx.spawn_in(window, async move |this, cx| {
        let result = outcome(request.await);
        this.update_in(cx, |view, window, cx| {
            done(view, result, window, cx);
            cx.notify();
        })
        .ok();
    })
    .detach();
}
