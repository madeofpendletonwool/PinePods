//! Building blocks shared by the settings pages: rows, forms, lists and the bar that saves a
//! form once something in it changed.

use crate::components::context::{AppState, NotificationState};
use crate::components::gen_components::FallbackImage;
use crate::components::gen_funcs::format_error_message;
use crate::components::i18n::{use_translation, I18n};
use crate::components::modal::{label_text, ConfirmModal};
use crate::requests::notify::{toast_error, toast_info};
use std::fmt::Display;
use std::future::Future;
use std::rc::Rc;
use wasm_bindgen_futures::spawn_local;
use web_sys::{HtmlInputElement, HtmlSelectElement, MouseEvent};
use yew::prelude::*;
use yewdux::prelude::*;

pub fn say(message: impl Into<String>) {
    toast_info(&Dispatch::<NotificationState>::global(), message);
}

/// Shows an error behind a translated prefix such as "Failed to save: ".
pub fn say_failed(prefix: &str, error: impl Display) {
    let error = format_error_message(&error.to_string());
    let prefix = prefix.trim_end().trim_end_matches(':');
    toast_error(&Dispatch::<NotificationState>::global(), format!("{prefix}: {error}"));
}

/// `(server, api key, user id)` once signed in, which on a fresh load is after the first render.
/// Effects that fetch should depend on it.
#[hook]
pub fn use_account() -> Option<(String, String, i32)> {
    (*use_selector(|s: &AppState| {
        let auth = s.auth_details.as_ref()?;
        Some((auth.server_name.clone(), auth.api_key.clone()?, s.user_details.as_ref()?.UserID))
    }))
    .clone()
}

// Forms

pub struct FormState<T> {
    saved: T,
    now: T,
    loaded: bool,
}

pub enum FormAction<T> {
    Load(T),
    Edit(Box<dyn FnOnce(&mut T)>),
    Discard,
}

impl<T: Clone + PartialEq + 'static> Reducible for FormState<T> {
    type Action = FormAction<T>;

    fn reduce(self: Rc<Self>, action: Self::Action) -> Rc<Self> {
        let (saved, mut now) = (self.saved.clone(), self.now.clone());
        Rc::new(match action {
            FormAction::Load(values) => FormState { saved: values.clone(), now: values, loaded: true },
            FormAction::Edit(edit) => {
                edit(&mut now);
                FormState { saved, now, loaded: self.loaded }
            }
            FormAction::Discard => FormState { now: saved.clone(), saved, loaded: self.loaded },
        })
    }
}

/// A form's values next to the ones last saved. Edits build on each other, so a password manager
/// filling several fields at once loses none of them.
pub struct Form<T: Clone + PartialEq + 'static>(UseReducerHandle<FormState<T>>);

impl<T: Clone + PartialEq + 'static> Clone for Form<T> {
    fn clone(&self) -> Self {
        Form(self.0.clone())
    }
}

impl<T: Clone + PartialEq + 'static> std::ops::Deref for Form<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0.now
    }
}

#[hook]
pub fn use_form<T: Clone + PartialEq + Default + 'static>() -> Form<T> {
    Form(use_reducer(|| FormState { saved: T::default(), now: T::default(), loaded: false }))
}

impl<T: Clone + PartialEq + 'static> Form<T> {
    pub fn loaded(&self) -> bool {
        self.0.loaded
    }
    pub fn changed(&self) -> bool {
        self.0.now != self.0.saved
    }
    pub fn saved(&self) -> &T {
        &self.0.saved
    }
    /// The values the server has: what the form now shows and goes back to.
    pub fn load(&self, values: T) {
        self.0.dispatch(FormAction::Load(values));
    }
    pub fn discard(&self) {
        self.0.dispatch(FormAction::Discard);
    }
    pub fn edit(&self, edit: impl FnOnce(&mut T) + 'static) {
        self.0.dispatch(FormAction::Edit(Box::new(edit)));
    }
    /// Keeps what is typed into an input or textarea.
    pub fn typed(&self, set: fn(&mut T, String)) -> Callback<InputEvent> {
        let form = self.clone();
        Callback::from(move |e: InputEvent| {
            let value = e.target_unchecked_into::<HtmlInputElement>().value();
            form.edit(move |values| set(values, value));
        })
    }
    /// Keeps what is picked in a select.
    pub fn picked(&self, set: fn(&mut T, String)) -> Callback<Event> {
        let form = self.clone();
        Callback::from(move |e: Event| {
            let value = e.target_unchecked_into::<HtmlInputElement>().value();
            form.edit(move |values| set(values, value));
        })
    }
    /// For [`switch`] and [`segments`].
    pub fn set<V: 'static>(&self, set: fn(&mut T, V)) -> Callback<V> {
        let form = self.clone();
        Callback::from(move |value: V| form.edit(move |values| set(values, value)))
    }
}

/// Save and discard, shown once a form has changes.
pub fn save_bar<T: Clone + PartialEq + 'static>(
    i18n: &I18n,
    form: &Form<T>,
    saving: bool,
    on_save: Callback<()>,
) -> Html {
    if !form.changed() && !saving {
        return html! {};
    }
    let discard = {
        let form = form.clone();
        Callback::from(move |_: MouseEvent| form.discard())
    };
    html! {
        <div class="st-savebar">
            <span>{ i18n.t("settings_ui.unsaved") }</span>
            <button type="button" class="pm-btn pm-btn--sm pm-btn--ghost" onclick={discard} disabled={saving}>
                { i18n.t("settings_ui.discard") }
            </button>
            <button type="button" class="pm-btn pm-btn--sm pm-btn--primary" disabled={saving}
                onclick={on_save.reform(|_: MouseEvent| ())}>
                if saving { <span class="pm-spinner"></span> }
                { i18n.t("settings.save_changes") }
            </button>
        </div>
    }
}

/// A form's label, input and hint, top to bottom. `error` takes the hint's place.
pub fn field(label: impl Into<String>, hint: Option<String>, error: Option<String>, input: Html) -> Html {
    html! {
        <label class={classes!("pm-field", error.is_some().then_some("has-error"))}>
            <span class="pm-label">{ label_text(&label.into()) }</span>
            { input }
            if let Some(error) = error {
                <span class="pm-error" role="alert"><i class="ph ph-warning-circle"></i>{ error }</span>
            } else if let Some(hint) = hint {
                <span class="pm-hint">{ hint }</span>
            }
        </label>
    }
}

/// The options of a select, from `(value, label)`.
pub fn options<'a>(choices: impl IntoIterator<Item = (&'a str, String)>, current: &str) -> Html {
    choices
        .into_iter()
        .map(|(value, label)| {
            html! { <option value={value.to_string()} selected={value == current}>{ label }</option> }
        })
        .collect()
}

// Rows

/// One setting: what it is on the left, its control on the right.
pub fn row(label: impl Into<String>, about: Option<String>, control: Html) -> Html {
    html! {
        <div class="settings-row">
            <div>
                <div class="settings-row-label">{ label_text(&label.into()) }</div>
                if let Some(about) = about { <div class="settings-row-desc">{ about }</div> }
            </div>
            <div class="settings-row-control">{ control }</div>
        </div>
    }
}

pub fn switch(label: &str, on: bool, disabled: bool, onchange: Callback<bool>) -> Html {
    let onchange = onchange.reform(|e: Event| e.target_unchecked_into::<HtmlInputElement>().checked());
    html! {
        <label class="toggle">
            <input type="checkbox" checked={on} {disabled} {onchange} aria-label={label.to_string()} />
            <span class="toggle-track"><span class="toggle-thumb"></span></span>
        </label>
    }
}

pub fn switch_row(label: String, about: Option<String>, on: bool, disabled: bool, onchange: Callback<bool>) -> Html {
    let control = switch(&label, on, disabled, onchange);
    row(label, about, control)
}

/// A few choices side by side, from `(value, label)`.
pub fn segments(label: &str, choices: &[(&'static str, String)], current: &str, onpick: Callback<String>) -> Html {
    html! {
        <div class="st-segments" role="group" aria-label={label.to_string()}>
            { for choices.iter().map(|(value, label)| {
                let (value, on) = (*value, *value == current);
                let onclick = onpick.reform(move |_: MouseEvent| value.to_string());
                html! {
                    <button type="button" class={on.then_some("is-on")} aria-pressed={on.to_string()} {onclick}>{ label }</button>
                }
            }) }
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct NumberProps {
    pub value: f64,
    pub min: f64,
    pub max: f64,
    #[prop_or(1.0)]
    pub step: f64,
    pub label: String,
    #[prop_or_default]
    pub unit: String,
    #[prop_or_default]
    pub disabled: bool,
    #[prop_or_default]
    pub id: Option<AttrValue>,
    /// Called on Enter or on leaving the input, with a number between `min` and `max`.
    pub on_save: Callback<f64>,
}

/// A number that saves itself.
#[function_component(NumberInput)]
pub fn number_input(props: &NumberProps) -> Html {
    let onchange = {
        let (value, min, max, on_save) = (props.value, props.min, props.max, props.on_save.clone());
        Callback::from(move |e: Event| {
            let input: HtmlInputElement = e.target_unchecked_into();
            let typed = input.value().trim().parse::<f64>().ok().filter(|n| n.is_finite());
            let next = typed.map_or(value, |n| n.clamp(min, max));
            input.set_value(&next.to_string());
            if next != value {
                on_save.emit(next);
            }
        })
    };
    html! {
        <span class="st-number">
            <input type="number" class="input" id={props.id.clone()} value={props.value.to_string()}
                min={props.min.to_string()} max={props.max.to_string()} step={props.step.to_string()}
                aria-label={props.label.clone()} disabled={props.disabled} {onchange} />
            if !props.unit.is_empty() { <span class="pm-unit">{ props.unit.clone() }</span> }
        </span>
    }
}

// Lists

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Plain,
    Good,
    Bad,
}

pub fn chip(text: impl Into<String>, tone: Tone) -> Html {
    let tone = match tone {
        Tone::Plain => None,
        Tone::Good => Some("is-good"),
        Tone::Bad => Some("is-bad"),
    };
    html! { <span class={classes!("pm-chip", "st-chip", tone)}>{ text.into() }</span> }
}

/// One entry of a list: icon or initial, title with chips, a line about it, and its buttons.
pub fn item(lead: Html, title: Html, about: Html, actions: Html) -> Html {
    html! {
        <div class="st-item">
            { lead }
            <div class="st-item-text">
                <div class="st-item-title">{ title }</div>
                <div class="st-item-about">{ about }</div>
            </div>
            <div class="st-item-actions">{ actions }</div>
        </div>
    }
}

pub fn lead_icon(icon: &str) -> Html {
    html! { <span class="st-lead"><i class={format!("ph {icon}")}></i></span> }
}

/// A podcast's artwork.
pub fn cover(artwork: Option<&str>) -> Html {
    html! {
        <FallbackImage size={Some(96)} src={artwork.unwrap_or_default().to_string()} alt="" class="st-lead st-lead--cover" />
    }
}

/// The first letter of a name, in a circle.
pub fn lead_initial(name: &str) -> Html {
    let initial: String = name.trim().chars().take(1).flat_map(char::to_uppercase).collect();
    html! { <span class="st-lead st-lead--round" aria-hidden="true">{ initial }</span> }
}

pub fn icon_button(icon: &str, label: String, disabled: bool, onclick: Callback<MouseEvent>) -> Html {
    html! {
        <button type="button" class="pm-icon-btn" title={label.clone()} aria-label={label} {disabled} {onclick}>
            <i class={format!("ph {icon}")}></i>
        </button>
    }
}

/// Copies `text`, and says so.
pub fn copy_button(label: String, copied: String, text: String) -> Html {
    let onclick = Callback::from(move |_: MouseEvent| {
        if let Some(window) = web_sys::window() {
            let _ = window.navigator().clipboard().write_text(&text);
        }
        say(copied.clone());
    });
    icon_button("ph-copy", label, false, onclick)
}

pub fn loading() -> Html {
    html! { <div class="st-empty"><i class="ph ph-spinner animate-spin"></i></div> }
}

pub fn empty(icon: &str, text: String) -> Html {
    html! { <div class="st-empty"><i class={format!("ph {icon}")}></i><span>{ text }</span></div> }
}

/// A heading inside a card, with an optional line about it and controls at its end.
pub fn heading(title: impl Into<String>, about: Option<String>, actions: Html) -> Html {
    html! {
        <div class="st-heading">
            <div>
                <h3>{ label_text(&title.into()) }</h3>
                if let Some(about) = about { <p>{ about }</p> }
            </div>
            <div class="st-heading-actions">{ actions }</div>
        </div>
    }
}

/// The add button at the end of a heading or list.
pub fn add_button(label: String, onclick: Callback<MouseEvent>) -> Html {
    html! {
        <button type="button" class="pm-btn pm-btn--sm" {onclick}><i class="ph ph-plus"></i>{ label.trim().to_string() }</button>
    }
}

/// What a card is for, with its main button.
pub fn toolbar(about: String, actions: Html) -> Html {
    html! { <div class="st-toolbar"><p>{ about }</p>{ actions }</div> }
}

/// A setting that saves as soon as it's changed.
#[derive(Clone, PartialEq)]
pub struct Saved<T> {
    /// None until loaded.
    pub value: Option<T>,
    pub set: Callback<T>,
}

/// Loads a setting once signed in. A change shows right away, and goes back if saving fails. `done`
/// is said after saving, for controls that don't show it themselves.
#[hook]
pub fn use_saved<T, R, Get, GetFuture, Put, PutFuture>(get: Get, put: Put, done: Option<String>) -> Saved<T>
where
    T: Clone + PartialEq + 'static,
    Get: Fn(String, String, i32) -> GetFuture + 'static,
    GetFuture: Future<Output = Result<T, anyhow::Error>> + 'static,
    Put: Fn(String, String, i32, T) -> PutFuture + 'static,
    PutFuture: Future<Output = Result<R, anyhow::Error>> + 'static,
{
    let (i18n, _) = use_translation();
    let account = use_account();
    let value = use_state(|| None::<T>);
    {
        let value = value.clone();
        use_effect_with(account.clone(), move |account| {
            if let Some((server, key, user_id)) = account.clone() {
                let found = get(server, key, user_id);
                spawn_local(async move {
                    match found.await {
                        Ok(found) => value.set(Some(found)),
                        Err(e) => log::error!("Failed to load a setting: {e}"),
                    }
                });
            }
        });
    }
    let set = {
        let (value, failed) = (value.clone(), i18n.t("settings_ui.save_failed"));
        Callback::from(move |next: T| {
            let Some((server, key, user_id)) = account.clone() else { return };
            let before = (*value).clone();
            value.set(Some(next.clone()));
            let sent = put(server, key, user_id, next);
            let (value, done, failed) = (value.clone(), done.clone(), failed.clone());
            spawn_local(async move {
                match sent.await {
                    Ok(_) => {
                        if let Some(done) = done {
                            say(done);
                        }
                    }
                    Err(e) => {
                        value.set(before);
                        say_failed(&failed, e);
                    }
                }
            });
        })
    };
    Saved { value: (*value).clone(), set }
}

impl<T: Clone + 'static> Saved<T> {
    /// One part of a setting that is saved as a whole.
    pub fn map<P: 'static>(&self, get: fn(&T) -> P, change: fn(&mut T, P)) -> Saved<P> {
        let (now, save) = (self.value.clone(), self.set.clone());
        let set = Callback::from(move |part: P| {
            if let Some(mut wanted) = now.clone() {
                change(&mut wanted, part);
                save.emit(wanted);
            }
        });
        Saved { value: self.value.as_ref().map(get), set }
    }
}

impl Saved<bool> {
    pub fn switch_row(&self, label: String, about: Option<String>) -> Html {
        switch_row(label, about, self.value == Some(true), self.value.is_none(), self.set.clone())
    }
}

impl Saved<String> {
    /// A select, or a spinner until its value is known.
    pub fn select(&self, label: &str, choices: &[(&'static str, String)]) -> Html {
        let Some(current) = &self.value else { return html! { <i class="ph ph-spinner animate-spin"></i> } };
        let onchange = self.set.reform(|e: Event| e.target_unchecked_into::<HtmlSelectElement>().value());
        html! {
            <select class="select" aria-label={label.to_string()} {onchange}>
                { options(choices.iter().map(|(value, name)| (*value, name.clone())), current) }
            </select>
        }
    }

    pub fn select_row(&self, label: String, about: Option<String>, choices: &[(&'static str, String)]) -> Html {
        let control = self.select(&label, choices);
        row(label, about, control)
    }
}

/// A question to ask before `run`.
#[derive(Clone, PartialEq)]
pub struct Question {
    pub message: String,
    /// What the button that goes ahead says.
    pub action: String,
    pub run: Callback<()>,
}

/// `(ask, dialog)`: `ask` opens the question in the dialog, which the component has to render.
#[hook]
pub fn use_question() -> (Callback<Question>, Html) {
    let asking = use_state(|| None::<Question>);
    let ask = {
        let asking = asking.clone();
        Callback::from(move |question| asking.set(Some(question)))
    };
    let dialog = match (*asking).clone() {
        Some(Question { message, action, run }) => html! {
            <ConfirmModal title={action.clone()} message={Some(AttrValue::from(message))} confirm_label={action} danger=true
                icon={Some(AttrValue::Static("ph-trash"))}
                on_confirm={let asking = asking.clone(); Callback::from(move |_: ()| { asking.set(None); run.emit(()); })}
                on_close={Callback::from(move |_: ()| asking.set(None))} />
        },
        None => html! {},
    };
    (ask, dialog)
}
