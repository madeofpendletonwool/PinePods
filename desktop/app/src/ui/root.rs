//! The window's root: the saved session is checked at startup, then it shows either
//! the sign-in screen or the app.

use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::*;
use pinepods_core::auth::{AuthState, LoginFlow, Restored, SessionInfo};
use pinepods_core::theme::Tokens;

use crate::runtime;
use crate::session::{self, Session};
use crate::ui::login::{LoginEvent, LoginView};
use crate::ui::shell::{Shell, ShellEvent};

enum Screen {
    Starting,
    Login(Entity<LoginView>),
    Main(Entity<Shell>),
}

pub struct RootView {
    screen: Screen,
    _subscription: Option<Subscription>,
}

impl RootView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The window was closed and opened again while signed in.
        if cx.has_global::<Session>() {
            let mut root = Self {
                screen: Screen::Starting,
                _subscription: None,
            };
            root.show_main(window, cx);
            return root;
        }
        // Development: the sign-in screen for this server, whatever is saved.
        if let Ok(server) = std::env::var("PINEPODS_DEV_LOGIN") {
            let mut root = Self {
                screen: Screen::Starting,
                _subscription: None,
            };
            root.show_login(Some(server).filter(|s| !s.is_empty()), false, window, cx);
            return root;
        }
        cx.observe_window_appearance(window, |_, _, cx| {
            if cx.has_global::<Session>() {
                load_theme(cx);
            }
        })
        .detach();
        let from_env = std::env::var("PINEPODS_SERVER")
            .ok()
            .zip(std::env::var("PINEPODS_API_KEY").ok());
        let restore = runtime::spawn(async move {
            let flow = match LoginFlow::new() {
                Ok(flow) => flow,
                Err(e) => {
                    tracing::warn!("couldn't start sign-in: {e:#}");
                    return Restored::None;
                }
            };
            // An account given in the environment signs in without being saved.
            if let Some((server, key)) = from_env {
                return match flow.account_for_key(server, key).await {
                    Ok(auth_state) => Restored::Session(Box::new(SessionInfo { auth_state })),
                    Err(e) => {
                        tracing::warn!("PINEPODS_SERVER/PINEPODS_API_KEY didn't sign in: {e:#}");
                        Restored::None
                    }
                };
            }
            flow.restore_session().await
        });
        cx.spawn_in(window, async move |this, cx| {
            let restored = restore.await.unwrap_or(Restored::None);
            this.update_in(cx, |root, window, cx| match restored {
                Restored::Session(info) => {
                    crate::offline::set(crate::offline::forced(), cx);
                    root.signed_in(info.auth_state, window, cx)
                }
                Restored::Offline(info) => {
                    crate::offline::set(true, cx);
                    root.signed_in(info.auth_state, window, cx)
                }
                Restored::None => root.show_login(None, false, window, cx),
                Restored::Rejected { server } => root.show_login(Some(server), true, window, cx),
            })
            .ok();
        })
        .detach();
        Self {
            screen: Screen::Starting,
            _subscription: None,
        }
    }

    fn show_login(
        &mut self,
        server: Option<String>,
        expired: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let login = cx.new(|cx| LoginView::new(server, expired, window, cx));
        self._subscription = Some(
            cx.subscribe_in(&login, window, |root, _, event, window, cx| match event {
                LoginEvent::SignedIn(auth) => root.signed_in((**auth).clone(), window, cx),
            }),
        );
        self.screen = Screen::Login(login);
        cx.notify();
    }

    fn signed_in(&mut self, auth: AuthState, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = session::start(auth, cx) {
            tracing::error!("couldn't start: {e:#}");
            self.show_login(None, false, window, cx);
            return;
        }
        load_theme(cx);
        load_date_format(cx);
        self.show_main(window, cx);
    }

    fn show_main(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shell = cx.new(|cx| Shell::new(window, cx));
        self._subscription = Some(
            cx.subscribe_in(&shell, window, |root, _, event, window, cx| match event {
                ShellEvent::SignedOut { switch_server } => {
                    let server = cx.try_global::<Session>().map(|s| s.server().to_string());
                    session::sign_out(cx);
                    let server = server.filter(|_| !switch_server);
                    root.show_login(server, false, window, cx);
                }
            }),
        );
        self.screen = Screen::Main(shell);
        cx.notify();
        // A link opened before signing in.
        cx.defer_in(window, |_, window, cx| {
            crate::platform::deep_link::open_pending(window, cx)
        });
    }
}

fn load_date_format(cx: &mut App) {
    let http = crate::ui::request::http(cx);
    let clock = runtime::spawn(async move { http.account_clock().await });
    cx.spawn(async move |cx| {
        if let Ok(Ok(clock)) = clock.await {
            crate::ui::set_date_format(&clock.dateformat);
            cx.update(|cx| cx.refresh_windows());
        }
    })
    .detach();
}

fn system_is_dark(cx: &App) -> bool {
    matches!(
        cx.window_appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// Uses the account's theme, or the one it has for the system's light or dark look: built in or one of its custom themes.
pub(crate) fn load_theme(cx: &mut App) {
    let api = cx.global::<Session>().api();
    let dark = system_is_dark(cx);
    let request = runtime::spawn(async move {
        let name = match api.http().theme_settings().await {
            Ok(settings) => crate::theme::chosen(&settings, dark).to_string(),
            Err(_) => api.get_theme().await.ok()?,
        };
        if Tokens::builtin(&name).is_some() {
            return Some((name, None));
        }
        let custom = api.get_custom_themes().await.ok()?;
        let tokens = custom
            .iter()
            .find(|c| c.name == name)
            .and_then(Tokens::from_custom);
        Some((name, tokens))
    });
    cx.spawn(async move |cx| {
        if let Ok(Some((name, custom))) = request.await {
            cx.update(|cx| match custom {
                Some(tokens) => crate::theme::apply(&name, &tokens, cx),
                None => crate::theme::apply_named(&name, cx),
            });
        }
    })
    .detach();
}

impl Render for RootView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.screen {
            Screen::Starting => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_4()
                .bg(cx.theme().background)
                .child(img("images/logo.png").size(px(72.)).rounded(px(16.)))
                .child(Spinner::new().color(crate::theme::accent(cx)))
                .into_any_element(),
            Screen::Login(login) => login.clone().into_any_element(),
            Screen::Main(shell) => shell.clone().into_any_element(),
        }
    }
}
