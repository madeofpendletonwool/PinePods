use crate::components::clips::{date_text, now};
use crate::components::context::{AppState, NotificationState};
use crate::components::i18n::use_translation;
use crate::components::labels::creds;
use crate::components::listening_notes::error;
use crate::components::modal::{ConfirmModal, Modal, ModalSize};
use crate::requests::notes_req::{call_get_shared_clips, call_share_clip, call_unshare_clip, Note};
use crate::requests::notify::toast_info;
use wasm_bindgen_futures::spawn_local;
use web_sys::HtmlSelectElement;
use yew::prelude::*;
use yewdux::prelude::*;

#[derive(Clone, PartialEq)]
enum Open {
    Remove(i32),
    Expiry(i32),
}

/// The links of the user's clips, below those of whole episodes.
#[function_component(SharedClips)]
pub fn shared_clips() -> Html {
    let (i18n, _) = use_translation();
    let clips = use_state(Vec::<Note>::new);
    let open = use_state(|| None::<Open>);
    // Days the link gets; None for no end.
    let days = use_state(|| Some(60i64));
    let busy = use_state(|| false);
    let refresh = use_state(|| 0u32);

    // On a page opened directly, the sign-in is restored after this is shown.
    let signed_in = use_selector(|s: &AppState| s.auth_details.is_some());
    {
        let clips = clips.clone();
        use_effect_with((*signed_in, *refresh), move |_| {
            if let Some((server, api_key, _)) = creds() {
                spawn_local(async move {
                    match call_get_shared_clips(&server, &api_key, now()).await {
                        Ok(found) => clips.set(found),
                        Err(e) => error(e.to_string()),
                    }
                });
            }
        });
    }

    let close = {
        let open = open.clone();
        Callback::from(move |_: ()| open.set(None))
    };
    let done = {
        let (open, busy, refresh) = (open.clone(), busy.clone(), refresh.clone());
        Callback::from(move |result: Result<Note, String>| {
            if let Err(e) = result {
                error(e);
            }
            busy.set(false);
            open.set(None);
            refresh.set(*refresh + 1);
        })
    };
    let dialog = match (*open).clone() {
        None => html! {},
        Some(Open::Remove(id)) => {
            let on_confirm = Callback::from(move |_| {
                let Some((server, api_key, _)) = creds() else { return };
                let done = done.clone();
                spawn_local(async move { done.emit(call_unshare_clip(&server, &api_key, id).await.map_err(|e| e.to_string())) });
            });
            html! {
                <ConfirmModal title={i18n.t("shared_links.delete_link")}
                    message={Some(AttrValue::from(i18n.t("shared_links.delete_link_confirm")))}
                    confirm_label={i18n.t("shared_links.delete")}
                    cancel_label={Some(AttrValue::from(i18n.t("shared_links.cancel")))}
                    icon={Some(AttrValue::Static("ph-link-break"))} danger=true {on_confirm} on_close={close} />
            }
        }
        Some(Open::Expiry(id)) => {
            let on_save = {
                let (busy, days) = (busy.clone(), *days);
                Callback::from(move |_: MouseEvent| {
                    let Some((server, api_key, _)) = creds() else { return };
                    busy.set(true);
                    let done = done.clone();
                    // It's shared already, so a private feed was confirmed then.
                    spawn_local(async move { done.emit(call_share_clip(&server, &api_key, id, days, true).await.map_err(|e| e.to_string())) });
                })
            };
            let on_days = {
                let days = days.clone();
                Callback::from(move |e: Event| days.set(e.target_unchecked_into::<HtmlSelectElement>().value().parse().ok()))
            };
            let lasts = |value: &'static str, label: String| {
                html! { <option {value} selected={days.map(|d| d.to_string()).unwrap_or_default() == value}>{ label }</option> }
            };
            let count = |n: &str| i18n.t("clips.days").replace("{count}", n);
            let on_cancel = {
                let close = close.clone();
                Callback::from(move |_: MouseEvent| close.emit(()))
            };
            html! {
                <Modal title={i18n.t("shared_links.change_end")} icon={Some(AttrValue::Static("ph-calendar-plus"))}
                    size={ModalSize::Sm} on_close={close}
                    footer={html! {
                        <>
                            <button type="button" class="pm-btn pm-btn--ghost" onclick={on_cancel}>{ i18n.t("shared_links.cancel") }</button>
                            <button type="button" class="pm-btn pm-btn--primary" onclick={on_save} disabled={*busy}>
                                <i class="ph ph-check"></i>{ i18n.t("common.save") }
                            </button>
                        </>
                    }}>
                    <label class="pm-field">
                        <span class="pm-label">{ i18n.t("shared_links.works_for") }</span>
                        <select class="select" onchange={on_days}>
                            { lasts("7", count("7")) }
                            { lasts("30", count("30")) }
                            { lasts("60", count("60")) }
                            { lasts("365", i18n.t("clips.a_year")) }
                            { lasts("", i18n.t("clips.no_end")) }
                        </select>
                    </label>
                </Modal>
            }
        }
    };

    let server = creds().map(|c| c.0).unwrap_or_default();
    let copied = i18n.t("shared_links.link_copied");
    let row = |clip: &Note| {
        let Some(link) = &clip.share else { return html! {} };
        let (id, address) = (clip.note_id, link.address(&server));
        let show = |which: Open| {
            let open = open.clone();
            Callback::from(move |_: MouseEvent| open.set(Some(which.clone())))
        };
        let on_copy = {
            let (address, copied) = (address.clone(), copied.clone());
            Callback::from(move |_: MouseEvent| {
                if let Some(window) = web_sys::window() {
                    let _ = window.navigator().clipboard().write_text(&address);
                }
                toast_info(&Dispatch::<NotificationState>::global(), copied.clone());
            })
        };
        let small = "margin-top:0;margin-bottom:0;";
        html! {
            <tr class="table-row border-b" key={id}>
                <td class="px-6 py-4">
                    <a href={address} target="_blank" rel="noopener noreferrer" class="font-semibold hover:underline">{ clip.title.clone().unwrap_or_default() }</a>
                    <div class="settings-row-desc">{ clip.episode_title.clone().unwrap_or_default() }</div>
                </td>
                <td class="px-6 py-4">{ clip.podcast_name.clone().unwrap_or_default() }</td>
                <td class="px-6 py-4">{ link.expires_at.map(date_text).unwrap_or_else(|| i18n.t("clips.no_end")) }</td>
                <td class="px-6 py-4">
                    <div class="flex items-center gap-2">
                        <button type="button" onclick={on_copy} class="settings-button text-xs font-bold h-8 px-3 rounded" style={small}>{ i18n.t("shared_links.copy_link") }</button>
                        // The server only renews links of episodes still in the library.
                        if clip.available {
                            <button type="button" onclick={show(Open::Expiry(id))} class="settings-button text-xs font-bold h-8 px-3 rounded" style={small}>{ i18n.t("shared_links.change_end") }</button>
                        }
                        <button type="button" onclick={show(Open::Remove(id))} class="download-button text-xs font-bold h-8 px-3 rounded" style={small}>{ i18n.t("shared_links.delete") }</button>
                    </div>
                </td>
            </tr>
        }
    };

    html! {
        <>
            { dialog }
            <div class="settings-section-subhead">{ i18n.t("shared_links.clips") }</div>
            <div class="relative overflow-x-auto">
                <table class="w-full text-sm text-left rtl:text-right">
                    <thead class="text-xs uppercase table-header">
                        <tr>
                            <th scope="col" class="px-6 py-3">{ i18n.t("shared_links.clip") }</th>
                            <th scope="col" class="px-6 py-3">{ i18n.t("shared_links.podcast") }</th>
                            <th scope="col" class="px-6 py-3">{ i18n.t("shared_links.expires") }</th>
                            <th scope="col" class="px-6 py-3">{ i18n.t("shared_links.actions") }</th>
                        </tr>
                    </thead>
                    <tbody>
                        if clips.is_empty() {
                            <tr class="table-row border-b">
                                <td colspan="4" class="px-6 py-4 text-center">{ i18n.t("shared_links.no_clip_links") }</td>
                            </tr>
                        } else {
                            { for clips.iter().map(row) }
                        }
                    </tbody>
                </table>
            </div>
        </>
    }
}
