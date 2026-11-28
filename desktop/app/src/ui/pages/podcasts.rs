//! Every subscribed podcast as a grid of covers, with a filter.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use pinepods_core::api::Podcast;

use crate::i18n::{t, tn};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::ui::shell::Shell;
use crate::ui::{Loadable, empty, failed, page_header};

pub struct PodcastsPage {
    podcasts: Loadable<Vec<Podcast>>,
    filter: Entity<InputState>,
    shell: WeakEntity<Shell>,
    _task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl PodcastsPage {
    pub fn new(shell: WeakEntity<Shell>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "podcasts.filter")));
        let subscription = cx.subscribe_in(&filter, window, |_, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let mut page = Self {
            podcasts: Loadable::Loading,
            filter,
            shell,
            _task: None,
            _subscriptions: vec![subscription],
        };
        page.load(cx);
        page
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let api = cx.global::<Session>().api();
        let request = runtime::spawn(async move { api.get_podcasts().await });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |page, cx| {
                page.podcasts = match result {
                    Ok(Ok(mut podcasts)) => {
                        podcasts.sort_by_key(|p| p.podcastname.to_lowercase());
                        Loadable::Ready(podcasts)
                    }
                    Ok(Err(e)) => Loadable::Failed(e.to_string().into()),
                    Err(e) => Loadable::Failed(e.to_string().into()),
                };
                cx.notify();
            })
            .ok();
        }));
    }
}

impl Render for PodcastsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.filter.read(cx).value().to_lowercase();
        let count = match &self.podcasts {
            Loadable::Ready(p) => p.len(),
            _ => 0,
        };
        let header = page_header(t(cx, "nav.podcasts"), cx)
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(tn(cx, "podcasts.count", count as i64)),
            )
            .child(div().flex_1())
            .child(
                div().w(px(280.)).child(
                    Input::new(&self.filter)
                        .small()
                        .cleanable(true)
                        .prefix(Icon::new(Ph::MagnifyingGlass).small()),
                ),
            );

        let body = match &self.podcasts {
            Loadable::Loading => crate::ui::skeleton::podcast_grid(18, cx),
            Loadable::Failed(message) => failed(message, cx),
            Loadable::Ready(podcasts) if podcasts.is_empty() => empty(
                Ph::MicrophoneStage,
                t(cx, "empty.podcasts_title"),
                t(cx, "empty.podcasts_body"),
                cx,
            ),
            Loadable::Ready(podcasts) => {
                let shown = podcasts.iter().filter(|p| {
                    query.is_empty()
                        || p.podcastname.to_lowercase().contains(&query)
                        || p.author.to_lowercase().contains(&query)
                });
                div()
                    .id("podcast-grid")
                    .size_full()
                    .overflow_y_scroll()
                    .pb_8()
                    .child(h_flex().flex_wrap().items_start().gap_2().children(
                        shown.map(|p| super::home::podcast_card(p, self.shell.clone(), cx)),
                    ))
                    .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .px_8()
            .pt_6()
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
    }
}
