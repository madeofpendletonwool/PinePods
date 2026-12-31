//! The About window: the logo, the version, the server and where to find more.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{APP_ID, DOCS, SOURCE, WEBSITE};
use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::session::Session;

struct AboutWindow(AnyWindowHandle);

impl Global for AboutWindow {}

/// Opens the About window, or brings it forward if it's open.
pub fn open(cx: &mut App) {
    if let Some(window) = cx.try_global::<AboutWindow>().map(|w| w.0)
        && cx.windows().contains(&window)
    {
        window
            .update(cx, |_, window, _| window.activate_window())
            .ok();
        cx.activate(true);
        return;
    }
    let mut options = TitleBar::window_options();
    options.window_bounds = Some(WindowBounds::centered(None, size(px(360.), px(400.)), cx));
    options.is_resizable = false;
    options.is_minimizable = false;
    options.app_id = Some(APP_ID.into());
    match gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| AboutView)) {
        Ok((window, _)) => cx.set_global(AboutWindow(window)),
        Err(e) => tracing::warn!("couldn't open the About window: {e:#}"),
    }
    cx.activate(true);
}

struct AboutView;

impl Render for AboutView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_window_title(&t(cx, "about.title"));
        let server = cx.try_global::<Session>().map(|s| s.server().to_string());
        let muted = cx.theme().muted_foreground;
        let link = |id: &'static str, icon: Ph, key: &str, url: &'static str, cx: &App| {
            Button::new(id)
                .icon(icon)
                .label(t(cx, key))
                .small()
                .ghost()
                .on_click(move |_, _, cx| cx.open_url(url))
        };
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .font_family(crate::theme::FONT_FAMILY)
            .child(TitleBar::new())
            .child(
                v_flex()
                    .flex_1()
                    .items_center()
                    .px_8()
                    .pt_2()
                    .pb_6()
                    .gap_1()
                    .child(img("images/logo.png").size(px(88.)).rounded(px(20.)).mb_3())
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .child("PinePods"),
                    )
                    .child(div().text_sm().text_color(muted).child(tf(
                        cx,
                        "about.version",
                        &[("version", &env!("CARGO_PKG_VERSION"))],
                    )))
                    .when_some(server, |col, server| {
                        col.child(
                            div()
                                .max_w_full()
                                .text_sm()
                                .text_color(muted)
                                .truncate()
                                .child(tf(cx, "about.server", &[("server", &server)])),
                        )
                    })
                    .child(
                        div()
                            .pt_4()
                            .text_sm()
                            .text_center()
                            .child(t(cx, "about.tagline")),
                    )
                    .child(div().flex_1())
                    .child(
                        h_flex()
                            .gap_1()
                            .child(link("website", Ph::Globe, "about.website", WEBSITE, cx))
                            .child(link("docs", Ph::BookOpen, "about.docs", DOCS, cx))
                            .child(link("source", Ph::GithubLogo, "about.source", SOURCE, cx)),
                    )
                    .child(
                        div()
                            .pt_3()
                            .text_xs()
                            .text_center()
                            .text_color(muted)
                            .child(t(cx, "about.license")),
                    ),
            )
    }
}
