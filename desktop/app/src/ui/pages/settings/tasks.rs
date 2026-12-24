//! Background work: the scheduled backup, a backup on demand, and recent jobs.

use std::path::PathBuf;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use pinepods_core::api::{ApiError, ScheduledBackup, TaskInfo};

use super::{api, failed, field, group, note, notify_done, notify_error, row, send, spinner};
use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::ui::Loadable;

/// How many recent jobs to list.
const RECENT: usize = 15;

struct State {
    backup: ScheduledBackup,
    tasks: Vec<TaskInfo>,
}

pub struct TasksSection {
    state: Loadable<State>,
    backing_up: bool,
}

impl TasksSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut section = Self {
            state: Loadable::Loading,
            backing_up: false,
        };
        section.reload(window, cx);
        section
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let api = api(cx);
        send(
            window,
            cx,
            async move {
                Ok::<_, ApiError>(State {
                    backup: api.get_scheduled_backup().await.unwrap_or_default(),
                    tasks: api.get_tasks().await?,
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

    /// Asks for the database password, then where to save the dump.
    fn backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

/// A job's kind, as people would say it.
fn task_label(task: &TaskInfo, cx: &App) -> SharedString {
    let key = match task.task_type.as_str() {
        "download_episode" | "download_youtube_video" => "settings.task_download",
        "add_podcast_episodes" => "settings.task_add_podcast",
        "opml_import" => "settings.task_opml_import",
        "refresh_podcasts" | "refresh_feed" => "settings.task_refresh",
        "transcribe_episode" => "settings.task_transcribe",
        _ => "",
    };
    if key.is_empty() {
        task.task_type.replace('_', " ").into()
    } else {
        t(cx, key)
    }
}

fn status_tag(status: &str, cx: &App) -> Tag {
    match status {
        "SUCCESS" => Tag::success().small().child(t(cx, "settings.task_done")),
        "FAILED" => Tag::danger().small().child(t(cx, "settings.task_failed")),
        "PENDING" => Tag::secondary()
            .small()
            .child(t(cx, "settings.task_waiting")),
        _ => Tag::primary().small().child(t(cx, "settings.task_running")),
    }
}

impl Render for TasksSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = match &self.state {
            Loadable::Loading => return spinner(cx),
            Loadable::Failed(e) => return failed(e, cx),
            Loadable::Ready(state) => state,
        };
        let theme = cx.theme().clone();
        let schedule: SharedString = match (&state.backup.schedule, state.backup.enabled) {
            (Some(cron), true) => tf(cx, "settings.backup_scheduled", &[("cron", cron)]),
            _ => t(cx, "settings.backup_not_scheduled"),
        };
        let none = state
            .tasks
            .is_empty()
            .then(|| note(t(cx, "settings.tasks_none"), cx));
        let tasks = state.tasks.iter().take(RECENT).map(|task| {
            let subject = task
                .episode_title
                .clone()
                .or_else(|| task.podcast_name.clone())
                .or_else(|| task.message.clone())
                .unwrap_or_default();
            let at = task
                .completed_at
                .as_deref()
                .unwrap_or(&task.created_at)
                .to_string();
            h_flex()
                .gap_3()
                .px_4()
                .py_2()
                .rounded(theme.radius_lg)
                .bg(theme.muted)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(task_label(task, cx)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .truncate()
                                .text_color(theme.muted_foreground)
                                .child(if subject.is_empty() {
                                    crate::ui::date(&at)
                                } else {
                                    format!("{subject} · {}", crate::ui::date(&at))
                                }),
                        ),
                )
                .child(status_tag(&task.status, cx))
        });
        v_flex()
            .child(
                group(t(cx, "settings.backups"), cx)
                    .child(row(
                        t(cx, "settings.backup_schedule"),
                        Some(schedule),
                        div(),
                        cx,
                    ))
                    .child(row(
                        t(cx, "settings.backup_now"),
                        Some(t(cx, "settings.backup_now_description")),
                        Button::new("backup-now")
                            .icon(Ph::Database)
                            .label(t(cx, "settings.backup_now_button"))
                            .small()
                            .outline()
                            .loading(self.backing_up)
                            .on_click(
                                cx.listener(|section, _, window, cx| section.backup(window, cx)),
                            ),
                        cx,
                    )),
            )
            .child(
                group(t(cx, "settings.tasks_recent"), cx)
                    .child(
                        h_flex()
                            .child(
                                div()
                                    .flex_1()
                                    .child(note(t(cx, "settings.tasks_description"), cx)),
                            )
                            .child(
                                Button::new("tasks-reload")
                                    .icon(Ph::ArrowClockwise)
                                    .ghost()
                                    .small()
                                    .tooltip(t(cx, "settings.reload"))
                                    .on_click(cx.listener(|section, _, window, cx| {
                                        section.reload(window, cx)
                                    })),
                            ),
                    )
                    .children(tasks)
                    .children(none),
            )
            .into_any_element()
    }
}
