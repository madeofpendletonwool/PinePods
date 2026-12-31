//! About this app.

use gpui_kit::component::button::Button;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Sizable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::row;
use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::settings::Settings;

pub struct AboutSection;

impl Render for AboutSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let check_for_updates = cx.global::<Settings>().check_for_updates;
        v_flex()
            .gap_3()
            .pt_4()
            .child(row(
                "PinePods Desktop".into(),
                Some(tf(
                    cx,
                    "settings.version",
                    &[("version", &env!("CARGO_PKG_VERSION"))],
                )),
                Button::new("about")
                    .icon(Ph::Info)
                    .label(t(cx, "settings.about_open"))
                    .small()
                    .outline()
                    .on_click(|_, _, cx| crate::platform::about::open(cx)),
                cx,
            ))
            .when(crate::platform::updates::supported(), |s| {
                s.child(row(
                    t(cx, "settings.check_updates"),
                    Some(t(cx, "settings.check_updates_description")),
                    Switch::new("check-updates")
                        .checked(check_for_updates)
                        .on_click(|checked, _, cx| {
                            let on = *checked;
                            Settings::update(cx, |s| s.check_for_updates = on);
                            cx.refresh_windows();
                        }),
                    cx,
                ))
            })
    }
}
