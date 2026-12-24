//! Every listening note, grouped by episode, with search and export.

use std::time::Duration;

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::library::{Note, NoteItem, Notes, NotesQuery};

use crate::i18n::t;
use crate::icons::Ph;
use crate::ui::notes::{NotesChanged, export_button, note_row};
use crate::ui::request::{http, load};
use crate::ui::shell::{self, Route};
use crate::ui::{Loadable, cover, empty, failed, page_header, skeleton};

const PAGE: usize = 100;
/// Typing pauses this long before the search goes out.
const DEBOUNCE: Duration = Duration::from_millis(300);

pub struct NotesPage {
    notes: Loadable<Notes>,
    search: Entity<InputState>,
    _load: Task<()>,
    _wait: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl NotesPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "notes.search")));
        let _subscriptions = vec![
            cx.subscribe(&search, |page, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    page._wait = cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(DEBOUNCE).await;
                        this.update(cx, |page, cx| page.load(0, cx)).ok();
                    });
                }
            }),
            cx.observe_global::<NotesChanged>(|page, cx| page.load(0, cx)),
        ];
        let mut page = Self {
            notes: Loadable::Loading,
            search,
            _load: Task::ready(()),
            _wait: Task::ready(()),
            _subscriptions,
        };
        page.load(0, cx);
        page
    }

    fn load(&mut self, offset: usize, cx: &mut Context<Self>) {
        let http = http(cx);
        let query = NotesQuery {
            search: Some(self.search.read(cx).value().to_string()),
            offset,
            limit: PAGE,
            ..Default::default()
        };
        self._load = load(
            cx,
            async move { http.notes(&query).await },
            move |page: &mut Self, result, _| match (result, &mut page.notes) {
                (Ok(mut more), Loadable::Ready(shown)) if offset > 0 => {
                    shown.notes.append(&mut more.notes);
                    shown.total = more.total;
                }
                (Ok(notes), _) => page.notes = Loadable::Ready(notes),
                (Err(e), _) => page.notes = Loadable::Failed(e),
            },
        );
    }
}

/// Notes of one episode, or about one podcast, in the order they came.
fn groups(notes: &[Note]) -> Vec<Vec<&Note>> {
    let mut groups: Vec<Vec<&Note>> = Vec::new();
    let same = |a: &Note, b: &Note| {
        a.item == b.item
            && a.episode_id == b.episode_id
            && a.episode_title == b.episode_title
            && a.podcast_name == b.podcast_name
    };
    for note in notes {
        match groups.iter_mut().find(|g| same(g[0], note)) {
            Some(group) => group.push(note),
            None => groups.push(vec![note]),
        }
    }
    groups
}

fn group_view(index: usize, notes: &[&Note], cx: &App) -> AnyElement {
    let first = notes[0].clone();
    let theme = cx.theme().clone();
    let about_podcast = first.item == NoteItem::Podcast;
    let title = first
        .episode_title
        .clone()
        .filter(|_| !about_podcast)
        .unwrap_or_else(|| first.podcast_name.clone());
    let art = first.artwork.clone().unwrap_or_default();
    v_flex()
        .w_full()
        .p_3()
        .rounded(theme.radius_lg)
        .border_1()
        .border_color(theme.border)
        .child(
            h_flex()
                .id(("note-group", index))
                .gap_3()
                .p_2()
                .rounded(theme.radius)
                .when(first.available, |row| {
                    let first = first.clone();
                    row.cursor_pointer()
                        .tab_index(0)
                        .role(Role::Link)
                        .aria_label(title.clone())
                        .hover(|r| r.bg(theme.list_hover))
                        .on_click(move |_, window, cx| open(&first, window, cx))
                })
                .child(cover(("note-art", index), &art, px(44.), cx))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(title),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(if about_podcast {
                                    t(cx, "notes.about_podcast")
                                } else {
                                    first.podcast_name.clone().into()
                                }),
                        ),
                )
                .when(!first.available, |row| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t(cx, "notes.gone")),
                    )
                }),
        )
        .children(notes.iter().map(|n| note_row(n, cx)))
        .into_any_element()
}

fn open(note: &Note, window: &mut Window, cx: &mut App) {
    if note.item == NoteItem::Podcast {
        if let Some(id) = note.podcast_id {
            shell::go_to_podcast(id, window, cx);
        }
        return;
    }
    let Some(key) = note.episode() else { return };
    let api = cx.global::<crate::session::Session>().api();
    shell::go_when_ready(
        crate::runtime::spawn(async move { api.get_episode_metadata(key).await }),
        |episode| Some(Route::Episode(Box::new(episode.ok()?))),
        window,
        cx,
    );
}

impl Render for NotesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let searching = !self.search.read(cx).value().trim().is_empty();
        let has_notes = matches!(&self.notes, Loadable::Ready(n) if n.total > 0);
        let header = page_header(t(cx, "nav.notes"), cx)
            .child(div().flex_1())
            .when(has_notes || searching, |row| {
                row.child(
                    div().w(px(260.)).child(
                        Input::new(&self.search)
                            .small()
                            .prefix(Icon::new(Ph::MagnifyingGlass).small())
                            .cleanable(true),
                    ),
                )
                .child(export_button(cx))
            });
        let body = match &self.notes {
            Loadable::Loading => skeleton::episode_rows(6, cx),
            Loadable::Failed(e) => failed(e, cx),
            Loadable::Ready(notes) if notes.notes.is_empty() && searching => empty(
                Ph::MagnifyingGlass,
                t(cx, "notes.no_matches_title"),
                t(cx, "notes.no_matches_body"),
                cx,
            ),
            Loadable::Ready(notes) if notes.notes.is_empty() => empty(
                Ph::NotePencil,
                t(cx, "empty.notes_title"),
                t(cx, "empty.notes_body"),
                cx,
            ),
            Loadable::Ready(notes) => {
                let shown = notes.notes.len();
                let more = (shown as i64) < notes.total;
                v_flex()
                    .id("notes")
                    .size_full()
                    .overflow_y_scroll()
                    .gap_3()
                    .pb_8()
                    .children(
                        groups(&notes.notes)
                            .iter()
                            .enumerate()
                            .map(|(i, group)| group_view(i, group, cx)),
                    )
                    .when(more, |col| {
                        col.child(
                            h_flex().justify_center().child(
                                Button::new("more-notes")
                                    .label(t(cx, "common.show_more"))
                                    .outline()
                                    .small()
                                    .on_click(
                                        cx.listener(move |page, _, _, cx| page.load(shown, cx)),
                                    ),
                            ),
                        )
                    })
                    .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .px_8()
            .pt_6()
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::groups;
    use pinepods_core::api::library::Note;

    #[test]
    fn notes_gather_by_episode() {
        let note = |note_id, episode_id| Note {
            note_id,
            episode_id: Some(episode_id),
            ..Default::default()
        };
        let notes = [note(1, 7), note(2, 8), note(3, 7)];
        let groups = groups(&notes);
        assert_eq!(groups.len(), 2);
        assert_eq!(
            groups[0].iter().map(|n| n.note_id).collect::<Vec<_>>(),
            [1, 3]
        );
    }
}
