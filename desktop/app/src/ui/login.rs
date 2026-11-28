//! Signing in: server, username and password, then a code if the account has MFA.

use futures::FutureExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::auth::login_flow::MfaSession;
use pinepods_core::auth::{AuthState, LoginFlow, LoginResult, SessionStorage};

use crate::i18n::t;
use crate::icons::Ph;
use crate::runtime;

pub enum LoginEvent {
    SignedIn(Box<AuthState>),
}

impl EventEmitter<LoginEvent> for LoginView {}

enum Step {
    Credentials,
    Mfa(MfaSession),
}

pub struct LoginView {
    server: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    code: Entity<InputState>,
    step: Step,
    busy: bool,
    error: Option<SharedString>,
    notice: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl LoginView {
    /// `server` prefills the server field, after a session was rejected.
    pub fn new(server: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        ];
        Self {
            server: server_input,
            username,
            password,
            code,
            step: Step::Credentials,
            busy: false,
            error: None,
            notice: server.map(|_| t(cx, "login.session_expired")),
            _subscriptions,
        }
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
        let request = match std::mem::replace(&mut self.step, Step::Credentials) {
            Step::Credentials => {
                let server = self.server.read(cx).value().trim().to_string();
                let username = self.username.read(cx).value().trim().to_string();
                let password = self.password.read(cx).value().to_string();
                if server.is_empty() || username.is_empty() || password.is_empty() {
                    self.error = Some(t(cx, "login.fill_everything"));
                    cx.notify();
                    return;
                }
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
        };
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
                self.error = Some(t(cx, "login.first_admin_required"))
            }
            LoginResult::ServerVerified => {}
            LoginResult::Error(message) => {
                if let Some(session) = retry {
                    self.step = Step::Mfa(session);
                }
                self.error = Some(message.into());
            }
        }
    }
}

impl Render for LoginView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let mfa = matches!(self.step, Step::Mfa(_));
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

        let form = if mfa {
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
                .child(field(t(cx, "login.username"), Ph::User, &self.username))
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
                            Input::new(&self.password)
                                .large()
                                .mask_toggle()
                                .prefix(Icon::new(Ph::LockSimple).small().text_color(muted)),
                        ),
                )
        };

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
                        .child(div().flex_1().child(error)),
                )
            })
            .child(
                Button::new("sign-in")
                    .primary()
                    .large()
                    .w_full()
                    .loading(self.busy)
                    .label(t(cx, if mfa { "login.verify" } else { "login.sign_in" }))
                    .on_click(cx.listener(|view, _, window, cx| view.submit(window, cx))),
            );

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
