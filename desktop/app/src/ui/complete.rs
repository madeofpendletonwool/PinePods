//! Marking a podcast's episodes completed: all of them, or those before a day.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::date_picker::{DatePicker, DatePickerEvent, DatePickerState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::Podcast;

use crate::i18n::{t, tn};
use crate::ui::Loadable;
use crate::ui::request::{ask, http, load};

pub fn open(podcast: Podcast, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Complete::new(podcast, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(t(cx, "complete.title"))
            .w(px(460.))
            .child(view.clone())
    });
}

struct Complete {
    podcast: Podcast,
    before_day: bool,
    day: Entity<DatePickerState>,
    /// How many it would mark.
    count: Loadable<i64>,
    _count: Task<()>,
    _subscription: Subscription,
}

impl Complete {
    fn new(podcast: Podcast, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let day = cx.new(|cx| DatePickerState::new(window, cx));
        let _subscription = cx.subscribe(&day, |view, _, _: &DatePickerEvent, cx| view.count(cx));
        let mut view = Self {
            podcast,
            before_day: false,
            day,
            count: Loadable::Loading,
            _count: Task::ready(()),
            _subscription,
        };
        view.count(cx);
        view
    }

    /// The day chosen, or `None` for every episode. `Err` while there's still a day
    /// to choose.
    fn before(&self, cx: &App) -> Result<Option<String>, ()> {
        if !self.before_day {
            return Ok(None);
        }
        let day = self.day.read(cx).date_time().format("%Y-%m-%d");
        day.map(|d| Some(d.to_string())).ok_or(())
    }

    fn count(&mut self, cx: &mut Context<Self>) {
        self.count = Loadable::Loading;
        cx.notify();
        let Ok(before) = self.before(cx) else {
            self._count = Task::ready(());
            self.count = Loadable::Ready(0);
            return;
        };
        let http = http(cx);
        let id = self.podcast.podcastid;
        self._count = load(
            cx,
            async move { http.complete_podcast(id, before.as_deref(), true).await },
            |view: &mut Self, result, _| {
                view.count = match result {
                    Ok(n) => Loadable::Ready(n),
                    Err(e) => Loadable::Failed(e),
                }
            },
        );
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(before) = self.before(cx) else { return };
        let http = http(cx);
        let id = self.podcast.podcastid;
        window.close_dialog(cx);
        ask(
            window,
            cx,
            async move { http.complete_podcast(id, before.as_deref(), false).await },
            |count, window, cx| {
                window.push_notification(Notification::success(tn(cx, "complete.done", count)), cx);
                crate::ui::shell::reload_page(cx);
            },
        );
    }
}

impl Render for Complete {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = match &self.count {
            Loadable::Ready(n) => *n,
            _ => 0,
        };
        let summary = match &self.count {
            Loadable::Loading => t(cx, "account.loading"),
            Loadable::Failed(e) => e.clone(),
            Loadable::Ready(_) if self.before(cx).is_err() => t(cx, "complete.pick_day"),
            Loadable::Ready(0) => t(cx, "complete.nothing"),
            Loadable::Ready(n) => tn(cx, "complete.count", *n),
        };
        v_flex()
            .gap_4()
            .child(
                RadioGroup::vertical("complete-what")
                    .selected_index(Some(usize::from(self.before_day)))
                    .child(Radio::new("complete-all").label(t(cx, "complete.all")))
                    .child(Radio::new("complete-before").label(t(cx, "complete.before")))
                    .on_click(cx.listener(|view, index: &usize, _, cx| {
                        view.before_day = *index == 1;
                        view.count(cx);
                    })),
            )
            .when(self.before_day, |col| {
                col.child(DatePicker::new(&self.day).placeholder(t(cx, "complete.day")))
            })
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(summary),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("complete-cancel")
                            .label(t(cx, "common.cancel"))
                            .ghost()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("complete-ok")
                            .label(t(cx, "complete.confirm"))
                            .primary()
                            .disabled(count == 0)
                            .on_click(cx.listener(|view, _, window, cx| view.run(window, cx))),
                    ),
            )
    }
}
