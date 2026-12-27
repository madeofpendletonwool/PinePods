//! Choose one of the user's podcasts, or all of them: a button showing the choice, and a list with
//! artwork that narrows down while typing.

use crate::components::gen_components::{FallbackImage, DEFAULT_EPISODE_ART};
use crate::components::i18n::use_translation;
use crate::requests::pod_req::Podcast;
use gloo_events::EventListener;
use wasm_bindgen::JsCast;
use yew::prelude::*;

/// The podcasts matching `search`, names starting with it first; otherwise in the order given.
pub fn matching<'a>(podcasts: &'a [Podcast], search: &str) -> Vec<&'a Podcast> {
    let search = search.trim().to_lowercase();
    let words: Vec<&str> = search.split_whitespace().collect();
    let mut found: Vec<(bool, &Podcast)> = podcasts
        .iter()
        .filter_map(|p| {
            let name = p.podcastname.to_lowercase();
            let author = p.author.as_deref().unwrap_or_default().to_lowercase();
            words.iter().all(|w| name.contains(w) || author.contains(w)).then(|| (!name.starts_with(&search), p))
        })
        .collect();
    found.sort_by_key(|(later, _)| *later);
    found.into_iter().map(|(_, p)| p).collect()
}

fn art(p: &Podcast) -> Html {
    html! {
        <FallbackImage size={Some(128)} src={p.artworkurl.clone().unwrap_or_default()} fallback={DEFAULT_EPISODE_ART} alt="" class="pp-art" />
    }
}

#[derive(Properties, PartialEq)]
pub struct PodcastPickerProps {
    pub podcasts: Vec<Podcast>,
    /// None is all of them.
    pub selected: Option<i32>,
    pub on_select: Callback<Option<i32>>,
    /// What the choice is for, for screen readers.
    pub label: AttrValue,
}

#[function_component(PodcastPicker)]
pub fn podcast_picker(props: &PodcastPickerProps) -> Html {
    let (i18n, _) = use_translation();
    let open = use_state(|| false);
    let search = use_state(String::new);
    // The row the arrow keys are on.
    let active = use_state(|| 0usize);
    let (root, input, button, list) = (use_node_ref(), use_node_ref(), use_node_ref(), use_node_ref());

    {
        let (root, input, setter) = (root.clone(), input.clone(), open.setter());
        use_effect_with(*open, move |open| {
            let outside = open.then(|| {
                if let Some(input) = input.cast::<web_sys::HtmlElement>() {
                    let _ = input.focus();
                }
                let document = web_sys::window().unwrap().document().unwrap();
                EventListener::new(&document, "pointerdown", move |e| {
                    let target = e.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok());
                    if !root.cast::<web_sys::Node>().is_some_and(|r| r.contains(target.as_ref())) {
                        setter.set(false);
                    }
                })
            });
            move || drop(outside)
        });
    }
    {
        let list = list.clone();
        use_effect_with((*active, *open), move |_| {
            let row = list.cast::<web_sys::Element>().and_then(|l| l.query_selector(".is-active").ok().flatten());
            if let Some(row) = row {
                let nearest = web_sys::ScrollIntoViewOptions::new();
                nearest.set_block(web_sys::ScrollLogicalPosition::Nearest);
                row.scroll_into_view_with_scroll_into_view_options(&nearest);
            }
        });
    }

    let chosen = props.selected.and_then(|id| props.podcasts.iter().find(|p| p.podcastid == id));
    // "All podcasts" is there until something is typed.
    let mut rows: Vec<Option<&Podcast>> = Vec::new();
    if *open {
        if search.trim().is_empty() {
            rows.push(None);
        }
        rows.extend(matching(&props.podcasts, &search).into_iter().map(Some));
    }

    let close = {
        let (open, button) = (open.clone(), button.clone());
        move || {
            open.set(false);
            if let Some(button) = button.cast::<web_sys::HtmlElement>() {
                let _ = button.focus();
            }
        }
    };
    let pick = {
        let (close, on_select) = (close.clone(), props.on_select.clone());
        Callback::from(move |id: Option<i32>| {
            close();
            on_select.emit(id);
        })
    };
    let toggle = {
        let (open, search, active) = (open.clone(), search.clone(), active.clone());
        Callback::from(move |_: MouseEvent| {
            search.set(String::new());
            active.set(0);
            open.set(!*open);
        })
    };
    let on_input = {
        let (search, active) = (search.clone(), active.clone());
        Callback::from(move |e: InputEvent| {
            search.set(e.target_unchecked_into::<web_sys::HtmlInputElement>().value());
            active.set(0);
        })
    };
    let on_key = {
        let (active, pick, close) = (active.clone(), pick.clone(), close.clone());
        let ids: Vec<Option<i32>> = rows.iter().map(|r| r.map(|p| p.podcastid)).collect();
        Callback::from(move |e: KeyboardEvent| {
            match e.key().as_str() {
                _ if e.is_composing() => return,
                "ArrowDown" if !ids.is_empty() => active.set((*active + 1) % ids.len()),
                "ArrowUp" if !ids.is_empty() => active.set((*active + ids.len() - 1) % ids.len()),
                "Enter" => {
                    if let Some(id) = ids.get(*active) {
                        pick.emit(*id);
                    }
                }
                "Escape" => close(),
                _ => return,
            }
            // Enter would send the form around it.
            e.prevent_default();
            e.stop_propagation();
        })
    };

    html! {
        <div class="pp" ref={root}>
            <button type="button" class="pp-button" ref={button} onclick={toggle}
                aria-haspopup="listbox" aria-expanded={open.to_string()} aria-label={format!("{}: {}", props.label, chosen.map_or_else(|| i18n.t("podcast_picker.all"), |p| p.podcastname.clone()))}>
                { chosen.map_or_else(|| html! { <i class="ph ph-books"></i> }, art) }
                <span>{ chosen.map_or_else(|| i18n.t("podcast_picker.all"), |p| p.podcastname.clone()) }</span>
                <i class="ph ph-caret-down pp-caret"></i>
            </button>
            if *open {
                <div class="pp-panel">
                    <label class="pp-search">
                        <i class="ph ph-magnifying-glass"></i>
                        <input ref={input} type="text" autocomplete="off" spellcheck="false" value={(*search).clone()} oninput={on_input} onkeydown={on_key}
                            role="combobox" aria-expanded="true" aria-controls="pp-list"
                            aria-activedescendant={(!rows.is_empty()).then(|| format!("pp-row-{}", *active))}
                            placeholder={i18n.t("podcast_picker.search")} aria-label={i18n.t("podcast_picker.search")} />
                    </label>
                    <div class="pp-list" id="pp-list" role="listbox" aria-label={props.label.clone()} ref={list}>
                        { for rows.iter().enumerate().map(|(i, row)| {
                            let id = row.map(|p| p.podcastid);
                            let on = id == props.selected;
                            let pick = pick.clone();
                            html! {
                                <button type="button" tabindex="-1" role="option" id={format!("pp-row-{i}")} key={id.unwrap_or_default()} aria-selected={on.to_string()}
                                    class={classes!("pp-row", (i == *active).then_some("is-active"), on.then_some("is-selected"))}
                                    onclick={Callback::from(move |_: MouseEvent| pick.emit(id))}>
                                    if let Some(p) = row {
                                        { art(p) }
                                        <span class="pp-names">
                                            <strong>{ &p.podcastname }</strong>
                                            if let Some(author) = p.author.as_deref().filter(|a| !a.is_empty()) { <small>{ author }</small> }
                                        </span>
                                    } else {
                                        <span class="pp-art pp-all"><i class="ph ph-books"></i></span>
                                        <span class="pp-names"><strong>{ i18n.t("podcast_picker.all") }</strong></span>
                                    }
                                    if on { <i class="ph ph-check"></i> }
                                </button>
                            }
                        }) }
                        if rows.is_empty() { <p class="pp-none">{ i18n.t("podcast_picker.no_matches") }</p> }
                    </div>
                </div>
            }
        </div>
    }
}
