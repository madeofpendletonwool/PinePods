//! One episode in a list: cover, title, where it's from, how far in, and its actions.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::Episode;

use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::ui::actions::{self, Change};
use crate::ui::shell::Route;

pub const ROW_HEIGHT: Pixels = px(84.);

/// Called after an action changes an episode, to update the list.
pub type OnChanged = Rc<dyn Fn(i64, Change, &mut Window, &mut App)>;

/// Ticks an episode, or with `true` everything between the last one ticked and it.
pub type OnSelect = Rc<dyn Fn(i64, bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct EpisodeRow {
    episode: Episode,
    /// This episode is the one loaded in the player.
    current: bool,
    playing: bool,
    show_podcast: bool,
    /// Started from this playlist, its next episode follows.
    playlist: Option<i64>,
    on_changed: Option<OnChanged>,
    note: Option<SharedString>,
    in_inbox: bool,
    /// Whether it's ticked, while the list is being selected from.
    selected: Option<bool>,
    on_select: Option<OnSelect>,
}

impl EpisodeRow {
    pub fn new(episode: Episode) -> Self {
        Self {
            episode,
            current: false,
            playing: false,
            show_podcast: true,
            playlist: None,
            on_changed: None,
            note: None,
            in_inbox: false,
            selected: None,
            on_select: None,
        }
    }

    /// Offers to take it out of the inbox.
    pub fn in_inbox(mut self) -> Self {
        self.in_inbox = true;
        self
    }

    /// Lets the row be ticked; `selected` is `None` while nothing is being selected.
    pub fn selectable(mut self, selected: Option<bool>, on_select: OnSelect) -> Self {
        self.selected = selected;
        self.on_select = Some(on_select);
        self
    }

    pub fn current(mut self, current: bool, playing: bool) -> Self {
        self.current = current;
        self.playing = playing;
        self
    }

    /// Leave out the podcast name, on the podcast's own page.
    pub fn hide_podcast(mut self) -> Self {
        self.show_podcast = false;
        self
    }

    pub fn playlist(mut self, playlist: Option<i64>) -> Self {
        self.playlist = playlist;
        self
    }

    /// Text to lead the details line with, like when it was played.
    pub fn note(mut self, note: Option<SharedString>) -> Self {
        self.note = note;
        self
    }

    pub fn on_changed(mut self, f: OnChanged) -> Self {
        self.on_changed = Some(f);
        self
    }
}

/// How far into the episode, 0–1, if started and not finished.
fn progress(episode: &Episode) -> Option<f32> {
    let listened = episode.listen_duration? as f32;
    let total = episode.episode_duration as f32;
    (!episode.completed && listened > 0.0 && total > 0.0)
        .then(|| (listened / total).clamp(0.0, 1.0))
}

impl RenderOnce for EpisodeRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let narrow = window.viewport_size().width < crate::ui::shell::NARROW_WINDOW;
        let episode = self.episode;
        let id = episode.episode_id;
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let accent = crate::theme::accent(cx);

        let mut meta: Vec<SharedString> = self.note.into_iter().collect();
        if self.show_podcast
            && let Some(name) = episode.podcast_name.clone().filter(|n| !n.is_empty())
        {
            meta.push(name.into());
        }
        if !episode.episode_pub_date.is_empty() {
            meta.push(super::date(&episode.episode_pub_date).into());
        }
        if let Some(length) = super::length(episode.episode_duration, cx) {
            meta.push(length);
        }
        let meta = meta.join("  ·  ");
        let preview = super::plain_text(&episode.episode_description);
        let progress = progress(&episode);

        let play_icon = crate::ui::motion::PlayIcon::new(
            ("episode-play-icon", id as u64),
            self.current && self.playing,
            px(16.),
            theme.primary_foreground,
        );
        let play_episode = episode.clone();
        let current = self.current;
        let playlist = self.playlist;

        let menu = RowMenu {
            episode: episode.clone(),
            on_changed: self.on_changed.clone(),
            on_select: self.on_select.clone(),
            in_inbox: self.in_inbox,
        };
        let context_menu = menu.clone();
        let open_episode = episode.clone();
        let selected = self.selected;
        let on_select = self.on_select.clone();
        let tick = self.on_select.clone();

        let title = episode.episode_title.clone();
        let row = h_flex()
            .id(("episode", id as u64))
            .key_context("EpisodeRow")
            .h(ROW_HEIGHT)
            .w_full()
            .px_3()
            .gap_4()
            .rounded(theme.radius_lg)
            .when(self.current, |row| row.bg(theme.list_active))
            .when(selected == Some(true), |row| row.bg(accent.opacity(0.12)))
            .hover(|row| row.bg(theme.list_hover))
            .child(super::cover(
                ("episode-art", id as u64),
                &episode.episode_artwork,
                px(60.),
                cx,
            ))
            .child(
                v_flex()
                    .id(("episode-info", id as u64))
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .cursor_pointer()
                    .tab_index(0)
                    .role(Role::Link)
                    .aria_label(title.clone())
                    .rounded(theme.radius)
                    .focus_visible(|s| s.bg(theme.list_hover).border_color(accent))
                    .on_click(move |event: &ClickEvent, window, cx| {
                        // ⌘/Ctrl-click ticks one, Shift-click a run of them.
                        let keys = event.modifiers();
                        if let Some(select) = &on_select
                            && (selected.is_some() || keys.secondary(cx) || keys.shift)
                        {
                            select(id, keys.shift, window, cx);
                            return;
                        }
                        let route = Route::Episode(Box::new(open_episode.clone()));
                        crate::ui::shell::go(route, window, cx);
                    })
                    .child(
                        super::title_tooltip(
                            div().id(("episode-title", id as u64)),
                            &episode.episode_title,
                        )
                        .text_base()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if self.current {
                            accent
                        } else {
                            theme.foreground
                        })
                        .truncate()
                        .child(episode.episode_title.clone()),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .when(episode.hidden, |row| {
                                row.child(Icon::new(Ph::EyeSlash).size(px(13.)).text_color(muted))
                            })
                            .child(div().text_xs().text_color(muted).truncate().child(meta))
                            .children(crate::ui::labels::chips(episode.key(), cx)),
                    )
                    .when(!preview.is_empty() && !narrow, |col| {
                        col.child(div().text_sm().text_color(muted).truncate().child(preview))
                    })
                    .when_some(progress, |col, fraction| {
                        col.child(
                            div()
                                .mt_1()
                                .h(px(3.))
                                .w(px(160.))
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
            .when(episode.completed, |row| {
                row.child(Icon::new(Ph::CheckCircle).small().text_color(accent))
            })
            .children(crate::downloads::row_indicator(&episode, cx))
            .child(match (selected, tick) {
                (Some(ticked), Some(tick)) => Checkbox::new(("tick", id as u64))
                    .checked(ticked)
                    .accessibility_label(title.clone())
                    .on_click(move |_, window, cx| tick(id, false, window, cx))
                    .into_any_element(),
                _ => Button::new(("play", id as u64))
                    .child(play_icon)
                    .size(px(40.))
                    .flex_shrink_0()
                    .rounded_full()
                    .primary()
                    .accessibility_label(format!("{} · {title}", t(cx, "player.play")))
                    .tooltip(t(cx, "player.play"))
                    .on_click(move |_, _, cx| {
                        if current {
                            actions::toggle_play(cx);
                        } else if let Some(playlist) = playlist {
                            actions::play_from_playlist(play_episode.clone(), playlist, cx);
                        } else {
                            actions::play(play_episode.clone(), cx);
                        }
                    })
                    .into_any_element(),
            })
            .child(
                Button::new(("menu", id as u64))
                    .icon(Ph::DotsThree)
                    .accessibility_label(format!("{} · {title}", t(cx, "episode.more_actions")))
                    .ghost()
                    .small()
                    .dropdown_menu(move |m, _, cx| menu.build(m, cx)),
            )
            .context_menu(move |m, _, cx| context_menu.build(m, cx));
        crate::ui::motion::lift(("episode-lift", id as u64), theme.radius_lg, row).subtle()
    }
}

/// The ⋯ menu of a row, which a right-click opens too.
#[derive(Clone)]
struct RowMenu {
    episode: Episode,
    on_changed: Option<OnChanged>,
    on_select: Option<OnSelect>,
    in_inbox: bool,
}

impl RowMenu {
    fn item(&self, label: &str, icon: Ph, change: Change, cx: &App) -> PopupMenuItem {
        let key = self.episode.key();
        let on_changed = self.on_changed.clone();
        PopupMenuItem::new(t(cx, label))
            .icon(icon)
            .on_click(move |_, window, cx| {
                let on_changed = on_changed.clone();
                actions::apply(change, key, window, cx, move |ok, window, cx| {
                    if ok && let Some(f) = on_changed {
                        f(key.episode_id, change, window, cx);
                    }
                });
            })
    }

    fn build(&self, menu: PopupMenu, cx: &App) -> PopupMenu {
        let ep = &self.episode;
        let key = ep.key();
        let id = ep.episode_id;
        menu.when(self.in_inbox, |menu| {
            menu.item(self.item("inbox.remove", Ph::CheckCircle, Change::LeaveInbox, cx))
                .separator()
        })
        .when(ep.queued, |menu| {
            menu.item(self.item("episode.move_to_top", Ph::ArrowLineUp, Change::QueueTop, cx))
        })
        .when(!ep.queued, |menu| {
            menu.item(self.item("episode.play_next", Ph::ArrowLineUp, Change::QueueTop, cx))
        })
        .item(if ep.queued {
            self.item("episode.remove_from_queue", Ph::Queue, Change::Unqueue, cx)
        } else {
            self.item("episode.add_to_queue", Ph::Queue, Change::Queue, cx)
        })
        .item(if ep.saved {
            self.item("episode.unsave", Ph::BookmarkSimple, Change::Unsave, cx)
        } else {
            self.item("episode.save", Ph::BookmarkSimple, Change::Save, cx)
        })
        .map(|menu| {
            crate::ui::devices::online(cx)
                .into_iter()
                .fold(menu, |menu, device| {
                    menu.item(
                        PopupMenuItem::new(tf(cx, "devices.play_on", &[("name", &device.label())]))
                            .icon(Ph::Devices)
                            .on_click(move |_, _, cx| {
                                cx.global::<crate::session::Session>()
                                    .remote()
                                    .play_on(&device.device_id, key)
                            }),
                    )
                })
        })
        .item({
            let (label, icon, run) = crate::downloads::menu_item(ep, cx);
            PopupMenuItem::new(label)
                .icon(icon)
                .on_click(move |_, window, cx| run(window, cx))
        })
        .item({
            let on_changed = self.on_changed.clone();
            PopupMenuItem::new(t(cx, "collections.add"))
                .icon(Ph::FolderSimplePlus)
                .on_click(move |_, window, cx| {
                    let on_changed = on_changed.clone();
                    let on_saved: crate::ui::collections::OnSaved =
                        Rc::new(move |saved, window, cx| {
                            let change = if saved { Change::Save } else { Change::Unsave };
                            if let Some(f) = &on_changed {
                                f(id, change, window, cx);
                            }
                        });
                    crate::ui::collections::pick(key, Some(on_saved), window, cx)
                })
        })
        .item(
            PopupMenuItem::new(t(cx, "labels.edit"))
                .icon(Ph::Tag)
                .on_click(move |_, window, cx| crate::ui::labels::pick(vec![key], window, cx)),
        )
        // A local podcast's files are already there, and not ours to delete.
        .when(!crate::ui::episode_edit::is_local(ep), |menu| {
            menu.item(if ep.downloaded {
                self.item(
                    "episode.delete_from_server",
                    Ph::Trash,
                    Change::DeleteDownload,
                    cx,
                )
            } else {
                self.item(
                    "episode.download_to_server",
                    Ph::CloudArrowDown,
                    Change::Download,
                    cx,
                )
            })
        })
        .separator()
        .item(if ep.completed {
            self.item(
                "episode.mark_unplayed",
                Ph::ArrowCounterClockwise,
                Change::MarkUnplayed,
                cx,
            )
        } else {
            self.item(
                "episode.mark_played",
                Ph::CheckCircle,
                Change::MarkPlayed,
                cx,
            )
        })
        .item(if ep.hidden {
            self.item("episode.unhide", Ph::Eye, Change::Unhide, cx)
        } else {
            self.item("episode.hide", Ph::EyeSlash, Change::Hide, cx)
        })
        .when_some(self.on_select.clone(), |menu, select| {
            menu.item(
                PopupMenuItem::new(t(cx, "select.start"))
                    .icon(Ph::CheckSquare)
                    .on_click(move |_, window, cx| select(id, false, window, cx)),
            )
        })
        .separator()
        .when(!ep.is_youtube, |menu| {
            menu.item(
                PopupMenuItem::new(t(cx, "episode.copy_share_link"))
                    .icon(Ph::ShareNetwork)
                    .on_click(move |_, window, cx| {
                        crate::ui::share::copy_share_link(id, window, cx)
                    }),
            )
        })
        .item(
            PopupMenuItem::new(t(cx, "episode.open_in_browser"))
                .icon(Ph::ArrowSquareOut)
                .on_click(move |_, _, cx| crate::ui::share::open_in_browser(key, cx)),
        )
        .map(|menu| crate::ui::episode_edit::menu_items(menu, ep, cx))
    }
}

/// Applies a successful change to an episode in a list the page holds.
pub fn apply_change(episode: &mut Episode, change: Change) {
    match change {
        Change::Queue => episode.queued = true,
        Change::Unqueue => episode.queued = false,
        Change::QueueTop => episode.queued = true,
        Change::Save => episode.saved = true,
        Change::Unsave => episode.saved = false,
        Change::Download => {}
        Change::DeleteDownload => episode.downloaded = false,
        Change::MarkPlayed => episode.completed = true,
        Change::MarkUnplayed => episode.completed = false,
        Change::Hide => {
            episode.hidden = true;
            episode.queued = false;
        }
        Change::Unhide => episode.hidden = false,
        Change::LeaveInbox => {}
    }
}
