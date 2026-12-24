//! Backups and recent background jobs.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use pinepods_core::api::{ApiError, TaskInfo};

use super::backups::Backups;
use super::{api, failed, group, note, send, spinner};
use crate::i18n::t;
use crate::icons::Ph;
use crate::ui::Loadable;

/// How many recent jobs to list.
const RECENT: usize = 15;

struct State {
    tasks: Vec<TaskInfo>,
}

pub struct TasksSection {
    state: Loadable<State>,
    backups: Entity<Backups>,
}

impl TasksSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut section = Self {
            state: Loadable::Loading,
            backups: cx.new(|cx| Backups::new(window, cx)),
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
}

/// A job's kind, as people would say it.
pub fn task_label(task: &TaskInfo, cx: &App) -> SharedString {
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
            .child(self.backups.clone())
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
