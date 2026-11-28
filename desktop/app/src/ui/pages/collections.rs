//! The account's collections as cards: named sets of episodes people put together
//! themselves. The default one is the saved episodes.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::Collection;

use crate::i18n::{t, tn};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::ui::collections::{self, collection_icon};
use crate::ui::shell::{self, Route};
use crate::ui::{Loadable, empty, failed, loading, page_header};

pub struct CollectionsPage {
    collections: Loadable<Vec<Collection>>,
    _task: Option<Task<()>>,
}

impl CollectionsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            collections: Loadable::Loading,
            _task: None,
        };
        page.load(cx);
        page
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let api = cx.global::<Session>().api();
        let request = runtime::spawn(async move { api.get_collections().await });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |page, cx| {
                page.collections = match result {
                    Ok(Ok(mut collections)) => {
                        collections.sort_by_key(|c| (!c.is_default, c.name.to_lowercase()));
                        Loadable::Ready(collections)
                    }
                    Ok(Err(e)) => Loadable::Failed(e.to_string().into()),
                    Err(e) => Loadable::Failed(e.to_string().into()),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    fn new_collection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        let on_done: collections::OnEdited = Rc::new(move |collection, window, cx| {
            page.update(cx, |page, cx| page.load(cx)).ok();
            shell::go(Route::Collection(Box::new(collection)), window, cx);
        });
        collections::edit(None, on_done, window, cx);
    }
}

/// What a collection is called on screen: the default one is "Saved".
pub fn collection_name(collection: &Collection, cx: &App) -> SharedString {
    if collection.is_default {
        t(cx, "nav.saved")
    } else {
        collection.name.clone().into()
    }
}

/// The top of a collection's page: its icon, name and description, and for one you
/// made, rename and delete.
pub fn collection_header(
    collection: &Collection,
    count: Option<usize>,
    on_renamed: collections::OnEdited,
    cx: &App,
) -> AnyElement {
    let accent = crate::theme::accent(cx);
    let description = collection.description.clone().unwrap_or_default();
    let count = count.map(|c| c as i64).unwrap_or(collection.episode_count);
    let subtitle: SharedString = if description.is_empty() {
        tn(cx, "common.episode_count", count)
    } else {
        description.into()
    };
    let editable = (!collection.is_default).then(|| {
        let (rename, remove) = (collection.clone(), collection.clone());
        h_flex()
            .gap_2()
            .child(
                Button::new("rename-collection")
                    .icon(Ph::PencilSimple)
                    .label(t(cx, "collections.rename"))
                    .ghost()
                    .small()
                    .on_click(move |_, window, cx| {
                        collections::edit(Some(rename.clone()), on_renamed.clone(), window, cx)
                    }),
            )
            .child(
                Button::new("delete-collection")
                    .icon(Ph::Trash)
                    .label(t(cx, "collections.delete"))
                    .ghost()
                    .small()
                    .on_click(move |_, window, cx| {
                        collections::delete(
                            remove.clone(),
                            |window, cx| shell::go(Route::Collections, window, cx),
                            window,
                            cx,
                        )
                    }),
            )
    });
    h_flex()
        .w_full()
        .gap_4()
        .pb_4()
        .child(
            div()
                .size(px(56.))
                .flex_shrink_0()
                .rounded(cx.theme().radius_lg)
                .flex()
                .items_center()
                .justify_center()
                .bg(accent.opacity(0.15))
                .child(collection_icon(collection).size(px(28.)).text_color(accent)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_2xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(collection_name(collection, cx)),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .truncate()
                        .child(subtitle),
                ),
        )
        .children(editable)
        .into_any_element()
}

fn card(collection: &Collection, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let accent = crate::theme::accent(cx);
    let target = collection.clone();
    let description = collection.description.clone().unwrap_or_default();
    v_flex()
        .id(("collection", collection.collection_id as u64))
        .w(px(240.))
        .h(px(148.))
        .p_4()
        .gap_2()
        .rounded(theme.radius_lg)
        .border_1()
        .border_color(theme.border)
        .bg(theme.secondary)
        .cursor_pointer()
        .hover(|card| card.bg(theme.secondary_hover).border_color(accent))
        .on_click(move |_, window, cx| {
            shell::go(Route::Collection(Box::new(target.clone())), window, cx)
        })
        .child(
            h_flex()
                .justify_between()
                .child(
                    div()
                        .size(px(40.))
                        .rounded(theme.radius)
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(accent.opacity(0.15))
                        .child(collection_icon(collection).size(px(22.)).text_color(accent)),
                )
                .child(div().text_xs().text_color(theme.muted_foreground).child(tn(
                    cx,
                    "common.episode_count",
                    collection.episode_count,
                ))),
        )
        .child(
            div()
                .pt_1()
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(collection_name(collection, cx)),
        )
        .when(!description.is_empty(), |card| {
            card.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .line_clamp(2)
                    .child(description),
            )
        })
        .into_any_element()
}

impl Render for CollectionsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.collections {
            Loadable::Loading => loading(cx),
            Loadable::Failed(message) => failed(message, cx),
            Loadable::Ready(collections) if collections.is_empty() => empty(
                Ph::FolderSimple,
                t(cx, "collections.empty_title"),
                t(cx, "collections.empty_body"),
                cx,
            ),
            Loadable::Ready(collections) => div()
                .id("collection-grid")
                .size_full()
                .overflow_y_scroll()
                .pb_8()
                .child(
                    h_flex()
                        .flex_wrap()
                        .items_start()
                        .gap_4()
                        .children(collections.iter().map(|c| card(c, cx))),
                )
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .px_8()
            .pt_6()
            .child(
                page_header(t(cx, "collections.title"), cx)
                    .child(div().flex_1())
                    .child(
                        Button::new("new-collection")
                            .icon(Ph::Plus)
                            .label(t(cx, "collections.new"))
                            .outline()
                            .small()
                            .on_click(
                                cx.listener(|page, _, window, cx| page.new_collection(window, cx)),
                            ),
                    ),
            )
            .child(div().flex_1().min_h_0().child(body))
    }
}
