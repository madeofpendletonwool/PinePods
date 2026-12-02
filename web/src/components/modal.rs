//! Shared dialog shell, confirm dialog and one-time-code input.
//!
//! Every popup in the app goes through `Modal` so they share the same overlay,
//! header, footer, Escape handling, scroll lock and phone bottom-sheet layout.

use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlInputElement};
use yew::prelude::*;

#[derive(Clone, Copy, PartialEq, Default)]
pub enum ModalSize {
    /// Confirmations and short prompts.
    Sm,
    /// Forms.
    #[default]
    Md,
    /// Wide content such as tables, editors and option grids.
    Lg,
}

#[derive(Clone, Copy, PartialEq, Default)]
pub enum ModalTone {
    #[default]
    Default,
    Danger,
}

#[derive(Properties, PartialEq)]
pub struct ModalProps {
    pub title: AttrValue,
    #[prop_or_default]
    pub subtitle: Option<AttrValue>,
    /// Phosphor icon class for the header badge, e.g. "ph-user-plus".
    #[prop_or_default]
    pub icon: Option<AttrValue>,
    #[prop_or_default]
    pub tone: ModalTone,
    #[prop_or_default]
    pub size: ModalSize,
    pub on_close: Callback<()>,
    /// Buttons pinned under the scrolling body.
    #[prop_or_default]
    pub footer: Option<Html>,
    /// When false, the overlay and Escape don't close (e.g. mid-request).
    #[prop_or(true)]
    pub dismissible: bool,
    #[prop_or_default]
    pub class: Classes,
    #[prop_or_default]
    pub children: Html,
}

#[function_component(Modal)]
pub fn modal(props: &ModalProps) -> Html {
    let (i18n, _) = crate::components::i18n::use_translation();
    let overlay_ref = use_node_ref();
    // Only a press that starts and ends on the overlay closes, so dragging a
    // text selection out of an input doesn't dismiss the dialog.
    let pressed_overlay = use_mut_ref(|| false);

    {
        let on_close = props.on_close.clone();
        let dismissible = props.dismissible;
        let overlay_ref = overlay_ref.clone();
        use_effect_with(dismissible, move |dismissible| {
            let dismissible = *dismissible;
            let document = web_sys::window().and_then(|w| w.document());
            let listener = document.as_ref().map(|doc| {
                let doc = doc.clone();
                gloo_events::EventListener::new(&doc.clone(), "keydown", move |event| {
                    let Some(key) = event.dyn_ref::<web_sys::KeyboardEvent>() else {
                        return;
                    };
                    if key.key() != "Escape" || !dismissible {
                        return;
                    }
                    // Nested dialogs: only the topmost one closes.
                    let topmost = doc
                        .query_selector_all(".pm-overlay")
                        .ok()
                        .and_then(|list| list.item(list.length().saturating_sub(1)));
                    let mine = overlay_ref.get();
                    if topmost.is_some() && topmost == mine {
                        on_close.emit(());
                    }
                })
            });
            let body = document.and_then(|d| d.body());
            if let Some(body) = &body {
                let _ = body.class_list().add_1("pm-open");
            }
            move || {
                drop(listener);
                if let Some(body) = body {
                    let still_open = body
                        .owner_document()
                        .and_then(|d| d.query_selector(".pm-overlay").ok().flatten())
                        .is_some();
                    if !still_open {
                        let _ = body.class_list().remove_1("pm-open");
                    }
                }
            }
        });
    }

    let on_mousedown = {
        let pressed_overlay = pressed_overlay.clone();
        Callback::from(move |e: MouseEvent| {
            *pressed_overlay.borrow_mut() = is_overlay(&e);
        })
    };
    let on_click = {
        let on_close = props.on_close.clone();
        let dismissible = props.dismissible;
        Callback::from(move |e: MouseEvent| {
            if dismissible && *pressed_overlay.borrow() && is_overlay(&e) {
                on_close.emit(());
            }
        })
    };
    let close = {
        let on_close = props.on_close.clone();
        Callback::from(move |_: MouseEvent| on_close.emit(()))
    };

    let size = match props.size {
        ModalSize::Sm => "pm-dialog--sm",
        ModalSize::Md => "pm-dialog--md",
        ModalSize::Lg => "pm-dialog--lg",
    };
    let tone = matches!(props.tone, ModalTone::Danger).then_some("pm-dialog--danger");

    html! {
        <div class="pm-overlay" ref={overlay_ref} onmousedown={on_mousedown} onclick={on_click}>
            <div
                class={classes!("pm-dialog", size, tone, props.class.clone())}
                role="dialog"
                aria-modal="true"
                aria-label={props.title.clone()}
            >
                <header class="pm-head">
                    if let Some(icon) = &props.icon {
                        <span class="pm-badge" aria-hidden="true">
                            <i class={classes!("ph", icon.to_string())}></i>
                        </span>
                    }
                    <div class="pm-heading">
                        <h2 class="pm-title">{ props.title.clone() }</h2>
                        if let Some(subtitle) = &props.subtitle {
                            <p class="pm-subtitle">{ subtitle.clone() }</p>
                        }
                    </div>
                    if props.dismissible {
                        <button type="button" class="pm-close" onclick={close} aria-label={i18n.t("common.close")}>
                            <i class="ph ph-x"></i>
                        </button>
                    }
                </header>
                <div class="pm-body">
                    { props.children.clone() }
                </div>
                if let Some(footer) = &props.footer {
                    <footer class="pm-foot">{ footer.clone() }</footer>
                }
            </div>
        </div>
    }
}

fn is_overlay(e: &MouseEvent) -> bool {
    e.target_dyn_into::<Element>()
        .map(|t| t.class_list().contains("pm-overlay"))
        .unwrap_or(false)
}

#[derive(Properties, PartialEq)]
pub struct ConfirmModalProps {
    pub title: AttrValue,
    #[prop_or_default]
    pub message: Option<AttrValue>,
    pub confirm_label: AttrValue,
    #[prop_or_default]
    pub cancel_label: Option<AttrValue>,
    #[prop_or_default]
    pub icon: Option<AttrValue>,
    #[prop_or_default]
    pub danger: bool,
    #[prop_or_default]
    pub busy: bool,
    pub on_confirm: Callback<()>,
    pub on_close: Callback<()>,
    /// Extra content under the message (checkboxes, details).
    #[prop_or_default]
    pub children: Html,
}

/// A yes/no question: icon, title, message, cancel + confirm.
#[function_component(ConfirmModal)]
pub fn confirm_modal(props: &ConfirmModalProps) -> Html {
    let (i18n, _) = crate::components::i18n::use_translation();
    let cancel = {
        let on_close = props.on_close.clone();
        Callback::from(move |_: MouseEvent| on_close.emit(()))
    };
    let confirm = {
        let on_confirm = props.on_confirm.clone();
        Callback::from(move |e: MouseEvent| {
            e.prevent_default();
            on_confirm.emit(())
        })
    };
    let icon = props.icon.clone().or_else(|| {
        Some(AttrValue::Static(if props.danger {
            "ph-warning"
        } else {
            "ph-question"
        }))
    });
    let cancel_label = props
        .cancel_label
        .clone()
        .unwrap_or_else(|| AttrValue::from(i18n.t("common.cancel")));

    let footer = html! {
        <>
            <button type="button" class="pm-btn pm-btn--ghost" onclick={cancel}>{ cancel_label }</button>
            <button
                type="button"
                class={classes!("pm-btn", if props.danger { "pm-btn--danger" } else { "pm-btn--primary" })}
                onclick={confirm}
                disabled={props.busy}
            >
                if props.busy { <span class="pm-spinner" aria-hidden="true"></span> }
                { props.confirm_label.clone() }
            </button>
        </>
    };

    html! {
        <Modal
            title={props.title.clone()}
            icon={icon}
            size={ModalSize::Sm}
            tone={if props.danger { ModalTone::Danger } else { ModalTone::Default }}
            on_close={props.on_close.clone()}
            dismissible={!props.busy}
            footer={footer}
        >
            if let Some(message) = &props.message {
                <p class="pm-text">{ message.clone() }</p>
            }
            { props.children.clone() }
        </Modal>
    }
}

#[derive(Properties, PartialEq)]
pub struct OtpInputProps {
    #[prop_or(6)]
    pub length: usize,
    pub value: AttrValue,
    pub on_change: Callback<String>,
    /// Fires once every box is filled, so callers can submit right away.
    #[prop_or_default]
    pub on_complete: Option<Callback<String>>,
    #[prop_or_default]
    pub autofocus: bool,
    #[prop_or_default]
    pub error: bool,
    #[prop_or_default]
    pub disabled: bool,
    #[prop_or_default]
    pub id: Option<AttrValue>,
    #[prop_or_default]
    pub label: Option<AttrValue>,
}

/// One-time code entry drawn as separate digit boxes.
///
/// A single transparent input sits over the boxes, so paste, password-manager
/// and SMS autofill, and backspace behave like a normal field.
#[function_component(OtpInput)]
pub fn otp_input(props: &OtpInputProps) -> Html {
    let input_ref = use_node_ref();
    let focused = use_state(|| false);

    {
        let input_ref = input_ref.clone();
        use_effect_with(props.autofocus, move |autofocus| {
            if *autofocus {
                if let Some(input) = input_ref.cast::<HtmlInputElement>() {
                    let _ = input.focus();
                }
            }
        });
    }

    let oninput = {
        let on_change = props.on_change.clone();
        let on_complete = props.on_complete.clone();
        let length = props.length;
        Callback::from(move |e: InputEvent| {
            let input: HtmlInputElement = e.target_unchecked_into();
            let digits: String = input
                .value()
                .chars()
                .filter(|c| c.is_ascii_digit())
                .take(length)
                .collect();
            input.set_value(&digits);
            on_change.emit(digits.clone());
            if digits.len() == length {
                if let Some(cb) = &on_complete {
                    cb.emit(digits);
                }
            }
        })
    };
    let onfocus = {
        let focused = focused.clone();
        Callback::from(move |_: FocusEvent| focused.set(true))
    };
    let onblur = {
        let focused = focused.clone();
        Callback::from(move |_: FocusEvent| focused.set(false))
    };
    // Keep the caret at the end so typing always fills the next box.
    let onselect = Callback::from(|e: Event| {
        let input: HtmlInputElement = e.target_unchecked_into();
        let end = input.value().len() as u32;
        let _ = input.set_selection_range(end, end);
    });

    let chars: Vec<char> = props.value.chars().collect();
    let active = chars.len().min(props.length - 1);
    let boxes = (0..props.length).map(|i| {
        let ch = chars.get(i).copied();
        let classes = classes!(
            "pm-otp-box",
            ch.is_some().then_some("is-filled"),
            (*focused && i == active).then_some("is-active"),
        );
        html! {
            <span class={classes}>
                { ch.map(|c| c.to_string()).unwrap_or_default() }
            </span>
        }
    });
    // A visual gap in the middle of a 6-digit code makes it easier to read.
    let half = props.length / 2;
    let (first, second): (Vec<_>, Vec<_>) = boxes.enumerate().partition(|(i, _)| *i < half);

    html! {
        <div class={classes!("pm-otp", props.error.then_some("has-error"), props.disabled.then_some("is-disabled"))}>
            <input
                ref={input_ref}
                id={props.id.clone()}
                class="pm-otp-input"
                type="text"
                inputmode="numeric"
                autocomplete="one-time-code"
                pattern="[0-9]*"
                maxlength={props.length.to_string()}
                value={props.value.clone()}
                aria-label={props.label.clone()}
                // readonly rather than disabled, so focus stays put while a code is checked
                readonly={props.disabled}
                {oninput}
                {onfocus}
                {onblur}
                {onselect}
            />
            <div class="pm-otp-group" aria-hidden="true">
                { for first.into_iter().map(|(_, b)| b) }
            </div>
            if props.length > 4 {
                <span class="pm-otp-sep" aria-hidden="true"></span>
            }
            <div class="pm-otp-group" aria-hidden="true">
                { for second.into_iter().map(|(_, b)| b) }
            </div>
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct CopyFieldProps {
    pub value: AttrValue,
    #[prop_or_default]
    pub label: Option<AttrValue>,
    /// Masks the value until revealed (secrets).
    #[prop_or_default]
    pub secret: bool,
}

/// A read-only value with a copy button.
#[function_component(CopyField)]
pub fn copy_field(props: &CopyFieldProps) -> Html {
    let (i18n, _) = crate::components::i18n::use_translation();
    let copied = use_state(|| false);
    let revealed = use_state(|| !props.secret);

    let on_copy = {
        let copied = copied.clone();
        let value = props.value.to_string();
        Callback::from(move |_: MouseEvent| {
            if let Some(window) = web_sys::window() {
                let _ = window.navigator().clipboard().write_text(&value);
            }
            copied.set(true);
            let copied = copied.clone();
            gloo_timers::callback::Timeout::new(1600, move || copied.set(false)).forget();
        })
    };
    let toggle_reveal = {
        let revealed = revealed.clone();
        Callback::from(move |_: MouseEvent| revealed.set(!*revealed))
    };
    let shown = if *revealed {
        props.value.to_string()
    } else {
        "•".repeat(props.value.chars().count().min(32))
    };

    html! {
        <div class="pm-field">
            if let Some(label) = &props.label {
                <span class="pm-label">{ label.clone() }</span>
            }
            <div class="pm-code">
                <code>{ shown }</code>
                if props.secret {
                    <button type="button" class="pm-icon-btn" onclick={toggle_reveal}
                        title={i18n.t(if *revealed { "common.hide" } else { "common.show" })}>
                        <i class={classes!("ph", if *revealed { "ph-eye-slash" } else { "ph-eye" })}></i>
                    </button>
                }
                <button type="button" class={classes!("pm-icon-btn", (*copied).then_some("is-done"))} onclick={on_copy}
                    title={i18n.t("common.copy")}>
                    <i class={classes!("ph", if *copied { "ph-check" } else { "ph-copy" })}></i>
                </button>
            </div>
        </div>
    }
}

/// Strips the trailing colon older strings carry, for use as a row title.
pub fn label_text(s: &str) -> String {
    s.trim_end().trim_end_matches([':', '：']).trim_end().to_string()
}
