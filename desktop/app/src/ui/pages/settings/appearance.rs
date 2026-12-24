//! Theme, motion, language, and which pages the sidebar shows and opens on.

use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{CustomTheme, ThemeSettings};
use pinepods_core::theme::{BUILTIN, Tokens};

use super::clock::ClockRows;
use super::{api, group, load, notify_error, row, send};
use crate::i18n::{self, LANGUAGE_NAMES, t};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::settings::Settings;
use crate::ui::podcast_settings::choice;
use crate::ui::request::http;
use crate::ui::shell;

pub struct AppearanceSection {
    custom_themes: Vec<CustomTheme>,
    /// The light and dark pair; `None` on servers without them.
    pair: Option<ThemeSettings>,
    clock: Entity<ClockRows>,
    _task: Task<()>,
    _pair: Task<()>,
}

impl AppearanceSection {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let _task = load(
            cx,
            {
                let api = api(cx);
                async move { api.get_custom_themes().await }
            },
            |section: &mut Self, themes, _| section.custom_themes = themes.unwrap_or_default(),
        );
        let http = http(cx);
        let _pair = load(
            cx,
            async move { http.theme_settings().await },
            |section: &mut Self, settings, _| {
                section.pair = settings.ok().filter(|s| s.match_system.is_some())
            },
        );
        Self {
            custom_themes: Vec::new(),
            pair: None,
            clock: cx.new(ClockRows::new),
            _pair,
            _task,
        }
    }
}

impl AppearanceSection {
    /// Saves how the theme follows the system, and shows the one it leads to.
    fn follow(
        &mut self,
        on: Option<bool>,
        light: Option<String>,
        dark: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pair) = &mut self.pair else { return };
        let before = pair.clone();
        if on.is_some() {
            pair.match_system = on;
        }
        if light.is_some() {
            pair.light_theme = light.clone();
        }
        if dark.is_some() {
            pair.dark_theme = dark.clone();
        }
        cx.notify();
        let http = http(cx);
        send(
            window,
            cx,
            async move {
                http.set_theme_settings(on, light.as_deref(), dark.as_deref())
                    .await
            },
            move |section: &mut Self, result, window, cx| match result {
                Ok(()) => crate::ui::root::load_theme(cx),
                Err(e) => {
                    section.pair = Some(before);
                    notify_error(e, window, cx);
                }
            },
        );
    }

    /// A drop-down with every light, or every dark, theme.
    fn theme_menu(&self, dark: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut names: Vec<String> = BUILTIN
            .iter()
            .filter(|t| t.is_dark() == dark)
            .map(|t| t.name.to_string())
            .collect();
        names.extend(
            self.custom_themes
                .iter()
                .filter(|c| Tokens::from_custom(c).is_some_and(|t| t.is_dark() == dark))
                .map(|c| c.name.clone()),
        );
        let settings = ThemeSettings {
            match_system: Some(true),
            ..self.pair.clone().unwrap_or_default()
        };
        let current = crate::theme::chosen(&settings, dark).to_string();
        if !names.contains(&current) {
            names.push(current.clone());
        }
        let page = cx.entity().downgrade();
        let choices = names
            .iter()
            .map(|n| (n.clone().into(), *n == current))
            .collect();
        choice(
            if dark { "dark-theme" } else { "light-theme" },
            choices,
            move |i, window, cx| {
                let name = Some(names[i].clone());
                let (light, dark) = if dark { (None, name) } else { (name, None) };
                page.update(cx, |section, cx| {
                    section.follow(None, light, dark, window, cx)
                })
                .ok();
            },
        )
    }
}

/// Saves the theme to the account, so the web and mobile apps follow.
fn save_theme(name: String, cx: &mut App) {
    let api = cx.global::<Session>().api();
    cx.background_spawn(runtime::spawn(async move {
        if let Err(e) = api.set_theme(&name).await {
            tracing::warn!("couldn't save the theme: {e}");
        }
    }))
    .detach();
}

fn swatch(
    id: impl Into<ElementId>,
    name: SharedString,
    tokens: &Tokens,
    selected: bool,
    cx: &App,
) -> Stateful<Div> {
    let color = |hex: u32| -> Hsla { rgb(hex).into() };
    v_flex()
        .id(id)
        .w(px(132.))
        .gap_2()
        .p_2()
        .rounded(cx.theme().radius_lg)
        .border_2()
        .border_color(if selected {
            crate::theme::accent(cx)
        } else {
            gpui_kit::transparent_black()
        })
        .cursor_pointer()
        .hover(|s| s.bg(cx.theme().list_hover))
        .child(
            v_flex()
                .h(px(64.))
                .rounded(cx.theme().radius)
                .overflow_hidden()
                .border_1()
                .border_color(cx.theme().border)
                .bg(color(tokens.background))
                .p_2()
                .gap_1()
                .child(
                    div()
                        .h(px(6.))
                        .w(px(56.))
                        .rounded_full()
                        .bg(color(tokens.text)),
                )
                .child(
                    div()
                        .h(px(6.))
                        .w(px(36.))
                        .rounded_full()
                        .bg(color(tokens.text_secondary)),
                )
                .child(div().flex_1())
                .child(
                    h_flex()
                        .gap_1()
                        .child(div().size(px(12.)).rounded_full().bg(color(tokens.button)))
                        .child(
                            div()
                                .h(px(4.))
                                .flex_1()
                                .rounded_full()
                                .bg(color(tokens.prog_bar)),
                        ),
                ),
        )
        .child(div().text_xs().truncate().child(name))
}

/// "Open on": the last page, or a sidebar page.
fn start_page_button(cx: &App) -> impl IntoElement {
    let current = cx.global::<Settings>().start_page.clone();
    let pages = shell::nav_pages();
    let label = current
        .as_deref()
        .and_then(|name| pages.iter().find(|(route, _)| route.name() == Some(name)))
        .map_or_else(|| t(cx, "settings.start_last_page"), |(_, key)| t(cx, key));
    Button::new("start-page")
        .label(label)
        .small()
        .outline()
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, cx| {
            let current = cx.global::<Settings>().start_page.clone();
            let mut menu = menu.item(
                PopupMenuItem::new(t(cx, "settings.start_last_page"))
                    .checked(current.is_none())
                    .on_click(|_, _, cx| {
                        Settings::update(cx, |s| s.start_page = None);
                        cx.refresh_windows();
                    }),
            );
            for (route, key) in shell::nav_pages() {
                let Some(name) = route.name() else { continue };
                menu = menu.item(
                    PopupMenuItem::new(t(cx, key))
                        .checked(current.as_deref() == Some(name))
                        .on_click(move |_, _, cx| {
                            Settings::update(cx, |s| s.start_page = Some(name.to_string()));
                            cx.refresh_windows();
                        }),
                );
            }
            menu
        })
}

impl Render for AppearanceSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current_theme = cx.global::<crate::theme::ActiveTheme>().name.clone();
        let settings = cx.global::<Settings>().clone();
        let follows = self
            .pair
            .as_ref()
            .is_some_and(|p| p.match_system == Some(true));
        let language = cx.global::<i18n::I18n>().language();
        let language_name = LANGUAGE_NAMES
            .iter()
            .find(|(code, _)| *code == language)
            .map_or(language, |(_, name)| name);

        let themes = h_flex()
            .flex_wrap()
            .gap_2()
            .children(BUILTIN.iter().map(|tokens| {
                let name = tokens.name;
                swatch(
                    ElementId::Name(format!("theme-{name}").into()),
                    name.into(),
                    tokens,
                    current_theme == name,
                    cx,
                )
                .on_click(move |_, _, cx| {
                    crate::theme::apply_named(name, cx);
                    save_theme(name.to_string(), cx);
                })
            }));
        let custom = h_flex()
            .flex_wrap()
            .gap_2()
            .children(self.custom_themes.iter().filter_map(|custom| {
                let tokens = Tokens::from_custom(custom)?;
                let name = custom.name.clone();
                let selected = current_theme.as_ref() == name;
                Some(
                    swatch(
                        ElementId::Name(format!("custom-theme-{name}").into()),
                        name.clone().into(),
                        &tokens,
                        selected,
                        cx,
                    )
                    .on_click(move |_, _, cx| {
                        crate::theme::apply(&name, &tokens, cx);
                        save_theme(name.clone(), cx);
                    }),
                )
            }));

        let language_button = Button::new("language")
            .icon(Ph::Translate)
            .label(language_name.to_string())
            .small()
            .outline()
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, cx| {
                let mut menu = menu.scrollable(true).max_h(px(420.)).item(
                    PopupMenuItem::new(t(cx, "settings.language_system"))
                        .checked(cx.global::<Settings>().language.is_none())
                        .on_click(|_, _, cx| {
                            Settings::update(cx, |s| s.language = None);
                            let system = sys_locale::get_locale().unwrap_or_else(|| "en".into());
                            i18n::set_language(&system, cx);
                        }),
                );
                for (code, name) in LANGUAGE_NAMES.iter().filter(|(code, _)| i18n::has(code)) {
                    let code = *code;
                    menu = menu.item(
                        PopupMenuItem::new(*name)
                            .checked(code == language)
                            .on_click(move |_, _, cx| {
                                Settings::update(cx, |s| s.language = Some(code.to_string()));
                                i18n::set_language(code, cx);
                            }),
                    );
                }
                menu
            });

        let sidebar_rows = shell::nav_pages()
            .into_iter()
            .filter_map(|(route, key)| {
                let name = route.name()?;
                let shown = !settings.hidden_pages.iter().any(|p| p == name);
                Some(row(
                    t(cx, key),
                    None,
                    Switch::new(SharedString::from(format!("show-page-{name}")))
                        .checked(shown)
                        .on_click(move |checked, _, cx| {
                            let show = *checked;
                            Settings::update(cx, |s| {
                                s.hidden_pages.retain(|p| p != name);
                                if !show {
                                    s.hidden_pages.push(name.to_string());
                                }
                            });
                            cx.refresh_windows();
                        }),
                    cx,
                ))
            })
            .collect::<Vec<_>>();

        v_flex()
            .child(
                group(t(cx, "settings.appearance"), cx)
                    .when_some(self.pair.is_some().then_some(follows), |col, follows| {
                        col.child(row(
                            t(cx, "settings.match_system"),
                            Some(t(cx, "settings.match_system_description")),
                            Switch::new("match-system")
                                .checked(follows)
                                .on_click(cx.listener(|section, on: &bool, window, cx| {
                                    section.follow(Some(*on), None, None, window, cx)
                                })),
                            cx,
                        ))
                    })
                    .when(follows, |col| {
                        let light = self.theme_menu(false, cx);
                        let dark = self.theme_menu(true, cx);
                        col.child(row(t(cx, "settings.light_theme"), None, light, cx))
                            .child(row(t(cx, "settings.dark_theme"), None, dark, cx))
                    })
                    .when(!follows, |col| col.child(themes))
                    .when(!follows && !self.custom_themes.is_empty(), |s| {
                        s.child(
                            div()
                                .pt_2()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(t(cx, "settings.custom_themes")),
                        )
                        .child(custom)
                    })
                    .child(row(
                        t(cx, "settings.reduce_motion"),
                        Some(t(cx, "settings.reduce_motion_description")),
                        Switch::new("reduce-motion")
                            .checked(settings.reduce_motion)
                            .on_click(|checked, _, cx| {
                                let on = *checked;
                                Settings::update(cx, |s| s.reduce_motion = on);
                                cx.set_reduce_motion(on);
                                cx.refresh_windows();
                            }),
                        cx,
                    )),
            )
            .child(group(t(cx, "settings.language"), cx).child(row(
                t(cx, "settings.language"),
                Some(t(cx, "settings.language_description")),
                language_button,
                cx,
            )))
            .child(self.clock.clone())
            .child(
                group(t(cx, "settings.sidebar"), cx)
                    .child(row(
                        t(cx, "settings.start_page"),
                        Some(t(cx, "settings.start_page_description")),
                        start_page_button(cx),
                        cx,
                    ))
                    .children(sidebar_rows),
            )
    }
}
