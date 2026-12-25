//! What the app does on this computer: starting, closing, notifications, the mini
//! player and media keys.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::v_flex;
use gpui_kit::*;

use super::{group, notify_error, row};
use crate::i18n::t;
use crate::icons::Ph;
use crate::platform::{autostart, mini};
use crate::settings::Settings;

pub struct DesktopSection {
    starts_with_computer: bool,
}

impl DesktopSection {
    pub fn new() -> Self {
        Self {
            starts_with_computer: autostart::is_on(),
        }
    }
}

/// A switch for one of this computer's settings.
fn switch(id: &'static str, on: bool, set: fn(&mut Settings, bool)) -> Switch {
    Switch::new(id).checked(on).on_click(move |checked, _, cx| {
        let on = *checked;
        Settings::update(cx, |s| set(s, on));
        cx.refresh_windows();
    })
}

impl Render for DesktopSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = cx.global::<Settings>().clone();
        v_flex()
            .child(
                group(t(cx, "desktop.window"), cx)
                    .child(row(
                        t(cx, "desktop.start_with_computer"),
                        Some(t(cx, "desktop.start_with_computer_body")),
                        Switch::new("start-with-computer")
                            .checked(self.starts_with_computer)
                            .on_click(cx.listener(|view, on: &bool, window, cx| {
                                match autostart::set(*on) {
                                    Ok(()) => view.starts_with_computer = *on,
                                    Err(e) => notify_error(format!("{e:#}"), window, cx),
                                }
                                cx.notify();
                            })),
                        cx,
                    ))
                    .child(row(
                        t(cx, "settings.keep_playing"),
                        Some(t(cx, "settings.keep_playing_description")),
                        switch("keep-playing", settings.keep_playing_on_close, |s, on| {
                            s.keep_playing_on_close = on
                        }),
                        cx,
                    ))
                    .child(row(
                        t(cx, "mini.title"),
                        Some(t(cx, "mini.body")),
                        Button::new("open-mini")
                            .icon(Ph::PictureInPicture)
                            .label(t(cx, "mini.open"))
                            .small()
                            .outline()
                            .on_click(|_, _, cx| mini::open(cx)),
                        cx,
                    ))
                    .child(row(
                        t(cx, "settings.media_keys"),
                        Some(t(cx, "settings.media_keys_description")),
                        switch("media-keys", settings.media_keys, |s, on| s.media_keys = on),
                        cx,
                    )),
            )
            .child(
                group(t(cx, "desktop.notifications"), cx)
                    .child(row(
                        t(cx, "desktop.notify_new"),
                        Some(t(cx, "desktop.notify_new_body")),
                        switch("notify-new", settings.notify_new_episodes, |s, on| {
                            s.notify_new_episodes = on
                        }),
                        cx,
                    ))
                    .child(row(
                        t(cx, "desktop.notify_downloads"),
                        None,
                        switch("notify-downloads", settings.notify_downloads, |s, on| {
                            s.notify_downloads = on
                        }),
                        cx,
                    )),
            )
            .children(crate::log_file::path().map(|path| {
                group(t(cx, "desktop.log"), cx).child(row(
                    t(cx, "desktop.log_file"),
                    Some(t(cx, "desktop.log_body")),
                    Button::new("show-log")
                        .icon(Ph::FolderOpen)
                        .label(t(cx, "downloads.open_folder"))
                        .small()
                        .outline()
                        .on_click(move |_, _, cx| cx.reveal_path(&path)),
                    cx,
                ))
            }))
    }
}
