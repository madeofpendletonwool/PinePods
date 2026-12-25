//! Every subscribed podcast as a grid of covers, to sort and narrow down.

use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::Podcast;
use pinepods_core::api::bulk::PodcastChanges;

use crate::i18n::{t, tf, tn};
use crate::icons::{Fill, Ph};
use crate::runtime;
use crate::session::Session;
use crate::settings::Settings;
use crate::ui::Labelled as _;
use crate::ui::form::{self, Field};
use crate::ui::podcast_settings::choice;
use crate::ui::request::{Outcome, http, notify_done, notify_error, send};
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
    /// The podcasts picked out, while picking.
    selected: Option<HashSet<i64>>,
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
            // `PINEPODS_DEV_SELECT=1,2` starts with these picked, for screenshots.
            selected: std::env::var("PINEPODS_DEV_SELECT")
                .ok()
                .map(|ids| ids.split(',').filter_map(|id| id.parse().ok()).collect()),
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

impl PodcastsPage {
    fn picked(&self) -> Vec<i64> {
        self.selected.iter().flatten().copied().collect()
    }

    fn stop_selecting(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        cx.notify();
    }

    fn change_picked(
        &mut self,
        changes: PodcastChanges,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids = self.picked();
        let http = http(cx);
        send(
            window,
            cx,
            async move { http.change_podcasts(&ids, &changes).await },
            |page: &mut Self, result, window, cx| {
                page.finished(result, "podcasts.changed", window, cx)
            },
        );
    }

    fn remove_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.picked();
        let http = http(cx);
        send(
            window,
            cx,
            async move { http.remove_podcasts(&ids).await },
            |page: &mut Self, result, window, cx| {
                page.finished(result, "podcasts.removed", window, cx)
            },
        );
    }

    fn finished(
        &mut self,
        result: Outcome<Vec<i64>>,
        done: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(_) => {
                self.selected = None;
                self.load(cx);
                notify_done(done, window, cx);
            }
            Err(e) => notify_error(e, window, cx),
        }
    }

    /// The bar over the grid while podcasts are being picked out.
    fn selection_bar(&self, shown: Vec<i64>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let count = self.selected.as_ref()?.len();
        let theme = cx.theme().clone();
        let accent = crate::theme::accent(cx);
        let action = |id: &'static str, icon: Ph, key: &str| {
            Button::new(id)
                .icon(icon)
                .label(t(cx, key))
                .ghost()
                .small()
                .disabled(count == 0)
        };
        let star = |on| PodcastChanges {
            favorite: Some(on),
            ..Default::default()
        };
        Some(
            h_flex()
                .w_full()
                .flex_wrap()
                .gap_1()
                .px_3()
                .py_2()
                .mb_3()
                .rounded(theme.radius_lg)
                .border_1()
                .border_color(accent.opacity(0.4))
                .bg(accent.opacity(0.08))
                .child(
                    Button::new("select-all")
                        .icon(Ph::CheckSquare)
                        .label(tn(cx, "select.count", count as i64))
                        .ghost()
                        .small()
                        .tooltip(t(cx, "select.all"))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            let all: HashSet<i64> = shown.iter().copied().collect();
                            let every = page.selected.as_ref() == Some(&all);
                            page.selected = Some(if every { HashSet::new() } else { all });
                            cx.notify();
                        })),
                )
                .child(div().w(px(1.)).h(px(18.)).mx_1().bg(theme.border))
                .child(
                    action("bulk-star", Ph::Star, "podcasts.favorite").on_click(cx.listener(
                        move |page, _, window, cx| page.change_picked(star(true), window, cx),
                    )),
                )
                .child(
                    action("bulk-unstar", Ph::Star, "podcasts.unfavorite").on_click(cx.listener(
                        move |page, _, window, cx| page.change_picked(star(false), window, cx),
                    )),
                )
                .child(
                    action("bulk-category", Ph::Tag, "podcasts.add_category").on_click(
                        cx.listener(|_, _, window, cx| {
                            let page = cx.entity().downgrade();
                            let fields = vec![Field::new(t(cx, "podcasts.category"), "")];
                            let title = t(cx, "podcasts.add_category");
                            form::open(
                                title,
                                None,
                                fields,
                                None,
                                window,
                                cx,
                                move |v, window, cx| {
                                    if v[0].is_empty() {
                                        return;
                                    }
                                    let changes = PodcastChanges {
                                        add_category: Some(v[0].clone()),
                                        ..Default::default()
                                    };
                                    page.update(cx, |page, cx| {
                                        page.change_picked(changes, window, cx)
                                    })
                                    .ok();
                                },
                            )
                        }),
                    ),
                )
                .child(
                    action(
                        "bulk-settings",
                        Ph::SlidersHorizontal,
                        "podcasts.bulk_settings",
                    )
                    .on_click(cx.listener(|page, _, window, cx| {
                        let count = page.picked().len();
                        open_settings(count, cx.entity().downgrade(), window, cx)
                    })),
                )
                .child(
                    action("bulk-remove", Ph::Trash, "podcasts.unsubscribe").on_click(cx.listener(
                        |page, _, window, cx| {
                            let count = page.picked().len();
                            let page = cx.entity().downgrade();
                            crate::ui::podcast_menu::confirm(
                                tf(cx, "podcasts.bulk_remove_title", &[("count", &count)]),
                                t(cx, "podcasts.bulk_remove_body"),
                                t(cx, "podcasts.unsubscribe"),
                                true,
                                window,
                                cx,
                                move |window, cx| {
                                    page.update(cx, |page, cx| page.remove_picked(window, cx))
                                        .ok();
                                },
                            )
                        },
                    )),
                )
                .child(div().flex_1())
                .child(
                    Button::new("select-done")
                        .label(t(cx, "podcast_settings.done"))
                        .ghost()
                        .small()
                        .on_click(cx.listener(|page, _, _, cx| page.stop_selecting(cx))),
                )
                .into_any_element(),
        )
    }
}

type SetChange = fn(&mut PodcastChanges, Option<bool>);
type GetChange = fn(&PodcastChanges) -> Option<bool>;

/// The settings that can be changed on several podcasts.
const BULK: [(&str, &str, GetChange, SetChange); 5] = [
    (
        "bulk-download",
        "podcasts.bulk_download",
        |c| c.auto_download,
        |c, on| c.auto_download = on,
    ),
    (
        "bulk-queue",
        "podcasts.bulk_queue",
        |c| c.auto_queue,
        |c, on| c.auto_queue = on,
    ),
    (
        "bulk-refresh",
        "podcasts.bulk_refresh",
        |c| c.auto_refresh,
        |c, on| c.auto_refresh = on,
    ),
    (
        "bulk-inbox",
        "podcasts.bulk_inbox",
        |c| c.inbox,
        |c, on| c.inbox = on,
    ),
    (
        "bulk-notify",
        "podcasts.bulk_notify",
        |c| c.notifications,
        |c, on| c.notifications = on,
    ),
];

struct BulkSettings {
    changes: PodcastChanges,
}

impl Render for BulkSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().gap_1().children(BULK.map(|(id, key, get, set)| {
            let current = get(&self.changes);
            let view = cx.entity().downgrade();
            const VALUES: [(Option<bool>, &str); 3] = [
                (None, "podcasts.no_change"),
                (Some(true), "podcasts.on"),
                (Some(false), "podcasts.off"),
            ];
            let choices = VALUES
                .iter()
                .map(|(value, key)| (t(cx, key), *value == current))
                .collect();
            h_flex()
                .py_1()
                .gap_4()
                .child(div().flex_1().text_sm().child(t(cx, key)))
                .child(choice(id, choices, move |i, _, cx| {
                    view.update(cx, |view, cx| {
                        set(&mut view.changes, VALUES[i].0);
                        cx.notify();
                    })
                    .ok();
                }))
        }))
    }
}

fn open_settings(count: usize, page: WeakEntity<PodcastsPage>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|_| BulkSettings {
        changes: PodcastChanges::default(),
    });
    window.open_dialog(cx, move |dialog, _, cx| {
        let (view_ok, page) = (view.clone(), page.clone());
        dialog
            .title(tf(cx, "podcasts.bulk_settings_title", &[("count", &count)]))
            .w(px(480.))
            .child(view.clone())
            .footer(
                DialogFooter::new().child(
                    Button::new("bulk-apply")
                        .label(t(cx, "podcasts.apply"))
                        .primary()
                        .on_click(move |_, window, cx| {
                            let changes = view_ok.read(cx).changes.clone();
                            window.close_dialog(cx);
                            if changes != PodcastChanges::default() {
                                page.update(cx, |page, cx| page.change_picked(changes, window, cx))
                                    .ok();
                            }
                        }),
                ),
            )
    });
}

type OnPick = Rc<dyn Fn(i64, &mut App)>;

/// Covers a card while picking: a click picks it instead of opening it.
fn pick_cover(podcast: &Podcast, on: bool, pick: OnPick, cx: &App) -> impl IntoElement {
    let id = podcast.podcastid;
    let accent = crate::theme::accent(cx);
    div()
        .id(("pick-podcast", id as u64))
        .absolute()
        .inset_0()
        .occlude()
        .cursor_pointer()
        .rounded(cx.theme().radius_lg)
        .border_2()
        .border_color(if on { accent } else { transparent_black() })
        .when(on, |card| card.bg(accent.opacity(0.15)))
        .role(Role::CheckBox)
        .tab_index(0)
        .aria_label(tf(cx, "podcasts.pick", &[("name", &podcast.podcastname)]))
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .on_click(move |_, _, cx| pick(id, cx))
        .child(
            div()
                .absolute()
                .top_3()
                .right_3()
                .size(px(26.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(if on { accent } else { black().opacity(0.45) })
                .border_1()
                .border_color(white().opacity(0.7))
                .when(on, |dot| {
                    dot.child(Icon::new(Ph::Check).small().text_color(white()))
                }),
        )
}

/// Rows of covers, drawing only those in view.
fn grid(
    podcasts: Vec<Podcast>,
    picking: Option<(HashSet<i64>, OnPick)>,
    shell: WeakEntity<Shell>,
    cx: &App,
) -> AnyElement {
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
                        div()
                            .relative()
                            .h(card + px(48.))
                            .child(super::home::podcast_card(p, card, shell.clone(), cx))
                            .children(picking.as_ref().map(|(picked, pick)| {
                                pick_cover(p, picked.contains(&p.podcastid), pick.clone(), cx)
                            }))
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
            .child(
                Button::new("select-podcasts")
                    .icon(Ph::CheckSquare)
                    .ghost()
                    .small()
                    .labelled(t(cx, "podcasts.select"))
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.selected = match page.selected {
                            Some(_) => None,
                            None => Some(HashSet::new()),
                        };
                        cx.notify();
                    })),
            )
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

        let mut on_screen = Vec::new();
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
                on_screen = shown.iter().map(|p| p.podcastid).collect();
                if shown.is_empty() {
                    empty(
                        Ph::MagnifyingGlass,
                        t(cx, "search.no_results_title"),
                        t(cx, "search.no_results_body"),
                        cx,
                    )
                } else {
                    let picking = self.selected.clone().map(|picked| {
                        let page = cx.entity().downgrade();
                        let pick: OnPick = Rc::new(move |id, cx| {
                            page.update(cx, |page, cx| {
                                if let Some(picked) = &mut page.selected
                                    && !picked.remove(&id)
                                {
                                    picked.insert(id);
                                }
                                cx.notify();
                            })
                            .ok();
                        });
                        (picked, pick)
                    });
                    grid(shown, picking, self.shell.clone(), cx)
                }
            }
        };
        v_flex()
            .size_full()
            .px_8()
            .pt_6()
            .child(header)
            .children(self.selection_bar(on_screen, cx))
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
