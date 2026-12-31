//! Making a podcast from a folder of audio the server can read.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use pinepods_core::api::admin::MediaFolder;

use crate::i18n::{t, tn};
use crate::icons::Ph;
use crate::ui::Loadable;
use crate::ui::form::{self, Field};
use crate::ui::request::{ask, http, load, notify_done};

/// Looking through the server's folders for one to use.
struct Folders {
    path: String,
    folders: Loadable<Vec<MediaFolder>>,
    _load: Task<()>,
}

pub fn open(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let mut view = Folders {
            path: String::new(),
            folders: Loadable::Loading,
            _load: Task::ready(()),
        };
        view.enter(String::new(), cx);
        view
    });
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(t(cx, "local_podcast.title"))
            .w(px(520.))
            .child(view.clone())
    });
}

impl Folders {
    fn enter(&mut self, path: String, cx: &mut Context<Self>) {
        self.path = path.clone();
        self.folders = Loadable::Loading;
        cx.notify();
        let http = http(cx);
        self._load = load(
            cx,
            async move { http.media_folders(&path).await },
            |view: &mut Self, result, _| {
                view.folders = match result {
                    Ok(folders) => Loadable::Ready(folders),
                    Err(e) => Loadable::Failed(e),
                };
            },
        );
    }
}

/// Asks what to call the podcast in `folder`, then adds it.
fn describe(folder: MediaFolder, window: &mut Window, cx: &mut App) {
    window.close_dialog(cx);
    let fields = vec![
        Field::new(t(cx, "podcast.name"), &folder.name),
        Field::new(t(cx, "podcast.author"), ""),
        Field::new(t(cx, "podcast.description"), "").text(),
    ];
    form::open(
        t(cx, "local_podcast.title"),
        Some(folder.path.clone().into()),
        fields,
        None,
        window,
        cx,
        move |values, window, cx| {
            let http = http(cx);
            let folder = folder.clone();
            ask(
                window,
                cx,
                async move {
                    let name = if values[0].is_empty() {
                        &folder.name
                    } else {
                        &values[0]
                    };
                    http.add_local_podcast(&folder.path, name, &values[1], &values[2])
                        .await
                },
                |(), window, cx| {
                    notify_done("local_podcast.added", window, cx);
                    crate::ui::shell::go(crate::ui::shell::Route::Podcasts, window, cx);
                },
            );
        },
    );
}

impl Render for Folders {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let note = |text: SharedString| {
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let body = match &self.folders {
            Loadable::Loading => h_flex()
                .h(px(80.))
                .justify_center()
                .child(Spinner::new())
                .into_any_element(),
            Loadable::Failed(e) => div()
                .text_sm()
                .text_color(theme.danger)
                .child(e.clone())
                .into_any_element(),
            Loadable::Ready(folders) if folders.is_empty() => {
                note(t(cx, "local_podcast.empty")).into_any_element()
            }
            Loadable::Ready(folders) => v_flex()
                .id("folders")
                .max_h(px(360.))
                .overflow_y_scroll()
                .children(folders.iter().enumerate().map(|(i, folder)| {
                    let (inside, chosen) = (folder.path.clone(), folder.clone());
                    h_flex()
                        .gap_2()
                        .py_1()
                        .child(
                            Button::new(("folder", i))
                                .icon(Ph::FolderOpen)
                                .label(folder.name.clone())
                                .ghost()
                                .small()
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.enter(inside.clone(), cx)
                                })),
                        )
                        .child(div().flex_1())
                        .child(note(tn(cx, "local_podcast.files", folder.audio_count)))
                        .child(
                            Button::new(("use-folder", i))
                                .label(t(cx, "local_podcast.use"))
                                .small()
                                .outline()
                                .on_click(move |_, window, cx| {
                                    describe(chosen.clone(), window, cx)
                                }),
                        )
                }))
                .into_any_element(),
        };
        let parent = self
            .path
            .rsplit_once('/')
            .map(|(parent, _)| parent.to_string())
            .unwrap_or_default();
        v_flex()
            .gap_3()
            .child(note(t(cx, "local_podcast.body")))
            .children((!self.path.is_empty()).then(|| {
                Button::new("folder-up")
                    .icon(Ph::ArrowLeft)
                    .label(self.path.clone())
                    .ghost()
                    .small()
                    .on_click(cx.listener(move |view, _, _, cx| view.enter(parent.clone(), cx)))
            }))
            .child(body)
    }
}
