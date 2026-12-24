//! Every subscribed podcast as a grid of covers, to sort and narrow down.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::Podcast;

use crate::i18n::{t, tn};
use crate::icons::{Fill, Ph};
use crate::runtime;
use crate::session::Session;
use crate::settings::Settings;
use crate::ui::Labelled as _;
use crate::ui::podcast_settings::choice;
use crate::ui::shell::Shell;
use crate::ui::{Loadable, empty, failed, page_header};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sort {
    Name,
    Newest,
    Unplayed,
    MostPlayed,
}

const SORTS: [(Sort, &str, &str); 4] = [
    (Sort::Name, "name", "podcasts.sort_name"),
    (Sort::Newest, "newest", "podcasts.sort_newest"),
    (Sort::Unplayed, "unplayed", "podcasts.sort_unplayed"),
    (Sort::MostPlayed, "played", "podcasts.sort_played"),
];

/// Sorts podcasts already in alphabetical order; ties stay that way.
fn sort(podcasts: &mut [Podcast], by: Sort) {
    match by {
        Sort::Name => podcasts.sort_by_key(|p| p.podcastname.to_lowercase()),
        Sort::Newest => podcasts.sort_by(|a, b| b.newest_episode_date.cmp(&a.newest_episode_date)),
        Sort::Unplayed => {
            podcasts.sort_by_key(|p| std::cmp::Reverse(p.unplayed_count.unwrap_or(0)))
        }
        Sort::MostPlayed => podcasts.sort_by_key(|p| std::cmp::Reverse(p.play_count)),
    }
}

fn saved_sort(cx: &App) -> Sort {
    let name = cx.global::<Settings>().podcast_sort.clone();
    SORTS
        .iter()
        .find(|(_, n, _)| Some(*n) == name.as_deref())
        .map_or(Sort::Name, |(sort, _, _)| *sort)
}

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
                        sort(&mut podcasts, Sort::Name);
                        sort(&mut podcasts, saved_sort(cx));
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

impl PodcastsPage {
    fn sort_by(&mut self, i: usize, cx: &mut Context<Self>) {
        let (by, name, _) = SORTS[i];
        Settings::update(cx, |s| {
            s.podcast_sort = (by != Sort::Name).then(|| name.to_string())
        });
        if let Loadable::Ready(podcasts) = &mut self.podcasts {
            sort(podcasts, Sort::Name);
            sort(podcasts, by);
        }
        cx.notify();
    }
}

/// Rows of covers, drawing only those in view.
fn grid(podcasts: Vec<Podcast>, shell: WeakEntity<Shell>, cx: &App) -> AnyElement {
    let gap = px(8.);
    // The covers line up with the page's title; their hover background reaches past it.
    let width = crate::ui::grid::page_width(cx) + px(16.);
    let (columns, card) = crate::ui::grid::columns(width, px(168.), gap);
    let rows = podcasts.len().div_ceil(columns);
    uniform_list("podcast-grid", rows, move |range, _, cx| {
        range
            .map(|row| {
                let from = row * columns;
                let to = (from + columns).min(podcasts.len());
                h_flex()
                    .items_start()
                    .gap(gap)
                    .pb_2()
                    .children(podcasts[from..to].iter().map(|p| {
                        div().h(card + px(48.)).child(super::home::podcast_card(
                            p,
                            card,
                            shell.clone(),
                            cx,
                        ))
                    }))
            })
            .collect::<Vec<_>>()
    })
    .size_full()
    .into_any_element()
}

impl Render for PodcastsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.filter.read(cx).value().to_lowercase();
        let count = match &self.podcasts {
            Loadable::Ready(p) => p.len(),
            _ => 0,
        };
        let current = saved_sort(cx);
        let page = cx.entity().downgrade();
        let sorts = SORTS
            .iter()
            .map(|(s, _, key)| (t(cx, key), *s == current))
            .collect();
        let any_favorites =
            matches!(&self.podcasts, Loadable::Ready(p) if p.iter().any(|p| p.is_favorite));
        let only_favorites = any_favorites && cx.global::<Settings>().only_favorites;
        let header = page_header(t(cx, "nav.podcasts"), cx)
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(tn(cx, "podcasts.count", count as i64)),
            )
            .child(div().flex_1())
            .child(
                Button::new("add-link")
                    .icon(Ph::Link)
                    .label(t(cx, "add_link.open"))
                    .ghost()
                    .small()
                    .on_click(|_, window, cx| crate::ui::add_link::open(None, window, cx)),
            )
            .when(any_favorites, |row| {
                let star = Button::new("only-favorites").ghost().small();
                row.child(
                    if only_favorites {
                        star.icon(Icon::from(Fill(Ph::Star)).text_color(cx.theme().warning))
                    } else {
                        star.icon(Ph::Star)
                    }
                    .labelled(t(cx, "podcasts.only_favorites"))
                    .on_click(|_, _, cx| {
                        Settings::update(cx, |s| s.only_favorites = !s.only_favorites);
                        cx.refresh_windows();
                    }),
                )
            })
            .child(choice("podcast-sort", sorts, move |i, _, cx| {
                page.update(cx, |page, cx| page.sort_by(i, cx)).ok();
            }))
            .child(
                div().w(px(240.)).child(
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
                let shown: Vec<Podcast> = podcasts
                    .iter()
                    .filter(|p| {
                        (!only_favorites || p.is_favorite)
                            && (query.is_empty()
                                || p.podcastname.to_lowercase().contains(&query)
                                || p.author.to_lowercase().contains(&query))
                    })
                    .cloned()
                    .collect();
                if shown.is_empty() {
                    empty(
                        Ph::MagnifyingGlass,
                        t(cx, "search.no_results_title"),
                        t(cx, "search.no_results_body"),
                        cx,
                    )
                } else {
                    grid(shown, self.shell.clone(), cx)
                }
            }
        };
        v_flex()
            .size_full()
            .px_8()
            .pt_6()
            .child(header)
            .child(div().flex_1().min_h_0().mx(px(-8.)).child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::{Podcast, Sort, sort};

    #[test]
    fn sorts_with_ties_by_name() {
        let podcast = |name: &str, newest: &str, unplayed| Podcast {
            podcastname: name.into(),
            newest_episode_date: newest.into(),
            unplayed_count: Some(unplayed),
            ..Default::default()
        };
        let mut list = vec![
            podcast("beta", "2026-01-01", 3),
            podcast("Alpha", "2026-01-01", 1),
            podcast("gamma", "2026-02-01", 3),
        ];
        let names = |list: &[Podcast]| -> Vec<String> {
            list.iter().map(|p| p.podcastname.clone()).collect()
        };
        sort(&mut list, Sort::Name);
        assert_eq!(names(&list), ["Alpha", "beta", "gamma"]);
        sort(&mut list, Sort::Newest);
        assert_eq!(names(&list), ["gamma", "Alpha", "beta"]);
        sort(&mut list, Sort::Name);
        sort(&mut list, Sort::Unplayed);
        assert_eq!(names(&list), ["beta", "gamma", "Alpha"]);
    }
}
