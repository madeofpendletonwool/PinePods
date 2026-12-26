//! Push notifications for new episodes, sent by the server through ntfy, Gotify or
//! a plain HTTP request. Which podcasts notify is set on each podcast.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use pinepods_core::api::NotificationSetting;

use super::{api, failed, field, group, note, notify_done, notify_error, send, spinner};
use crate::i18n::t;
use crate::icons::Ph;
use crate::ui::Loadable;

/// A field a service needs: setting field, label key, secret.
type Field = (&'static str, &'static str, bool);

/// The services: name, label key, fields.
const PLATFORMS: &[(&str, &str, &[Field])] = &[
    (
        "ntfy",
        "settings.notify_ntfy",
        &[
            ("ntfy_server_url", "settings.notify_server_url", false),
            ("ntfy_topic", "settings.notify_topic", false),
            ("ntfy_username", "settings.notify_username", false),
            ("ntfy_password", "settings.notify_password", true),
            ("ntfy_access_token", "settings.notify_access_token", true),
        ],
    ),
    (
        "gotify",
        "settings.notify_gotify",
        &[
            ("gotify_url", "settings.notify_server_url", false),
            ("gotify_token", "settings.notify_app_token", true),
        ],
    ),
    (
        "http",
        "settings.notify_http",
        &[
            ("http_url", "settings.notify_url", false),
            ("http_token", "settings.notify_bearer_token", true),
        ],
    ),
];

fn get(setting: &NotificationSetting, field: &str) -> String {
    match field {
        "ntfy_server_url" => setting.ntfy_server_url.clone(),
        "ntfy_topic" => setting.ntfy_topic.clone(),
        "ntfy_username" => setting.ntfy_username.clone(),
        "ntfy_password" => setting.ntfy_password.clone(),
        "ntfy_access_token" => setting.ntfy_access_token.clone(),
        "gotify_url" => setting.gotify_url.clone(),
        "gotify_token" => setting.gotify_token.clone(),
        "http_url" => setting.http_url.clone(),
        "http_token" => setting.http_token.clone(),
        _ => None,
    }
    .unwrap_or_default()
}

fn set(setting: &mut NotificationSetting, field: &str, value: String) {
    let value = Some(value.trim().to_string()).filter(|v| !v.is_empty());
    match field {
        "ntfy_server_url" => setting.ntfy_server_url = value,
        "ntfy_topic" => setting.ntfy_topic = value,
        "ntfy_username" => setting.ntfy_username = value,
        "ntfy_password" => setting.ntfy_password = value,
        "ntfy_access_token" => setting.ntfy_access_token = value,
        "gotify_url" => setting.gotify_url = value,
        "gotify_token" => setting.gotify_token = value,
        "http_url" => setting.http_url = value,
        "http_token" => setting.http_token = value,
        _ => {}
    }
}

struct Platform {
    setting: NotificationSetting,
    inputs: Vec<(&'static str, Entity<InputState>)>,
    saving: bool,
}

pub struct NotificationsSection {
    platforms: Loadable<Vec<Platform>>,
}

impl NotificationsSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let api = api(cx);
        send(
            window,
            cx,
            async move { api.get_notification_settings().await },
            |section: &mut Self, result, window, cx| {
                section.platforms = match result {
                    Ok(saved) => Loadable::Ready(
                        PLATFORMS
                            .iter()
                            .map(|(name, _, fields)| {
                                let setting = saved
                                    .iter()
                                    .find(|s| s.platform == *name)
                                    .cloned()
                                    .unwrap_or_else(|| NotificationSetting {
                                        platform: name.to_string(),
                                        http_method: Some("POST".into()),
                                        ..Default::default()
                                    });
                                let inputs = fields
                                    .iter()
                                    .map(|(field, label, secret)| {
                                        let value = get(&setting, field);
                                        let input = cx.new(|cx| {
                                            InputState::new(window, cx)
                                                .placeholder(t(cx, label))
                                                .masked(*secret)
                                                .default_value(value)
                                        });
                                        (*field, input)
                                    })
                                    .collect();
                                Platform {
                                    setting,
                                    inputs,
                                    saving: false,
                                }
                            })
                            .collect(),
                    ),
                    Err(e) => Loadable::Failed(e),
                };
            },
        );
        Self {
            platforms: Loadable::Loading,
        }
    }

    /// Saves platform `i` with what's typed in, enabled or not.
    fn save(&mut self, i: usize, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Loadable::Ready(platforms) = &mut self.platforms else {
            return;
        };
        let Some(platform) = platforms.get_mut(i) else {
            return;
        };
        let mut setting = platform.setting.clone();
        setting.enabled = enabled;
        for (field, input) in &platform.inputs {
            set(&mut setting, field, input.read(cx).value().to_string());
        }
        platform.saving = true;
        cx.notify();
        let api = api(cx);
        let sent = setting.clone();
        send(
            window,
            cx,
            async move { api.save_notification_setting(&sent).await },
            move |section: &mut Self, result, window, cx| {
                if let Loadable::Ready(platforms) = &mut section.platforms
                    && let Some(platform) = platforms.get_mut(i)
                {
                    platform.saving = false;
                    match result {
                        Ok(()) => {
                            platform.setting = setting;
                            notify_done("settings.saved", window, cx);
                        }
                        Err(e) => notify_error(e, window, cx),
                    }
                }
            },
        );
    }

    fn test(&mut self, platform: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let api = api(cx);
        send(
            window,
            cx,
            async move { api.test_notification(platform).await },
            |_: &mut Self, result, window, cx| match result {
                Ok(()) => notify_done("settings.notify_test_sent", window, cx),
                Err(e) => notify_error(e, window, cx),
            },
        );
    }
}

impl Render for NotificationsSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let platforms = match &self.platforms {
            Loadable::Loading => return spinner(cx),
            Loadable::Failed(e) => return failed(e, cx),
            Loadable::Ready(p) => p,
        };
        let mut col = v_flex().child(div().pt_4().child(note(t(cx, "settings.notify_intro"), cx)));
        for (i, platform) in platforms.iter().enumerate() {
            let (name, label, _) = PLATFORMS[i];
            let enabled = platform.setting.enabled;
            let card = super::form_card(cx)
                .child(
                    h_flex()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .font_weight(FontWeight::MEDIUM)
                                .child(t(cx, "settings.notify_enabled")),
                        )
                        .child(
                            Switch::new(SharedString::from(format!("notify-{name}")))
                                .checked(enabled)
                                .on_click(cx.listener(
                                    move |section, checked: &bool, window, cx| {
                                        section.save(i, *checked, window, cx)
                                    },
                                )),
                        ),
                )
                .children(platform.inputs.iter().enumerate().map(|(n, (_, input))| {
                    let (_, key, secret) = PLATFORMS[i].2[n];
                    let input = Input::new(input).small();
                    field(
                        t(cx, key),
                        if secret { input.mask_toggle() } else { input },
                        cx,
                    )
                }))
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new(SharedString::from(format!("notify-test-{name}")))
                                .icon(Ph::PaperPlaneTilt)
                                .label(t(cx, "settings.notify_test"))
                                .small()
                                .outline()
                                .on_click(cx.listener(move |section, _, window, cx| {
                                    section.test(name, window, cx)
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("notify-save-{name}")))
                                .label(t(cx, "settings.save"))
                                .small()
                                .primary()
                                .loading(platform.saving)
                                .on_click(cx.listener(move |section, _, window, cx| {
                                    section.save(i, enabled, window, cx)
                                })),
                        ),
                );
            col = col.child(group(t(cx, label), cx).child(card));
        }
        col.into_any_element()
    }
}
