//! Moving subscriptions in and out as OPML, the format every podcast app reads.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::ApiError;
use pinepods_core::opml::{self, OpmlFeed};

use super::{api, group, note, notify_done, notify_error, row, send};
use crate::i18n::{t, tf, tn};
use crate::icons::{Fill, Ph};

const POLL: Duration = Duration::from_secs(2);

pub struct ImportExportSection {
    exporting: bool,
    /// (done, total) while an import runs.
    importing: Option<(i64, i64)>,
    /// An import finished while this was open.
    finished: bool,
    _poll: Option<Task<()>>,
}

/// An OPML file dropped on the window, waiting for this section to open.
#[derive(Default)]
pub struct DroppedOpml(pub Option<PathBuf>);

impl Global for DroppedOpml {}

impl ImportExportSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut section = Self {
            exporting: false,
            importing: None,
            finished: false,
            _poll: None,
        };
        // An import started earlier (or from another app) still shows its progress.
        section.poll(false, cx);
        // `PINEPODS_DEV_OPML=<file>` previews an import without picking the file.
        if let Ok(path) = std::env::var("PINEPODS_DEV_OPML") {
            let page = cx.entity().downgrade();
            cx.defer(move |cx| {
                if let Some(window) = cx.active_window() {
                    window
                        .update(cx, |_, window, cx| {
                            preview(PathBuf::from(path), page, window, cx)
                        })
                        .ok();
                }
            });
        }
        // A file dropped on the window.
        if let Some(path) = cx.default_global::<DroppedOpml>().0.take() {
            let page = cx.entity().downgrade();
            cx.defer_in(window, move |_, window, cx| preview(path, page, window, cx));
        }
        section
    }

    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = dirs_home();
        let chosen = cx.prompt_for_new_path(&dir, Some("pinepods-subscriptions.opml"));
        let api = api(cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            this.update(cx, |section, cx| {
                section.exporting = true;
                cx.notify();
            })
            .ok();
            let request = crate::runtime::spawn(async move {
                let text = api.export_opml().await?;
                tokio::fs::write(&path, text).await?;
                Ok::<_, ApiError>(())
            });
            let result = crate::ui::request::outcome(request.await);
            this.update_in(cx, |section, window, cx| {
                section.exporting = false;
                match result {
                    Ok(()) => notify_done("settings.opml_exported", window, cx),
                    Err(e) => notify_error(e, window, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn pick_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t(cx, "settings.opml_import")),
        });
        let page = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let Ok(Ok(Some(paths))) = chosen.await else {
                    return;
                };
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                cx.update(|window, cx| preview(path, page, window, cx)).ok();
            })
            .detach();
    }

    fn start_import(&mut self, feeds: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let total = feeds.len() as i64;
        self.importing = Some((0, total));
        cx.notify();
        let api = api(cx);
        send(
            window,
            cx,
            async move { api.import_opml(&feeds).await },
            |section: &mut Self, result, window, cx| match result {
                Ok(()) => section.poll(true, cx),
                Err(e) => {
                    section.importing = None;
                    notify_error(e, window, cx);
                }
            },
        );
    }

    /// Follows the server's import progress until it's done.
    fn poll(&mut self, just_started: bool, cx: &mut Context<Self>) {
        let api = api(cx);
        self._poll = Some(cx.spawn(async move |this, cx| {
            // The server records progress once the import begins; until then it has
            // the last import's.
            if just_started {
                cx.background_executor().timer(POLL).await;
            }
            loop {
                let api = api.clone();
                let progress =
                    crate::runtime::spawn(async move { api.import_progress().await }).await;
                let Ok(Ok(progress)) = progress else {
                    break;
                };
                let running = progress.total > 0 && progress.current < progress.total;
                let keep_going = this
                    .update(cx, |section, cx| {
                        let was_running = section.importing.is_some();
                        section.importing = running.then_some((progress.current, progress.total));
                        if was_running && !running {
                            section.finished = true;
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !running || !keep_going {
                    break;
                }
                cx.background_executor().timer(POLL).await;
            }
        }));
    }
}

fn dirs_home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Reads an OPML file and asks which of its podcasts to follow; ones already
/// followed are left out.
fn preview(
    path: PathBuf,
    page: WeakEntity<ImportExportSection>,
    window: &mut Window,
    cx: &mut App,
) {
    let api = cx.global::<crate::session::Session>().api();
    let request = crate::runtime::spawn(async move {
        let text = tokio::fs::read_to_string(&path).await;
        let followed: HashSet<String> = api
            .get_podcasts()
            .await
            .map(|p| p.into_iter().map(|p| p.feedurl).collect())
            .unwrap_or_default();
        (text, followed)
    });
    window
        .spawn(cx, async move |cx| {
            let Ok((text, followed)) = request.await else {
                return;
            };
            cx.update(|window, cx| {
                let feeds = match text
                    .map_err(|e| e.to_string())
                    .and_then(|t| opml::parse(&t))
                {
                    Ok(feeds) if !feeds.is_empty() => feeds,
                    Ok(_) => return notify_error(t(cx, "settings.opml_empty"), window, cx),
                    Err(e) => {
                        return notify_error(
                            tf(cx, "settings.opml_unreadable", &[("error", &e)]),
                            window,
                            cx,
                        );
                    }
                };
                let preview = cx.new(|_| ImportPreview::new(feeds, &followed));
                open_preview(preview, page, window, cx);
            })
            .ok();
        })
        .detach();
}

struct ImportPreview {
    feeds: Vec<OpmlFeed>,
    followed: Vec<bool>,
    selected: HashSet<usize>,
}

impl ImportPreview {
    fn new(feeds: Vec<OpmlFeed>, followed: &HashSet<String>) -> Self {
        let followed: Vec<bool> = feeds.iter().map(|f| followed.contains(&f.url)).collect();
        let selected = (0..feeds.len()).filter(|i| !followed[*i]).collect();
        Self {
            feeds,
            followed,
            selected,
        }
    }

    fn chosen(&self) -> Vec<String> {
        let mut picked: Vec<usize> = self.selected.iter().copied().collect();
        picked.sort_unstable();
        picked
            .into_iter()
            .map(|i| self.feeds[i].url.clone())
            .collect()
    }
}

impl Render for ImportPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let accent = crate::theme::accent(cx);
        let all =
            self.selected.len() == self.feeds.len() - self.followed.iter().filter(|f| **f).count();
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .child(note(
                        tn(cx, "settings.opml_found", self.feeds.len() as i64),
                        cx,
                    ))
                    .child(div().flex_1())
                    .child(
                        Button::new("opml-select-all")
                            .label(if all {
                                t(cx, "settings.select_none")
                            } else {
                                t(cx, "settings.select_all")
                            })
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |preview, _, _, cx| {
                                preview.selected = if all {
                                    HashSet::new()
                                } else {
                                    (0..preview.feeds.len())
                                        .filter(|i| !preview.followed[*i])
                                        .collect()
                                };
                                cx.notify();
                            })),
                    ),
            )
            .child(
                v_flex()
                    .id("opml-feeds")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .gap_0p5()
                    .children(self.feeds.iter().enumerate().map(|(i, feed)| {
                        let followed = self.followed[i];
                        let on = self.selected.contains(&i);
                        h_flex()
                            .id(("opml-feed", i))
                            .gap_3()
                            .px_3()
                            .py_2()
                            .rounded(theme.radius)
                            .when(!followed, |row| {
                                row.cursor_pointer()
                                    .hover(|row| row.bg(theme.list_hover))
                                    .on_click(cx.listener(move |preview, _, _, cx| {
                                        if !preview.selected.remove(&i) {
                                            preview.selected.insert(i);
                                        }
                                        cx.notify();
                                    }))
                            })
                            .child(if followed {
                                Icon::new(Ph::Check).text_color(theme.muted_foreground)
                            } else if on {
                                Icon::new(Fill(Ph::CheckSquare)).text_color(accent)
                            } else {
                                Icon::new(Ph::Square).text_color(theme.muted_foreground)
                            })
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().text_sm().truncate().child(feed.title.clone()))
                                    .child(
                                        div()
                                            .text_xs()
                                            .truncate()
                                            .text_color(theme.muted_foreground)
                                            .child(if followed {
                                                t(cx, "settings.opml_already_followed")
                                            } else {
                                                feed.url.clone().into()
                                            }),
                                    ),
                            )
                    })),
            )
    }
}

fn open_preview(
    preview: Entity<ImportPreview>,
    page: WeakEntity<ImportExportSection>,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_dialog(cx, move |dialog, _, cx| {
        let count = preview.read(cx).selected.len() as i64;
        let (preview_ok, page) = (preview.clone(), page.clone());
        dialog
            .title(t(cx, "settings.opml_import_title"))
            .w(px(520.))
            .child(preview.clone())
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("opml-cancel")
                            .label(t(cx, "common.cancel"))
                            .outline()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("opml-confirm")
                            .label(tn(cx, "settings.opml_import_count", count))
                            .primary()
                            .disabled(count == 0)
                            .on_click(move |_, window, cx| {
                                let feeds = preview_ok.read(cx).chosen();
                                window.close_dialog(cx);
                                page.update(cx, |section, cx| {
                                    section.start_import(feeds, window, cx)
                                })
                                .ok();
                            }),
                    ),
            )
    });
}

impl Render for ImportExportSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let accent = crate::theme::accent(cx);
        let import_control = match self.importing {
            Some((done, total)) => v_flex()
                .w(px(220.))
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(tf(
                            cx,
                            "settings.opml_importing",
                            &[("done", &done), ("total", &total)],
                        )),
                )
                .child(
                    Progress::new("opml-progress")
                        .color(accent)
                        .value(if total > 0 {
                            done as f32 / total as f32 * 100.
                        } else {
                            0.
                        }),
                )
                .into_any_element(),
            None => Button::new("opml-import")
                .icon(Ph::UploadSimple)
                .label(t(cx, "settings.opml_import"))
                .small()
                .outline()
                .on_click(cx.listener(|section, _, window, cx| section.pick_import(window, cx)))
                .into_any_element(),
        };
        v_flex().child(
            group(t(cx, "settings.opml"), cx)
                .child(note(t(cx, "settings.opml_description"), cx))
                .child(row(
                    t(cx, "settings.opml_export"),
                    Some(t(cx, "settings.opml_export_description")),
                    Button::new("opml-export")
                        .icon(Ph::DownloadSimple)
                        .label(t(cx, "settings.opml_export_button"))
                        .small()
                        .outline()
                        .loading(self.exporting)
                        .on_click(cx.listener(|section, _, window, cx| section.export(window, cx))),
                    cx,
                ))
                .child(row(
                    t(cx, "settings.opml_import"),
                    Some(t(cx, "settings.opml_import_description")),
                    import_control,
                    cx,
                ))
                .when(self.finished, |g| {
                    g.child(note(t(cx, "settings.opml_import_done"), cx))
                }),
        )
    }
}
