//! The activity panel behind the bell: what the server is doing, podcasts that have
//! stopped updating, and messages.

use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::library::{Activity, FailedImport, FailingFeed, FeedProblems};
use pinepods_core::api::{ApiResult, HttpApi, TaskInfo};

use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::ui::Labelled as _;
use crate::ui::pages::task_label;
use crate::ui::request::{http, load, notify_error, send};
use crate::ui::shell;

/// How often to look while something is running, and otherwise.
const BUSY: Duration = Duration::from_secs(3);
const IDLE: Duration = Duration::from_secs(60);

pub struct ActivityPanel {
    tasks: Vec<TaskInfo>,
    messages: Vec<Activity>,
    problems: FeedProblems,
    /// Asked something of the server that hasn't answered yet, by row.
    waiting: Vec<String>,
    _poll: Task<()>,
}

struct Shared(Entity<ActivityPanel>);

impl Global for Shared {}

struct News {
    tasks: Vec<TaskInfo>,
    messages: Vec<Activity>,
    problems: FeedProblems,
}

/// Older servers lack some of these; what's missing is empty.
async fn look(http: HttpApi) -> ApiResult<News> {
    let (tasks, messages, problems) =
        tokio::join!(http.active_tasks(), http.activity(), http.feed_problems());
    Ok(News {
        tasks: tasks?,
        messages: messages.unwrap_or_default(),
        problems: problems.unwrap_or_default(),
    })
}

fn is_running(task: &TaskInfo) -> bool {
    matches!(task.status.as_str(), "PENDING" | "DOWNLOADING")
}

/// Why a feed fails, as the web app says it.
fn problem_key(kind: &str) -> &'static str {
    match kind {
        "gone" => "feed_problems.kind_gone",
        "auth" => "feed_problems.kind_auth",
        "not_feed" => "feed_problems.kind_not_feed",
        "unreachable" => "feed_problems.kind_unreachable",
        "server" => "feed_problems.kind_server",
        "throttled" => "feed_problems.kind_throttled",
        "blocked" => "feed_problems.kind_blocked",
        _ => "feed_problems.kind_other",
    }
}

/// A message's two lines. Messages about feeds carry a name and a kind of problem;
/// the words are ours.
fn message_text(message: &Activity, cx: &App) -> (SharedString, SharedString) {
    let name: &[(&str, &dyn std::fmt::Display)] = &[("name", &message.title)];
    let body = message.body.clone().unwrap_or_default();
    match message.category.as_str() {
        "feed_problem" => (
            tf(cx, "feed_problems.msg_problem", name),
            t(cx, problem_key(&body)),
        ),
        "feed_recovered" => (
            tf(cx, "feed_problems.msg_recovered", name),
            SharedString::default(),
        ),
        "sync_import_failed" => (
            t(cx, "feed_problems.msg_import_failed"),
            format!("{} · {}", message.title, t(cx, problem_key(&body))).into(),
        ),
        _ => (message.title.clone().into(), body.into()),
    }
}

impl ActivityPanel {
    /// Starts watching for this session; made when the shell opens.
    pub fn start(cx: &mut App) {
        let panel = cx.new(|cx| {
            let mut panel = Self {
                tasks: Vec::new(),
                messages: Vec::new(),
                problems: FeedProblems::default(),
                waiting: Vec::new(),
                _poll: Task::ready(()),
            };
            panel.poll(cx);
            panel
        });
        cx.set_global(Shared(panel));
    }

    /// Looks now, then again after a while: soon when something is running.
    fn poll(&mut self, cx: &mut Context<Self>) {
        self._poll = cx.spawn(async move |this, cx| {
            loop {
                let Ok(http) = this.update(cx, |_, cx| {
                    (cx.has_global::<crate::session::Session>() && !crate::offline::is_offline(cx))
                        .then(|| http(cx))
                }) else {
                    return;
                };
                let mut wait = IDLE;
                if let Some(http) = http
                    && let Ok(Ok(news)) = crate::runtime::spawn(look(http)).await
                {
                    if news.tasks.iter().any(is_running) {
                        wait = BUSY;
                    }
                    let updated = this.update(cx, |panel, cx| {
                        panel.tasks = news.tasks;
                        panel.messages = news.messages;
                        panel.problems = news.problems;
                        cx.notify();
                    });
                    if updated.is_err() {
                        return;
                    }
                }
                cx.background_executor().timer(wait).await;
            }
        });
    }

    /// Does something about one row, then looks again.
    fn act(
        &mut self,
        row: String,
        request: impl Future<Output = ApiResult<()>> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.waiting.push(row.clone());
        cx.notify();
        send(
            window,
            cx,
            request,
            move |panel: &mut Self, result, window, cx| {
                panel.waiting.retain(|r| *r != row);
                if let Err(e) = result {
                    notify_error(e, window, cx);
                }
                panel.poll(cx);
            },
        );
    }

    fn attention(&self) -> usize {
        self.messages.iter().filter(|m| !m.read).count() + self.problems.imports.len()
    }

    fn mark_read(&mut self, cx: &mut Context<Self>) {
        let unread: Vec<String> = self
            .messages
            .iter_mut()
            .filter(|m| !m.read)
            .map(|m| {
                m.read = true;
                m.id.clone()
            })
            .collect();
        if unread.is_empty() {
            return;
        }
        let http = http(cx);
        load(
            cx,
            async move {
                for id in unread {
                    http.read_activity(&id).await?;
                }
                Ok(())
            },
            |_: &mut Self, _, _| {},
        )
        .detach();
        cx.notify();
    }

    fn task(&self, task: &TaskInfo, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let running = is_running(task);
        let failed = task.status == "FAILED";
        let subject = task
            .episode_title
            .clone()
            .or_else(|| task.podcast_name.clone())
            .or_else(|| task.message.clone())
            .unwrap_or_default();
        let id = task.id.clone();
        let icon = if failed {
            Icon::new(Ph::WarningCircle).text_color(theme.danger)
        } else if running {
            Icon::new(Ph::ArrowsClockwise).text_color(crate::theme::accent(cx))
        } else {
            Icon::new(Ph::CheckCircle).text_color(theme.success)
        };
        let action = Button::new(SharedString::from(format!("task-{id}")))
            .icon(Ph::X)
            .ghost()
            .xsmall()
            .loading(self.waiting.contains(&id))
            .labelled(t(
                cx,
                if running {
                    "common.cancel"
                } else {
                    "activity.dismiss"
                },
            ))
            .on_click(cx.listener(move |panel, _, window, cx| {
                let http = http(cx);
                let task = id.clone();
                panel.act(
                    id.clone(),
                    async move {
                        if running {
                            http.cancel_task(&task).await
                        } else {
                            http.dismiss_task(&task).await
                        }
                    },
                    window,
                    cx,
                )
            }));
        line(icon, task_label(task, cx), subject.into(), cx)
            .child(action)
            .when(running && task.progress > 0., |row| {
                row.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .h(px(2.))
                        .rounded_full()
                        .bg(crate::theme::accent(cx))
                        .w(relative((task.progress / 100.).clamp(0., 1.) as f32)),
                )
            })
            .into_any_element()
    }

    fn feed(&self, feed: &FailingFeed, cx: &mut Context<Self>) -> AnyElement {
        let id = feed.podcast_id;
        let row = format!("feed-{id}");
        let busy = self.waiting.contains(&row);
        let warning = cx.theme().warning;
        line(
            Icon::new(Ph::WarningCircle).text_color(warning),
            tf(cx, "feed_problems.msg_problem", &[("name", &feed.name)]),
            t(cx, problem_key(&feed.kind)),
            cx,
        )
        .id(SharedString::from(row.clone()))
        .cursor_pointer()
        .on_click(move |_, window, cx| shell::go_to_podcast(id, window, cx))
        .child(
            Button::new(("retry-feed", id as u64))
                .icon(Ph::ArrowClockwise)
                .ghost()
                .xsmall()
                .loading(busy)
                .labelled(t(cx, "feed_problems.retry"))
                .on_click(cx.listener(move |panel, _, window, cx| {
                    cx.stop_propagation();
                    let http = http(cx);
                    panel.act(
                        row.clone(),
                        async move { http.retry_feed(id).await.map(drop) },
                        window,
                        cx,
                    )
                })),
        )
        .into_any_element()
    }

    fn import(&self, import: &FailedImport, cx: &mut Context<Self>) -> AnyElement {
        let id = import.id;
        let row = format!("import-{id}");
        let busy = self.waiting.contains(&row);
        let warning = cx.theme().warning;
        let dismissed = row.clone();
        line(
            Icon::new(Ph::WarningCircle).text_color(warning),
            t(cx, "feed_problems.msg_import_failed"),
            format!("{} · {}", import.feed_url, t(cx, problem_key(&import.kind))).into(),
            cx,
        )
        .child(
            Button::new(("retry-import", id as u64))
                .icon(Ph::ArrowClockwise)
                .ghost()
                .xsmall()
                .loading(busy)
                .labelled(t(cx, "feed_problems.retry"))
                .on_click(cx.listener(move |panel, _, window, cx| {
                    let http = http(cx);
                    panel.act(
                        row.clone(),
                        async move { http.retry_import(id).await },
                        window,
                        cx,
                    )
                })),
        )
        .child(
            Button::new(("dismiss-import", id as u64))
                .icon(Ph::X)
                .ghost()
                .xsmall()
                .labelled(t(cx, "activity.dismiss"))
                .on_click(cx.listener(move |panel, _, window, cx| {
                    let http = http(cx);
                    panel.act(
                        dismissed.clone(),
                        async move { http.dismiss_import(id).await },
                        window,
                        cx,
                    )
                })),
        )
        .into_any_element()
    }

    fn message(&self, message: &Activity, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let icon = match message.severity.as_str() {
            "error" => Icon::new(Ph::WarningCircle).text_color(theme.danger),
            "warning" => Icon::new(Ph::WarningCircle).text_color(theme.warning),
            "success" => Icon::new(Ph::CheckCircle).text_color(theme.success),
            _ => Icon::new(Ph::Info).text_color(theme.muted_foreground),
        };
        let (title, body) = message_text(message, cx);
        let id = message.id.clone();
        let podcast = message.podcast_id;
        line(icon, title, body, cx)
            .id(SharedString::from(format!("message-{id}")))
            .when_some(podcast, |row, podcast| {
                row.cursor_pointer()
                    .on_click(move |_, window, cx| shell::go_to_podcast(podcast, window, cx))
            })
            .child(
                Button::new(SharedString::from(format!("dismiss-{id}")))
                    .icon(Ph::X)
                    .ghost()
                    .xsmall()
                    .labelled(t(cx, "activity.dismiss"))
                    .on_click(cx.listener(move |panel, _, window, cx| {
                        cx.stop_propagation();
                        panel.messages.retain(|m| m.id != id);
                        let http = http(cx);
                        let message = id.clone();
                        panel.act(
                            id.clone(),
                            async move { http.dismiss_activity(&message).await },
                            window,
                            cx,
                        )
                    })),
            )
            .into_any_element()
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.messages.clear();
        self.tasks.retain(is_running);
        let http = http(cx);
        self.act(
            "clear".into(),
            async move {
                http.clear_activity().await?;
                http.clear_finished_tasks().await
            },
            window,
            cx,
        );
    }
}

/// An icon, two lines of text, and room for buttons.
fn line(icon: Icon, title: SharedString, body: SharedString, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .relative()
        .items_start()
        .gap_2()
        .px_2()
        .py_2()
        .rounded(theme.radius)
        .hover(|row| row.bg(theme.list_hover))
        .child(div().pt_0p5().child(icon.small()))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .line_clamp(2)
                        .child(title),
                )
                .when(!body.is_empty(), |col| {
                    col.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .line_clamp(2)
                            .child(body),
                    )
                }),
        )
}

impl Render for ActivityPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (tasks, messages) = (self.tasks.clone(), self.messages.clone());
        let problems = self.problems.clone();
        let quiet = tasks.is_empty()
            && messages.is_empty()
            && problems.feeds.is_empty()
            && problems.imports.is_empty();
        let clearable = !messages.is_empty() || tasks.iter().any(|t| !is_running(t));
        v_flex()
            .w(px(380.))
            .gap_2()
            .child(
                h_flex()
                    .px_2()
                    .justify_between()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t(cx, "activity.title")),
                    )
                    .when(clearable, |row| {
                        row.child(
                            Button::new("clear-activity")
                                .label(t(cx, "activity.clear"))
                                .ghost()
                                .xsmall()
                                .on_click(
                                    cx.listener(|panel, _, window, cx| panel.clear(window, cx)),
                                ),
                        )
                    }),
            )
            .child(
                v_flex()
                    .id("activity")
                    .max_h(px(460.))
                    .overflow_y_scroll()
                    .gap_0p5()
                    .when(quiet, |col| {
                        col.child(
                            div()
                                .px_2()
                                .py_6()
                                .text_center()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(t(cx, "activity.none")),
                        )
                    })
                    .children(tasks.iter().map(|t| self.task(t, cx)))
                    .children(problems.imports.iter().map(|i| self.import(i, cx)))
                    .children(problems.feeds.iter().map(|f| self.feed(f, cx)))
                    .children(messages.iter().map(|m| self.message(m, cx))),
            )
    }
}

/// The bell, with a dot when something is new and a tint while something runs.
pub fn button(cx: &App) -> Option<AnyElement> {
    let panel = cx.try_global::<Shared>()?.0.clone();
    let state = panel.read(cx);
    let (news, running) = (state.attention() > 0, state.tasks.iter().any(is_running));
    let accent = crate::theme::accent(cx);
    let icon = if running {
        Icon::new(Ph::ArrowsClockwise).text_color(accent)
    } else {
        Icon::new(Ph::Bell)
    };
    let opened = panel.clone();
    Some(
        div()
            .relative()
            .child(
                Popover::new("activity-popover")
                    .anchor(Anchor::TopLeft)
                    .trigger(
                        Button::new("activity-button")
                            .icon(icon)
                            .ghost()
                            .small()
                            .labelled(t(cx, "activity.title")),
                    )
                    .default_open(std::env::var("PINEPODS_DEV_DIALOG").as_deref() == Ok("activity"))
                    .on_open_change(move |open, _, cx| {
                        if *open {
                            opened.update(cx, |panel, cx| {
                                panel.mark_read(cx);
                                panel.poll(cx);
                            });
                        }
                    })
                    .content(move |_, _, _| panel.clone()),
            )
            .when(news, |bell| {
                bell.child(
                    div()
                        .absolute()
                        .top(px(3.))
                        .right(px(3.))
                        .size(px(7.))
                        .rounded_full()
                        .bg(accent),
                )
            })
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::{ActivityPanel, FeedProblems, Task};
    use pinepods_core::api::library::{Activity, FailedImport};

    #[test]
    fn only_unread_messages_and_failed_imports_ask_for_attention() {
        let message = |read| Activity {
            read,
            ..Default::default()
        };
        let panel = ActivityPanel {
            tasks: Vec::new(),
            messages: vec![message(true), message(false)],
            problems: FeedProblems {
                feeds: vec![Default::default()],
                imports: vec![FailedImport::default()],
            },
            waiting: Vec::new(),
            _poll: Task::ready(()),
        };
        assert_eq!(panel.attention(), 2);
    }
}
