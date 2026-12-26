//! Backups: on a schedule, on demand, and putting one back.

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogButtonProps, DialogFooter};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use pinepods_core::api::{ApiError, BackupFiles, ScheduledBackup};

use super::{
    api, failed, field, group, load, note, notify_done, notify_error, row, send, spinner, when,
};
use crate::i18n::{t, tf, tn};
use crate::icons::Ph;
use crate::runtime;
use crate::ui::podcast_settings::choice;
use crate::ui::request::http;
use crate::ui::{Labelled as _, Loadable, shell};

/// The times the web app offers, in the server's clock.
const SCHEDULES: [(&str, &str); 5] = [
    ("0 0 */6 * * *", "backups.every_6_hours"),
    ("0 0 */12 * * *", "backups.every_12_hours"),
    ("0 0 2 * * *", "backups.daily"),
    ("0 0 3 * * 0", "backups.weekly"),
    ("0 0 1 1 * *", "backups.monthly"),
];
const KEEP: [i64; 6] = [0, 3, 7, 14, 30, 60];

struct State {
    schedule: ScheduledBackup,
    /// `None` when the server can't list them.
    files: Option<BackupFiles>,
}

pub struct Backups {
    state: Loadable<State>,
    backing_up: bool,
    _load: Task<()>,
}

/// What to put back.
#[derive(Clone)]
enum Restore {
    OnServer(String),
    File(PathBuf, String),
}

impl Backups {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            state: Loadable::Loading,
            backing_up: false,
            _load: Task::ready(()),
        };
        view.reload(cx);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let api = api(cx);
        self._load = load(
            cx,
            async move {
                Ok::<_, ApiError>(State {
                    schedule: api.get_scheduled_backup().await.unwrap_or_default(),
                    files: api.http().backup_files().await.ok(),
                })
            },
            |view: &mut Self, result, _| {
                view.state = match result {
                    Ok(state) => Loadable::Ready(state),
                    Err(e) => Loadable::Failed(e),
                }
            },
        );
    }

    fn needs_password(&self) -> bool {
        !matches!(&self.state, Loadable::Ready(State { files: Some(f), .. })
            if f.database_type == "sqlite")
    }

    /// `None` turns the schedule off.
    fn schedule(
        &mut self,
        cron: Option<&'static str>,
        keep: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let http = http(cx);
        send(
            window,
            cx,
            async move {
                let keep = Some(keep).filter(|k| *k > 0);
                http.schedule_backup(cron.is_some(), cron.unwrap_or(SCHEDULES[2].0), keep)
                    .await
            },
            |view: &mut Self, result, window, cx| {
                if let Err(e) = result {
                    notify_error(e, window, cx);
                }
                view.reload(cx);
            },
        );
    }

    fn backup_on_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.backing_up = true;
        cx.notify();
        let http = http(cx);
        send(
            window,
            cx,
            async move { http.backup_on_server().await },
            |view: &mut Self, result, window, cx| {
                view.backing_up = false;
                match result {
                    Ok(()) => notify_done("settings.backup_saved", window, cx),
                    Err(e) => notify_error(e, window, cx),
                }
                view.reload(cx);
            },
        );
    }

    fn delete(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let http = http(cx);
        send(
            window,
            cx,
            async move { http.delete_backup_file(&name).await },
            |view: &mut Self, result, window, cx| {
                if let Err(e) = result {
                    notify_error(e, window, cx);
                }
                view.reload(cx);
            },
        );
    }

    /// Picks a backup on this computer, then asks for the database password if the
    /// server's database has one.
    fn restore_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let needs_password = self.needs_password();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            cx.update(|window, cx| {
                let password = needs_password.then(|| {
                    cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder(t(cx, "settings.backup_password"))
                            .masked(true)
                    })
                });
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                confirm_restore(
                    name,
                    password,
                    move |password| Restore::File(path.clone(), password),
                    window,
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }

    /// Asks for the database password, then where to save the dump.
    fn backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.needs_password() {
            return self.save_backup(String::new(), window, cx);
        }
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t(cx, "settings.backup_password"))
                .masked(true)
        });
        let page = cx.entity().downgrade();
        let focused = std::cell::Cell::new(false);
        window.open_dialog(cx, move |dialog, window, cx| {
            if !focused.replace(true) {
                password.focus_handle(cx).focus(window, cx);
            }
            let (password_ok, page) = (password.clone(), page.clone());
            dialog
                .title(t(cx, "settings.backup_title"))
                .w(px(440.))
                .child(
                    v_flex()
                        .gap_3()
                        .child(note(t(cx, "settings.backup_body"), cx))
                        .child(field(
                            t(cx, "settings.backup_password"),
                            Input::new(&password).mask_toggle(),
                            cx,
                        )),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("backup-cancel")
                                .label(t(cx, "common.cancel"))
                                .outline()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("backup-save")
                                .label(t(cx, "settings.backup_choose_file"))
                                .primary()
                                .on_click(move |_, window, cx| {
                                    let secret = password_ok.read(cx).value().to_string();
                                    window.close_dialog(cx);
                                    page.update(cx, |section, cx| {
                                        section.save_backup(secret, window, cx)
                                    })
                                    .ok();
                                }),
                        ),
                )
        });
    }

    fn save_backup(&mut self, password: String, window: &mut Window, cx: &mut Context<Self>) {
        let dir = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let name = format!(
            "pinepods-backup-{}.sql",
            chrono::Local::now().format("%Y-%m-%d")
        );
        let chosen = cx.prompt_for_new_path(&dir, Some(&name));
        let api = api(cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            this.update(cx, |section, cx| {
                section.backing_up = true;
                cx.notify();
            })
            .ok();
            let request =
                crate::runtime::spawn(async move { api.backup_server(&password, &path).await });
            let result = crate::ui::request::outcome(request.await);
            this.update_in(cx, |section, window, cx| {
                section.backing_up = false;
                match result {
                    Ok(_) => notify_done("settings.backup_saved", window, cx),
                    Err(e) => notify_error(e, window, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// Says what a restore does before doing it.
fn confirm_restore(
    name: String,
    password: Option<Entity<InputState>>,
    restore: impl Fn(String) -> Restore + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let restore = std::rc::Rc::new(restore);
    window.open_dialog(cx, move |dialog, _, cx| {
        let (password_ok, restore) = (password.clone(), restore.clone());
        let danger = cx.theme().danger;
        dialog
            .title(t(cx, "backups.restore_title"))
            .w(px(460.))
            .child(
                v_flex()
                    .gap_3()
                    .child(note(tf(cx, "backups.restore_body", &[("name", &name)]), cx))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(danger)
                            .child(t(cx, "backups.restore_warning")),
                    )
                    .children(password.as_ref().map(|input| {
                        field(
                            t(cx, "settings.backup_password"),
                            Input::new(input).mask_toggle(),
                            cx,
                        )
                    })),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("restore-cancel")
                            .label(t(cx, "common.cancel"))
                            .outline()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("restore-ok")
                            .label(t(cx, "backups.restore"))
                            .danger()
                            .on_click(move |_, window, cx| {
                                let password = password_ok
                                    .as_ref()
                                    .map(|p| p.read(cx).value().to_string())
                                    .unwrap_or_default();
                                window.close_dialog(cx);
                                run_restore(restore(password), window, cx);
                            }),
                    ),
            )
    });
}

/// Restores, waits for the server to finish, then signs out: everyone's sessions went
/// with the old database.
fn run_restore(restore: Restore, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, |dialog, _, cx| {
        dialog
            .title(t(cx, "backups.restoring"))
            .w(px(420.))
            .close_button(false)
            .overlay_closable(false)
            .keyboard(false)
            .child(
                h_flex()
                    .gap_3()
                    .child(Spinner::new().color(crate::theme::accent(cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .child(t(cx, "backups.restoring_body")),
                    ),
            )
    });
    let http = http(cx);
    let work = runtime::spawn(async move {
        match &restore {
            Restore::OnServer(name) => http.restore_from_server(name).await?,
            Restore::File(path, password) => http.restore_from_file(path, password).await?,
        }
        // The server says when it's done; it may not answer for a moment.
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            if matches!(http.restoring().await, Ok(false)) {
                return Ok(());
            }
        }
    });
    window
        .spawn(cx, async move |cx| {
            let result: crate::ui::request::Outcome<()> = crate::ui::request::outcome(work.await);
            cx.update(|window, cx| {
                window.close_dialog(cx);
                match result {
                    Ok(()) => {
                        if let Some(shell) = shell::current(cx) {
                            shell
                                .update(cx, |shell, cx| shell.sign_out(window, cx))
                                .ok();
                        }
                        window.push_notification(
                            Notification::success(t(cx, "backups.restored")).autohide(false),
                            cx,
                        );
                    }
                    Err(e) => notify_error(e, window, cx),
                }
            })
            .ok();
        })
        .detach();
}

impl Render for Backups {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = match &self.state {
            Loadable::Loading => return spinner(cx),
            Loadable::Failed(e) => return failed(e, cx),
            Loadable::Ready(state) => state,
        };
        let page = cx.entity().downgrade();
        let schedule = &state.schedule;
        let cron = schedule.schedule.clone().filter(|_| schedule.enabled);
        let keep = schedule.retention_count.unwrap_or(0);
        let current = cron
            .as_deref()
            .and_then(|cron| SCHEDULES.iter().find(|(c, _)| *c == cron))
            .map(|(c, _)| *c);
        let mut times = vec![(t(cx, "backups.off"), cron.is_none())];
        times.extend(
            SCHEDULES
                .iter()
                .map(|(c, key)| (t(cx, key), current == Some(*c))),
        );
        if let (Some(cron), None) = (&cron, current) {
            times.push((cron.clone().into(), true));
        }
        let mut kept = KEEP.to_vec();
        if !kept.contains(&keep) {
            kept.push(keep);
        }
        let keep_choices = kept
            .iter()
            .map(|&n| {
                let label = if n == 0 {
                    t(cx, "podcast_settings.keep_all")
                } else {
                    tn(cx, "podcast_settings.keep_count", n)
                };
                (label, n == keep)
            })
            .collect();
        let on_time = {
            let page = page.clone();
            move |i: usize, window: &mut Window, cx: &mut App| {
                let cron = i.checked_sub(1).map(|i| SCHEDULES.get(i).map(|s| s.0));
                // The last entry can be a schedule set elsewhere: already chosen.
                if cron == Some(None) {
                    return;
                }
                page.update(cx, |view, cx| {
                    view.schedule(cron.flatten(), keep, window, cx)
                })
                .ok();
            }
        };
        let mut scheduled = group(t(cx, "settings.backups"), cx).child(row(
            t(cx, "settings.backup_schedule"),
            Some(t(cx, "backups.schedule_body")),
            choice("backup-schedule", times, on_time),
            cx,
        ));
        if let Some(cron) = current {
            scheduled = scheduled.child(row(
                t(cx, "backups.keep"),
                Some(t(cx, "backups.keep_body")),
                choice("backup-keep", keep_choices, move |i, window, cx| {
                    page.update(cx, |view, cx| {
                        view.schedule(Some(cron), kept[i], window, cx)
                    })
                    .ok();
                }),
                cx,
            ));
        }
        let now = group(t(cx, "settings.backup_now"), cx)
            .child(row(
                t(cx, "backups.on_server"),
                Some(t(cx, "backups.on_server_body")),
                Button::new("backup-on-server")
                    .icon(Ph::HardDrive)
                    .label(t(cx, "settings.backup_now_button"))
                    .small()
                    .outline()
                    .loading(self.backing_up)
                    .on_click(cx.listener(|view, _, window, cx| view.backup_on_server(window, cx))),
                cx,
            ))
            .child(row(
                t(cx, "backups.to_computer"),
                Some(t(cx, "settings.backup_now_description")),
                Button::new("backup-now")
                    .icon(Ph::DownloadSimple)
                    .label(t(cx, "settings.backup_choose_file"))
                    .small()
                    .outline()
                    .loading(self.backing_up)
                    .on_click(cx.listener(|view, _, window, cx| view.backup(window, cx))),
                cx,
            ))
            .child(row(
                t(cx, "backups.restore_file"),
                Some(t(cx, "backups.restore_file_body")),
                Button::new("restore-file")
                    .icon(Ph::UploadSimple)
                    .label(t(cx, "backups.choose"))
                    .small()
                    .outline()
                    .on_click(cx.listener(|view, _, window, cx| view.restore_file(window, cx))),
                cx,
            ));
        let files = state.files.as_ref().map(|files| {
            let list = group(t(cx, "backups.existing"), cx);
            if files.backup_files.is_empty() {
                return list.child(note(t(cx, "backups.none"), cx));
            }
            list.children(files.backup_files.iter().enumerate().map(|(i, file)| {
                let detail = format!(
                    "{} · {}",
                    when(file.modified as i64),
                    crate::downloads::format_bytes(file.size)
                );
                let (restore, delete) = (file.filename.clone(), file.filename.clone());
                row(
                    file.filename.clone().into(),
                    Some(detail.into()),
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new(("restore-backup", i))
                                .label(t(cx, "backups.restore"))
                                .small()
                                .outline()
                                .on_click(move |_, window, cx| {
                                    let name = restore.clone();
                                    confirm_restore(
                                        name.clone(),
                                        None,
                                        move |_| Restore::OnServer(name.clone()),
                                        window,
                                        cx,
                                    )
                                }),
                        )
                        .child(
                            Button::new(("delete-backup", i))
                                .icon(Ph::Trash)
                                .ghost()
                                .small()
                                .labelled(t(cx, "backups.delete"))
                                .on_click(cx.listener(move |_, _, window, cx| {
                                    confirm_delete(
                                        delete.clone(),
                                        cx.entity().downgrade(),
                                        window,
                                        cx,
                                    )
                                })),
                        ),
                    cx,
                )
            }))
        });
        v_flex()
            .child(scheduled)
            .child(now)
            .children(files)
            .into_any_element()
    }
}

fn confirm_delete(name: String, view: WeakEntity<Backups>, window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let (name, view) = (name.clone(), view.clone());
        alert
            .confirm()
            .title(t(cx, "backups.delete_title"))
            .description(name.clone())
            .button_props(
                DialogButtonProps::default()
                    .ok_text(t(cx, "backups.delete"))
                    .ok_variant(ButtonVariant::Danger)
                    .cancel_text(t(cx, "common.cancel")),
            )
            .on_ok(move |_, window, cx| {
                let name = name.clone();
                view.update(cx, |view, cx| view.delete(name, window, cx))
                    .ok();
                true
            })
    });
}
