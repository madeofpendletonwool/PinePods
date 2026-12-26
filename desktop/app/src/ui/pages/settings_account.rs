//! Settings, Account: the profile, password, two-factor sign-in, API keys, and
//! signing out or switching server. The endpoints are the web app's account settings.

use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::ApiError;
use pinepods_core::auth::account::{PasswordProblem, check_new_password, looks_like_email};
use pinepods_core::auth::{Account, ApiKeyInfo, MfaSetup, SessionStorage};

use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::ui::shell::Shell;

/// A section's result line: done, or what went wrong.
#[derive(Clone)]
enum Status {
    Done(SharedString),
    Failed(SharedString),
}

#[derive(Clone, Copy, PartialEq)]
enum Busy {
    Profile,
    Password,
    Mfa,
    Keys,
}

pub struct AccountSettings {
    shell: WeakEntity<Shell>,
    account: Option<Account>,
    fullname: Entity<InputState>,
    username: Entity<InputState>,
    email: Entity<InputState>,
    password: Entity<InputState>,
    confirm: Entity<InputState>,
    mfa_code: Entity<InputState>,
    /// `None` until the server says.
    mfa_enabled: Option<bool>,
    /// A secret waiting for its first code.
    mfa_setup: Option<(MfaSetup, Arc<Image>)>,
    keys: Option<Vec<ApiKeyInfo>>,
    /// A key just made; shown once.
    new_key: Option<String>,
    busy: Option<Busy>,
    profile_status: Option<Status>,
    password_status: Option<Status>,
    mfa_status: Option<Status>,
    keys_status: Option<Status>,
}

impl AccountSettings {
    pub fn new(shell: WeakEntity<Shell>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = cx.global::<Session>();
        let user = session.auth.user_details.clone();
        let account = match Account::new(&session.auth) {
            Ok(account) => Some(account),
            Err(e) => {
                tracing::warn!("couldn't start the account client: {e}");
                None
            }
        };
        let input = |value: Option<String>, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).default_value(value.unwrap_or_default()))
        };
        let masked = |placeholder: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .masked(true)
            })
        };
        let mut page = Self {
            shell,
            account,
            fullname: input(user.Fullname, window, cx),
            username: input(user.Username, window, cx),
            email: input(user.Email, window, cx),
            password: masked(t(cx, "account.new_password"), window, cx),
            confirm: masked(t(cx, "account.confirm_password"), window, cx),
            mfa_code: cx.new(|cx| InputState::new(window, cx).placeholder("123456")),
            mfa_enabled: None,
            mfa_setup: None,
            keys: None,
            new_key: None,
            busy: None,
            profile_status: None,
            password_status: None,
            mfa_status: None,
            keys_status: None,
        };
        page.load(cx);
        if std::env::var("PINEPODS_DEV_ACCOUNT").as_deref() == Ok("mfa-setup") {
            page.start_mfa(cx);
        }
        page
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(account) = self.account.clone() else {
            return;
        };
        let request = runtime::spawn(async move {
            let (mfa, keys) = futures::join!(account.mfa_enabled(), account.api_keys());
            (mfa, keys)
        });
        cx.spawn(async move |this, cx| {
            let Ok((mfa, keys)) = request.await else {
                return;
            };
            this.update(cx, |page, cx| {
                match mfa {
                    Ok(on) => page.mfa_enabled = Some(on),
                    Err(e) => page.mfa_status = Some(Status::Failed(api_error(&e, cx))),
                }
                match keys {
                    Ok(keys) => page.keys = Some(keys),
                    Err(e) => page.keys_status = Some(Status::Failed(api_error(&e, cx))),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Runs `work` on the account in the background and hands its result to `done`.
    fn run<T: Send + 'static, F: Future<Output = T> + Send + 'static>(
        &mut self,
        busy: Busy,
        work: impl FnOnce(Account) -> F,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy.is_some() {
            return;
        }
        let Some(account) = self.account.clone() else {
            return;
        };
        self.busy = Some(busy);
        cx.notify();
        let request = runtime::spawn(work(account));
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |page, cx| {
                page.busy = None;
                if let Ok(result) = result {
                    done(page, result, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn save_profile(&mut self, cx: &mut Context<Self>) {
        let user = cx.global::<Session>().auth.user_details.clone();
        let value =
            |input: &Entity<InputState>, cx: &App| input.read(cx).value().trim().to_string();
        let fullname = value(&self.fullname, cx);
        let username = value(&self.username, cx);
        let email = value(&self.email, cx);
        let changed = |new: &str, old: &Option<String>| new != old.as_deref().unwrap_or("");
        let fullname = changed(&fullname, &user.Fullname).then_some(fullname);
        let username = changed(&username, &user.Username).then_some(username);
        let email = changed(&email, &user.Email).then_some(email);
        if username.as_deref().is_some_and(str::is_empty) {
            self.profile_status = Some(Status::Failed(t(cx, "account.username_empty")));
            cx.notify();
            return;
        }
        if email.as_deref().is_some_and(|e| !looks_like_email(e)) {
            self.profile_status = Some(Status::Failed(t(cx, "account.email_invalid")));
            cx.notify();
            return;
        }
        if fullname.is_none() && username.is_none() && email.is_none() {
            self.profile_status = Some(Status::Done(t(cx, "account.no_changes")));
            cx.notify();
            return;
        }
        let saved = (fullname.clone(), username.clone(), email.clone());
        self.run(
            Busy::Profile,
            move |account: Account| async move {
                if let Some(name) = &fullname {
                    account.set_fullname(name).await?;
                }
                if let Some(name) = &username {
                    account.set_username(name).await?;
                }
                if let Some(email) = &email {
                    account.set_email(email).await?;
                }
                Ok::<_, ApiError>(())
            },
            move |page, result, cx| match result {
                Ok(()) => {
                    let (fullname, username, email) = saved;
                    cx.update_global::<Session, _>(|session, _| {
                        let user = &mut session.auth.user_details;
                        if fullname.is_some() {
                            user.Fullname = fullname;
                        }
                        if let Some(username) = username {
                            // The server keeps usernames in lower case.
                            user.Username = Some(username.to_lowercase());
                        }
                        if email.is_some() {
                            user.Email = email;
                        }
                        if let Err(e) = SessionStorage::save_session(&session.auth) {
                            tracing::warn!("couldn't save the session: {e:#}");
                        }
                    });
                    page.profile_status = Some(Status::Done(t(cx, "account.profile_saved")));
                    cx.refresh_windows();
                }
                Err(e) => page.profile_status = Some(Status::Failed(api_error(&e, cx))),
            },
            cx,
        );
    }

    fn save_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let password = self.password.read(cx).value().to_string();
        let confirm = self.confirm.read(cx).value().to_string();
        if let Err(problem) = check_new_password(&password, &confirm) {
            let key = match problem {
                PasswordProblem::TooShort => "account.password_too_short",
                PasswordProblem::Mismatch => "account.password_mismatch",
            };
            self.password_status = Some(Status::Failed(t(cx, key)));
            cx.notify();
            return;
        }
        let window_handle = window.window_handle();
        self.run(
            Busy::Password,
            move |account: Account| async move { account.set_password(&password).await },
            move |page, result, cx| match result {
                Ok(()) => {
                    page.password_status = Some(Status::Done(t(cx, "account.password_saved")));
                    let (password, confirm) = (page.password.clone(), page.confirm.clone());
                    window_handle
                        .update(cx, |_, window, cx| {
                            for input in [password, confirm] {
                                input.update(cx, |input, cx| input.set_value("", window, cx));
                            }
                        })
                        .ok();
                }
                Err(e) => page.password_status = Some(Status::Failed(format!("{e:#}").into())),
            },
            cx,
        );
    }

    fn start_mfa(&mut self, cx: &mut Context<Self>) {
        self.run(
            Busy::Mfa,
            move |account: Account| async move { account.start_mfa().await },
            |page, result, cx| match result {
                Ok(setup) => {
                    let qr = Arc::new(Image::from_bytes(
                        ImageFormat::Svg,
                        setup.qr_code_svg.clone().into_bytes(),
                    ));
                    page.mfa_setup = Some((setup, qr));
                    page.mfa_status = None;
                }
                Err(e) => page.mfa_status = Some(Status::Failed(api_error(&e, cx))),
            },
            cx,
        );
    }

    fn confirm_mfa(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let code: String = self
            .mfa_code
            .read(cx)
            .value()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if code.is_empty() {
            return;
        }
        let window_handle = window.window_handle();
        self.run(
            Busy::Mfa,
            move |account: Account| async move { account.confirm_mfa(&code).await },
            move |page, result, cx| match result {
                Ok(true) => {
                    page.mfa_enabled = Some(true);
                    page.mfa_setup = None;
                    page.mfa_status = Some(Status::Done(t(cx, "account.mfa_turned_on")));
                    let code = page.mfa_code.clone();
                    window_handle
                        .update(cx, |_, window, cx| {
                            code.update(cx, |code, cx| code.set_value("", window, cx))
                        })
                        .ok();
                }
                Ok(false) => {
                    page.mfa_status = Some(Status::Failed(t(cx, "login.error_mfa_rejected")))
                }
                Err(e) => page.mfa_status = Some(Status::Failed(api_error(&e, cx))),
            },
            cx,
        );
    }

    fn confirm_disable_mfa(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let page = page.clone();
            alert
                .confirm()
                .title(t(cx, "account.mfa_disable_title"))
                .description(t(cx, "account.mfa_disable_body"))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t(cx, "account.mfa_disable"))
                        .ok_variant(ButtonVariant::Danger)
                        .cancel_text(t(cx, "common.cancel")),
                )
                .on_ok(move |_, _, cx| {
                    page.update(cx, |page, cx| page.disable_mfa(cx)).ok();
                    true
                })
        });
    }

    fn disable_mfa(&mut self, cx: &mut Context<Self>) {
        self.run(
            Busy::Mfa,
            move |account: Account| async move { account.disable_mfa().await },
            |page, result, cx| match result {
                Ok(()) => {
                    page.mfa_enabled = Some(false);
                    page.mfa_status = Some(Status::Done(t(cx, "account.mfa_turned_off")));
                }
                Err(e) => page.mfa_status = Some(Status::Failed(api_error(&e, cx))),
            },
            cx,
        );
    }

    fn create_key(&mut self, cx: &mut Context<Self>) {
        self.run(
            Busy::Keys,
            move |account: Account| async move {
                let key = account.create_api_key().await?;
                let keys = account.api_keys().await?;
                Ok::<_, ApiError>((key, keys))
            },
            |page, result, cx| match result {
                Ok((key, keys)) => {
                    page.new_key = Some(key);
                    page.keys = Some(keys);
                    page.keys_status = None;
                }
                Err(e) => page.keys_status = Some(Status::Failed(api_error(&e, cx))),
            },
            cx,
        );
    }

    fn confirm_delete_key(
        &mut self,
        key: &ApiKeyInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.entity().downgrade();
        let id = key.apikeyid;
        let last_four = key.lastfourdigits.clone();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let page = page.clone();
            alert
                .confirm()
                .title(t(cx, "account.key_delete_title"))
                .description(tf(cx, "account.key_delete_body", &[("digits", &last_four)]))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t(cx, "account.key_delete"))
                        .ok_variant(ButtonVariant::Danger)
                        .cancel_text(t(cx, "common.cancel")),
                )
                .on_ok(move |_, _, cx| {
                    page.update(cx, |page, cx| page.delete_key(id, cx)).ok();
                    true
                })
        });
    }

    fn delete_key(&mut self, id: i32, cx: &mut Context<Self>) {
        self.run(
            Busy::Keys,
            move |account: Account| async move {
                account.delete_api_key(id).await?;
                account.api_keys().await
            },
            |page, result, cx| match result {
                Ok(keys) => {
                    page.keys = Some(keys);
                    page.keys_status = Some(Status::Done(t(cx, "account.key_deleted")));
                }
                Err(e) => page.keys_status = Some(Status::Failed(api_error(&e, cx))),
            },
            cx,
        );
    }
}

/// The server's own reason where it gave one.
fn api_error(error: &ApiError, cx: &App) -> SharedString {
    match error {
        ApiError::Network(_) => t(cx, "account.offline"),
        ApiError::Status { message, .. } if !message.is_empty() => message.clone().into(),
        other => other.to_string().into(),
    }
}

fn section(title: SharedString, icon: Ph, cx: &App) -> Div {
    v_flex().gap_3().pt_8().child(
        h_flex()
            .gap_2()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(icon).xsmall())
            .child(title.to_uppercase()),
    )
}

fn card(cx: &App) -> Div {
    v_flex()
        .w_full()
        .gap_4()
        .p_4()
        .rounded(cx.theme().radius_lg)
        .bg(cx.theme().muted)
}

/// An input that stands out on a card.
fn field(input: &Entity<InputState>, cx: &App) -> Input {
    Input::new(input)
        .bg(cx.theme().background)
        .border_color(cx.theme().border)
}

fn labelled(label: SharedString, input: &Entity<InputState>, cx: &App) -> Div {
    v_flex()
        .flex_1()
        .min_w(px(200.))
        .gap_1p5()
        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(label))
        .child(field(input, cx))
}

fn status_line(status: &Option<Status>, cx: &App) -> Option<Div> {
    let (icon, color, text) = match status.clone()? {
        Status::Done(text) => (Ph::CheckCircle, crate::theme::accent(cx), text),
        Status::Failed(text) => (Ph::WarningCircle, cx.theme().danger, text),
    };
    Some(
        h_flex()
            .gap_2()
            .text_sm()
            .text_color(color)
            .child(Icon::new(icon).small())
            .child(div().flex_1().child(text)),
    )
}

fn description(text: SharedString, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

fn copy_button(id: &'static str, text: String, cx: &App) -> Button {
    Button::new(id)
        .icon(Ph::Copy)
        .label(t(cx, "account.copy"))
        .small()
        .outline()
        .on_click(move |_, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            window.push_notification(Notification::success(t(cx, "account.copied")), cx);
        })
}

impl AccountSettings {
    fn profile(&self, cx: &mut Context<Self>) -> Div {
        section(t(cx, "account.profile"), Ph::UserCircle, cx).child(
            card(cx)
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_4()
                        .child(labelled(t(cx, "account.full_name"), &self.fullname, cx))
                        .child(labelled(t(cx, "login.username"), &self.username, cx))
                        .child(labelled(t(cx, "account.email"), &self.email, cx)),
                )
                .child(
                    h_flex()
                        .gap_3()
                        .child(
                            Button::new("save-profile")
                                .primary()
                                .small()
                                .label(t(cx, "account.save"))
                                .loading(self.busy == Some(Busy::Profile))
                                .on_click(cx.listener(|page, _, _, cx| page.save_profile(cx))),
                        )
                        .children(status_line(&self.profile_status, cx)),
                ),
        )
    }

    fn password_section(&self, cx: &mut Context<Self>) -> Div {
        section(t(cx, "account.password"), Ph::LockSimple, cx).child(
            card(cx)
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_4()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(200.))
                                .child(field(&self.password, cx).mask_toggle()),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(200.))
                                .child(field(&self.confirm, cx).mask_toggle()),
                        ),
                )
                .child(
                    h_flex()
                        .gap_3()
                        .child(
                            Button::new("save-password")
                                .primary()
                                .small()
                                .label(t(cx, "account.change_password"))
                                .loading(self.busy == Some(Busy::Password))
                                .on_click(cx.listener(|page, _, window, cx| {
                                    page.save_password(window, cx)
                                })),
                        )
                        .children(status_line(&self.password_status, cx)),
                ),
        )
    }

    fn mfa_section(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.busy == Some(Busy::Mfa);
        let body = card(cx).child(
            h_flex()
                .gap_6()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(t(cx, "account.mfa")),
                        )
                        .child(description(
                            t(
                                cx,
                                match self.mfa_enabled {
                                    Some(true) => "account.mfa_on",
                                    Some(false) => "account.mfa_off",
                                    None => "account.loading",
                                },
                            ),
                            cx,
                        )),
                )
                .map(|row| match (self.mfa_enabled, &self.mfa_setup) {
                    (Some(true), _) => row.child(
                        Button::new("mfa-off")
                            .small()
                            .danger()
                            .label(t(cx, "account.mfa_disable"))
                            .loading(busy)
                            .on_click(cx.listener(|page, _, window, cx| {
                                page.confirm_disable_mfa(window, cx)
                            })),
                    ),
                    (Some(false), None) => row.child(
                        Button::new("mfa-on")
                            .small()
                            .primary()
                            .label(t(cx, "account.mfa_enable"))
                            .loading(busy)
                            .on_click(cx.listener(|page, _, _, cx| page.start_mfa(cx))),
                    ),
                    _ => row,
                }),
        );
        let body = match &self.mfa_setup {
            Some((setup, qr)) => body.child(
                h_flex()
                    .gap_6()
                    .items_start()
                    .flex_wrap()
                    .child(
                        div()
                            .p_2()
                            .rounded(cx.theme().radius)
                            .bg(white())
                            .child(img(qr.clone()).size(px(180.))),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(240.))
                            .gap_3()
                            .child(description(t(cx, "account.mfa_scan"), cx))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .px_2()
                                            .py_1()
                                            .rounded(cx.theme().radius)
                                            .bg(cx.theme().background)
                                            .font_family("monospace")
                                            .text_sm()
                                            .truncate()
                                            .child(setup.secret.clone()),
                                    )
                                    .child(copy_button("copy-secret", setup.secret.clone(), cx)),
                            )
                            .child(description(t(cx, "account.mfa_enter_code"), cx))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(div().w(px(160.)).child(field(&self.mfa_code, cx)))
                                    .child(
                                        Button::new("mfa-confirm")
                                            .small()
                                            .primary()
                                            .label(t(cx, "login.verify"))
                                            .loading(busy)
                                            .on_click(cx.listener(|page, _, window, cx| {
                                                page.confirm_mfa(window, cx)
                                            })),
                                    )
                                    .child(
                                        Button::new("mfa-cancel")
                                            .small()
                                            .ghost()
                                            .label(t(cx, "common.cancel"))
                                            .on_click(cx.listener(|page, _, _, cx| {
                                                page.mfa_setup = None;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    ),
            ),
            None => body,
        };
        section(t(cx, "account.security"), Ph::LockSimple, cx)
            .child(body.children(status_line(&self.mfa_status, cx)))
    }

    fn keys_section(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.busy == Some(Busy::Keys);
        let rows: Vec<AnyElement> = self
            .keys
            .iter()
            .flatten()
            .enumerate()
            .map(|(i, key)| {
                let current = self
                    .account
                    .as_ref()
                    .is_some_and(|account| account.is_current_key(key));
                let created = key
                    .created
                    .split(['T', ' '])
                    .next()
                    .unwrap_or_default()
                    .to_string();
                let clicked = key.clone();
                h_flex()
                    .gap_3()
                    .py_2()
                    .when(i > 0, |row| {
                        row.border_t_1().border_color(cx.theme().border)
                    })
                    .child(
                        div()
                            .font_family("monospace")
                            .text_sm()
                            .child(format!("••••{}", key.lastfourdigits)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(tf(cx, "account.key_created", &[("date", &created)])),
                    )
                    .when(current, |row| {
                        row.child(
                            div()
                                .px_2()
                                .rounded_full()
                                .text_xs()
                                .bg(crate::theme::accent(cx).opacity(0.15))
                                .text_color(crate::theme::accent(cx))
                                .child(t(cx, "account.key_this_app")),
                        )
                    })
                    .child(
                        Button::new(("delete-key", i))
                            .icon(Ph::Trash)
                            .small()
                            .ghost()
                            .disabled(current || busy)
                            .on_click(cx.listener(move |page, _, window, cx| {
                                page.confirm_delete_key(&clicked, window, cx)
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let body = card(cx)
            .child(
                h_flex()
                    .gap_6()
                    .child(description(t(cx, "account.keys_description"), cx).flex_1())
                    .child(
                        Button::new("create-key")
                            .icon(Ph::Plus)
                            .small()
                            .outline()
                            .label(t(cx, "account.key_create"))
                            .loading(busy)
                            .on_click(cx.listener(|page, _, _, cx| page.create_key(cx))),
                    ),
            )
            .when_some(self.new_key.clone(), |body, key| {
                body.child(
                    v_flex()
                        .gap_2()
                        .p_3()
                        .rounded(cx.theme().radius)
                        .border_1()
                        .border_color(crate::theme::accent(cx).opacity(0.5))
                        .child(description(t(cx, "account.key_new"), cx))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family("monospace")
                                        .text_sm()
                                        .truncate()
                                        .child(key.clone()),
                                )
                                .child(copy_button("copy-key", key, cx)),
                        ),
                )
            })
            .when(self.keys.is_none() && self.keys_status.is_none(), |body| {
                body.child(description(t(cx, "account.loading"), cx))
            })
            .child(v_flex().children(rows))
            .children(status_line(&self.keys_status, cx));
        section(t(cx, "account.api_keys"), Ph::Link, cx).child(body)
    }

    fn session_section(&self, cx: &mut Context<Self>) -> Div {
        let session = cx.global::<Session>();
        let account = session.display_name();
        let server = session.server().to_string();
        let shell = self.shell.clone();
        let switch_shell = self.shell.clone();
        section(t(cx, "settings.account"), Ph::Globe, cx).child(
            card(cx).child(
                h_flex()
                    .gap_6()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::MEDIUM).child(account))
                            .child(description(
                                tf(cx, "account.signed_in_to", &[("server", &server)]),
                                cx,
                            )),
                    )
                    .child(
                        Button::new("switch-server")
                            .icon(Ph::ArrowsClockwise)
                            .label(t(cx, "account.switch_server"))
                            .small()
                            .outline()
                            .on_click(move |_, _, cx| {
                                switch_shell
                                    .update(cx, |shell, cx| shell.switch_server(cx))
                                    .ok();
                            }),
                    )
                    .child(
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
                    ),
            ),
        )
    }
}

impl Render for AccountSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .child(self.session_section(cx))
            .child(self.profile(cx))
            .child(self.password_section(cx))
            .child(self.mfa_section(cx))
            .child(self.keys_section(cx))
    }
}
