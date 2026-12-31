//! The server's accounts: adding them, making them admins, removing them.

use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogButtonProps, DialogFooter};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{ApiError, UserInfo};

use super::{api, failed, field, group, notify_done, notify_error, send, spinner};
use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::ui::Loadable;

pub struct UsersSection {
    users: Loadable<Vec<UserInfo>>,
}

impl UsersSection {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut section = Self {
            users: Loadable::Loading,
        };
        section.reload(cx);
        // `PINEPODS_DEV_DIALOG=add-user` opens the new-account form.
        if std::env::var("PINEPODS_DEV_DIALOG").as_deref() == Ok("add-user") {
            let page = cx.entity().downgrade();
            cx.defer(move |cx| {
                if let Some(window) = cx.active_window() {
                    window
                        .update(cx, |_, window, cx| add_user(page, window, cx))
                        .ok();
                }
            });
        }
        section
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let api = api(cx);
        super::load(
            cx,
            async move { api.list_users().await },
            |section: &mut Self, result, _| {
                section.users = match result {
                    Ok(mut users) => {
                        users.retain(|u| !u.is_background());
                        users.sort_by_key(|u| u.username.to_lowercase());
                        Loadable::Ready(users)
                    }
                    Err(e) => Loadable::Failed(e),
                }
            },
        )
        .detach();
    }

    fn set_admin(
        &mut self,
        user: &UserInfo,
        admin: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let api = api(cx);
        let id = user.userid;
        send(
            window,
            cx,
            async move {
                if !admin && api.is_final_admin(id).await? {
                    return Ok(false);
                }
                api.set_user_admin(id, admin).await?;
                Ok::<_, ApiError>(true)
            },
            |section: &mut Self, result, window, cx| match result {
                Ok(true) => section.reload(cx),
                Ok(false) => notify_error(t(cx, "settings.users_last_admin"), window, cx),
                Err(e) => notify_error(e, window, cx),
            },
        );
    }

    fn delete(&mut self, user: UserInfo, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let page = page.clone();
            let user = user.clone();
            alert
                .confirm()
                .title(t(cx, "settings.users_delete_title"))
                .description(tf(
                    cx,
                    "settings.users_delete_body",
                    &[("username", &user.username)],
                ))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t(cx, "settings.users_delete"))
                        .ok_variant(ButtonVariant::Danger)
                        .cancel_text(t(cx, "common.cancel")),
                )
                .on_ok(move |_, window, cx| {
                    let api = api(cx);
                    let (id, admin) = (user.userid, user.isadmin);
                    page.update(cx, |_, cx| {
                        send(
                            window,
                            cx,
                            async move {
                                if admin && api.is_final_admin(id).await? {
                                    return Ok(false);
                                }
                                api.delete_user(id).await?;
                                Ok::<_, ApiError>(true)
                            },
                            |section: &mut Self, result, window, cx| match result {
                                Ok(true) => {
                                    notify_done("settings.users_deleted", window, cx);
                                    section.reload(cx);
                                }
                                Ok(false) => {
                                    notify_error(t(cx, "settings.users_last_admin"), window, cx)
                                }
                                Err(e) => notify_error(e, window, cx),
                            },
                        )
                    })
                    .ok();
                    true
                })
        });
    }
}

/// The new-account form.
fn add_user(page: WeakEntity<UsersSection>, window: &mut Window, cx: &mut App) {
    let input = |placeholder: SharedString, masked: bool, window: &mut Window, cx: &mut App| {
        cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .masked(masked)
        })
    };
    let fullname = input(t(cx, "settings.users_fullname"), false, window, cx);
    let username = input(t(cx, "settings.users_username"), false, window, cx);
    let email = input(t(cx, "settings.users_email"), false, window, cx);
    let password = input(t(cx, "settings.users_password"), true, window, cx);
    let saving = Rc::new(std::cell::Cell::new(false));
    let focused = std::cell::Cell::new(false);
    window.open_dialog(cx, move |dialog, window, cx| {
        if !focused.replace(true) {
            fullname.focus_handle(cx).focus(window, cx);
        }
        let save = {
            let inputs = (
                fullname.clone(),
                username.clone(),
                email.clone(),
                password.clone(),
            );
            let (page, saving) = (page.clone(), saving.clone());
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                let value = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
                let (fullname, username, email) =
                    (value(&inputs.0), value(&inputs.1), value(&inputs.2));
                let password = inputs.3.read(cx).value().to_string();
                if username.is_empty() || !email.contains('@') {
                    return notify_error(t(cx, "settings.users_need_name_email"), window, cx);
                }
                if password.chars().count() < 8 {
                    return notify_error(t(cx, "settings.users_password_short"), window, cx);
                }
                if saving.replace(true) {
                    return;
                }
                let hash = match pinepods_core::auth::auth_manager::hash_password(&password) {
                    Ok(hash) => hash,
                    Err(e) => {
                        saving.set(false);
                        return notify_error(e.to_string(), window, cx);
                    }
                };
                let api = api(cx);
                let saving = saving.clone();
                page.update(cx, |_, cx| {
                    send(
                        window,
                        cx,
                        async move { api.add_user(&fullname, &username, &email, &hash).await },
                        move |section: &mut UsersSection, result, window, cx| {
                            saving.set(false);
                            match result {
                                Ok(()) => {
                                    window.close_dialog(cx);
                                    notify_done("settings.users_added", window, cx);
                                    section.reload(cx);
                                }
                                Err(e) => notify_error(e, window, cx),
                            }
                        },
                    )
                })
                .ok();
            }
        };
        dialog
            .title(t(cx, "settings.users_add_title"))
            .w(px(440.))
            .child(
                v_flex()
                    .gap_3()
                    .child(field(
                        t(cx, "settings.users_fullname"),
                        Input::new(&fullname),
                        cx,
                    ))
                    .child(field(
                        t(cx, "settings.users_username"),
                        Input::new(&username),
                        cx,
                    ))
                    .child(field(t(cx, "settings.users_email"), Input::new(&email), cx))
                    .child(field(
                        t(cx, "settings.users_password"),
                        Input::new(&password).mask_toggle(),
                        cx,
                    )),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("add-user-cancel")
                            .label(t(cx, "common.cancel"))
                            .outline()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("add-user-save")
                            .label(t(cx, "settings.users_add"))
                            .primary()
                            .on_click(save),
                    ),
            )
    });
}

impl Render for UsersSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let users = match &self.users {
            Loadable::Loading => return spinner(cx),
            Loadable::Failed(e) => return failed(e, cx),
            Loadable::Ready(users) => users,
        };
        let theme = cx.theme().clone();
        let me = cx.global::<crate::session::Session>().api().user_id();
        let page = cx.entity().downgrade();
        let rows = users.iter().map(|user| {
            let is_me = user.userid == me;
            let name: SharedString = if user.fullname.trim().is_empty() {
                user.username.clone().into()
            } else {
                user.fullname.clone().into()
            };
            let menu_user = user.clone();
            let page = page.clone();
            h_flex()
                .gap_3()
                .px_4()
                .py_3()
                .rounded(theme.radius_lg)
                .bg(theme.muted)
                .child(Icon::new(Ph::UserCircle).text_color(theme.muted_foreground))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            h_flex()
                                .gap_2()
                                .child(div().font_weight(FontWeight::MEDIUM).truncate().child(name))
                                .when(user.isadmin, |row| {
                                    row.child(
                                        Tag::primary().small().child(t(cx, "settings.users_admin")),
                                    )
                                })
                                .when(is_me, |row| {
                                    row.child(
                                        Tag::secondary().small().child(t(cx, "settings.users_you")),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_sm()
                                .truncate()
                                .text_color(theme.muted_foreground)
                                .child(format!("{} · {}", user.username, user.email)),
                        ),
                )
                .when(!is_me, |row| {
                    row.child(
                        Button::new(("user-menu", user.userid as u64))
                            .icon(Ph::DotsThree)
                            .ghost()
                            .small()
                            .dropdown_menu(move |menu, _, cx| {
                                let (promote, remove) = (menu_user.clone(), menu_user.clone());
                                let (p1, p2) = (page.clone(), page.clone());
                                let admin = promote.isadmin;
                                menu.item(
                                    PopupMenuItem::new(if admin {
                                        t(cx, "settings.users_remove_admin")
                                    } else {
                                        t(cx, "settings.users_make_admin")
                                    })
                                    .on_click(
                                        move |_, window, cx| {
                                            p1.update(cx, |section, cx| {
                                                section.set_admin(&promote, !admin, window, cx)
                                            })
                                            .ok();
                                        },
                                    ),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new(t(cx, "settings.users_delete")).on_click(
                                        move |_, window, cx| {
                                            p2.update(cx, |section, cx| {
                                                section.delete(remove.clone(), window, cx)
                                            })
                                            .ok();
                                        },
                                    ),
                                )
                            }),
                    )
                })
        });
        let page = cx.entity().downgrade();
        v_flex()
            .child(
                group(t(cx, "settings.users_accounts"), cx)
                    .child(
                        h_flex().child(div().flex_1()).child(
                            Button::new("add-user")
                                .icon(Ph::UserPlus)
                                .label(t(cx, "settings.users_add"))
                                .small()
                                .primary()
                                .on_click(move |_, window, cx| add_user(page.clone(), window, cx)),
                        ),
                    )
                    .children(rows),
            )
            .into_any_element()
    }
}
