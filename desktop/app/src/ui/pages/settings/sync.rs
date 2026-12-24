//! Podcast sync: the server's own gpodder endpoint for apps like AntennaPod, and
//! syncing with another gpodder or Nextcloud server.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{
    ApiError, AppPassword, SyncCredentials, SyncDevice, SyncServerInfo, SyncTarget,
};

use super::{api, failed, field, group, note, notify_done, notify_error, row, send, spinner, when};
use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::ui::{Labelled as _, Loadable};

struct State {
    server: SyncServerInfo,
    passwords: Vec<AppPassword>,
    target: Option<SyncTarget>,
    devices: Vec<SyncDevice>,
}

pub struct SyncSection {
    state: Loadable<State>,
    kind: &'static str,
    url: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    device: Entity<InputState>,
    label: Entity<InputState>,
    busy: bool,
}

impl SyncSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = |placeholder: SharedString,
                     masked: bool,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .masked(masked)
            })
        };
        let section = Self {
            state: Loadable::Loading,
            kind: "gpodder",
            url: input("https://gpodder.example.com".into(), false, window, cx),
            username: input(t(cx, "settings.sync_username"), false, window, cx),
            password: input(t(cx, "settings.sync_password"), true, window, cx),
            device: input("pinepods".into(), false, window, cx),
            label: input(t(cx, "settings.app_password_label"), false, window, cx),
            busy: false,
        };
        let mut section = section;
        section.reload(window, cx);
        section
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let api = api(cx);
        send(
            window,
            cx,
            async move {
                let server = api.get_sync_server().await?;
                let passwords = if server.enabled {
                    api.list_app_passwords().await.unwrap_or_default()
                } else {
                    Vec::new()
                };
                let target = api.get_sync_target().await?;
                let devices = api.http().sync_devices().await.unwrap_or_default();
                Ok::<_, ApiError>(State {
                    devices,
                    server,
                    passwords,
                    target,
                })
            },
            |section: &mut Self, result, _, _| {
                section.state = match result {
                    Ok(state) => Loadable::Ready(state),
                    Err(e) => Loadable::Failed(e),
                };
            },
        );
    }

    /// Runs a change and reloads the section after it, notifying with `done_key`.
    fn act<T: Send + 'static>(
        &mut self,
        request: impl std::future::Future<Output = pinepods_core::api::ApiResult<T>> + Send + 'static,
        done_key: Option<&'static str>,
        then: impl FnOnce(&mut Self, &T, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        cx.notify();
        send(
            window,
            cx,
            request,
            move |section: &mut Self, result: crate::ui::request::Outcome<T>, window, cx| {
                section.busy = false;
                match result {
                    Ok(value) => {
                        if let Some(key) = done_key {
                            notify_done(key, window, cx);
                        }
                        then(section, &value, window, cx);
                        section.reload(window, cx);
                    }
                    Err(e) => notify_error(e, window, cx),
                }
            },
        );
    }

    fn set_server(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let api = api(cx);
        self.act(
            async move { api.set_sync_server(on).await },
            None,
            |_, _, _, _| {},
            window,
            cx,
        );
    }

    fn create_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.label.read(cx).value().trim().to_string();
        let label = if label.is_empty() {
            "PinePods".to_string()
        } else {
            label
        };
        let api = api(cx);
        self.act(
            async move { api.create_app_password(&label).await },
            None,
            |section, created, window, cx| {
                section
                    .label
                    .update(cx, |input, cx| input.set_value("", window, cx));
                show_password(created.password.clone(), window, cx);
            },
            window,
            cx,
        );
    }

    fn revoke(&mut self, password: AppPassword, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let page = page.clone();
            let id = password.id;
            alert
                .confirm()
                .title(t(cx, "settings.app_password_revoke_title"))
                .description(tf(
                    cx,
                    "settings.app_password_revoke_body",
                    &[("label", &password.label)],
                ))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t(cx, "settings.revoke"))
                        .ok_variant(ButtonVariant::Danger)
                        .cancel_text(t(cx, "common.cancel")),
                )
                .on_ok(move |_, window, cx| {
                    let api = api(cx);
                    page.update(cx, |section, cx| {
                        section.act(
                            async move { api.revoke_app_password(id).await },
                            None,
                            |_, _, _, _| {},
                            window,
                            cx,
                        )
                    })
                    .ok();
                    true
                })
        });
    }

    fn credentials(&self, cx: &App) -> SyncCredentials {
        let value = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let device = value(&self.device);
        SyncCredentials {
            kind: self.kind.to_string(),
            url: value(&self.url),
            username: value(&self.username),
            password: Some(value(&self.password)).filter(|p| !p.is_empty()),
            device_name: Some(device).filter(|d| !d.is_empty() && self.kind == "gpodder"),
        }
    }

    fn test_target(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let api = api(cx);
        let credentials = self.credentials(cx);
        self.busy = true;
        cx.notify();
        send(
            window,
            cx,
            async move { api.test_sync_target(&credentials).await },
            |section: &mut Self, result, window, cx| {
                section.busy = false;
                match result {
                    Ok(r) if r.success => notify_done("settings.sync_test_ok", window, cx),
                    Ok(r) => notify_error(r.message, window, cx),
                    Err(e) => notify_error(e, window, cx),
                }
            },
        );
    }

    fn save_target(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let api = api(cx);
        let credentials = self.credentials(cx);
        self.act(
            async move { api.save_sync_target(&credentials).await },
            Some("settings.sync_connected"),
            |section, _, window, cx| {
                section
                    .password
                    .update(cx, |input, cx| input.set_value("", window, cx));
            },
            window,
            cx,
        );
    }

    fn sync_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let api = api(cx);
        self.busy = true;
        cx.notify();
        send(
            window,
            cx,
            async move { api.run_sync().await },
            |section: &mut Self, result, window, cx| {
                section.busy = false;
                match result {
                    Ok(r) if r.success => notify_done("settings.sync_done", window, cx),
                    Ok(r) => notify_error(r.message.unwrap_or_default(), window, cx),
                    Err(e) => notify_error(e, window, cx),
                }
                section.reload(window, cx);
            },
        );
    }

    fn disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let page = page.clone();
            alert
                .confirm()
                .title(t(cx, "settings.sync_disconnect_title"))
                .description(t(cx, "settings.sync_disconnect_body"))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t(cx, "settings.sync_disconnect"))
                        .ok_variant(ButtonVariant::Danger)
                        .cancel_text(t(cx, "common.cancel")),
                )
                .on_ok(move |_, window, cx| {
                    let api = api(cx);
                    page.update(cx, |section, cx| {
                        section.act(
                            async move { api.delete_sync_target().await },
                            None,
                            |_, _, _, _| {},
                            window,
                            cx,
                        )
                    })
                    .ok();
                    true
                })
        });
    }

    fn server_group(&self, state: &State, cx: &mut Context<Self>) -> Div {
        let server = &state.server;
        let mut group = group(t(cx, "settings.sync_this_server"), cx).child(row(
            t(cx, "settings.sync_server_toggle"),
            Some(t(cx, "settings.sync_server_description")),
            Switch::new("sync-server")
                .checked(server.enabled)
                .on_click(cx.listener(|section, checked: &bool, window, cx| {
                    section.set_server(*checked, window, cx)
                })),
            cx,
        ));
        if let Some(notice) = server.notice.clone() {
            group = group.child(note(notice, cx));
        }
        if !server.enabled {
            return group;
        }
        let theme = cx.theme().clone();
        group = group
            .child(row(
                t(cx, "settings.sync_server_address"),
                Some(tf(
                    cx,
                    "settings.sync_server_sign_in",
                    &[("username", &server.username)],
                )),
                copy_button("copy-sync-url", server.server_url.clone(), cx),
                cx,
            ))
            .child(
                div()
                    .pt_2()
                    .font_weight(FontWeight::MEDIUM)
                    .child(t(cx, "settings.app_passwords")),
            )
            .child(note(t(cx, "settings.app_passwords_description"), cx));
        if state.passwords.is_empty() {
            group = group.child(note(t(cx, "settings.app_passwords_none"), cx));
        }
        for password in &state.passwords {
            let used = match password.last_used_at {
                Some(at) => tf(cx, "settings.last_used", &[("when", &when(at))]),
                None => t(cx, "settings.never_used"),
            };
            let target = password.clone();
            group = group.child(
                h_flex()
                    .gap_3()
                    .px_4()
                    .py_2()
                    .rounded(theme.radius_lg)
                    .bg(theme.muted)
                    .child(
                        Icon::new(Ph::Key)
                            .small()
                            .text_color(theme.muted_foreground),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().truncate().child(password.label.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(used),
                            ),
                    )
                    .child(
                        Button::new(("revoke-app-password", password.id as u64))
                            .label(t(cx, "settings.revoke"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |section, _, window, cx| {
                                section.revoke(target.clone(), window, cx)
                            })),
                    ),
            );
        }
        group.child(
            h_flex()
                .gap_2()
                .child(div().flex_1().child(Input::new(&self.label).small()))
                .child(
                    Button::new("create-app-password")
                        .icon(Ph::Plus)
                        .label(t(cx, "settings.app_password_create"))
                        .small()
                        .outline()
                        .loading(self.busy)
                        .on_click(cx.listener(|section, _, window, cx| {
                            section.create_password(window, cx)
                        })),
                ),
        )
    }

    fn target_group(&self, state: &State, cx: &mut Context<Self>) -> Div {
        let group = group(t(cx, "settings.sync_other_server"), cx);
        if let Some(target) = &state.target {
            let kind = kind_label(&target.kind, cx);
            let status: SharedString = match (&target.last_error, target.last_success_at) {
                (Some(error), _) if target.consecutive_failures > 0 => {
                    tf(cx, "settings.sync_failing", &[("error", error)])
                }
                (_, Some(at)) => tf(cx, "settings.sync_last", &[("when", &when(at))]),
                _ => t(cx, "settings.sync_never"),
            };
            return group.child(row(
                format!("{kind} · {}", target.url).into(),
                Some(
                    format!(
                        "{} · {status}",
                        tf(cx, "settings.sync_as", &[("username", &target.username)])
                    )
                    .into(),
                ),
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("sync-now")
                            .icon(Ph::ArrowsClockwise)
                            .label(t(cx, "settings.sync_now"))
                            .small()
                            .outline()
                            .loading(self.busy)
                            .on_click(
                                cx.listener(|section, _, window, cx| section.sync_now(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("sync-disconnect")
                            .label(t(cx, "settings.sync_disconnect"))
                            .small()
                            .ghost()
                            .on_click(
                                cx.listener(|section, _, window, cx| {
                                    section.disconnect(window, cx)
                                }),
                            ),
                    ),
                cx,
            ));
        }
        let kind = self.kind;
        let kind_button = Button::new("sync-kind")
            .label(kind_label(kind, cx))
            .small()
            .outline()
            .dropdown_caret(true)
            .dropdown_menu({
                let page = cx.entity().downgrade();
                move |menu, _, cx| {
                    ["gpodder", "nextcloud"].into_iter().fold(menu, |menu, k| {
                        let page = page.clone();
                        menu.item(
                            PopupMenuItem::new(kind_label(k, cx))
                                .checked(k == kind)
                                .on_click(move |_, _, cx| {
                                    page.update(cx, |section, cx| {
                                        section.kind = k;
                                        cx.notify();
                                    })
                                    .ok();
                                }),
                        )
                    })
                }
            });
        group
            .child(note(t(cx, "settings.sync_other_description"), cx))
            .child(
                super::form_card(cx)
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(t(cx, "settings.sync_kind")),
                            )
                            .child(kind_button),
                    )
                    .child(field(
                        t(cx, "settings.sync_url"),
                        Input::new(&self.url).small(),
                        cx,
                    ))
                    .child(field(
                        t(cx, "settings.sync_username"),
                        Input::new(&self.username).small(),
                        cx,
                    ))
                    .child(field(
                        t(cx, "settings.sync_password"),
                        Input::new(&self.password).small().mask_toggle(),
                        cx,
                    ))
                    .when(kind == "gpodder", |col| {
                        col.child(field(
                            t(cx, "settings.sync_device"),
                            Input::new(&self.device).small(),
                            cx,
                        ))
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("sync-test")
                                    .label(t(cx, "settings.sync_test"))
                                    .small()
                                    .outline()
                                    .loading(self.busy)
                                    .on_click(cx.listener(|section, _, window, cx| {
                                        section.test_target(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("sync-connect")
                                    .label(t(cx, "settings.sync_connect"))
                                    .small()
                                    .primary()
                                    .loading(self.busy)
                                    .on_click(cx.listener(|section, _, window, cx| {
                                        section.save_target(window, cx)
                                    })),
                            ),
                    ),
            )
    }
}

impl SyncSection {
    /// The apps and devices that sync with this account.
    fn devices_group(&self, devices: &[SyncDevice], cx: &mut Context<Self>) -> Option<Div> {
        if devices.is_empty() {
            return None;
        }
        let rows = devices.iter().map(|device| {
            let name = if device.caption.is_empty() {
                device.name.clone()
            } else {
                device.caption.clone()
            };
            let seen = match device.last_seen {
                Some(at) => tf(cx, "settings.device_seen", &[("when", &when(at))]),
                None => t(cx, "settings.device_never_seen"),
            };
            let (id, protected) = (device.id, device.protected);
            row(
                name.into(),
                Some(seen),
                div().when(!protected, |cell| {
                    cell.child(
                        Button::new(("remove-device", id as u64))
                            .icon(Ph::Trash)
                            .ghost()
                            .small()
                            .labelled(t(cx, "settings.device_remove"))
                            .on_click(cx.listener(move |section, _, window, cx| {
                                let api = api(cx);
                                section.act(
                                    async move { api.http().remove_sync_device(id).await },
                                    None,
                                    |_, _, _, _| {},
                                    window,
                                    cx,
                                )
                            })),
                    )
                }),
                cx,
            )
        });
        Some(
            group(t(cx, "settings.devices"), cx)
                .child(note(t(cx, "settings.devices_description"), cx))
                .children(rows),
        )
    }
}

fn kind_label(kind: &str, cx: &App) -> SharedString {
    match kind {
        "nextcloud" => t(cx, "settings.sync_nextcloud"),
        _ => t(cx, "settings.sync_gpodder"),
    }
}

fn copy_button(id: &'static str, text: String, cx: &App) -> Button {
    Button::new(id)
        .icon(Ph::Copy)
        .label(t(cx, "settings.copy"))
        .small()
        .outline()
        .on_click(move |_, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            notify_done("settings.copied", window, cx);
        })
}

/// Shows a new app password once, to copy into the app.
fn show_password(password: String, window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let password = password.clone();
        alert
            .title(t(cx, "settings.app_password_created"))
            .description(t(cx, "settings.app_password_created_body"))
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .child(
                        div()
                            .flex_1()
                            .px_3()
                            .py_2()
                            .rounded(cx.theme().radius)
                            .bg(cx.theme().muted)
                            .font_family("monospace")
                            .text_sm()
                            .child(password.clone()),
                    )
                    .child(copy_button("copy-app-password", password, cx)),
            )
            .button_props(DialogButtonProps::default().ok_text(t(cx, "collections.done")))
    });
}

impl Render for SyncSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = match &self.state {
            Loadable::Loading => return spinner(cx),
            Loadable::Failed(e) => return failed(e, cx),
            Loadable::Ready(_) => {
                let Loadable::Ready(state) = std::mem::replace(&mut self.state, Loadable::Loading)
                else {
                    unreachable!()
                };
                state
            }
        };
        let view = v_flex()
            .child(self.server_group(&state, cx))
            .child(self.target_group(&state, cx))
            .children(self.devices_group(&state.devices, cx))
            .into_any_element();
        self.state = Loadable::Ready(state);
        view
    }
}
