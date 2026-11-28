//! About this app.

use gpui_kit::component::button::Button;
use gpui_kit::component::{Sizable as _, v_flex};
use gpui_kit::*;

use super::row;
use crate::i18n::{t, tf};
use crate::icons::Ph;

pub struct AboutSection;

impl Render for AboutSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().gap_3().pt_4().child(row(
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
    }
}
