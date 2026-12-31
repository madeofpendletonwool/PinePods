//! Collection dialogs: picking which collections an episode is in, and making,
//! renaming or deleting a collection.

use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogButtonProps, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use pinepods_core::api::{ApiError, Collection, EpisodeKey};

use crate::i18n::{t, tf, tn};
use crate::icons::{Fill, Ph};
use crate::runtime;
use crate::session::Session;
use crate::ui::Loadable;

/// Called with the new membership of the default collection (the saved episodes),
/// so a page can update its saved flag.
pub type OnSaved = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// The icon a collection was given in the web app, or a folder.
pub fn collection_icon(collection: &Collection) -> Icon {
    crate::ui::pages::named_icon(&collection.icon, Ph::FolderSimple)
}

/// Shows an error from a collection request, naming a taken name plainly.
fn notify_error(error: String, window: &mut Window, cx: &mut App) {
    window.push_notification(
        Notification::error(error).title(t(cx, "common.something_went_wrong")),
        cx,
    );
}

fn describe(error: ApiError, cx: &App) -> String {
    match error {
        ApiError::Status { status: 409, .. } => t(cx, "collections.name_taken").to_string(),
        e => e.to_string(),
    }
}

/// Opens the "Add to collection" dialog for an episode.
pub fn pick(episode: EpisodeKey, on_saved: Option<OnSaved>, window: &mut Window, cx: &mut App) {
    let picker = cx.new(|cx| CollectionPicker::new(episode, on_saved, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(t(cx, "collections.add_title"))
            .w(px(440.))
            .child(picker.clone())
    });
}

pub struct CollectionPicker {
    episode: EpisodeKey,
    collections: Loadable<Vec<Collection>>,
    members: HashSet<i64>,
    new_name: Entity<InputState>,
    creating: bool,
    on_saved: Option<OnSaved>,
    _tasks: Vec<Task<()>>,
    _subscription: Subscription,
}

impl CollectionPicker {
    fn new(
        episode: EpisodeKey,
        on_saved: Option<OnSaved>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let new_name = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(cx, "collections.new_placeholder"))
        });
        let _subscription = cx.subscribe_in(&new_name, window, |picker, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                picker.create(window, cx);
            }
        });
        let api = cx.global::<Session>().api();
        let request = runtime::spawn(async move {
            let collections = api.get_collections().await?;
            let members = api.get_episode_collections(episode).await?;
            Ok::<_, ApiError>((collections, members))
        });
        let load = cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |picker, cx| {
                match result {
                    Ok(Ok((collections, members))) => {
                        picker.members = members.into_iter().collect();
                        picker.collections = Loadable::Ready(sorted(collections));
                    }
                    Ok(Err(e)) => picker.collections = Loadable::Failed(e.to_string().into()),
                    Err(e) => picker.collections = Loadable::Failed(e.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        });
        Self {
            episode,
            collections: Loadable::Loading,
            members: HashSet::new(),
            new_name,
            creating: false,
            on_saved,
            _tasks: vec![load],
            _subscription,
        }
    }

    fn toggle(&mut self, collection: &Collection, window: &mut Window, cx: &mut Context<Self>) {
        let id = collection.collection_id;
        let is_default = collection.is_default;
        let adding = !self.members.contains(&id);
        if adding {
            self.members.insert(id);
        } else {
            self.members.remove(&id);
        }
        cx.notify();
        let api = cx.global::<Session>().api();
        let episode = self.episode;
        let request = runtime::spawn(async move {
            if adding {
                api.add_to_collection(id, episode).await
            } else {
                api.remove_from_collection(id, episode).await
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = request
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            this.update_in(cx, |picker, window, cx| match result {
                Ok(()) => {
                    if is_default && let Some(f) = picker.on_saved.clone() {
                        f(adding, window, cx);
                    }
                    picker.bump_count(id, if adding { 1 } else { -1 });
                    cx.notify();
                }
                Err(e) => {
                    // Put the checkmark back the way the server has it.
                    if adding {
                        picker.members.remove(&id);
                    } else {
                        picker.members.insert(id);
                    }
                    cx.notify();
                    notify_error(e, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn bump_count(&mut self, id: i64, by: i64) {
        if let Loadable::Ready(collections) = &mut self.collections
            && let Some(c) = collections.iter_mut().find(|c| c.collection_id == id)
        {
            c.episode_count = (c.episode_count + by).max(0);
        }
    }

    /// Makes a collection from the name typed in, with this episode in it.
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_name.read(cx).value().trim().to_string();
        if name.is_empty() || self.creating {
            return;
        }
        self.creating = true;
        cx.notify();
        let api = cx.global::<Session>().api();
        let episode = self.episode;
        let request = runtime::spawn(async move {
            let id = api.create_collection(&name, None).await?;
            api.add_to_collection(id, episode).await?;
            let collections = api.get_collections().await?;
            Ok::<_, ApiError>((id, collections))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            this.update_in(cx, |picker, window, cx| {
                picker.creating = false;
                match result {
                    Ok(Ok((id, collections))) => {
                        picker.members.insert(id);
                        picker.collections = Loadable::Ready(sorted(collections));
                        picker
                            .new_name
                            .update(cx, |input, cx| input.set_value("", window, cx));
                    }
                    Ok(Err(e)) => {
                        let message = describe(e, cx);
                        notify_error(message, window, cx);
                    }
                    Err(e) => notify_error(e.to_string(), window, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// The default collection first, then the rest by name.
fn sorted(mut collections: Vec<Collection>) -> Vec<Collection> {
    collections.sort_by_key(|c| (!c.is_default, c.name.to_lowercase()));
    collections
}

impl Render for CollectionPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let accent = crate::theme::accent(cx);
        let list = match &self.collections {
            Loadable::Loading => h_flex()
                .h(px(120.))
                .justify_center()
                .child(Spinner::new().color(accent))
                .into_any_element(),
            Loadable::Failed(message) => div()
                .py_4()
                .text_sm()
                .text_color(theme.danger)
                .child(message.clone())
                .into_any_element(),
            Loadable::Ready(collections) => v_flex()
                .id("collection-choices")
                .max_h(px(320.))
                .overflow_y_scroll()
                .gap_0p5()
                .children(collections.iter().map(|collection| {
                    let member = self.members.contains(&collection.collection_id);
                    let target = collection.clone();
                    let name: SharedString = if collection.is_default {
                        t(cx, "nav.saved")
                    } else {
                        collection.name.clone().into()
                    };
                    h_flex()
                        .id(("collection-choice", collection.collection_id as u64))
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded(theme.radius)
                        .cursor_pointer()
                        .hover(|row| row.bg(theme.list_hover))
                        .on_click(cx.listener(move |picker, _, window, cx| {
                            picker.toggle(&target, window, cx)
                        }))
                        .child(
                            collection_icon(collection)
                                .small()
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_sm().truncate().child(name))
                                .child(div().text_xs().text_color(theme.muted_foreground).child(
                                    tn(cx, "common.episode_count", collection.episode_count),
                                )),
                        )
                        .child(if member {
                            Icon::new(Fill(Ph::CheckSquare)).text_color(accent)
                        } else {
                            Icon::new(Ph::Square).text_color(theme.muted_foreground)
                        })
                }))
                .into_any_element(),
        };
        v_flex()
            .gap_3()
            .child(list)
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(div().flex_1().child(Input::new(&self.new_name).small()))
                    .child(
                        Button::new("create-collection")
                            .icon(Ph::Plus)
                            .label(t(cx, "collections.create"))
                            .small()
                            .outline()
                            .loading(self.creating)
                            .on_click(
                                cx.listener(|picker, _, window, cx| picker.create(window, cx)),
                            ),
                    ),
            )
            .child(
                DialogFooter::new().child(
                    Button::new("collections-done")
                        .label(t(cx, "collections.done"))
                        .primary()
                        .small()
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    }
}

/// Called with the collection after it's made or renamed.
pub type OnEdited = Rc<dyn Fn(Collection, &mut Window, &mut App)>;

/// Opens the dialog for a new collection, or for renaming `existing`.
pub fn edit(existing: Option<Collection>, on_done: OnEdited, window: &mut Window, cx: &mut App) {
    let name = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(t(cx, "collections.name"))
            .default_value(
                existing
                    .as_ref()
                    .map(|c| c.name.clone())
                    .unwrap_or_default(),
            )
    });
    let description = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(t(cx, "collections.description"))
            .default_value(
                existing
                    .as_ref()
                    .and_then(|c| c.description.clone())
                    .unwrap_or_default(),
            )
    });
    let saving = Rc::new(std::cell::Cell::new(false));
    let focused = std::cell::Cell::new(false);
    window.open_dialog(cx, move |dialog, window, cx| {
        if !focused.replace(true) {
            name.focus_handle(cx).focus(window, cx);
        }
        let title = if existing.is_some() {
            t(cx, "collections.rename_title")
        } else {
            t(cx, "collections.new_title")
        };
        let save = {
            let (name, description) = (name.clone(), description.clone());
            let existing = existing.clone();
            let on_done = on_done.clone();
            let saving = saving.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                save_collection(
                    existing.clone(),
                    name.read(cx).value().trim().to_string(),
                    description.read(cx).value().trim().to_string(),
                    saving.clone(),
                    on_done.clone(),
                    window,
                    cx,
                );
            }
        };
        dialog
            .title(title)
            .w(px(440.))
            .child(
                v_flex()
                    .gap_3()
                    .child(field(t(cx, "collections.name"), Input::new(&name), cx))
                    .child(field(
                        t(cx, "collections.description"),
                        Input::new(&description),
                        cx,
                    )),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("collection-cancel")
                            .label(t(cx, "common.cancel"))
                            .outline()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("collection-save")
                            .label(t(cx, "collections.save"))
                            .primary()
                            .on_click(save),
                    ),
            )
    });
}

fn field(label: SharedString, input: impl IntoElement, cx: &App) -> Div {
    v_flex()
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

fn save_collection(
    existing: Option<Collection>,
    name: String,
    description: String,
    saving: Rc<std::cell::Cell<bool>>,
    on_done: OnEdited,
    window: &mut Window,
    cx: &mut App,
) {
    if name.is_empty() || saving.replace(true) {
        return;
    }
    let api = cx.global::<Session>().api();
    let id = existing.as_ref().map(|c| c.collection_id);
    let request = runtime::spawn(async move {
        let description = Some(description.as_str()).filter(|d| !d.is_empty());
        let id = match id {
            Some(id) => {
                api.update_collection(id, &name, description).await?;
                id
            }
            None => api.create_collection(&name, description).await?,
        };
        let collections = api.get_collections().await?;
        Ok::<_, ApiError>(collections.into_iter().find(|c| c.collection_id == id))
    });
    window
        .spawn(cx, async move |cx| {
            let result = request.await;
            saving.set(false);
            cx.update(|window, cx| match result {
                Ok(Ok(Some(collection))) => {
                    window.close_dialog(cx);
                    on_done(collection, window, cx);
                }
                Ok(Ok(None)) => window.close_dialog(cx),
                Ok(Err(e)) => {
                    let message = describe(e, cx);
                    notify_error(message, window, cx);
                }
                Err(e) => notify_error(e.to_string(), window, cx),
            })
            .ok();
        })
        .detach();
}

/// Asks, then deletes a collection. The episodes stay in the library.
pub fn delete(
    collection: Collection,
    on_deleted: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let on_deleted = Rc::new(on_deleted);
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let collection = collection.clone();
        let on_deleted = on_deleted.clone();
        alert
            .confirm()
            .title(t(cx, "collections.delete_title"))
            .description(tf(
                cx,
                "collections.delete_body",
                &[("name", &collection.name)],
            ))
            .button_props(
                DialogButtonProps::default()
                    .ok_text(t(cx, "collections.delete"))
                    .ok_variant(ButtonVariant::Danger)
                    .cancel_text(t(cx, "common.cancel")),
            )
            .on_ok(move |_, window, cx| {
                let api = cx.global::<Session>().api();
                let id = collection.collection_id;
                let request = runtime::spawn(async move { api.delete_collection(id).await });
                let on_deleted = on_deleted.clone();
                window
                    .spawn(cx, async move |cx| {
                        let result = request
                            .await
                            .map_err(|e| e.to_string())
                            .and_then(|r| r.map_err(|e| e.to_string()));
                        cx.update(|window, cx| match result {
                            Ok(()) => {
                                window.push_notification(
                                    Notification::success(t(cx, "collections.deleted")),
                                    cx,
                                );
                                on_deleted(window, cx);
                            }
                            Err(e) => notify_error(e, window, cx),
                        })
                        .ok();
                    })
                    .detach();
                true
            })
    });
}
