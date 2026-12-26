//! The sidebar: every page, reachable with the mouse, Tab and the arrow keys.

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::t;
use crate::icons::{Fill, Ph};
use crate::ui::shell::Route;

const WIDTH: Pixels = px(232.);
const COLLAPSED_WIDTH: Pixels = px(60.);

pub fn width(collapsed: bool) -> Pixels {
    if collapsed { COLLAPSED_WIDTH } else { WIDTH }
}

/// One page in the sidebar.
pub struct Entry {
    pub route: Route,
    pub icon: Ph,
    pub label: &'static str,
    /// Shown at the end of the row when it isn't zero.
    pub count: i64,
}

type OnOpen = std::rc::Rc<dyn Fn(Route, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Sidebar {
    groups: Vec<(&'static str, Vec<Entry>)>,
    current: Route,
    collapsed: bool,
    user: SharedString,
    on_open: OnOpen,
}

impl Sidebar {
    pub fn new(
        groups: Vec<(&'static str, Vec<Entry>)>,
        current: Route,
        collapsed: bool,
        user: impl Into<SharedString>,
        on_open: impl Fn(Route, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            groups,
            current,
            collapsed,
            user: user.into(),
            on_open: std::rc::Rc::new(on_open),
        }
    }
}

fn entry(
    entry: Entry,
    active: bool,
    collapsed: bool,
    on_open: OnOpen,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let accent = crate::theme::accent(cx);
    let label = t(cx, entry.label);
    let icon: Icon = if active {
        Fill(entry.icon).into()
    } else {
        entry.icon.into()
    };
    let count = entry.count;
    let spoken: SharedString = if count > 0 {
        format!("{label}, {count}").into()
    } else {
        label.clone()
    };
    let tip = label.clone();
    let route = entry.route;
    h_flex()
        .id(entry.label)
        .relative()
        .h(px(34.))
        .w_full()
        .flex_shrink_0()
        .px_2p5()
        .gap_3()
        .when(collapsed, |row| row.justify_center().px_0())
        .rounded(theme.radius)
        .border_1()
        .border_color(transparent_black())
        .text_sm()
        .cursor_pointer()
        .tab_index(0)
        .role(Role::Link)
        .aria_label(spoken)
        .aria_selected(active)
        .key_context("SidebarEntry")
        .when(active, |row| {
            row.bg(theme.sidebar_accent)
                .text_color(theme.sidebar_accent_foreground)
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!active, |row| {
            row.text_color(theme.sidebar_foreground)
                .hover(|row| row.bg(theme.sidebar_accent.opacity(0.6)))
        })
        .focus_visible(|s| s.border_color(accent))
        .on_click(move |_, window, cx| on_open(route.clone(), window, cx))
        .child(icon.small().text_color(if active {
            accent
        } else {
            theme.sidebar_foreground.opacity(0.75)
        }))
        .when(!collapsed, |row| {
            row.child(div().flex_1().min_w_0().truncate().child(label))
                .when(count > 0, |row| {
                    row.child(
                        div()
                            .px_1p5()
                            .rounded_full()
                            .bg(accent.opacity(0.16))
                            .text_color(accent)
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if count > 999 {
                                "999+".to_string()
                            } else {
                                count.to_string()
                            }),
                    )
                })
        })
        .when(collapsed, |row| {
            row.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .when(count > 0, |row| {
                    row.child(
                        div()
                            .absolute()
                            .top(px(5.))
                            .right(px(7.))
                            .size(px(7.))
                            .rounded_full()
                            .bg(accent),
                    )
                })
        })
}

impl RenderOnce for Sidebar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let collapsed = self.collapsed;
        let mut list = v_flex()
            .id("sidebar-pages")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .gap_0p5();
        for (i, (title, entries)) in self.groups.into_iter().enumerate() {
            list = if collapsed {
                list.when(i > 0, |l| {
                    l.child(
                        div()
                            .my_2()
                            .mx_2()
                            .h(px(1.))
                            .flex_shrink_0()
                            .bg(theme.sidebar_border),
                    )
                })
            } else {
                list.child(
                    div()
                        .px_2p5()
                        .pt_3()
                        .pb_1()
                        .flex_shrink_0()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(t(cx, title)),
                )
            };
            for e in entries {
                let active = e.route == self.current;
                list = list.child(entry(e, active, collapsed, self.on_open.clone(), cx));
            }
        }
        v_flex()
            .id("sidebar")
            .h_full()
            .w(width(collapsed))
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .role(Role::Navigation)
            .child(
                h_flex()
                    .px_4()
                    .pt_3()
                    .pb_1()
                    .gap_2()
                    .when(collapsed, |h| h.justify_center().px_0())
                    .child(
                        img("images/logo.png")
                            .size(px(28.))
                            .rounded(px(6.))
                            .flex_shrink_0(),
                    )
                    .when(!collapsed, |h| {
                        h.child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::BOLD)
                                .child("PinePods"),
                        )
                    }),
            )
            .child(list)
            .child(
                h_flex()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .min_w_0()
                    .when(collapsed, |h| h.justify_center().px_0())
                    .border_t_1()
                    .border_color(theme.sidebar_border)
                    .child(Icon::new(Ph::UserCircle).text_color(theme.muted_foreground))
                    .when(!collapsed, |row| {
                        row.child(div().text_sm().truncate().child(self.user))
                    }),
            )
    }
}
