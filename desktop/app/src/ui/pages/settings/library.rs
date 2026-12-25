//! What podcasts start with, how long the inbox and server downloads keep episodes,
//! and the account's labels.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{ApiError, NewPodcastDefaults, PodcastOption};

use super::{failed, group, load, note, notify_done, notify_error, row, send, spinner};
use crate::i18n::{t, tn};
use crate::ui::Loadable;
use crate::ui::labels::ManageLabels;
use crate::ui::podcast_settings::{DELETE_DAYS, KEEP_CHOICES, choice, delete_label, keep_label};
use crate::ui::request::{ask, http};

const INBOX_DAYS: [i64; 6] = [7, 14, 30, 60, 90, 365];

/// Each is `None` on servers without it.
#[derive(Clone, Copy, Default)]
struct Values {
    defaults: Option<NewPodcastDefaults>,
    keep: Option<i64>,
    delete: Option<bool>,
    delete_after: Option<i64>,
    covers: Option<bool>,
    inbox_days: Option<i64>,
}

#[derive(Clone, Copy)]
enum Save {
    Default(PodcastOption, bool),
    Keep(i64),
    Delete(bool),
    DeleteAfter(i64),
    Covers(bool),
    InboxDays(i64),
}

pub struct LibrarySection {
    values: Loadable<Values>,
    labels: Entity<ManageLabels>,
    _load: Task<()>,
}

impl LibrarySection {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let http = http(cx);
        let _load = load(
            cx,
            async move {
                let (defaults, keep, delete, covers, days, after) = futures::join!(
                    http.new_podcast_defaults(),
                    http.keep_latest(None),
                    http.auto_delete(None),
                    http.uses_podcast_covers(None),
                    http.inbox_days(),
                    http.delete_after(None),
                );
                Ok::<_, ApiError>(Values {
                    defaults: defaults.ok(),
                    keep: keep.ok().map(|k| k.count),
                    delete: delete.ok().map(|d| d.enabled),
                    delete_after: after.ok().map(|a| a.days),
                    covers: covers.ok(),
                    inbox_days: days.ok(),
                })
            },
            |section: &mut Self, result, _| {
                section.values = match result {
                    Ok(values) => Loadable::Ready(values),
                    Err(e) => Loadable::Failed(e),
                }
            },
        );
        Self {
            values: Loadable::Loading,
            labels: cx.new(ManageLabels::new),
            _load,
        }
    }

    fn save(&mut self, save: Save, window: &mut Window, cx: &mut Context<Self>) {
        let Loadable::Ready(values) = &mut self.values else {
            return;
        };
        let before = *values;
        match save {
            Save::Default(option, on) => {
                if let Some(defaults) = &mut values.defaults {
                    *field(defaults, option) = on;
                }
            }
            Save::Keep(n) => values.keep = Some(n),
            Save::Delete(on) => values.delete = Some(on),
            Save::DeleteAfter(n) => values.delete_after = Some(n),
            Save::Covers(on) => values.covers = Some(on),
            Save::InboxDays(n) => values.inbox_days = Some(n),
        }
        cx.notify();
        let http = http(cx);
        send(
            window,
            cx,
            async move {
                match save {
                    Save::Default(option, on) => http
                        .set_new_podcast_default(option.name(), on)
                        .await
                        .map(drop),
                    Save::Keep(n) => http.set_keep_latest(n).await,
                    Save::Delete(on) => http.set_auto_delete(on).await,
                    Save::DeleteAfter(n) => http.set_delete_after(n).await,
                    Save::Covers(on) => http.use_podcast_covers(None, on).await,
                    Save::InboxDays(n) => http.set_inbox_days(n).await,
                }
            },
            move |section: &mut Self, result, window, cx| {
                if let Err(e) = result {
                    section.values = Loadable::Ready(before);
                    notify_error(e, window, cx);
                }
            },
        );
    }

    fn default_row(
        &self,
        option: PodcastOption,
        on: bool,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let label = t(cx, &format!("new_podcasts.{key}"));
        let asked = label.clone();
        row(
            label,
            Some(t(cx, &format!("new_podcasts.{key}_body"))),
            h_flex()
                .gap_3()
                .child(
                    Button::new(SharedString::from(format!("apply-{key}")))
                        .label(t(cx, "new_podcasts.apply"))
                        .ghost()
                        .xsmall()
                        .on_click(move |_, window, cx| {
                            confirm_apply(option, on, asked.clone(), window, cx)
                        }),
                )
                .child(
                    Switch::new(SharedString::from(format!("default-{key}")))
                        .checked(on)
                        .on_click(cx.listener(move |section, on: &bool, window, cx| {
                            section.save(Save::Default(option, *on), window, cx)
                        })),
                ),
            cx,
        )
    }
}

fn field(defaults: &mut NewPodcastDefaults, option: PodcastOption) -> &mut bool {
    match option {
        PodcastOption::AutoDownload => &mut defaults.auto_download,
        PodcastOption::AutoQueue => &mut defaults.auto_queue,
        PodcastOption::Notifications => &mut defaults.notifications,
        PodcastOption::AutoPlayNext => &mut defaults.auto_play_next,
        PodcastOption::TrimSilence => &mut defaults.trim_silence,
    }
}

/// Asks before changing every podcast there is.
fn confirm_apply(
    option: PodcastOption,
    on: bool,
    label: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_alert_dialog(cx, move |alert, _, cx| {
        alert
            .confirm()
            .title(label.clone())
            .description(t(
                cx,
                if on {
                    "new_podcasts.apply_on"
                } else {
                    "new_podcasts.apply_off"
                },
            ))
            .button_props(
                DialogButtonProps::default()
                    .ok_text(t(cx, "new_podcasts.apply"))
                    .cancel_text(t(cx, "common.cancel")),
            )
            .on_ok(move |_, window, cx| {
                let http = http(cx);
                ask(
                    window,
                    cx,
                    async move { http.apply_to_all(option, on).await },
                    |(), window, cx| notify_done("new_podcasts.applied", window, cx),
                );
                true
            })
    });
}

impl Render for LibrarySection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let values = match &self.values {
            Loadable::Loading => return spinner(cx),
            Loadable::Failed(e) => return failed(e, cx),
            Loadable::Ready(values) => *values,
        };
        let page = cx.entity().downgrade();
        let pick = move |save: Save, window: &mut Window, cx: &mut App| {
            page.update(cx, |section, cx| section.save(save, window, cx))
                .ok();
        };
        let defaults = values.defaults.map(|d| {
            let rows = [
                (PodcastOption::AutoDownload, d.auto_download, "download"),
                (PodcastOption::Notifications, d.notifications, "notify"),
                (PodcastOption::AutoPlayNext, d.auto_play_next, "play_next"),
                (PodcastOption::TrimSilence, d.trim_silence, "trim"),
            ]
            .map(|(option, on, key)| self.default_row(option, on, key, cx));
            group(t(cx, "new_podcasts.title"), cx)
                .child(note(t(cx, "new_podcasts.body"), cx))
                .children(rows)
        });
        let downloads = (values.keep.is_some() || values.delete.is_some()).then(|| {
            group(t(cx, "podcast_settings.server_downloads"), cx)
                .when_some(values.keep, |col, keep| {
                    let pick = pick.clone();
                    let mut counts = KEEP_CHOICES.to_vec();
                    if !counts.contains(&keep) {
                        counts.push(keep);
                    }
                    let choices = counts
                        .iter()
                        .map(|&n| (keep_label(n, cx), n == keep))
                        .collect();
                    col.child(row(
                        t(cx, "podcast_settings.keep"),
                        Some(t(cx, "podcast_settings.keep_body")),
                        choice("account-keep", choices, move |i, window, cx| {
                            pick(Save::Keep(counts[i]), window, cx)
                        }),
                        cx,
                    ))
                })
                .when_some(values.delete, |col, on| {
                    col.child(row(
                        t(cx, "podcast_settings.delete"),
                        Some(t(cx, "podcast_settings.delete_body")),
                        Switch::new("account-delete")
                            .checked(on)
                            .on_click(cx.listener(|section, on: &bool, window, cx| {
                                section.save(Save::Delete(*on), window, cx)
                            })),
                        cx,
                    ))
                })
                .when_some(values.delete_after, |col, days| {
                    let pick = pick.clone();
                    let mut all = DELETE_DAYS.to_vec();
                    if !all.contains(&days) {
                        all.push(days);
                    }
                    let choices = all
                        .iter()
                        .map(|&n| (delete_label(n, cx), n == days))
                        .collect();
                    col.child(row(
                        t(cx, "podcast_settings.delete_after"),
                        Some(t(cx, "podcast_settings.delete_after_body")),
                        choice("account-delete-after", choices, move |i, window, cx| {
                            pick(Save::DeleteAfter(all[i]), window, cx)
                        }),
                        cx,
                    ))
                })
        });
        let lists = group(t(cx, "settings.lists"), cx)
            .when_some(values.inbox_days, |col, days| {
                let pick = pick.clone();
                let mut all = INBOX_DAYS.to_vec();
                if !all.contains(&days) {
                    all.push(days);
                }
                let choices = all
                    .iter()
                    .map(|&n| (tn(cx, "settings.days", n), n == days))
                    .collect();
                col.child(row(
                    t(cx, "settings.inbox_days"),
                    Some(t(cx, "settings.inbox_days_description")),
                    choice("inbox-days", choices, move |i, window, cx| {
                        pick(Save::InboxDays(all[i]), window, cx)
                    }),
                    cx,
                ))
            })
            .when_some(values.covers, |col, on| {
                col.child(row(
                    t(cx, "podcast_settings.covers"),
                    Some(t(cx, "podcast_settings.covers_body")),
                    Switch::new("account-covers")
                        .checked(on)
                        .on_click(cx.listener(|section, on: &bool, window, cx| {
                            section.save(Save::Covers(*on), window, cx)
                        })),
                    cx,
                ))
            });
        v_flex()
            .children(defaults)
            .children(downloads)
            .child(lists)
            .child(group(t(cx, "labels.title"), cx).child(self.labels.clone()))
            .child(
                group(t(cx, "local_podcast.group"), cx).child(row(
                    t(cx, "local_podcast.title"),
                    Some(t(cx, "local_podcast.row_body")),
                    Button::new("local-podcast")
                        .label(t(cx, "local_podcast.browse"))
                        .small()
                        .outline()
                        .on_click(|_, window, cx| crate::ui::local_podcast::open(window, cx)),
                    cx,
                )),
            )
            .into_any_element()
    }
}
