//! The account: who is signed in, where, and signing out.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, v_flex};
use gpui_kit::*;

use super::row;
use crate::i18n::t;
use crate::icons::Ph;
use crate::session::Session;
use crate::ui::shell::Shell;

pub struct AccountSection {
    shell: WeakEntity<Shell>,
}

impl AccountSection {
    pub fn new(shell: WeakEntity<Shell>, _: &mut Context<Self>) -> Self {
        Self { shell }
    }
}

impl Render for AccountSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let session = cx.global::<Session>();
        let account = session.display_name();
        let server = session.server().to_string();
        let shell = self.shell.clone();
        v_flex().gap_3().pt_4().child(row(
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
        ))
    }
}
