//! The dialog that edits a local podcast episode's title, description, date and artwork.

use std::str::FromStr;

use chrono::{NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use web_sys::{HtmlInputElement, HtmlTextAreaElement};
use yew::prelude::*;
use yewdux::prelude::*;

use crate::components::context::{AppState, NotificationState, UserPreferencesState};
use crate::components::gen_funcs::{format_error_message, parse_date};
use crate::components::i18n::use_translation;
use crate::components::modal::Modal;
use crate::requests::episode_details_req::{
    call_get_episode_details, call_reset_episode_details, call_update_episode_details, EpisodeDetails,
    EpisodeDetailsEdit,
};
use crate::requests::notify::{toast_error, toast_success};

const INPUT_DATE: &str = "%Y-%m-%dT%H:%M";

/// The form's fields, as typed.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct EditForm {
    pub title: String,
    pub description: String,
    pub date: String,
    pub artwork: String,
}

impl EditForm {
    pub fn new(details: &EpisodeDetails, user_tz: &Option<String>) -> Self {
        EditForm {
            title: details.title.clone(),
            description: details.description.clone(),
            date: parse_date(&details.pub_date, user_tz).format(INPUT_DATE).to_string(),
            artwork: details.artwork_url.clone(),
        }
    }

    /// What changed since `original`, to send to the server. Unchanged fields stay out, so they
    /// aren't marked as edited.
    pub fn changes(&self, original: &EditForm, user_tz: &Option<String>) -> EpisodeDetailsEdit {
        let changed = |new: &str, old: &str| (new.trim() != old.trim()).then(|| new.trim().to_string());
        EpisodeDetailsEdit {
            title: changed(&self.title, &original.title),
            description: changed(&self.description, &original.description),
            pub_date: changed(&self.date, &original.date).and_then(|d| to_utc(&d, user_tz)),
            artwork_url: changed(&self.artwork, &original.artwork),
        }
    }
}

/// A `datetime-local` value in the user's timezone as UTC.
fn to_utc(value: &str, user_tz: &Option<String>) -> Option<String> {
    let naive = NaiveDateTime::parse_from_str(value, INPUT_DATE)
        .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S"))
        .ok()?;
    let tz = user_tz.as_deref().and_then(|tz| Tz::from_str(tz).ok()).unwrap_or(chrono_tz::UTC);
    let utc = tz
        .from_local_datetime(&naive)
        .earliest()
        .map(|d| d.with_timezone(&Utc).naive_utc())
        .unwrap_or(naive);
    Some(utc.format("%Y-%m-%dT%H:%M:%SZ").to_string())
}

#[derive(Properties, PartialEq)]
pub struct EpisodeEditModalProps {
    pub episode_id: i32,
    pub on_close: Callback<()>,
    /// The details as they now are, after a save or reset.
    pub on_saved: Callback<EpisodeDetails>,
}

#[function_component(EpisodeEditModal)]
pub fn episode_edit_modal(props: &EpisodeEditModalProps) -> Html {
    let (i18n, _) = use_translation();
    let auth = use_selector(|s: &AppState| s.auth_details.clone());
    let user_tz = use_selector(|s: &UserPreferencesState| s.user_tz.clone());
    // What the server has, and what's typed. None while loading.
    let original = use_state(|| None::<EpisodeDetails>);
    let form = use_state(EditForm::default);
    let busy = use_state(|| false);

    let credentials = auth
        .as_ref()
        .as_ref()
        .and_then(|a| Some((a.server_name.clone(), a.api_key.clone()?)));

    {
        let original = original.clone();
        let form = form.clone();
        let user_tz = user_tz.clone();
        let on_close = props.on_close.clone();
        let credentials = credentials.clone();
        use_effect_with(props.episode_id, move |&episode_id| {
            if let Some((server, key)) = credentials {
                wasm_bindgen_futures::spawn_local(async move {
                    match call_get_episode_details(&server, &key, episode_id).await {
                        Ok(details) => {
                            form.set(EditForm::new(&details, &user_tz));
                            original.set(Some(details));
                        }
                        Err(e) => {
                            toast_error(&Dispatch::<NotificationState>::global(), format_error_message(&e.to_string()));
                            on_close.emit(());
                        }
                    }
                });
            }
        });
    }

    let before = original.as_ref().map(|d| EditForm::new(d, &user_tz));
    let changes = before.as_ref().map(|b| form.changes(b, &user_tz)).unwrap_or_default();
    let can_save = changes != EpisodeDetailsEdit::default() && !form.title.trim().is_empty() && !*busy;
    let has_edits = original.as_ref().is_some_and(|d| !d.edited.is_empty());

    // Save when given changes, reset without.
    let submit = {
        let busy = busy.clone();
        let on_saved = props.on_saved.clone();
        let episode_id = props.episode_id;
        let saved = i18n.t("episode_edit.saved").to_string();
        let was_reset = i18n.t("episode_edit.reset_done").to_string();
        Callback::from(move |edit: Option<EpisodeDetailsEdit>| {
            let Some((server, key)) = credentials.clone() else { return };
            let (busy, on_saved) = (busy.clone(), on_saved.clone());
            let message = if edit.is_some() { saved.clone() } else { was_reset.clone() };
            busy.set(true);
            wasm_bindgen_futures::spawn_local(async move {
                let result = match &edit {
                    Some(edit) => call_update_episode_details(&server, &key, episode_id, edit).await,
                    None => call_reset_episode_details(&server, &key, episode_id).await,
                };
                let notify = Dispatch::<NotificationState>::global();
                busy.set(false);
                match result {
                    Ok(details) => {
                        toast_success(&notify, message);
                        on_saved.emit(details);
                    }
                    Err(e) => toast_error(&notify, format_error_message(&e.to_string())),
                }
            });
        })
    };

    let onsubmit = {
        let submit = submit.clone();
        let changes = changes.clone();
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            if can_save {
                submit.emit(Some(changes.clone()));
            }
        })
    };
    let input = |set: fn(&mut EditForm, String)| {
        let form = form.clone();
        Callback::from(move |e: InputEvent| {
            let mut next = (*form).clone();
            set(&mut next, e.target_unchecked_into::<HtmlInputElement>().value());
            form.set(next);
        })
    };
    let on_description = {
        let form = form.clone();
        Callback::from(move |e: InputEvent| {
            let mut next = (*form).clone();
            next.description = e.target_unchecked_into::<HtmlTextAreaElement>().value();
            form.set(next);
        })
    };

    let footer = html! {
        <>
            <button type="submit" form="episode-edit-form" class="pm-btn pm-btn--primary" disabled={!can_save}>
                { i18n.t("episode_edit.save") }
            </button>
            if has_edits {
                <button
                    type="button"
                    class="pm-btn"
                    title={i18n.t("episode_edit.reset_hint").to_string()}
                    disabled={*busy}
                    onclick={submit.reform(|_: MouseEvent| None)}
                >
                    { i18n.t("episode_edit.reset") }
                </button>
            }
            <button type="button" class="pm-btn pm-btn--ghost" onclick={props.on_close.reform(|_: MouseEvent| ())}>
                { i18n.t("episode_edit.cancel") }
            </button>
        </>
    };

    html! {
        <Modal
            title={i18n.t("episode_edit.title").to_string()}
            subtitle={Some(AttrValue::from(i18n.t("episode_edit.subtitle").to_string()))}
            icon={Some(AttrValue::Static("ph-pencil-simple"))}
            on_close={props.on_close.clone()}
            dismissible={!*busy}
            footer={Some(footer)}
        >
            if original.is_none() {
                <p class="pm-text"><i class="ph ph-spinner animate-spin"></i></p>
            } else {
                <form id="episode-edit-form" class="pm-body-form" onsubmit={onsubmit}>
                    <div class="pm-field">
                        <label class="pm-label" for="episode-edit-title">{ i18n.t("episode_edit.field_title") }</label>
                        <input
                            id="episode-edit-title"
                            class="input"
                            type="text"
                            maxlength="1000"
                            required={true}
                            value={form.title.clone()}
                            oninput={input(|f, v| f.title = v)}
                        />
                    </div>
                    <div class="pm-field">
                        <label class="pm-label" for="episode-edit-description">{ i18n.t("episode_edit.field_description") }</label>
                        <textarea
                            id="episode-edit-description"
                            class="input"
                            rows="6"
                            value={form.description.clone()}
                            oninput={on_description}
                        />
                    </div>
                    <div class="pm-field">
                        <label class="pm-label" for="episode-edit-date">{ i18n.t("episode_edit.field_date") }</label>
                        <input
                            id="episode-edit-date"
                            class="input"
                            type="datetime-local"
                            required={true}
                            value={form.date.clone()}
                            oninput={input(|f, v| f.date = v)}
                        />
                    </div>
                    <div class="pm-field">
                        <label class="pm-label" for="episode-edit-artwork">{ i18n.t("episode_edit.field_artwork") }</label>
                        <input
                            id="episode-edit-artwork"
                            class="input"
                            type="text"
                            inputmode="url"
                            value={form.artwork.clone()}
                            oninput={input(|f, v| f.artwork = v)}
                        />
                    </div>
                </form>
            }
        </Modal>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    fn details() -> EpisodeDetails {
        EpisodeDetails {
            title: "Track 01".into(),
            description: "".into(),
            pub_date: "2024-01-15T03:30:20".into(),
            artwork_url: "/api/local-media/_artwork/a.jpg".into(),
            edited: vec![],
        }
    }

    #[wasm_bindgen_test]
    fn only_changed_fields_are_sent() {
        let tz = Some("America/New_York".to_string());
        let before = EditForm::new(&details(), &tz);
        assert_eq!(before.date, "2024-01-14T22:30");
        assert_eq!(before.changes(&before, &tz), EpisodeDetailsEdit::default());

        let mut form = before.clone();
        form.title = " The Hobbit, part 1 ".into();
        form.artwork = "".into();
        let edit = form.changes(&before, &tz);
        assert_eq!(edit.title.as_deref(), Some("The Hobbit, part 1"));
        assert_eq!(edit.artwork_url.as_deref(), Some(""));
        assert_eq!((edit.description, edit.pub_date), (None, None));
    }

    #[wasm_bindgen_test]
    fn dates_are_in_the_users_timezone() {
        let tz = Some("America/New_York".to_string());
        assert_eq!(to_utc("1938-10-30T20:00", &tz).as_deref(), Some("1938-10-31T01:00:00Z"));
        assert_eq!(to_utc("1938-10-30T20:00", &None).as_deref(), Some("1938-10-30T20:00:00Z"));
        assert_eq!(to_utc("", &tz), None);
    }
}
