//! Downloads, in two tabs: episodes on this computer (which play offline) and the
//! server's downloads.

use crate::ui::Labelled as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::downloads::{Active, Status};

use crate::downloads;
use crate::i18n::{t, tf, tn};
use crate::icons::Ph;
use crate::settings::Settings;
use crate::ui::episode_row::EpisodeRow;
use crate::ui::pages::{EpisodesPage, Source};
use crate::ui::player::Player;
use crate::ui::{empty, page_header, segmented};

pub struct DownloadsPage {
    tab: usize,
    player: Entity<Player>,
    server: Option<Entity<EpisodesPage>>,
    _observe: Subscription,
}

impl DownloadsPage {
    pub fn new(player: Entity<Player>, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&player, |_, _, cx| cx.notify());
        let mut page = Self {
            tab: 0,
            player,
            server: None,
            _observe,
        };
        // For development and screenshots.
        if std::env::var("PINEPODS_DOWNLOADS_TAB").is_ok_and(|v| v == "server") {
            page.select(1, cx);
        }
        page
    }

    fn select(&mut self, tab: usize, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == 1 && self.server.is_none() {
            let player = self.player.clone();
            self.server = Some(cx.new(|cx| {
                let mut page = EpisodesPage::new(Source::Downloads, player, cx);
                page.hide_header();
                page
            }));
        }
        cx.notify();
    }

    fn header(&self, cx: &mut Context<Self>) -> Div {
        let page = cx.entity().downgrade();
        let tabs = segmented(
            "downloads-tabs",
            vec![t(cx, "downloads.tab_local"), t(cx, "downloads.tab_server")],
            self.tab,
            move |tab, _, cx| {
                let tab = *tab;
                page.update(cx, |page, cx| page.select(tab, cx)).ok();
            },
            cx,
        );
        let server = self.server.clone().filter(|_| self.tab == 1);
        page_header(t(cx, "nav.downloads"), cx)
            .child(tabs)
            .when_some(server, |row, server| {
                row.child(div().flex_1()).child(
                    Button::new("refresh-server-downloads")
                        .icon(Ph::ArrowsClockwise)
                        .ghost()
                        .small()
                        .labelled(t(cx, "common.refresh"))
                        .on_click(move |_, _, cx| {
                            server.update(cx, |page, cx| page.reload(cx));
                        }),
                )
            })
    }

    fn local(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(entity) = downloads::get(cx) else {
            return div().into_any_element();
        };
        let snapshot = entity.read(cx).snapshot().clone();
        if snapshot.done.is_empty() && snapshot.active.is_empty() {
            return empty(
                Ph::Laptop,
                t(cx, "downloads.empty_title"),
                t(cx, "downloads.empty_body"),
                cx,
            );
        }
        let muted = cx.theme().muted_foreground;
        let player = self.player.read(cx);
        let (current, playing) = (player.current_id(), player.is_playing());

        let summary = h_flex()
            .w_full()
            .gap_2()
            .pb_3()
            .text_sm()
            .text_color(muted)
            .child(Icon::new(Ph::Laptop).small())
            .child(tf(
                cx,
                "downloads.space_used",
                &[("size", &downloads::format_bytes(snapshot.total_bytes))],
            ))
            .child("·")
            .child(tn(cx, "common.episode_count", snapshot.done.len() as i64))
            .child(div().flex_1())
            .child(
                Button::new("open-folder")
                    .icon(Ph::FolderOpen)
                    .label(t(cx, "downloads.open_folder"))
                    .ghost()
                    .small()
                    .on_click(|_, _, cx| open_folder(cx)),
            )
            .child(
                Button::new("delete-all")
                    .icon(Ph::Trash)
                    .label(t(cx, "downloads.delete_all"))
                    .ghost()
                    .small()
                    .on_click(|_, window, cx| downloads::confirm_delete_all(window, cx)),
            );

        let active = (!snapshot.active.is_empty()).then(|| {
            v_flex()
                .pb_4()
                .gap_1()
                .child(
                    div()
                        .pb_1()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .child(t(cx, "downloads.in_progress").to_uppercase()),
                )
                .children(snapshot.active.iter().map(|a| active_row(a, cx)))
        });

        div()
            .id("local-downloads")
            .size_full()
            .overflow_y_scroll()
            .pb_6()
            .child(summary)
            .children(active)
            .children(snapshot.done.iter().map(|entry| {
                let episode = entry.episode.clone();
                let is_current = current == Some(episode.episode_id);
                EpisodeRow::new(episode).current(is_current, playing)
            }))
            .into_any_element()
    }
}

/// A download that isn't finished: its cover, title, how far along, and cancel or
/// retry.
fn active_row(active: &Active, cx: &App) -> AnyElement {
    let episode = &active.episode;
    let key = episode.key();
    let id = episode.episode_id as u64;
    let theme = cx.theme();
    let accent = crate::theme::accent(cx);
    let failed = matches!(active.status, Status::Failed(_));
    h_flex()
        .id(("active-download", id))
        .h(px(64.))
        .w_full()
        .px_3()
        .gap_4()
        .rounded(theme.radius_lg)
        .hover(|row| row.bg(theme.list_hover))
        .child(crate::ui::cover(
            ("active-art", id),
            &episode.episode_artwork,
            px(44.),
            cx,
        ))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(episode.episode_title.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .truncate()
                        .text_color(if failed {
                            theme.danger
                        } else {
                            theme.muted_foreground
                        })
                        .child(downloads::status_text(&active.status, cx)),
                )
                .when_some(active.status.fraction(), |col, fraction| {
                    col.child(
                        div()
                            .h(px(3.))
                            .w(px(220.))
                            .rounded_full()
                            .bg(theme.muted)
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(accent)
                                    .w(relative(fraction)),
                            ),
                    )
                }),
        )
        .when(failed, |row| {
            row.child(
                Button::new(("retry-download", id))
                    .icon(Ph::ArrowClockwise)
                    .label(t(cx, "downloads.retry"))
                    .outline()
                    .small()
                    .on_click(move |_, _, cx| downloads::retry(key, cx)),
            )
        })
        .child(
            Button::new(("cancel-download", id))
                .icon(Ph::X)
                .ghost()
                .small()
                .labelled(t(cx, "downloads.cancel"))
                .on_click(move |_, _, cx| downloads::cancel(key, cx)),
        )
        .into_any_element()
}

fn open_folder(cx: &mut App) {
    match pinepods_core::paths::downloads_dir() {
        Ok(dir) => cx.open_with_system(&dir),
        Err(e) => tracing::warn!("couldn't find the downloads folder: {e}"),
    }
}

/// Asks for a folder to keep downloads in. The files move at the next start, when
/// nothing is using them.
fn choose_folder(window: &mut Window, cx: &mut App) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: None,
    });
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            cx.update(|window, cx| {
                let now = pinepods_core::paths::downloads_dir().ok();
                Settings::update(cx, |s| {
                    s.downloads_moving_from = now.filter(|now| *now != folder);
                    s.downloads_folder = Some(folder);
                });
                crate::ui::request::notify_done("downloads.moves_later", window, cx);
                cx.refresh_windows();
            })
            .ok();
        })
        .detach();
}

/// The Downloads section of Settings: where the files are, and whether to delete
/// them after playing.
pub fn settings_rows(
    row: impl Fn(SharedString, Option<SharedString>, AnyElement, &App) -> Div,
    cx: &App,
) -> Vec<Div> {
    let folder = pinepods_core::paths::downloads_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_default();
    let settings = cx.global::<Settings>();
    let folder = match (&settings.downloads_folder, &settings.downloads_moving_from) {
        (Some(next), Some(_)) => tf(
            cx,
            "downloads.folder_next",
            &[("folder", &folder), ("next", &next.display())],
        ),
        _ => folder.into(),
    };
    let delete_after = cx.global::<Settings>().delete_downloads_after_playing;
    vec![
        row(
            t(cx, "downloads.folder"),
            Some(folder),
            h_flex()
                .gap_2()
                .child(
                    Button::new("open-downloads-folder")
                        .icon(Ph::FolderOpen)
                        .label(t(cx, "downloads.open_folder"))
                        .small()
                        .outline()
                        .on_click(|_, _, cx| open_folder(cx)),
                )
                // `PINEPODS_DATA_DIR` decides when it's set.
                .when(pinepods_core::paths::data_dir_override().is_none(), |row| {
                    row.child(
                        Button::new("choose-downloads-folder")
                            .label(t(cx, "downloads.change_folder"))
                            .small()
                            .outline()
                            .on_click(|_, window, cx| choose_folder(window, cx)),
                    )
                })
                .into_any_element(),
            cx,
        ),
        row(
            t(cx, "downloads.delete_after_playing"),
            Some(t(cx, "downloads.delete_after_playing_description")),
            Switch::new("delete-after-playing")
                .checked(delete_after)
                .on_click(|checked, _, cx| {
                    let on = *checked;
                    Settings::update(cx, |s| s.delete_downloads_after_playing = on);
                    if let Some(entity) = downloads::get(cx) {
                        entity.read(cx).handle().set_delete_after_playing(on);
                    }
                    cx.refresh_windows();
                })
                .into_any_element(),
            cx,
        ),
    ]
}

impl Render for DownloadsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.header(cx);
        let body = match (&self.server, self.tab) {
            (Some(server), 1) => server.clone().into_any_element(),
            _ => self.local(cx),
        };
        v_flex()
            .size_full()
            .px_8()
            .pt_6()
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
    }
}
