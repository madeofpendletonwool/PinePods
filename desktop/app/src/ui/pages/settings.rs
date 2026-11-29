//! Settings: theme and language, playback, and the account.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::CustomTheme;
use pinepods_core::theme::{BUILTIN, Tokens};

use crate::i18n::{self, LANGUAGE_NAMES, t};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::settings::Settings;
use crate::ui::page_header;
use crate::ui::shell::Shell;

const SKIP_CHOICES: &[u64] = &[5, 10, 15, 30, 45, 60];

pub struct SettingsPage {
    custom_themes: Vec<CustomTheme>,
    shell: WeakEntity<Shell>,
    _task: Option<Task<()>>,
}

impl SettingsPage {
    pub fn new(shell: WeakEntity<Shell>, cx: &mut Context<Self>) -> Self {
        let api = cx.global::<Session>().api();
        let request = runtime::spawn(async move { api.get_custom_themes().await });
        let _task = Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(themes)) = request.await {
                this.update(cx, |page, cx| {
                    page.custom_themes = themes;
                    cx.notify();
                })
                .ok();
            }
        }));
        Self {
            custom_themes: Vec::new(),
            shell,
            _task,
        }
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

fn section(title: SharedString, cx: &App) -> Div {
    v_flex().gap_3().pt_8().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(title.to_uppercase()),
    )
}

/// A labelled row: what it is on the left, the control on the right.
fn row(
    label: SharedString,
    description: Option<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    h_flex()
        .w_full()
        .gap_6()
        .px_4()
        .py_3()
        .rounded(cx.theme().radius_lg)
        .bg(cx.theme().muted)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().font_weight(FontWeight::MEDIUM).child(label))
                .when_some(description, |col, d| {
                    col.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(d),
                    )
                }),
        )
        .child(control)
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

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current_theme = cx.global::<crate::theme::ActiveTheme>().name.clone();
        let settings = cx.global::<Settings>().clone();
        let session = cx.global::<Session>();
        let account = session.display_name();
        let server = session.server().to_string();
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

        let skip_menu = |id: &'static str, current: u64, forward: bool, cx: &App| {
            Button::new(id)
                .label(crate::i18n::tf(
                    cx,
                    "settings.seconds",
                    &[("seconds", &current)],
                ))
                .small()
                .outline()
                .dropdown_menu(move |menu, _, cx| {
                    SKIP_CHOICES.iter().fold(menu, |menu, &secs| {
                        menu.item(
                            PopupMenuItem::new(crate::i18n::tf(
                                cx,
                                "settings.seconds",
                                &[("seconds", &secs)],
                            ))
                            .checked(secs == current)
                            .on_click(move |_, _, cx| {
                                Settings::update(cx, |s| {
                                    if forward {
                                        s.skip_forward_secs = secs;
                                    } else {
                                        s.skip_back_secs = secs;
                                    }
                                });
                                cx.refresh_windows();
                            }),
                        )
                    })
                })
        };

        let language_button = Button::new("language")
            .icon(Ph::Translate)
            .label(language_name.to_string())
            .small()
            .outline()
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

        let shell = self.shell.clone();
        div()
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .px_8()
            .pt_6()
            .pb_10()
            .child(page_header(t(cx, "nav.settings"), cx))
            .child(
                v_flex()
                    .max_w(px(920.))
                    .child(
                        section(t(cx, "settings.appearance"), cx)
                            .child(themes)
                            .when(!self.custom_themes.is_empty(), |s| {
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
                    .child(section(t(cx, "settings.language"), cx).child(row(
                        t(cx, "settings.language"),
                        Some(t(cx, "settings.language_description")),
                        language_button,
                        cx,
                    )))
                    .child(
                        section(t(cx, "settings.playback"), cx)
                            .child(row(
                                t(cx, "settings.skip_forward"),
                                None,
                                skip_menu("skip-forward", settings.skip_forward_secs, true, cx),
                                cx,
                            ))
                            .child(row(
                                t(cx, "settings.skip_back"),
                                None,
                                skip_menu("skip-back", settings.skip_back_secs, false, cx),
                                cx,
                            ))
                            .child(row(
                                t(cx, "settings.media_keys"),
                                Some(t(cx, "settings.media_keys_description")),
                                Switch::new("media-keys")
                                    .checked(settings.media_keys)
                                    .on_click(|checked, _, cx| {
                                        let on = *checked;
                                        Settings::update(cx, |s| s.media_keys = on);
                                        cx.refresh_windows();
                                    }),
                                cx,
                            ))
                            .child(row(
                                t(cx, "settings.keep_playing"),
                                Some(t(cx, "settings.keep_playing_description")),
                                Switch::new("keep-playing")
                                    .checked(settings.keep_playing_on_close)
                                    .on_click(|checked, _, cx| {
                                        let on = *checked;
                                        Settings::update(cx, |s| s.keep_playing_on_close = on);
                                        cx.refresh_windows();
                                    }),
                                cx,
                            )),
                    )
                    .child(
                        section(t(cx, "downloads.settings_section"), cx)
                            .children(super::download_settings_rows(row, cx)),
                    )
                    .child(
                        section(t(cx, "settings.account"), cx).child(row(
                            account.into(),
                            Some(server.into()),
                            Button::new("sign-out")
                                .icon(Ph::SignOut)
                                .label(t(cx, "settings.sign_out"))
                                .small()
                                .danger()
                                .on_click(move |_, window, cx| {
                                    shell
                                        .update(cx, |shell, cx| shell.sign_out(window, cx))
                                        .ok();
                                }),
                            cx,
                        )),
                    )
                    .child(
                        section(t(cx, "settings.about"), cx)
                            .child(row(
                                "PinePods Desktop".into(),
                                Some(crate::i18n::tf(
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
                                        .checked(settings.check_for_updates)
                                        .on_click(|checked, _, cx| {
                                            let on = *checked;
                                            Settings::update(cx, |s| s.check_for_updates = on);
                                            cx.refresh_windows();
                                        }),
                                    cx,
                                ))
                            }),
                    ),
            )
    }
}
