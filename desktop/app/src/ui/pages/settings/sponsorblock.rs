//! Which parts of YouTube videos to skip, from SponsorBlock. Nothing shows when the
//! server has it turned off.

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::SponsorBlock;

use super::{group, load, notify_error, row, send};
use crate::i18n::t;
use crate::ui::request::http;

const CATEGORIES: [&str; 9] = [
    "sponsor",
    "selfpromo",
    "interaction",
    "intro",
    "outro",
    "preview",
    "hook",
    "filler",
    "music_offtopic",
];

pub struct SponsorBlockRows {
    settings: Option<SponsorBlock>,
    _load: Task<()>,
}

impl SponsorBlockRows {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let http = http(cx);
        let _load = load(
            cx,
            async move { http.sponsorblock().await },
            |rows: &mut Self, result, _| rows.settings = result.ok().filter(|s| s.available),
        );
        Self {
            settings: None,
            _load,
        }
    }

    fn save(&mut self, wanted: SponsorBlock, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.settings.replace(wanted.clone());
        cx.notify();
        let http = http(cx);
        send(
            window,
            cx,
            async move { http.set_sponsorblock(&wanted).await },
            move |rows: &mut Self, result, window, cx| {
                if let Err(e) = result {
                    rows.settings = before;
                    notify_error(e, window, cx);
                }
            },
        );
    }
}

impl Render for SponsorBlockRows {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(settings) = self.settings.clone() else {
            return div().into_any_element();
        };
        let (accent, border) = (crate::theme::accent(cx), cx.theme().border);
        let switch = {
            let settings = settings.clone();
            Switch::new("sponsorblock")
                .checked(settings.enabled)
                .on_click(cx.listener(move |rows, on: &bool, window, cx| {
                    let wanted = SponsorBlock {
                        enabled: *on,
                        ..settings.clone()
                    };
                    rows.save(wanted, window, cx)
                }))
        };
        group(t(cx, "sponsorblock.title"), cx)
            .child(row(
                t(cx, "sponsorblock.skip"),
                Some(t(cx, "sponsorblock.skip_body")),
                switch,
                cx,
            ))
            .when(settings.enabled, |col| {
                col.child(
                    v_flex()
                        .gap_3()
                        .ml_4()
                        .pl_4()
                        .border_l_2()
                        .border_color(accent.opacity(0.4).blend(border.opacity(0.2)))
                        .children(CATEGORIES.map(|category| {
                            let on = settings.categories.iter().any(|c| c == category);
                            let settings = settings.clone();
                            Checkbox::new(category)
                                .checked(on)
                                .label(t(cx, &format!("sponsorblock.{category}")))
                                .on_click(cx.listener(move |rows, on: &bool, window, cx| {
                                    let mut wanted = settings.clone();
                                    wanted.categories.retain(|c| c != category);
                                    if *on {
                                        wanted.categories.push(category.to_string());
                                    }
                                    rows.save(wanted, window, cx)
                                }))
                        })),
                )
            })
            .into_any_element()
    }
}
