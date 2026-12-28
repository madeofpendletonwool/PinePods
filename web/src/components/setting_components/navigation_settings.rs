//! Settings: the pages in the menu and their order, and the top bar's shortcut.

use super::ui::{heading, icon_button, lead_icon, loading, options, row, save_bar, say_failed, switch, use_account, use_form};
use crate::components::i18n::use_translation;
use crate::components::nav_pages::{arrange, shortcut_pages, show, use_page_available, QUEUE};
use crate::requests::navigation_req::{call_get_navigation, call_set_navigation, MenuPage, Navigation};
use wasm_bindgen_futures::spawn_local;
use web_sys::{DragEvent, MouseEvent};
use yew::prelude::*;

/// The whole menu written out, so an edit can move or hide any page of it.
fn written_out(menu: &[MenuPage]) -> Vec<MenuPage> {
    arrange(menu).into_iter().map(|(page, shown)| MenuPage { page: page.id.to_string(), shown }).collect()
}

fn move_page(menu: &mut Vec<MenuPage>, page: &str, to: &str) {
    let at = |id: &str| menu.iter().position(|p| p.page == id);
    if let (Some(from), Some(to)) = (at(page), at(to)) {
        let moved = menu.remove(from);
        menu.insert(to, moved);
    }
}

#[function_component(NavigationSettings)]
pub fn navigation_settings() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let available = use_page_available();
    let form = use_form::<Navigation>();
    let saving = use_state(|| false);
    let dragging = use_state(|| None::<&'static str>);
    let over = use_state(|| None::<&'static str>);

    let ready = |navigation: Navigation| Navigation { menu: written_out(&navigation.menu), ..navigation };
    {
        let (form, failed) = (form.clone(), i18n.t("navigation_settings.load_failed"));
        use_effect_with(account.clone(), move |account| {
            let Some((server, key, _)) = account.clone() else { return };
            spawn_local(async move {
                match call_get_navigation(&server, &key).await {
                    Ok(found) => form.load(ready(found)),
                    Err(e) => say_failed(&failed, e),
                }
            });
        });
    }
    if !form.loaded() {
        return loading();
    }

    let on_save = {
        let (form, saving, failed) = (form.clone(), saving.clone(), i18n.t("settings_ui.save_failed"));
        Callback::from(move |_: ()| {
            let Some((server, key, user_id)) = account.clone() else { return };
            let mut wanted = (*form).clone();
            // Stored as "default", so it follows the default menu if that changes.
            if wanted.menu == written_out(&[]) {
                wanted.menu.clear();
            }
            let (form, saving, failed) = (form.clone(), saving.clone(), failed.clone());
            saving.set(true);
            spawn_local(async move {
                match call_set_navigation(&server, &key, &wanted).await {
                    Ok(stored) => {
                        form.load(ready(stored.clone()));
                        show((server, user_id), stored);
                    }
                    Err(e) => say_failed(&failed, e),
                }
                saving.set(false);
            });
        })
    };

    // Pages this server doesn't have keep their place, but aren't listed.
    let pages: Vec<_> = arrange(&form.menu).into_iter().filter(|(page, _)| available(page)).collect();
    let rows = pages.iter().enumerate().map(|(i, (page, shown))| {
        let (id, name) = (page.id, i18n.t(page.label_key));
        let step = |to: Option<usize>, icon: &str, key: &str| {
            let to = to.and_then(|to| pages.get(to)).map(|(page, _)| page.id);
            let form = form.clone();
            let onclick = Callback::from(move |_: MouseEvent| {
                if let Some(to) = to {
                    form.edit(move |n| move_page(&mut n.menu, id, to));
                }
            });
            icon_button(icon, i18n.t(key).replace("{page}", &name), to.is_none(), onclick)
        };
        let on_shown = {
            let form = form.clone();
            Callback::from(move |on: bool| {
                form.edit(move |n| n.menu.iter_mut().filter(|p| p.page == id).for_each(|p| p.shown = on));
            })
        };
        let ondragstart = {
            let dragging = dragging.clone();
            Callback::from(move |e: DragEvent| {
                if let Some(data) = e.data_transfer() {
                    data.set_effect_allowed("move");
                    // Firefox only drags what carries data.
                    let _ = data.set_data("text/plain", id);
                }
                dragging.set(Some(id));
            })
        };
        let ondragover = {
            let (over, on) = (over.clone(), dragging.is_some());
            Callback::from(move |e: DragEvent| {
                if on {
                    e.prevent_default();
                    if *over != Some(id) {
                        over.set(Some(id));
                    }
                }
            })
        };
        let ondragend = {
            let (dragging, over) = (dragging.clone(), over.clone());
            Callback::from(move |_: DragEvent| {
                dragging.set(None);
                over.set(None);
            })
        };
        // The row moves here and not while it's dragged: moving it would lose its dragend.
        let ondrop = {
            let (form, dragged, done) = (form.clone(), *dragging, ondragend.clone());
            Callback::from(move |e: DragEvent| {
                e.prevent_default();
                if let Some(dragged) = dragged.filter(|dragged| *dragged != id) {
                    form.edit(move |n| move_page(&mut n.menu, dragged, id));
                }
                done.emit(e);
            })
        };
        // Which side of this row the dragged one lands on.
        let lands = dragging.filter(|dragged| *over == Some(id) && *dragged != id).map(|dragged| {
            let from = pages.iter().position(|(page, _)| page.id == dragged);
            if from < Some(i) { "is-after" } else { "is-before" }
        });
        let about = match id {
            "feed" => i18n.t("navigation_settings.feed_about"),
            "inbox" => i18n.t("navigation_settings.inbox_about"),
            _ => String::new(),
        };
        html! {
            <div key={id} data-page={id} draggable="true" {ondragstart} {ondragover} {ondrop} {ondragend}
                class={classes!("st-item", "st-item--drag", (!shown).then_some("is-off"), (*dragging == Some(id)).then_some("is-dragging"), lands)}>
                <i class="ph ph-dots-six-vertical st-grip" aria-hidden="true"></i>
                { lead_icon(page.icon) }
                <div class="st-item-text">
                    <div class="st-item-title">{ name.clone() }</div>
                    if !about.is_empty() { <div class="st-item-about">{ about }</div> }
                </div>
                <div class="st-item-actions">
                    { step(i.checked_sub(1), "ph-arrow-up", "navigation_settings.move_up") }
                    { step(Some(i + 1), "ph-arrow-down", "navigation_settings.move_down") }
                    { switch(&i18n.t("navigation_settings.show").replace("{page}", &name), *shown, false, on_shown) }
                </div>
            </div>
        }
    });

    let shortcut = form.shortcut.as_deref().unwrap_or(QUEUE);
    let icon = shortcut_pages().find(|p| p.id == shortcut).map_or("ph-queue", |p| p.icon);
    let choices = shortcut_pages().filter(|p| available(p)).map(|p| (p.id, i18n.t(p.label_key)));
    let picked = form.picked(|n, page| n.shortcut = (page != QUEUE).then_some(page));
    let shortcut_label = i18n.t("navigation_settings.shortcut");
    let is_default = form.menu == written_out(&[]) && form.shortcut.is_none();
    let reset = {
        let form = form.clone();
        Callback::from(move |_: MouseEvent| form.edit(|n| *n = Navigation { menu: written_out(&[]), shortcut: None }))
    };

    html! {
        <>
            { row(shortcut_label.clone(), Some(i18n.t("navigation_settings.shortcut_about")), html! {
                <span class="st-with-icon">
                    <i class={classes!("ph", icon)} aria-hidden="true"></i>
                    <select class="select" aria-label={shortcut_label} onchange={picked}>{ options(choices, shortcut) }</select>
                </span>
            }) }
            { heading(i18n.t("navigation_settings.menu"), Some(i18n.t("navigation_settings.menu_about")), html! {
                <button type="button" class="pm-btn pm-btn--sm pm-btn--ghost" onclick={reset} disabled={is_default}>
                    { i18n.t("navigation_settings.reset") }
                </button>
            }) }
            { for rows }
            { save_bar(&i18n, &form, *saving, on_save) }
        </>
    }
}
