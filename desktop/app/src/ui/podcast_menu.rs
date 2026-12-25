//! What can be done with a podcast, from the buttons and menu on its page.

use std::collections::BTreeMap;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{ApiError, Podcast, PodcastEdit};

use crate::i18n::{t, tf, tn};
use crate::icons::{Fill, Ph};
use crate::session::Session;
use crate::ui::request::{ask, http, load, notify_done, send};
use crate::ui::shell::{Route, go, reload_page};
use crate::ui::{Labelled as _, Loadable, notes, podcast_settings};

/// The buttons under a podcast's name.
pub fn actions(podcast: &Podcast, cx: &App) -> impl IntoElement {
    let target = |f: fn(Podcast, &mut Window, &mut App)| {
        let podcast = podcast.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| f(podcast.clone(), window, cx)
    };
    let star = if podcast.is_favorite {
        Button::new("favorite")
            .icon(Fill(Ph::Star))
            .labelled(t(cx, "podcast.unfavorite"))
    } else {
        Button::new("favorite")
            .icon(Ph::Star)
            .labelled(t(cx, "podcast.favorite"))
    };
    let menu_podcast = podcast.clone();
    h_flex()
        .gap_2()
        .pt_3()
        .child(
            Button::new("podcast-settings")
                .icon(Ph::SlidersHorizontal)
                .label(t(cx, "podcast_settings.open"))
                .outline()
                .small()
                .on_click(target(podcast_settings::open)),
        )
        .child(
            Button::new("check-episodes")
                .icon(Ph::ArrowsClockwise)
                .outline()
                .small()
                .labelled(t(cx, "podcast.check"))
                .on_click(target(check)),
        )
        .child(star.outline().small().on_click(target(toggle_favorite)))
        .child(
            Button::new("podcast-more")
                .icon(Ph::DotsThree)
                .outline()
                .small()
                .labelled(t(cx, "actions.more"))
                .dropdown_menu(move |menu, _, cx| {
                    let podcast = &menu_podcast;
                    let item = |icon: Ph, key: &str, run: fn(Podcast, &mut Window, &mut App)| {
                        let podcast = podcast.clone();
                        PopupMenuItem::new(t(cx, key))
                            .icon(icon)
                            .on_click(move |_, window, cx| run(podcast.clone(), window, cx))
                    };
                    let website = podcast.websiteurl.starts_with("http");
                    menu.when(website, |menu| {
                        menu.item(item(Ph::Globe, "podcast.website", |p, _, cx| {
                            cx.open_url(&p.websiteurl)
                        }))
                    })
                    .item(item(Ph::NotePencil, "notes.mine", show_notes))
                    .item(item(Ph::Rss, "podcast.copy_feed", copy_feed))
                    .item(item(
                        Ph::ShareNetwork,
                        "podcast.copy_own_feed",
                        copy_own_feed,
                    ))
                    .separator()
                    .item(item(Ph::PencilSimple, "podcast.edit", edit))
                    .item(item(Ph::Tag, "podcast.categories", categories))
                    .item(item(Ph::Playlist, "podcast.merge", merge))
                    .when(!podcast.is_youtube, |menu| {
                        menu.item(item(
                            Ph::DownloadSimple,
                            "podcast.download_all",
                            confirm_download_all,
                        ))
                    })
                    .separator()
                    .item(item(
                        Ph::XCircle,
                        "podcast.unsubscribe",
                        confirm_unsubscribe,
                    ))
                }),
        )
}

/// Opens the podcast's page again with what changed about it.
fn reopen(podcast: Podcast, window: &mut Window, cx: &mut App) {
    go(Route::Podcast(Box::new(podcast)), window, cx);
}

fn check(podcast: Podcast, window: &mut Window, cx: &mut App) {
    let http = http(cx);
    let id = podcast.podcastid;
    window.push_notification(Notification::info(t(cx, "podcast.checking")), cx);
    ask(
        window,
        cx,
        async move { http.check_for_episodes(id).await },
        |found, window, cx| {
            if let (true, Some(problem)) = (found.new_episodes.is_empty(), found.detail) {
                window.push_notification(
                    Notification::warning(problem).title(t(cx, "podcast.check_failed")),
                    cx,
                );
                return;
            }
            let text = match found.new_episodes.len() {
                0 => t(cx, "podcast.check_nothing"),
                n => tn(cx, "podcast.check_found", n as i64),
            };
            window.push_notification(Notification::success(text), cx);
            reload_page(cx);
        },
    );
}

fn toggle_favorite(mut podcast: Podcast, window: &mut Window, cx: &mut App) {
    podcast.is_favorite = !podcast.is_favorite;
    let http = http(cx);
    let (id, on) = (podcast.podcastid, podcast.is_favorite);
    ask(
        window,
        cx,
        async move { http.set_favorite(id, on).await },
        move |(), window, cx| reopen(podcast, window, cx),
    );
}

fn show_notes(podcast: Podcast, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| notes::NotesSection::podcast(podcast.podcastid, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(SharedString::from(podcast.podcastname.clone()))
            .w(px(640.))
            .child(
                div()
                    .id("podcast-notes")
                    .max_h(px(520.))
                    .overflow_y_scroll()
                    .child(view.clone()),
            )
    });
}

fn copy_feed(podcast: Podcast, window: &mut Window, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(podcast.feedurl));
    notify_done("common.copied", window, cx);
}

/// A feed of the podcast from PinePods itself, for other apps.
fn copy_own_feed(podcast: Podcast, window: &mut Window, cx: &mut App) {
    let http = http(cx);
    let id = podcast.podcastid;
    ask(
        window,
        cx,
        async move { http.feed_key(Some(id)).await },
        move |key, window, cx| {
            let address = crate::ui::pages::settings::sharing::feed_address(&key, "", Some(id), cx);
            cx.write_to_clipboard(ClipboardItem::new_string(address));
            notify_done("common.copied", window, cx);
        },
    );
}

pub fn confirm(
    title: SharedString,
    body: SharedString,
    ok: SharedString,
    danger: bool,
    window: &mut Window,
    cx: &mut App,
    run: impl Fn(&mut Window, &mut App) + 'static,
) {
    let run = std::rc::Rc::new(run);
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let run = run.clone();
        alert
            .confirm()
            .title(title.clone())
            .description(body.clone())
            .button_props(
                DialogButtonProps::default()
                    .ok_text(ok.clone())
                    .ok_variant(if danger {
                        ButtonVariant::Danger
                    } else {
                        ButtonVariant::Primary
                    })
                    .cancel_text(t(cx, "common.cancel")),
            )
            .on_ok(move |_, window, cx| {
                run(window, cx);
                true
            })
    });
}

fn confirm_download_all(podcast: Podcast, window: &mut Window, cx: &mut App) {
    let id = podcast.podcastid;
    confirm(
        t(cx, "podcast.download_all_title"),
        tn(
            cx,
            "podcast.download_all_body",
            i64::from(podcast.episodecount),
        ),
        t(cx, "podcast.download_all"),
        false,
        window,
        cx,
        move |window, cx| {
            let http = http(cx);
            ask(
                window,
                cx,
                async move { http.download_all(id).await },
                |(), window, cx| notify_done("podcast.download_all_started", window, cx),
            );
        },
    );
}

fn confirm_unsubscribe(podcast: Podcast, window: &mut Window, cx: &mut App) {
    confirm(
        t(cx, "podcast.unsubscribe_title"),
        tf(
            cx,
            "podcast.unsubscribe_body",
            &[("name", &podcast.podcastname)],
        ),
        t(cx, "podcast.unsubscribe"),
        true,
        window,
        cx,
        move |window, cx| {
            let api = cx.global::<Session>().api();
            let podcast = podcast.clone();
            let name = podcast.podcastname.clone();
            ask(
                window,
                cx,
                async move { api.remove_podcast(&podcast).await },
                move |_, window, cx| {
                    window.push_notification(
                        Notification::success(tf(cx, "podcast.unsubscribed", &[("name", &name)])),
                        cx,
                    );
                    go(Route::Podcasts, window, cx);
                },
            );
        },
    );
}

// Editing the details

pub fn edit(podcast: Podcast, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Edit::new(podcast, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(t(cx, "podcast.edit"))
            .w(px(560.))
            .child(view.clone())
    });
}

struct Edit {
    podcast: Podcast,
    name: Entity<InputState>,
    author: Entity<InputState>,
    artwork: Entity<InputState>,
    website: Entity<InputState>,
    feed: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    description: Entity<TextareaState>,
}

impl Edit {
    fn new(podcast: Podcast, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input =
            |value: &str| cx.new(|cx| InputState::new(window, cx).default_value(value.to_string()));
        let name = input(&podcast.podcastname);
        let author = input(&podcast.author);
        let artwork = input(&podcast.artworkurl);
        let website = input(&podcast.websiteurl);
        let feed = input(&podcast.feedurl);
        let username = input("");
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 6)
                .default_value(podcast.description.clone())
        });
        Self {
            podcast,
            name,
            author,
            artwork,
            website,
            feed,
            username,
            password,
            description,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Only what changed: the server leaves edited details alone on a refresh.
        let changed = |input: &Entity<InputState>, before: &str, cx: &App| {
            let value = input.read(cx).value().trim().to_string();
            (value != before.trim()).then_some(value)
        };
        let old = &self.podcast;
        let description = self.description.read(cx).value().trim().to_string();
        let edit = PodcastEdit {
            podcast_name: changed(&self.name, &old.podcastname, cx).filter(|n| !n.is_empty()),
            author: changed(&self.author, &old.author, cx),
            artwork_url: changed(&self.artwork, &old.artworkurl, cx),
            website_url: changed(&self.website, &old.websiteurl, cx),
            feed_url: changed(&self.feed, &old.feedurl, cx).filter(|f| !f.is_empty()),
            username: changed(&self.username, "", cx),
            password: changed(&self.password, "", cx),
            description: (description != old.description.trim()).then_some(description),
        };
        window.close_dialog(cx);
        if edit == PodcastEdit::default() {
            return;
        }
        let mut podcast = self.podcast.clone();
        let http = http(cx);
        let (id, sent) = (podcast.podcastid, edit.clone());
        ask(
            window,
            cx,
            async move { http.edit_podcast(id, &sent).await },
            move |(), window, cx| {
                let set = |field: &mut String, value: Option<String>| {
                    if let Some(value) = value {
                        *field = value;
                    }
                };
                set(&mut podcast.podcastname, edit.podcast_name);
                set(&mut podcast.author, edit.author);
                set(&mut podcast.artworkurl, edit.artwork_url);
                set(&mut podcast.websiteurl, edit.website_url);
                set(&mut podcast.feedurl, edit.feed_url);
                set(&mut podcast.description, edit.description);
                notify_done("podcast.saved", window, cx);
                reopen(podcast, window, cx);
            },
        );
    }

    fn reread(&mut self, reset: bool, window: &mut Window, cx: &mut Context<Self>) {
        let api = cx.global::<Session>().api();
        let id = self.podcast.podcastid;
        window.close_dialog(cx);
        ask(
            window,
            cx,
            async move {
                api.http().reread_feed(id, reset).await?;
                let podcasts = api.get_podcasts().await?;
                Ok::<_, ApiError>(podcasts.into_iter().find(|p| p.podcastid == id))
            },
            |podcast, window, cx| {
                notify_done("podcast.reread_done", window, cx);
                if let Some(podcast) = podcast {
                    reopen(podcast, window, cx);
                }
            },
        );
    }
}

fn labelled_input(label: SharedString, input: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .flex_1()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(input)
}

impl Render for Edit {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = |key: &str, input: &Entity<InputState>, cx: &App| {
            labelled_input(t(cx, key), Input::new(input), cx)
        };
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .child(field("podcast.name", &self.name, cx))
                    .child(field("podcast.author", &self.author, cx)),
            )
            .child(labelled_input(
                t(cx, "podcast.description"),
                Textarea::new(&self.description),
                cx,
            ))
            .child(field("podcast.artwork", &self.artwork, cx))
            .child(field("podcast.website", &self.website, cx))
            .child(field("podcast.feed", &self.feed, cx))
            .child(
                h_flex()
                    .gap_3()
                    .child(field("podcast.feed_username", &self.username, cx))
                    .child(labelled_input(
                        t(cx, "podcast.feed_password"),
                        Input::new(&self.password).mask_toggle(),
                        cx,
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(cx, "podcast.edit_hint")),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("reread")
                            .label(t(cx, "podcast.reread"))
                            .ghost()
                            .small()
                            .on_click(
                                cx.listener(|view, _, window, cx| view.reread(false, window, cx)),
                            ),
                    )
                    .child(
                        Button::new("reset-details")
                            .label(t(cx, "podcast.reset"))
                            .ghost()
                            .small()
                            .on_click(
                                cx.listener(|view, _, window, cx| view.reread(true, window, cx)),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("save-podcast")
                            .label(t(cx, "account.save"))
                            .primary()
                            .on_click(cx.listener(|view, _, window, cx| view.save(window, cx))),
                    ),
            )
    }
}

// Categories

/// A podcast's categories, however the server wrote them.
pub fn categories_of(podcast: &Podcast) -> Vec<String> {
    let tidy = |names: Vec<String>| {
        names
            .into_iter()
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .collect()
    };
    match &podcast.categories {
        serde_json::Value::Object(map) => {
            let sorted: BTreeMap<&String, &serde_json::Value> = map.iter().collect();
            tidy(
                sorted
                    .values()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect(),
            )
        }
        serde_json::Value::String(names) => tidy(names.split(',').map(str::to_string).collect()),
        _ => Vec::new(),
    }
}

fn categories(podcast: Podcast, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Categories::new(podcast, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(t(cx, "podcast.categories"))
            .w(px(440.))
            .child(view.clone())
    });
}

struct Categories {
    podcast: Podcast,
    names: Vec<String>,
    input: Entity<InputState>,
    _enter: Subscription,
}

impl Categories {
    fn new(podcast: Podcast, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "podcast.category_new")));
        let _enter = cx.subscribe_in(&input, window, |view, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                view.add(window, cx);
            }
        });
        Self {
            names: categories_of(&podcast),
            podcast,
            input,
            _enter,
        }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.input.read(cx).value().trim().to_string();
        if name.is_empty() || self.names.contains(&name) {
            return;
        }
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.set(name, true, window, cx);
    }

    fn set(&mut self, name: String, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let http = http(cx);
        let (id, sent) = (self.podcast.podcastid, name.clone());
        send(
            window,
            cx,
            async move { http.set_category(id, &sent, on).await },
            move |view: &mut Self, result, window, cx| match result {
                Ok(()) if on => view.names.push(name),
                Ok(()) => view.names.retain(|n| *n != name),
                Err(e) => crate::ui::request::notify_error(e, window, cx),
            },
        );
    }
}

impl Render for Categories {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        v_flex()
            .gap_4()
            .child(if self.names.is_empty() {
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(t(cx, "podcast.no_categories"))
                    .into_any_element()
            } else {
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(self.names.iter().enumerate().map(|(i, name)| {
                        let gone = name.clone();
                        h_flex()
                            .gap_1()
                            .pl_3()
                            .pr_1()
                            .py_0p5()
                            .rounded_full()
                            .bg(theme.muted)
                            .text_sm()
                            .child(name.clone())
                            .child(
                                Button::new(("remove-category", i))
                                    .icon(Ph::X)
                                    .ghost()
                                    .xsmall()
                                    .labelled(t(cx, "podcast.category_remove"))
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        view.set(gone.clone(), false, window, cx)
                                    })),
                            )
                    }))
                    .into_any_element()
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.input)))
                    .child(
                        Button::new("add-category")
                            .label(t(cx, "podcast.category_add"))
                            .primary()
                            .on_click(cx.listener(|view, _, window, cx| view.add(window, cx))),
                    ),
            )
    }
}

// Merging

fn merge(podcast: Podcast, window: &mut Window, cx: &mut App) {
    let title = tf(cx, "podcast.merge_title", &[("name", &podcast.podcastname)]);
    let view = cx.new(|cx| Merge::new(podcast, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(520.)).child(view.clone())
    });
}

struct Merge {
    podcast: Podcast,
    /// Every other podcast, and which of them are merged into this one.
    others: Loadable<(Vec<Podcast>, Vec<i64>)>,
    filter: Entity<InputState>,
    busy: bool,
    _load: Task<()>,
    _filter: Subscription,
}

impl Merge {
    fn new(podcast: Podcast, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "podcasts.filter")));
        let _filter = cx.subscribe(&filter, |_, _, _: &InputEvent, cx| cx.notify());
        let api = cx.global::<Session>().api();
        let id = podcast.podcastid;
        let _load = load(
            cx,
            async move {
                let merged = api.http().merged_podcasts(id).await?;
                let mut podcasts = api.get_podcasts().await?;
                podcasts.retain(|p| p.podcastid != id);
                podcasts.sort_by_key(|p| p.podcastname.to_lowercase());
                Ok::<_, ApiError>((podcasts, merged))
            },
            |view: &mut Self, result, _| {
                view.others = match result {
                    Ok(others) => Loadable::Ready(others),
                    Err(e) => Loadable::Failed(e),
                }
            },
        );
        Self {
            podcast,
            others: Loadable::Loading,
            filter,
            busy: false,
            _load,
            _filter,
        }
    }

    fn set(&mut self, other: i64, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        let http = http(cx);
        let id = self.podcast.podcastid;
        send(
            window,
            cx,
            async move {
                if on {
                    http.merge_podcast(id, other).await
                } else {
                    http.unmerge_podcast(id, other).await
                }
            },
            move |view: &mut Self, result, window, cx| {
                view.busy = false;
                if let Err(e) = result {
                    return crate::ui::request::notify_error(e, window, cx);
                }
                if let Loadable::Ready((_, merged)) = &mut view.others {
                    merged.retain(|m| *m != other);
                    if on {
                        merged.push(other);
                    }
                }
                reload_page(cx);
            },
        );
    }
}

impl Render for Merge {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let query = self.filter.read(cx).value().to_lowercase();
        let body = match &self.others {
            Loadable::Loading => div().child(t(cx, "account.loading")).into_any_element(),
            Loadable::Failed(e) => div()
                .text_color(theme.danger)
                .child(e.clone())
                .into_any_element(),
            Loadable::Ready((podcasts, merged)) => {
                let mut shown: Vec<_> = podcasts
                    .iter()
                    .filter(|p| p.podcastname.to_lowercase().contains(&query))
                    .map(|p| (p, merged.contains(&p.podcastid)))
                    .collect();
                shown.sort_by_key(|(_, merged)| !merged);
                v_flex()
                    .id("merge-list")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .gap_1()
                    .children(shown.into_iter().map(|(p, merged)| {
                        let id = p.podcastid;
                        let button = Button::new(("merge", id as u64))
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.set(id, !merged, window, cx)
                            }));
                        h_flex()
                            .gap_3()
                            .py_1()
                            .pr_2()
                            .child(crate::ui::cover(
                                ("merge-art", id as u64),
                                &p.artworkurl,
                                px(36.),
                                cx,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(p.podcastname.clone()),
                            )
                            .child(if merged {
                                button.label(t(cx, "podcast.unmerge")).outline()
                            } else {
                                button.label(t(cx, "podcast.merge_one")).ghost()
                            })
                    }))
                    .into_any_element()
            }
        };
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(t(cx, "podcast.merge_body")),
            )
            .child(Input::new(&self.filter).small().cleanable(true))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::categories_of;
    use pinepods_core::api::Podcast;

    #[test]
    fn reads_categories_however_they_come() {
        let of = |json: &str| {
            let podcast: Podcast =
                serde_json::from_str(&format!(r#"{{"podcastid":1,"categories":{json}}}"#)).unwrap();
            categories_of(&podcast)
        };
        assert_eq!(of(r#"{"0":"News","1":" Arts"}"#), ["News", "Arts"]);
        assert_eq!(of(r#""News, Arts""#), ["News", "Arts"]);
        assert!(of(r#""""#).is_empty() && of("null").is_empty());
    }
}
