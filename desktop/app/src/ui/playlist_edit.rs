//! Making a smart playlist, and changing or deleting one.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{ApiError, Playlist, PlaylistRules, Podcast};

use crate::i18n::{t, tn};
use crate::icons::Ph;
use crate::session::Session;
use crate::ui::labels::{self, Labels};
use crate::ui::pages::named_icon;
use crate::ui::podcast_settings::choice;
use crate::ui::request::{ask, http, load, notify_done, notify_error, send};
use crate::ui::shell::{Route, go};

const ICONS: [&str; 24] = [
    "playlist",
    "music-notes",
    "headphones",
    "microphone",
    "broadcast",
    "star",
    "heart",
    "bookmark",
    "fire",
    "lightning",
    "coffee",
    "car",
    "train",
    "bicycle",
    "barbell",
    "house",
    "moon",
    "sun",
    "book-open",
    "brain",
    "globe",
    "game-controller",
    "film-slate",
    "leaf",
];

const SORTS: [(&str, &str); 6] = [
    ("date_desc", "playlist_edit.newest"),
    ("date_asc", "playlist_edit.oldest"),
    ("duration_asc", "playlist_edit.shortest"),
    ("duration_desc", "playlist_edit.longest"),
    ("listen_progress", "playlist_edit.by_progress"),
    ("completion", "playlist_edit.by_completion"),
];

/// How podcasts are arranged: grouping, and the server's `podcast_order`.
const ARRANGE: [(bool, Option<&str>, &str); 4] = [
    (false, None, "playlist_edit.mixed"),
    (true, None, "playlist_edit.grouped"),
    (false, Some("alternate"), "playlist_edit.turns"),
    (false, Some("priority"), "playlist_edit.priority"),
];

/// Hours, as the server counts them.
const SINCE: [i64; 6] = [24, 24 * 3, 24 * 7, 24 * 14, 24 * 30, 24 * 90];

/// `None` makes a new playlist.
pub fn open(playlist: Option<Playlist>, window: &mut Window, cx: &mut App) {
    let Some(playlist) = playlist else {
        return show(None, PlaylistRules::default(), window, cx);
    };
    let http = http(cx);
    let id = playlist.playlist_id;
    ask(
        window,
        cx,
        async move { http.playlist_rules(id).await },
        move |rules, window, cx| show(Some(id), rules, window, cx),
    );
}

fn show(id: Option<i64>, rules: PlaylistRules, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Editor::new(id, rules, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(t(
                cx,
                if id.is_some() {
                    "playlist_edit.edit"
                } else {
                    "playlist_edit.new"
                },
            ))
            .w(px(620.))
            .child(view.clone())
    });
}

struct Editor {
    id: Option<i64>,
    rules: PlaylistRules,
    name: Entity<InputState>,
    description: Entity<InputState>,
    min_length: Entity<InputState>,
    max_length: Entity<InputState>,
    min_progress: Entity<InputState>,
    max_progress: Entity<InputState>,
    max_episodes: Entity<InputState>,
    podcasts: Vec<Podcast>,
    /// The names of the user's other playlists; the server wants them unique.
    taken: Vec<String>,
    filter: Entity<InputState>,
    problem: Option<&'static str>,
    busy: bool,
    _load: Task<()>,
    _filter: Subscription,
}

impl Editor {
    fn new(
        id: Option<i64>,
        rules: PlaylistRules,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input = |value: String, placeholder: SharedString| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            })
        };
        let number = |n: Option<i64>| n.map(|n| n.to_string()).unwrap_or_default();
        let percent = |n: Option<f64>| n.map(|n| format!("{n:.0}")).unwrap_or_default();
        let name = input(rules.name.clone(), SharedString::default());
        let description = input(
            rules.description.clone().unwrap_or_default(),
            SharedString::default(),
        );
        let min_length = input(number(rules.min_duration), "0".into());
        let max_length = input(number(rules.max_duration), "∞".into());
        let min_progress = input(percent(rules.play_progress_min), "0".into());
        let max_progress = input(percent(rules.play_progress_max), "100".into());
        let max_episodes = input(number(rules.max_episodes), "∞".into());
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "podcasts.filter")));
        let _filter = cx.subscribe(&filter, |_, _, _: &InputEvent, cx| cx.notify());
        name.update(cx, |name, cx| name.focus(window, cx));
        let api = cx.global::<Session>().api();
        let _load = load(
            cx,
            async move {
                let playlists = api.get_playlists().await.unwrap_or_default();
                Ok::<_, ApiError>((api.get_podcasts().await?, playlists))
            },
            move |view: &mut Self, result, _| {
                let (podcasts, playlists) = result.unwrap_or_default();
                view.podcasts = podcasts;
                view.taken = playlists
                    .into_iter()
                    .filter(|p| Some(p.playlist_id) != id)
                    .map(|p| p.name)
                    .collect();
                view.podcasts.sort_by_key(|p| p.podcastname.to_lowercase());
            },
        );
        Self {
            id,
            rules,
            name,
            description,
            min_length,
            max_length,
            min_progress,
            max_progress,
            max_episodes,
            podcasts: Vec::new(),
            taken: Vec::new(),
            filter,
            problem: None,
            busy: false,
            _load,
            _filter,
        }
    }

    /// The rules as typed, or what's wrong with them.
    fn read(&self, cx: &App) -> Result<PlaylistRules, &'static str> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let mut rules = self.rules.clone();
        rules.name = text(&self.name);
        if rules.name.is_empty() {
            return Err("playlist_edit.need_name");
        }
        if self.taken.contains(&rules.name) {
            return Err("playlist_edit.name_taken");
        }
        if !(rules.include_unplayed || rules.include_partially_played || rules.include_played) {
            return Err("playlist_edit.need_state");
        }
        rules.description = Some(text(&self.description)).filter(|d| !d.is_empty());
        rules.min_duration = whole(&text(&self.min_length))?;
        rules.max_duration = whole(&text(&self.max_length))?;
        rules.max_episodes = whole(&text(&self.max_episodes))?.filter(|n| *n > 0);
        let percent = |input| -> Result<Option<f64>, &'static str> {
            match whole(&text(input))? {
                Some(n) if n > 100 => Err("playlist_edit.bad_number"),
                n => Ok(n.map(|n| n as f64)),
            }
        };
        rules.play_progress_min = percent(&self.min_progress)?;
        rules.play_progress_max = percent(&self.max_progress)?;
        let backwards =
            |min: Option<f64>, max: Option<f64>| matches!((min, max), (Some(a), Some(b)) if a > b);
        let length = |n: Option<i64>| n.map(|n| n as f64);
        if backwards(length(rules.min_duration), length(rules.max_duration))
            || backwards(rules.play_progress_min, rules.play_progress_max)
        {
            return Err("playlist_edit.backwards");
        }
        Ok(rules)
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rules = match self.read(cx) {
            Ok(rules) => rules,
            Err(problem) => {
                self.problem = Some(problem);
                cx.notify();
                return;
            }
        };
        self.problem = None;
        self.busy = true;
        cx.notify();
        let api = cx.global::<Session>().api();
        let id = self.id;
        send(
            window,
            cx,
            async move {
                let id = match id {
                    Some(id) => {
                        api.http().update_playlist(id, &rules).await?;
                        id
                    }
                    None => api.http().create_playlist(&rules).await?,
                };
                let playlists = api.get_playlists().await?;
                Ok::<_, ApiError>(playlists.into_iter().find(|p| p.playlist_id == id))
            },
            |view: &mut Self, result, window, cx| {
                view.busy = false;
                match result {
                    Ok(playlist) => {
                        window.close_dialog(cx);
                        notify_done("playlist_edit.saved", window, cx);
                        let route = match playlist {
                            Some(playlist) => Route::Playlist(Box::new(playlist)),
                            None => Route::Playlists,
                        };
                        go(route, window, cx);
                    }
                    Err(e) => notify_error(e, window, cx),
                }
            },
        );
    }

    fn icons(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let accent = crate::theme::accent(cx);
        let theme = cx.theme().clone();
        let current = self.rules.icon_name.trim_start_matches("ph-").to_string();
        let mut names: Vec<String> = ICONS
            .iter()
            .filter(|n| crate::assets::exists(&format!("icons/ph/{n}.svg")))
            .map(|n| n.to_string())
            .collect();
        if !names.contains(&current) && !current.is_empty() {
            names.insert(0, current.clone());
        }
        h_flex()
            .flex_wrap()
            .gap_1()
            .children(names.into_iter().map(|name| {
                let on = name == current;
                let picked = format!("ph-{name}");
                div()
                    .id(SharedString::from(format!("icon-{name}")))
                    .size(px(34.))
                    .rounded(theme.radius)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .tab_index(0)
                    .role(Role::Button)
                    .aria_label(name.clone())
                    .when(on, |b| b.bg(accent.opacity(0.18)).text_color(accent))
                    .when(!on, |b| {
                        b.text_color(theme.muted_foreground)
                            .hover(|b| b.bg(theme.list_hover))
                    })
                    .child(named_icon(&name, Ph::Playlist))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.rules.icon_name = picked.clone();
                        cx.notify();
                    }))
            }))
    }

    /// Which podcasts it draws from: none ticked means all of them.
    fn podcast_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let query = self.filter.read(cx).value().to_lowercase();
        let chosen = self.rules.podcast_ids.clone().unwrap_or_default();
        let mut shown: Vec<_> = self
            .podcasts
            .iter()
            .filter(|p| p.podcastname.to_lowercase().contains(&query))
            .map(|p| (p.podcastid, p.podcastname.clone()))
            .collect();
        shown.sort_by_key(|(id, _)| !chosen.contains(id));
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.filter).small().cleanable(true)),
                    )
                    .child(div().text_xs().text_color(theme.muted_foreground).child(
                        if chosen.is_empty() {
                            t(cx, "playlist_edit.all_podcasts")
                        } else {
                            tn(cx, "podcasts.count", chosen.len() as i64)
                        },
                    )),
            )
            .child(
                v_flex()
                    .id("playlist-podcasts")
                    .max_h(px(150.))
                    .overflow_y_scroll()
                    .gap_2()
                    .p_3()
                    .rounded(theme.radius)
                    .bg(theme.muted)
                    .children(shown.into_iter().map(|(id, name)| {
                        Checkbox::new(("from-podcast", id as u64))
                            .label(name)
                            .checked(chosen.contains(&id))
                            .on_click(cx.listener(move |view, on: &bool, _, cx| {
                                toggle(&mut view.rules.podcast_ids, id, *on);
                                cx.notify();
                            }))
                    })),
            )
    }

    fn label_list(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let all = cx.global::<Labels>().all.clone();
        if all.is_empty() {
            return None;
        }
        let chosen = self.rules.label_ids.clone().unwrap_or_default();
        let muted = cx.theme().muted;
        Some(
            h_flex()
                .flex_wrap()
                .gap_2()
                .children(all.into_iter().map(|label| {
                    let id = label.label_id;
                    let on = chosen.contains(&id);
                    let color = labels::color(&label);
                    h_flex()
                        .id(("with-label", id as u64))
                        .gap_2()
                        .px_3()
                        .py_1()
                        .rounded_full()
                        .cursor_pointer()
                        .tab_index(0)
                        .role(Role::CheckBox)
                        .aria_label(label.name.clone())
                        .border_1()
                        .border_color(if on { color } else { transparent_black() })
                        .bg(if on { color.opacity(0.2) } else { muted })
                        .text_sm()
                        .child(div().size(px(8.)).rounded_full().bg(color))
                        .child(label.name)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            toggle(&mut view.rules.label_ids, id, !on);
                            cx.notify();
                        }))
                })),
        )
    }
}

/// A typed whole number; nothing typed is no limit.
fn whole(text: &str) -> Result<Option<i64>, &'static str> {
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<i64>() {
        Ok(n) if (0..=1_000_000).contains(&n) => Ok(Some(n)),
        _ => Err("playlist_edit.bad_number"),
    }
}

/// Adds or removes an id; an empty choice is no choice.
fn toggle(ids: &mut Option<Vec<i64>>, id: i64, on: bool) {
    let mut list = ids.take().unwrap_or_default();
    list.retain(|i| *i != id);
    if on {
        list.push(id);
    }
    *ids = Some(list).filter(|l| !l.is_empty());
}

fn field(label: SharedString, control: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(control)
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let set = move |edit: Box<dyn FnOnce(&mut PlaylistRules)>, cx: &mut App| {
            view.update(cx, |view, cx| {
                edit(&mut view.rules);
                cx.notify();
            })
            .ok();
        };
        let state = |id: &'static str,
                     on: bool,
                     change: fn(&mut PlaylistRules, bool),
                     cx: &mut Context<Self>| {
            Checkbox::new(id)
                .label(t(cx, &format!("playlist_edit.{id}")))
                .checked(on)
                .on_click(cx.listener(move |view, on: &bool, _, cx| {
                    change(&mut view.rules, *on);
                    cx.notify();
                }))
        };
        let states = h_flex()
            .gap_5()
            .child(state(
                "unplayed",
                self.rules.include_unplayed,
                |r, on| r.include_unplayed = on,
                cx,
            ))
            .child(state(
                "started",
                self.rules.include_partially_played,
                |r, on| r.include_partially_played = on,
                cx,
            ))
            .child(state(
                "played",
                self.rules.include_played,
                |r, on| r.include_played = on,
                cx,
            ));
        let sorts = SORTS
            .iter()
            .map(|(v, key)| (t(cx, key), *v == self.rules.sort_order))
            .collect();
        let sort = {
            let set = set.clone();
            choice("playlist-sort", sorts, move |i, _, cx| {
                set(Box::new(move |r| r.sort_order = SORTS[i].0.into()), cx)
            })
        };
        let order = self.rules.podcast_order.clone();
        let arrangements = ARRANGE
            .iter()
            .map(|(grouped, by, key)| {
                let on = order.as_deref() == *by
                    && (by.is_some() || *grouped == self.rules.group_by_podcast);
                (t(cx, key), on)
            })
            .collect();
        let arrange = {
            let set = set.clone();
            choice("playlist-arrange", arrangements, move |i, _, cx| {
                set(
                    Box::new(move |r| {
                        r.group_by_podcast = ARRANGE[i].0;
                        r.podcast_order = ARRANGE[i].1.map(str::to_string);
                    }),
                    cx,
                )
            })
        };
        let hours = self.rules.time_filter_hours;
        let mut since: Vec<Option<i64>> = vec![None];
        since.extend(SINCE.map(Some));
        if !since.contains(&hours) {
            since.push(hours);
        }
        let times = since
            .iter()
            .map(|h| {
                let label = match h {
                    None => t(cx, "playlist_edit.any_time"),
                    Some(h) if h % 24 == 0 => tn(cx, "playlist_edit.last_days", h / 24),
                    Some(h) => tn(cx, "playlist_edit.last_hours", *h),
                };
                (label, *h == hours)
            })
            .collect();
        let time = choice("playlist-since", times, move |i, _, cx| {
            let hours = since[i];
            set(Box::new(move |r| r.time_filter_hours = hours), cx)
        });
        let range = |min: &Entity<InputState>, max: &Entity<InputState>, unit: SharedString| {
            h_flex()
                .gap_2()
                .child(div().w(px(64.)).child(Input::new(min).small()))
                .child("–")
                .child(div().w(px(64.)).child(Input::new(max).small()))
                .child(div().text_sm().child(unit))
        };
        let labels = self.label_list(cx);
        let danger = cx.theme().danger;
        let form = v_flex()
            .id("playlist-form")
            .max_h(px(560.))
            .overflow_y_scroll()
            .pr_3()
            .gap_5()
            .child(
                h_flex()
                    .gap_3()
                    .child(field(t(cx, "playlist_edit.name"), Input::new(&self.name), cx).flex_1())
                    .child(
                        field(
                            t(cx, "playlist_edit.description"),
                            Input::new(&self.description),
                            cx,
                        )
                        .flex_1(),
                    ),
            )
            .child(field(t(cx, "playlist_edit.icon"), self.icons(cx), cx))
            .child(field(t(cx, "playlist_edit.include"), states, cx))
            .child(field(t(cx, "nav.podcasts"), self.podcast_list(cx), cx))
            .children(labels.map(|l| field(t(cx, "labels.title"), l, cx)))
            .child(
                h_flex()
                    .items_start()
                    .gap_8()
                    .child(field(
                        t(cx, "playlist_edit.length"),
                        range(
                            &self.min_length,
                            &self.max_length,
                            t(cx, "playlist_edit.minutes"),
                        ),
                        cx,
                    ))
                    .when(self.rules.include_partially_played, |row| {
                        row.child(field(
                            t(cx, "playlist_edit.progress"),
                            range(&self.min_progress, &self.max_progress, "%".into()),
                            cx,
                        ))
                    }),
            )
            .child(
                h_flex()
                    .items_start()
                    .gap_6()
                    .child(field(t(cx, "playlist_edit.sort"), h_flex().child(sort), cx))
                    .child(field(
                        t(cx, "playlist_edit.arrange"),
                        h_flex().child(arrange),
                        cx,
                    ))
                    .child(field(
                        t(cx, "playlist_edit.since"),
                        h_flex().child(time),
                        cx,
                    ))
                    .child(field(
                        t(cx, "playlist_edit.at_most"),
                        div()
                            .w(px(80.))
                            .child(Input::new(&self.max_episodes).small()),
                        cx,
                    )),
            );
        v_flex()
            .gap_4()
            .child(form)
            .when_some(self.problem, |col, key| {
                col.child(div().text_sm().text_color(danger).child(t(cx, key)))
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("playlist-cancel")
                            .label(t(cx, "common.cancel"))
                            .outline()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("playlist-save")
                            .label(t(cx, "account.save"))
                            .primary()
                            .loading(self.busy)
                            .on_click(cx.listener(|view, _, window, cx| view.save(window, cx))),
                    ),
            )
    }
}

pub fn confirm_delete(playlist: Playlist, window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let id = playlist.playlist_id;
        alert
            .confirm()
            .title(t(cx, "playlist_edit.delete_title"))
            .description(crate::i18n::tf(
                cx,
                "playlist_edit.delete_body",
                &[("name", &playlist.name)],
            ))
            .button_props(
                DialogButtonProps::default()
                    .ok_text(t(cx, "playlist_edit.delete"))
                    .ok_variant(ButtonVariant::Danger)
                    .cancel_text(t(cx, "common.cancel")),
            )
            .on_ok(move |_, window, cx| {
                let http = http(cx);
                ask(
                    window,
                    cx,
                    async move { http.delete_playlist(id).await },
                    |(), window, cx| go(Route::Playlists, window, cx),
                );
                true
            })
    });
}

#[cfg(test)]
mod tests {
    use super::{toggle, whole};

    #[test]
    fn reads_limits() {
        assert_eq!(whole(""), Ok(None));
        assert_eq!(whole("45"), Ok(Some(45)));
        assert!(whole("-1").is_err() && whole("4.5").is_err() && whole("x").is_err());
    }

    #[test]
    fn an_empty_choice_is_no_filter() {
        let mut ids = None;
        toggle(&mut ids, 3, true);
        toggle(&mut ids, 4, true);
        toggle(&mut ids, 3, false);
        assert_eq!(ids, Some(vec![4]));
        toggle(&mut ids, 4, false);
        assert_eq!(ids, None);
    }
}
