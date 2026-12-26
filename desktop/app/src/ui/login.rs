//! Signing in: server, username and password, then a code if the account has MFA.
//! Servers with OIDC providers also get a button for each; those sign-ins finish in
//! the system browser, which comes back with a `pinepods://` link.

use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::http::normalize_server_url;
use pinepods_core::auth::account::{check_new_password, looks_like_email};
use pinepods_core::auth::error::MIN_SERVER_VERSION;
use pinepods_core::auth::login_flow::{MfaSession, NewAdmin};
use pinepods_core::auth::{
    AuthState, LoginError, LoginFlow, LoginResult, OidcProvider, OidcProviders, PendingOidc,
    SessionStorage,
};
use pinepods_core::net::Connection;

use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::platform::deep_link::SignInLink;
use crate::runtime;
use crate::ui::headers::{HeaderEditor, HeadersChanged};

/// How long typing in the server field pauses before its providers are fetched.
const PROVIDER_DEBOUNCE: Duration = Duration::from_millis(500);

pub enum LoginEvent {
    SignedIn(Box<AuthState>),
}

impl EventEmitter<LoginEvent> for LoginView {}

enum Step {
    Credentials,
    /// The server is new: the account typed becomes its administrator.
    FirstAdmin,
    Mfa(MfaSession),
    /// Waiting for the browser to come back from a provider's page.
    Browser {
        pending: PendingOidc,
        url: String,
    },
}

pub struct LoginView {
    server: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    code: Entity<InputState>,
    /// For a new server's first account.
    email: Entity<InputState>,
    fullname: Entity<InputState>,
    /// What an access proxy in front of the server wants with every request.
    headers: Entity<HeaderEditor>,
    show_headers: bool,
    step: Step,
    busy: bool,
    error: Option<SharedString>,
    notice: Option<SharedString>,
    /// The OIDC providers of the server in the field, and which server that is.
    providers: (String, OidcProviders),
    _providers_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl LoginView {
    /// `server` prefills the server field; `expired` says the last session ended.
    pub fn new(
        server: Option<String>,
        expired: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let server_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://pinepods.example.com")
                .default_value(server.clone().unwrap_or_default())
        });
        let username =
            cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "login.username")));
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t(cx, "login.password"))
                .masked(true)
        });
        let code = cx.new(|cx| InputState::new(window, cx).placeholder("123456"));
        let email = cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "login.email")));
        let fullname =
            cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "login.fullname")));
        let headers = cx.new(|cx| HeaderEditor::new(Vec::new(), window, cx));
        let submit_on_enter =
            |input: &Entity<InputState>, window: &mut Window, cx: &mut Context<Self>| {
                cx.subscribe_in(input, window, |view, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        view.submit(window, cx);
                    }
                })
            };
        let _subscriptions = vec![
            submit_on_enter(&server_input, window, cx),
            submit_on_enter(&username, window, cx),
            submit_on_enter(&password, window, cx),
            submit_on_enter(&code, window, cx),
            submit_on_enter(&email, window, cx),
            submit_on_enter(&fullname, window, cx),
            cx.subscribe(&headers, |view, _, _: &HeadersChanged, cx| {
                view.providers = Default::default();
                view.fetch_providers(Duration::ZERO, cx);
            }),
            cx.subscribe(&server_input, |view, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    view.fetch_providers(PROVIDER_DEBOUNCE, cx);
                }
            }),
            cx.observe_global_in::<SignInLink>(window, |view, window, cx| {
                view.returned_from_browser(window, cx)
            }),
        ];
        let mut view = Self {
            server: server_input,
            username,
            password,
            code,
            email,
            fullname,
            headers,
            show_headers: false,
            step: Step::Credentials,
            busy: false,
            error: None,
            notice: expired.then(|| t(cx, "login.session_expired")),
            providers: Default::default(),
            _providers_task: None,
            _subscriptions,
        };
        if server.is_some() {
            view.fetch_providers(Duration::ZERO, cx);
        }
        // Development: sign in as `user:password` straight away, to see what happens.
        if let Some((user, password)) = std::env::var("PINEPODS_DEV_LOGIN_AS").ok().and_then(|v| {
            v.split_once(':')
                .map(|(u, p)| (u.to_string(), p.to_string()))
        }) {
            view.username
                .update(cx, |input, cx| input.set_value(user, window, cx));
            view.password
                .update(cx, |input, cx| input.set_value(password, window, cx));
            cx.defer_in(window, |view, window, cx| view.submit(window, cx));
        }
        view
    }

    fn server_text(&self, cx: &App) -> String {
        self.server.read(cx).value().trim().to_string()
    }

    /// Requests to the typed server carry the headers typed with it from now on.
    fn use_headers(&self, cx: &App) {
        Connection::global().set_sign_in(
            &normalize_server_url(&self.server_text(cx)),
            self.headers.read(cx).headers().to_vec(),
        );
    }

    /// The providers shown are the server field's; anything else is stale.
    fn shown_providers(&self, cx: &App) -> Option<&OidcProviders> {
        let server = self.server_text(cx);
        (!server.is_empty() && self.providers.0 == server).then_some(&self.providers.1)
    }

    fn fetch_providers(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let server = self.server_text(cx);
        // A bare word isn't a server yet; wait for a dot, port or scheme.
        if !server.contains(['.', ':']) {
            self._providers_task = None;
            return;
        }
        let Ok(flow) = LoginFlow::new() else { return };
        self._providers_task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            this.update(cx, |view, cx| view.use_headers(cx)).ok();
            let lookup = server.clone();
            let providers = runtime::spawn(async move { flow.oidc_providers(lookup).await })
                .await
                .unwrap_or_default();
            this.update(cx, |view, cx| {
                view.providers = (server, providers);
                cx.notify();
            })
            .ok();
        }));
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let flow = match LoginFlow::new() {
            Ok(flow) => flow,
            Err(e) => {
                self.error = Some(e.to_string().into());
                cx.notify();
                return;
            }
        };
        let ready = self
            .headers
            .update(cx, |headers, cx| headers.take_typed(window, cx));
        if !ready {
            self.show_headers = true;
            cx.notify();
            return;
        }
        let request = match std::mem::replace(&mut self.step, Step::Credentials) {
            Step::FirstAdmin => {
                self.step = Step::FirstAdmin;
                let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
                let server = self.server_text(cx);
                let admin = NewAdmin {
                    username: text(&self.username),
                    password: self.password.read(cx).value().to_string(),
                    email: text(&self.email),
                    fullname: text(&self.fullname),
                };
                if admin.username.is_empty() || admin.fullname.is_empty() || server.is_empty() {
                    self.error = Some(t(cx, "login.fill_everything"));
                } else if !looks_like_email(&admin.email) {
                    self.error = Some(t(cx, "account.email_invalid"));
                } else if check_new_password(&admin.password, &admin.password).is_err() {
                    self.error = Some(t(cx, "login.password_short"));
                } else {
                    self.use_headers(cx);
                    let request = runtime::spawn(async move {
                        (flow.create_first_admin(server, admin).await, None)
                    })
                    .boxed_local();
                    return self.run(request, window, cx);
                }
                cx.notify();
                return;
            }
            Step::Credentials => {
                let server = self.server_text(cx);
                let username = self.username.read(cx).value().trim().to_string();
                let password = self.password.read(cx).value().to_string();
                if server.is_empty() || username.is_empty() || password.is_empty() {
                    self.error = Some(t(cx, "login.fill_everything"));
                    cx.notify();
                    return;
                }
                self.use_headers(cx);
                runtime::spawn(async move {
                    match flow.clone().verify_server(server.clone()).await {
                        LoginResult::ServerVerified => {
                            (flow.sign_in(server, username, password).await, None)
                        }
                        other => (other, None),
                    }
                })
                .boxed_local()
            }
            Step::Mfa(session) => {
                let code = self.code.read(cx).value().trim().to_string();
                runtime::spawn(async move { flow.verify_mfa(session, code).await }).boxed_local()
            }
            step @ Step::Browser { .. } => {
                self.step = step;
                return;
            }
        };
        self.run(request, window, cx);
    }

    fn run(
        &mut self,
        request: futures::future::LocalBoxFuture<
            'static,
            anyhow::Result<(LoginResult, Option<MfaSession>)>,
        >,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = request.await;
            this.update_in(cx, |view, window, cx| {
                view.busy = false;
                match outcome {
                    Ok((result, retry)) => view.handle(result, retry, window, cx),
                    Err(e) => view.error = Some(e.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Starts an OIDC sign-in: registers it with the server, then opens the
    /// provider's page in the browser.
    fn start_oidc(&mut self, provider: OidcProvider, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Ok(flow) = LoginFlow::new() else { return };
        self.use_headers(cx);
        let server = self.server_text(cx);
        let request = runtime::spawn(async move { flow.start_oidc(server, provider).await });
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let started = request.await;
            this.update(cx, |view, cx| {
                view.busy = false;
                match started {
                    Ok(Ok((url, pending))) => {
                        cx.open_url(&url);
                        view.step = Step::Browser { pending, url };
                    }
                    Ok(Err(e)) => view.error = Some(error_text(&e, cx)),
                    Err(e) => view.error = Some(e.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn returned_from_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(link) = cx.try_global::<SignInLink>().and_then(|l| l.0.clone()) else {
            return;
        };
        cx.set_global(SignInLink(None));
        let pending = match std::mem::replace(&mut self.step, Step::Credentials) {
            Step::Browser { pending, .. } => pending,
            step => {
                self.step = step;
                tracing::warn!("ignored a sign-in link: no sign-in was started here");
                return;
            }
        };
        let Ok(flow) = LoginFlow::new() else { return };
        let request = runtime::spawn(async move { (flow.finish_oidc(link, pending).await, None) })
            .boxed_local();
        self.run(request, window, cx);
    }

    fn cancel_browser(&mut self, cx: &mut Context<Self>) {
        if matches!(self.step, Step::Browser { .. }) {
            self.step = Step::Credentials;
            cx.notify();
        }
    }

    fn handle(
        &mut self,
        result: LoginResult,
        retry: Option<MfaSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            LoginResult::Success(info) => cx.emit(LoginEvent::SignedIn(Box::new(info.auth_state))),
            LoginResult::FirstTimeSetup(auth) => {
                // First-run questions (time zone, formats) are answered in the web app;
                // this account can still sign in here.
                if let Err(e) = SessionStorage::save_session(&auth) {
                    tracing::warn!("couldn't save the session: {e:#}");
                }
                cx.emit(LoginEvent::SignedIn(auth));
            }
            LoginResult::MfaRequired(session) => {
                self.step = Step::Mfa(session);
                self.code.update(cx, |code, cx| code.focus(window, cx));
            }
            LoginResult::FirstAdminRequired => {
                self.step = Step::FirstAdmin;
                self.email.update(cx, |email, cx| email.focus(window, cx));
            }
            LoginResult::ServerVerified => {}
            LoginResult::Error(error) => {
                if let Some(session) = retry {
                    self.step = Step::Mfa(session);
                }
                self.error = Some(error_text(&error, cx));
            }
        }
    }
}

/// A sign-in failure in the screen's words.
pub fn error_text(error: &LoginError, cx: &App) -> SharedString {
    match error {
        LoginError::Unreachable(_) => t(cx, "login.error_unreachable"),
        LoginError::NotPinepods => t(cx, "login.error_not_pinepods"),
        LoginError::OldServer(version) => {
            let (major, minor, patch) = MIN_SERVER_VERSION;
            let min = format!("{major}.{minor}.{patch}");
            tf(
                cx,
                "login.error_old_server",
                &[("version", version), ("min", &min)],
            )
        }
        LoginError::WrongCredentials => t(cx, "login.error_wrong_password"),
        LoginError::PasswordLoginDisabled => t(cx, "login.error_password_disabled"),
        LoginError::TooManyAttempts => t(cx, "login.error_too_many"),
        LoginError::MfaRejected => t(cx, "login.error_mfa_rejected"),
        LoginError::KeyRejected => t(cx, "login.error_key_rejected"),
        LoginError::OidcMismatch => t(cx, "login.error_sso_mismatch"),
        LoginError::Oidc(code) => match code.as_str() {
            "no_access" => t(cx, "login.error_sso_no_access"),
            "username_conflict" => t(cx, "login.error_sso_username_conflict"),
            "email_required" => t(cx, "login.error_sso_email_required"),
            _ => tf(cx, "login.error_sso_failed", &[("code", code)]),
        },
        LoginError::Other(detail) => detail.clone().into(),
    }
}

/// `#rrggbb` (or `#rgb`) to a colour.
pub fn hex_color(hex: &str) -> Option<Hsla> {
    let hex = hex.trim().trim_start_matches('#');
    let value = match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok()?,
        3 => {
            let short = u32::from_str_radix(hex, 16).ok()?;
            let (r, g, b) = ((short >> 8) & 0xf, (short >> 4) & 0xf, short & 0xf);
            ((r * 0x11) << 16) | ((g * 0x11) << 8) | (b * 0x11)
        }
        _ => return None,
    };
    Some(rgb(value).into())
}

impl LoginView {
    /// Custom headers, folded away until asked for, and where to go without a password.
    fn advanced(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let server = self.server_text(cx);
        let count = self.headers.read(cx).headers().len();
        let label = if count > 0 {
            format!("{} ({count})", t(cx, "login.advanced")).into()
        } else {
            t(cx, "login.advanced")
        };
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        Button::new("advanced")
                            .label(label)
                            .icon(if self.show_headers {
                                Ph::CaretUp
                            } else {
                                Ph::CaretDown
                            })
                            .ghost()
                            .small()
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.show_headers = !view.show_headers;
                                cx.notify();
                            })),
                    )
                    .when(server.contains(['.', ':']), |row| {
                        row.child(
                            Button::new("forgot")
                                .label(t(cx, "login.forgot"))
                                .link()
                                .small()
                                .on_click(move |_, _, cx| {
                                    cx.open_url(&normalize_server_url(&server))
                                }),
                        )
                    }),
            )
            .when(self.show_headers, |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(cx, "connection.headers_body")),
                )
                .child(self.headers.clone())
            })
    }

    fn provider_button(
        &self,
        index: usize,
        provider: &OidcProvider,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let bg = hex_color(&provider.button_color).unwrap_or(theme.secondary);
        let fg = hex_color(&provider.button_text_color).unwrap_or(theme.foreground);
        let icon = provider
            .icon_svg
            .as_ref()
            .filter(|svg| svg.contains("<svg"))
            .map(|svg| {
                Arc::new(Image::from_bytes(
                    ImageFormat::Svg,
                    svg.clone().into_bytes(),
                ))
            });
        let clicked = provider.clone();
        h_flex()
            .id(("oidc", index))
            .w_full()
            .h(px(44.))
            .gap_2()
            .justify_center()
            .rounded(theme.radius_lg)
            .bg(bg)
            .text_color(fg)
            .font_weight(FontWeight::MEDIUM)
            .border_1()
            .border_color(theme.foreground.opacity(0.1))
            .cursor_pointer()
            .hover(|s| s.opacity(0.9))
            .active(|s| s.opacity(0.8))
            .when_some(icon, |b, icon| b.child(img(icon).size(px(20.))))
            .child(provider.label().to_string())
            .on_click(
                cx.listener(move |view, _, window, cx| {
                    view.start_oidc(clicked.clone(), window, cx)
                }),
            )
    }
}

impl Render for LoginView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let mfa = matches!(self.step, Step::Mfa(_));
        let browser = matches!(self.step, Step::Browser { .. });
        let first_admin = matches!(self.step, Step::FirstAdmin);
        let providers = self.shown_providers(cx).cloned().unwrap_or_default();
        let sso_only = providers.disable_standard_login && !providers.providers.is_empty();
        let muted = theme.muted_foreground;
        let field = |label: SharedString, icon: Ph, input: &Entity<InputState>| {
            v_flex()
                .gap_1p5()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(label))
                .child(
                    Input::new(input)
                        .large()
                        .prefix(Icon::new(icon).small().text_color(muted)),
                )
        };

        let form = if browser {
            let url = match &self.step {
                Step::Browser { url, .. } => url.clone(),
                _ => String::new(),
            };
            v_flex()
                .gap_3()
                .child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(Icon::new(Ph::Globe).small())
                        .child(div().flex_1().min_w_0().child(t(cx, "login.sso_waiting"))),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("sso-reopen")
                                .outline()
                                .label(t(cx, "login.sso_reopen"))
                                .on_click(move |_, _, cx| cx.open_url(&url)),
                        )
                        .child(
                            Button::new("sso-cancel")
                                .ghost()
                                .label(t(cx, "login.sso_cancel"))
                                .on_click(cx.listener(|view, _, _, cx| view.cancel_browser(cx))),
                        ),
                )
        } else if mfa {
            v_flex()
                .gap_4()
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(t(cx, "login.mfa_prompt")),
                )
                .child(field(t(cx, "login.mfa_code"), Ph::LockSimple, &self.code))
        } else {
            v_flex()
                .gap_4()
                .child(field(t(cx, "login.server"), Ph::Globe, &self.server))
                .when(first_admin, |form| {
                    form.child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(t(cx, "login.first_admin_body")),
                    )
                    .child(field(
                        t(cx, "login.fullname"),
                        Ph::UserCircle,
                        &self.fullname,
                    ))
                    .child(field(
                        t(cx, "login.email"),
                        Ph::Envelope,
                        &self.email,
                    ))
                })
                .when(!sso_only, |form| {
                    form.child(field(t(cx, "login.username"), Ph::User, &self.username))
                        .child(
                            v_flex()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(t(cx, "login.password")),
                                )
                                .child(
                                    Input::new(&self.password).large().mask_toggle().prefix(
                                        Icon::new(Ph::LockSimple).small().text_color(muted),
                                    ),
                                ),
                        )
                })
                .child(self.advanced(cx))
        };

        let show_providers = !mfa && !browser && !first_admin && !providers.providers.is_empty();
        let provider_buttons: Vec<_> = if show_providers {
            providers
                .providers
                .iter()
                .enumerate()
                .map(|(i, p)| self.provider_button(i, p, cx).into_any_element())
                .collect()
        } else {
            Vec::new()
        };
        let theme = cx.theme();

        let card = v_flex()
            .w(px(420.))
            .p_8()
            .gap_6()
            .rounded(px(20.))
            .bg(theme.background.opacity(0.9))
            .border_1()
            .border_color(theme.foreground.opacity(0.08))
            .shadow_2xl()
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        img("images/logo.png")
                            .size(px(52.))
                            .rounded(px(12.))
                            .shadow_md(),
                    )
                    .child(
                        v_flex()
                            .child(
                                div()
                                    .text_2xl()
                                    .font_weight(FontWeight::BOLD)
                                    .child("PinePods"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(t(cx, "login.tagline")),
                            ),
                    ),
            )
            .when_some(self.notice.clone(), |card, notice| {
                card.child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(Icon::new(Ph::Info).small())
                        .child(notice),
                )
            })
            .child(form)
            .when_some(self.error.clone(), |card, error| {
                card.child(
                    h_flex()
                        .gap_2()
                        .items_start()
                        .p_3()
                        .rounded(theme.radius)
                        .bg(theme.danger.opacity(0.12))
                        .text_sm()
                        .text_color(theme.danger)
                        .child(Icon::new(Ph::WarningCircle).small())
                        .child(div().flex_1().min_w_0().child(error)),
                )
            })
            .when(!browser && !sso_only, |card| {
                card.child(
                    Button::new("sign-in")
                        .primary()
                        .large()
                        .w_full()
                        .loading(self.busy)
                        .label(t(
                            cx,
                            if mfa {
                                "login.verify"
                            } else if first_admin {
                                "login.create_admin"
                            } else {
                                "login.sign_in"
                            },
                        ))
                        .on_click(cx.listener(|view, _, window, cx| view.submit(window, cx))),
                )
            })
            .when(show_providers, |card| {
                card.child(
                    v_flex()
                        .gap_3()
                        .when(!sso_only, |col| {
                            col.child(
                                h_flex()
                                    .gap_3()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(div().flex_1().h(px(1.)).bg(theme.border))
                                    .child(t(cx, "login.or_continue_with"))
                                    .child(div().flex_1().h(px(1.)).bg(theme.border)),
                            )
                        })
                        .children(provider_buttons),
                )
            });

        div()
            .size_full()
            .relative()
            .bg(theme.background)
            .font_family(crate::theme::FONT_FAMILY)
            .text_color(theme.foreground)
            .child(
                img("images/login-bg.webp")
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            )
            // Darkens the photo toward the bottom so the card stands out on it.
            .child(div().absolute().inset_0().bg(linear_gradient(
                180.,
                linear_color_stop(black().opacity(0.05), 0.),
                linear_color_stop(black().opacity(0.45), 1.),
            )))
            .child(
                v_flex()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .child(
                        div().relative().child(card).with_animation(
                            "login-in",
                            Animation::new(std::time::Duration::from_millis(480))
                                .with_easing(ease_out_quint()),
                            |card, d| card.top(px(16. * (1. - d))).opacity(d),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::hex_color;
    use gpui_kit::{Hsla, rgb};

    #[test]
    fn reads_button_colours() {
        assert_eq!(hex_color("#ff0000"), Some(Hsla::from(rgb(0xff0000))));
        assert_eq!(hex_color("#0f0"), Some(Hsla::from(rgb(0x00ff00))));
        assert_eq!(hex_color("blue"), None);
    }
}
