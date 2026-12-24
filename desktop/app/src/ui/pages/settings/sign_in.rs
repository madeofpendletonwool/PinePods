//! Single sign-on providers people can sign in to the server with.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::ApiResult;
use pinepods_core::api::HttpApi;
use pinepods_core::api::admin::OidcSetup;
use pinepods_core::net::Connection;

use super::{failed, group, load, note, notify_done, row, spinner};
use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::session::Session;
use crate::ui::form::{self, Field};
use crate::ui::request::{ask, http};
use crate::ui::{Labelled as _, Loadable};

pub struct SignInSection {
    providers: Loadable<Vec<OidcSetup>>,
    _load: Task<()>,
}

impl SignInSection {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut section = Self {
            providers: Loadable::Loading,
            _load: Task::ready(()),
        };
        section.load(cx);
        section
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let http = http(cx);
        self._load = load(
            cx,
            async move { http.oidc_setups().await },
            |section: &mut Self, result, _| {
                section.providers = match result {
                    Ok(providers) => Loadable::Ready(providers),
                    Err(e) => Loadable::Failed(e),
                };
            },
        );
    }

    fn edit(&self, provider: OidcSetup, window: &mut Window, cx: &mut Context<Self>) {
        let new = provider.provider_id == 0;
        let secret = Field::new(t(cx, "oidc.client_secret"), "").secret();
        let fields = vec![
            Field::new(t(cx, "oidc.discovery_url"), "").help(t(cx, "oidc.discovery_help")),
            Field::new(t(cx, "oidc.provider_name"), &provider.provider_name),
            Field::new(t(cx, "oidc.client_id"), &provider.client_id),
            if new {
                secret
            } else {
                secret.help(t(cx, "oidc.secret_kept"))
            },
            Field::new(t(cx, "oidc.authorization_url"), &provider.authorization_url),
            Field::new(t(cx, "oidc.token_url"), &provider.token_url),
            Field::new(t(cx, "oidc.user_info_url"), &provider.user_info_url),
            Field::new(t(cx, "oidc.button_text"), &provider.button_text),
            Field::new(t(cx, "oidc.scopes"), &provider.scope),
            Field::new(t(cx, "oidc.button_color"), &provider.button_color),
            Field::new(t(cx, "oidc.button_text_color"), &provider.button_text_color),
            Field::new(t(cx, "oidc.name_claim"), &provider.name_claim),
            Field::new(t(cx, "oidc.email_claim"), &provider.email_claim),
            Field::new(t(cx, "oidc.username_claim"), &provider.username_claim),
            Field::new(t(cx, "oidc.roles_claim"), &provider.roles_claim)
                .help(t(cx, "oidc.roles_help")),
            Field::new(t(cx, "oidc.user_role"), &provider.user_role),
            Field::new(t(cx, "oidc.admin_role"), &provider.admin_role),
        ];
        let title = if new {
            "oidc.add_oidc_provider"
        } else {
            "oidc.edit_oidc_provider"
        };
        let page = cx.entity().downgrade();
        form::open(
            t(cx, title),
            None,
            fields,
            None,
            window,
            cx,
            move |values, window, cx| {
                let (discovery, setup) = from_values(provider.clone(), values);
                let (http, page) = (http(cx), page.clone());
                ask(
                    window,
                    cx,
                    async move { save(http, discovery, setup).await },
                    move |(), window, cx| {
                        notify_done("settings.saved", window, cx);
                        page.update(cx, |section, cx| section.load(cx)).ok();
                    },
                );
            },
        );
    }

    fn remove(&self, provider: &OidcSetup, window: &mut Window, cx: &mut Context<Self>) {
        let (id, name) = (provider.provider_id, provider.provider_name.clone());
        let page = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let page = page.clone();
            alert
                .confirm()
                .title(t(cx, "oidc.remove"))
                .description(tf(cx, "oidc.remove_body", &[("name", &name)]))
                .on_ok(move |_, window, cx| {
                    let (http, page) = (http(cx), page.clone());
                    ask(
                        window,
                        cx,
                        async move { http.remove_oidc(id).await },
                        move |(), _, cx| {
                            page.update(cx, |section, cx| section.load(cx)).ok();
                        },
                    );
                    true
                })
        });
    }
}

/// The form's values, in the order it shows them; the discovery address comes first.
fn from_values(mut setup: OidcSetup, values: Vec<String>) -> (String, OidcSetup) {
    let mut values = values.into_iter();
    let discovery = values.next().unwrap_or_default();
    for field in [
        &mut setup.provider_name,
        &mut setup.client_id,
        &mut setup.client_secret,
        &mut setup.authorization_url,
        &mut setup.token_url,
        &mut setup.user_info_url,
        &mut setup.button_text,
        &mut setup.scope,
        &mut setup.button_color,
        &mut setup.button_text_color,
        &mut setup.name_claim,
        &mut setup.email_claim,
        &mut setup.username_claim,
        &mut setup.roles_claim,
        &mut setup.user_role,
        &mut setup.admin_role,
    ] {
        *field = values.next().unwrap_or_default();
    }
    (discovery, setup)
}

/// Saves a provider, first asking it for its addresses when given where to ask.
async fn save(http: HttpApi, discovery: String, mut setup: OidcSetup) -> ApiResult<()> {
    if !discovery.is_empty() {
        let found = http.discover_oidc(&discovery).await?;
        setup.authorization_url = found.authorization_endpoint;
        setup.token_url = found.token_endpoint;
        setup.user_info_url = found.userinfo_endpoint;
    }
    http.save_oidc(&setup).await
}

/// What a new provider starts with.
fn fresh() -> OidcSetup {
    OidcSetup {
        scope: "openid email profile".into(),
        button_color: "#000000".into(),
        button_text_color: "#FFFFFF".into(),
        ..Default::default()
    }
}

impl Render for SignInSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let providers = match &self.providers {
            Loadable::Loading => return spinner(cx),
            Loadable::Failed(e) => return failed(e, cx),
            Loadable::Ready(providers) => providers.clone(),
        };
        let server = Connection::global().public_address(cx.global::<Session>().server());
        let callback = format!("{server}/api/auth/callback");
        let copied = callback.clone();
        let rows = providers.iter().enumerate().map(|(i, provider)| {
            let (edited, removed) = (provider.clone(), provider.clone());
            let fixed = provider.initialized_from_env;
            row(
                provider.provider_name.clone().into(),
                Some(if fixed {
                    t(cx, "oidc.from_environment")
                } else {
                    provider.authorization_url.clone().into()
                }),
                h_flex().gap_1().when(!fixed, |buttons| {
                    buttons
                        .child(
                            Button::new(("edit-provider", i))
                                .icon(Ph::PencilSimple)
                                .ghost()
                                .small()
                                .labelled(t(cx, "oidc.edit_oidc_provider"))
                                .on_click(cx.listener(move |section, _, window, cx| {
                                    section.edit(edited.clone(), window, cx)
                                })),
                        )
                        .child(
                            Button::new(("remove-provider", i))
                                .icon(Ph::Trash)
                                .ghost()
                                .small()
                                .labelled(t(cx, "oidc.remove"))
                                .on_click(cx.listener(move |section, _, window, cx| {
                                    section.remove(&removed, window, cx)
                                })),
                        )
                }),
                cx,
            )
        });
        let rows: Vec<_> = rows.collect();
        v_flex()
            .child(
                group(t(cx, "oidc.providers"), cx)
                    .child(note(t(cx, "oidc.body"), cx))
                    .when(rows.is_empty(), |col| {
                        col.child(note(t(cx, "oidc.no_oidc_providers_configured"), cx))
                    })
                    .children(rows)
                    .child(
                        h_flex().child(
                            Button::new("add-provider")
                                .icon(Ph::Plus)
                                .label(t(cx, "oidc.add_oidc_provider"))
                                .outline()
                                .small()
                                .on_click(cx.listener(|section, _, window, cx| {
                                    section.edit(fresh(), window, cx)
                                })),
                        ),
                    ),
            )
            .child(
                group(t(cx, "oidc.oidc_redirect_url"), cx).child(row(
                    callback.into(),
                    Some(t(cx, "oidc.use_this_url_when_configuring")),
                    Button::new("copy-callback")
                        .icon(Ph::Copy)
                        .ghost()
                        .small()
                        .labelled(t(cx, "common.copy"))
                        .on_click(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            notify_done("common.copied", window, cx);
                        }),
                    cx,
                )),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{fresh, from_values};

    #[test]
    fn reads_the_form_in_its_own_order() {
        let values: Vec<String> = (0..17).map(|n| n.to_string()).collect();
        let (discovery, setup) = from_values(fresh(), values);
        assert_eq!(discovery, "0");
        assert_eq!(setup.provider_name, "1");
        assert_eq!(setup.client_secret, "3");
        assert_eq!(setup.scope, "8");
        assert_eq!(setup.admin_role, "16");
    }
}
