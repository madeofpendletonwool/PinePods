//! How this computer reaches the server: a second address and custom headers.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::net::{AddressCheck, Connection, link};

use super::{group, note};
use crate::i18n::t;
use crate::icons::Ph;
use crate::runtime;
use crate::ui::headers::{HeaderEditor, HeadersChanged};
use crate::ui::request::http;

pub struct ConnectionSection {
    second: Entity<InputState>,
    headers: Entity<HeaderEditor>,
    busy: bool,
    problem: Option<&'static str>,
    _changes: Task<()>,
    _headers: Subscription,
}

impl ConnectionSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let connection = Connection::global();
        let second =
            cx.new(|cx| InputState::new(window, cx).placeholder("http://192.168.1.10:8040"));
        let headers = cx.new(|cx| HeaderEditor::new(connection.headers(), window, cx));
        let _headers = cx.subscribe(&headers, |_, editor, _: &HeadersChanged, cx| {
            Connection::global().set_headers(editor.read(cx).headers().to_vec());
        });
        let mut changes = connection.subscribe();
        let _changes = cx.spawn(async move |this, cx| {
            while changes.changed().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        Self {
            second,
            headers,
            busy: false,
            problem: None,
            _changes,
            _headers,
        }
    }

    /// Runs `work` with the buttons off, then shows how it went.
    fn run(
        &mut self,
        work: impl Future<Output = Option<&'static str>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.problem = None;
        cx.notify();
        let work = runtime::spawn(work);
        cx.spawn(async move |this, cx| {
            let problem = work.await.unwrap_or(None);
            this.update(cx, |section, cx| {
                section.busy = false;
                section.problem = problem;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.second.read(cx).value().trim().to_string();
        let Some(address) = tidy(&typed) else {
            self.problem = Some("connection.bad_address");
            cx.notify();
            return;
        };
        if Connection::global().info().server.as_deref() == Some(address.as_str()) {
            self.problem = Some("connection.same_address");
            cx.notify();
            return;
        }
        self.second
            .update(cx, |input, cx| input.set_value("", window, cx));
        let http = http(cx);
        self.run(
            async move {
                match link::add_alternate(&Connection::global(), &http, &address).await {
                    AddressCheck::NotPinepods => Some("connection.not_pinepods"),
                    AddressCheck::DifferentServer => Some("connection.different_server"),
                    _ => None,
                }
            },
            cx,
        );
    }

    fn address(
        &self,
        address: &str,
        second: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let info = Connection::global().info();
        let theme = cx.theme().clone();
        let active = info.active.as_deref() == Some(address);
        let result = info.results.get(address);
        let status = match result {
            _ if active => ("connection.in_use", theme.success),
            Some(AddressCheck::Ok) => ("connection.reachable", theme.muted_foreground),
            Some(AddressCheck::Unreachable) => ("connection.unreachable", theme.muted_foreground),
            Some(AddressCheck::NotPinepods) => ("connection.not_pinepods", theme.danger),
            Some(AddressCheck::DifferentServer) => ("connection.different_server", theme.danger),
            Some(AddressCheck::Unconfirmed) => ("connection.unconfirmed", theme.warning),
            None => ("connection.unchecked", theme.muted_foreground),
        };
        let trustable = !active
            && info.needs_confirmation()
            && matches!(
                result,
                Some(AddressCheck::DifferentServer | AddressCheck::Unconfirmed)
            );
        let trusted = address.to_string();
        h_flex()
            .gap_4()
            .px_4()
            .py_3()
            .rounded(theme.radius_lg)
            .bg(theme.muted)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .child(address.to_string()),
                    )
                    .child(div().text_sm().text_color(status.1).child(t(cx, status.0))),
            )
            .when(trustable, |row| {
                row.child(
                    Button::new(("use-anyway", usize::from(second)))
                        .label(t(cx, "connection.use_anyway"))
                        .small()
                        .outline()
                        .on_click(move |_, _, _| Connection::global().trust(&trusted)),
                )
            })
            .when(info.alternate.is_some(), |row| {
                row.child(
                    Radio::new(("prefer", usize::from(second)))
                        .label(t(cx, "connection.preferred"))
                        .checked(info.prefer_alternate == second)
                        .on_click(cx.listener(move |section, _, _, cx| {
                            section.run(
                                async move {
                                    Connection::global().prefer_alternate(second).await;
                                    None
                                },
                                cx,
                            )
                        })),
                )
            })
    }
}

/// An address as it's saved: with a scheme, without a trailing slash.
fn tidy(typed: &str) -> Option<String> {
    if typed.ends_with("://") {
        return None;
    }
    let typed = typed.trim_end_matches('/');
    let with_scheme = if typed.contains("://") {
        typed.to_string()
    } else {
        format!("http://{typed}")
    };
    let rest = with_scheme
        .strip_prefix("http://")
        .or_else(|| with_scheme.strip_prefix("https://"))?;
    (!rest.is_empty() && !rest.contains(char::is_whitespace) && !rest.starts_with(['/', ':']))
        .then_some(with_scheme)
}

impl Render for ConnectionSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let info = Connection::global().info();
        let theme = cx.theme().clone();
        let plain = [&info.server, &info.alternate]
            .into_iter()
            .flatten()
            .any(|a| a.starts_with("http://"));
        let addresses = group(t(cx, "connection.addresses"), cx)
            .child(note(t(cx, "connection.addresses_body"), cx))
            .children(info.server.as_deref().map(|a| self.address(a, false, cx)))
            .children(info.alternate.as_deref().map(|a| self.address(a, true, cx)))
            .child(if info.alternate.is_some() {
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("check-addresses")
                            .icon(Ph::ArrowsClockwise)
                            .label(t(cx, "connection.check_again"))
                            .small()
                            .outline()
                            .loading(self.busy)
                            .on_click(cx.listener(|section, _, _, cx| {
                                section.run(
                                    async {
                                        Connection::global().recheck().await;
                                        None
                                    },
                                    cx,
                                )
                            })),
                    )
                    .child(
                        Button::new("remove-second")
                            .label(t(cx, "connection.remove_second"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(|section, _, _, cx| {
                                let http = http(cx);
                                section.run(
                                    async move {
                                        link::remove_alternate(&Connection::global(), &http).await;
                                        None
                                    },
                                    cx,
                                )
                            })),
                    )
            } else {
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.second)))
                    .child(
                        Button::new("add-second")
                            .label(t(cx, "connection.add_second"))
                            .outline()
                            .loading(self.busy)
                            .on_click(
                                cx.listener(|section, _, window, cx| section.add(window, cx)),
                            ),
                    )
            })
            .when_some(self.problem, |col, key| {
                col.child(div().text_sm().text_color(theme.danger).child(t(cx, key)))
            });
        v_flex().child(addresses).child(
            group(t(cx, "connection.headers"), cx)
                .child(note(t(cx, "connection.headers_body"), cx))
                .child(self.headers.clone())
                .when(plain && !info.header_names.is_empty(), |col| {
                    col.child(
                        div()
                            .text_sm()
                            .text_color(theme.warning)
                            .child(t(cx, "connection.headers_plain")),
                    )
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::tidy;

    #[test]
    fn tidies_addresses() {
        assert_eq!(tidy("10.0.0.2:8040/").unwrap(), "http://10.0.0.2:8040");
        assert_eq!(tidy("https://a.example").unwrap(), "https://a.example");
        for bad in ["", "ftp://a", "http://", "a b"] {
            assert_eq!(tidy(bad), None, "{bad}");
        }
    }
}
