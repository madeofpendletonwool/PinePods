//! The mail server PinePods sends from (password resets, for one), and a test.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::EmailSettings;

use super::{api, failed, field, group, note, notify_done, notify_error, row, send, spinner};
use crate::i18n::t;
use crate::icons::Ph;
use crate::ui::Loadable;

const ENCRYPTION: &[&str] = &["none", "SSL/TLS", "StartTLS"];

struct Form {
    server: Entity<InputState>,
    port: Entity<InputState>,
    from: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    to: Entity<InputState>,
    encryption: String,
    auth_required: bool,
    send_mode: String,
}

pub struct EmailSection {
    form: Loadable<Form>,
    saving: bool,
    testing: bool,
}

impl EmailSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let api = api(cx);
        send(
            window,
            cx,
            async move { api.get_email_settings().await },
            |section: &mut Self, result, window, cx| {
                section.form = match result {
                    Ok(saved) => {
                        // A fresh server holds placeholders like `default_server`.
                        let real = |s: &str| {
                            if s.starts_with("default_") {
                                String::new()
                            } else {
                                s.to_string()
                            }
                        };
                        let mut input = |placeholder: &str, value: String, masked: bool| {
                            let placeholder = SharedString::from(placeholder.to_string());
                            cx.new(|cx| {
                                InputState::new(window, cx)
                                    .placeholder(placeholder)
                                    .masked(masked)
                                    .default_value(value)
                            })
                        };
                        let port = if saved.server_port > 0 {
                            saved.server_port.to_string()
                        } else {
                            String::new()
                        };
                        Loadable::Ready(Form {
                            server: input("smtp.example.com", real(&saved.server_name), false),
                            port: input("587", port, false),
                            from: input("pinepods@example.com", real(&saved.from_email), false),
                            username: input("", real(&saved.username), false),
                            password: input("", saved.password.clone(), true),
                            to: input("you@example.com", String::new(), false),
                            encryption: if ENCRYPTION.contains(&saved.encryption.as_str()) {
                                saved.encryption.clone()
                            } else {
                                "StartTLS".into()
                            },
                            auth_required: saved.auth_required,
                            send_mode: "SMTP".into(),
                        })
                    }
                    Err(e) => Loadable::Failed(e),
                };
            },
        );
        Self {
            form: Loadable::Loading,
            saving: false,
            testing: false,
        }
    }

    fn settings(&self, cx: &App) -> Option<EmailSettings> {
        let Loadable::Ready(form) = &self.form else {
            return None;
        };
        let value = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        Some(EmailSettings {
            server_name: value(&form.server),
            server_port: value(&form.port).parse().unwrap_or(587),
            from_email: value(&form.from),
            send_mode: form.send_mode.clone(),
            encryption: form.encryption.clone(),
            auth_required: form.auth_required,
            username: value(&form.username),
            password: form.password.read(cx).value().to_string(),
        })
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = self.settings(cx) else {
            return;
        };
        self.saving = true;
        cx.notify();
        let api = api(cx);
        send(
            window,
            cx,
            async move { api.save_email_settings(&settings).await },
            |section: &mut Self, result, window, cx| {
                section.saving = false;
                match result {
                    Ok(()) => notify_done("settings.saved", window, cx),
                    Err(e) => notify_error(e, window, cx),
                }
            },
        );
    }

    fn test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(settings), Loadable::Ready(form)) = (self.settings(cx), &self.form) else {
            return;
        };
        let to = form.to.read(cx).value().trim().to_string();
        if !to.contains('@') {
            return notify_error(t(cx, "settings.email_need_to"), window, cx);
        }
        self.testing = true;
        cx.notify();
        let api = api(cx);
        send(
            window,
            cx,
            async move { api.send_test_email(&settings, &to).await },
            |section: &mut Self, result, window, cx| {
                section.testing = false;
                match result {
                    Ok(()) => notify_done("settings.email_test_sent", window, cx),
                    Err(e) => notify_error(e, window, cx),
                }
            },
        );
    }
}

impl Render for EmailSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = match &self.form {
            Loadable::Loading => return spinner(cx),
            Loadable::Failed(e) => return failed(e, cx),
            Loadable::Ready(form) => form,
        };
        let encryption = form.encryption.clone();
        let page = cx.entity().downgrade();
        let encryption_button = Button::new("email-encryption")
            .label(if encryption == "none" {
                t(cx, "settings.email_no_encryption")
            } else {
                encryption.clone().into()
            })
            .small()
            .outline()
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, cx| {
                ENCRYPTION.iter().fold(menu, |menu, &choice| {
                    let page = page.clone();
                    let label: SharedString = if choice == "none" {
                        t(cx, "settings.email_no_encryption")
                    } else {
                        choice.into()
                    };
                    menu.item(
                        PopupMenuItem::new(label)
                            .checked(choice == encryption)
                            .on_click(move |_, _, cx| {
                                page.update(cx, |section, cx| {
                                    if let Loadable::Ready(form) = &mut section.form {
                                        form.encryption = choice.to_string();
                                    }
                                    cx.notify();
                                })
                                .ok();
                            }),
                    )
                })
            });
        let auth = form.auth_required;
        v_flex()
            .child(
                group(t(cx, "settings.email_server"), cx)
                    .child(note(t(cx, "settings.email_description"), cx))
                    .child(
                        super::form_card(cx)
                            .child(
                                h_flex()
                                    .gap_3()
                                    .child(div().flex_1().child(field(
                                        t(cx, "settings.email_host"),
                                        Input::new(&form.server).small(),
                                        cx,
                                    )))
                                    .child(div().w(px(110.)).child(field(
                                        t(cx, "settings.email_port"),
                                        Input::new(&form.port).small(),
                                        cx,
                                    ))),
                            )
                            .child(field(
                                t(cx, "settings.email_from"),
                                Input::new(&form.from).small(),
                                cx,
                            ))
                            .child(
                                h_flex()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex_1()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(t(cx, "settings.email_encryption")),
                                    )
                                    .child(encryption_button),
                            )
                            .child(
                                h_flex()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex_1()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(t(cx, "settings.email_auth")),
                                    )
                                    .child(Switch::new("email-auth").checked(auth).on_click(
                                        cx.listener(|section, checked: &bool, _, cx| {
                                            if let Loadable::Ready(form) = &mut section.form {
                                                form.auth_required = *checked;
                                            }
                                            cx.notify();
                                        }),
                                    )),
                            )
                            .when(auth, |col| {
                                col.child(field(
                                    t(cx, "settings.email_username"),
                                    Input::new(&form.username).small(),
                                    cx,
                                ))
                                .child(field(
                                    t(cx, "settings.email_password"),
                                    Input::new(&form.password).small().mask_toggle(),
                                    cx,
                                ))
                            })
                            .child(
                                h_flex().justify_end().child(
                                    Button::new("email-save")
                                        .label(t(cx, "settings.save"))
                                        .small()
                                        .primary()
                                        .loading(self.saving)
                                        .on_click(cx.listener(|section, _, window, cx| {
                                            section.save(window, cx)
                                        })),
                                ),
                            ),
                    ),
            )
            .child(
                group(t(cx, "settings.email_test"), cx).child(row(
                    t(cx, "settings.email_test_to"),
                    Some(t(cx, "settings.email_test_description")),
                    h_flex()
                        .gap_2()
                        .child(div().w(px(220.)).child(Input::new(&form.to).small()))
                        .child(
                            Button::new("email-test")
                                .icon(Ph::PaperPlaneTilt)
                                .label(t(cx, "settings.email_send_test"))
                                .small()
                                .outline()
                                .loading(self.testing)
                                .on_click(
                                    cx.listener(|section, _, window, cx| section.test(window, cx)),
                                ),
                        ),
                    cx,
                )),
            )
            .into_any_element()
    }
}
