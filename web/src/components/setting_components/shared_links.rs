//! Settings: links the user shared, to whole episodes and to clips.

use super::api_keys::date_of;
use super::shared_clips::SharedClips;
use super::ui::{
    copy_button, empty, heading, icon_button, item, lead_icon, loading, say, say_failed, segments, use_account,
};
use crate::components::i18n::use_translation;
use crate::components::modal::{ConfirmModal, Modal, ModalSize};
use crate::requests::setting_reqs::{
    call_delete_shared_link, call_extend_shared_link, call_get_user_shared_links, SharedLink,
};
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;

#[derive(Clone, PartialEq)]
enum Open {
    Delete(String),
    Extend(String),
}

#[function_component(SharedLinks)]
pub fn shared_links() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let links = use_state(|| None::<Vec<SharedLink>>);
    let open = use_state(|| None::<Open>);
    let days = use_state(|| 30i64);
    let busy = use_state(|| false);
    let reload = use_state(|| 0u32);

    {
        let (links, failed) = (links.clone(), i18n.t("shared_links.load_failed"));
        use_effect_with((account.clone(), *reload), move |(account, _)| {
            if let Some((server, key, user_id)) = account.clone() {
                spawn_local(async move {
                    match call_get_user_shared_links(&server, user_id, &key).await {
                        Ok(found) => links.set(Some(found.shared_links)),
                        Err(e) => {
                            say_failed(&failed, e);
                            links.set(Some(Vec::new()));
                        }
                    }
                });
            }
        });
    }

    let on_confirm = {
        let (account, open, days, busy, reload) = (account.clone(), open.clone(), days.clone(), busy.clone(), reload.clone());
        let (deleted, extended, failed) =
            (i18n.t("shared_links.deleted"), i18n.t("shared_links.extended"), i18n.t("shared_links.change_failed"));
        Callback::from(move |_: ()| {
            let (Some((server, key, _)), Some(change)) = (account.clone(), (*open).clone()) else { return };
            let (open, busy, reload, days) = (open.clone(), busy.clone(), reload.clone(), *days);
            let (deleted, extended, failed) = (deleted.clone(), extended.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                let result = match change {
                    Open::Delete(code) => call_delete_shared_link(&server, &code, &key).await.map(|_| deleted),
                    Open::Extend(code) => call_extend_shared_link(&server, &code, days, &key).await.map(|_| extended),
                };
                match result {
                    Ok(done) => say(done),
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(false);
                open.set(None);
                reload.set(*reload + 1);
            });
        })
    };
    let close = {
        let open = open.clone();
        Callback::from(move |_: ()| open.set(None))
    };
    let dialog = match &*open {
        None => html! {},
        Some(Open::Delete(_)) => html! {
            <ConfirmModal title={i18n.t("shared_links.delete_link")}
                message={Some(AttrValue::from(i18n.t("shared_links.delete_link_confirm")))}
                confirm_label={i18n.t("shared_links.delete")} cancel_label={Some(AttrValue::from(i18n.t("shared_links.cancel")))}
                icon={Some(AttrValue::Static("ph-link-break"))} danger=true busy={*busy} {on_confirm} on_close={close} />
        },
        Some(Open::Extend(_)) => {
            let choice = |n: &'static str| (n, i18n.t("clips.days").replace("{count}", n));
            let onpick = {
                let days = days.clone();
                Callback::from(move |n: String| days.set(n.parse().unwrap_or(30)))
            };
            html! {
                <Modal title={i18n.t("shared_links.extend_link")} icon={Some(AttrValue::Static("ph-calendar-plus"))}
                    size={ModalSize::Sm} on_close={close.clone()}
                    footer={html! {
                        <>
                            <button type="button" class="pm-btn pm-btn--ghost" onclick={close.reform(|_: MouseEvent| ())}>{ i18n.t("shared_links.cancel") }</button>
                            <button type="button" class="pm-btn pm-btn--primary" onclick={on_confirm.reform(|_: MouseEvent| ())} disabled={*busy}>
                                { i18n.t("shared_links.extend") }
                            </button>
                        </>
                    }}>
                    <p class="pm-text">{ i18n.t("shared_links.extend_link_description") }</p>
                    { segments(&i18n.t("shared_links.days_to_extend"),
                        &[choice("7"), choice("30"), choice("90"), choice("365")], &days.to_string(), onpick) }
                </Modal>
            }
        }
    };

    let server = account.as_ref().map(|(server, ..)| server.clone()).unwrap_or_default();
    let entry = |link: &SharedLink| {
        let address = format!("{server}/shared_episode/{}", link.share_code);
        let show = |which: Open| {
            let open = open.clone();
            Callback::from(move |_: MouseEvent| open.set(Some(which.clone())))
        };
        let expires = i18n.t("shared_links.expires_on").replace("{date}", &date_of(&link.expiration_date));
        item(
            lead_icon("ph-microphone"),
            html! { <a href={address.clone()} target="_blank" rel="noopener noreferrer">{ &link.episode_title }</a> },
            html! { { format!("{} · {}", link.podcast_name, expires) } },
            html! {
                <>
                    { copy_button(i18n.t("shared_links.copy_link"), i18n.t("shared_links.link_copied"), address) }
                    { icon_button("ph-calendar-plus", i18n.t("shared_links.extend"), false, show(Open::Extend(link.share_code.clone()))) }
                    { icon_button("ph-trash", i18n.t("shared_links.delete"), false, show(Open::Delete(link.share_code.clone()))) }
                </>
            },
        )
    };

    html! {
        <>
            { dialog }
            { heading(i18n.t("shared_links.episodes"), None, html! {}) }
            { match &*links {
                None => loading(),
                Some(links) if links.is_empty() => empty("ph-link", i18n.t("shared_links.no_links")),
                Some(links) => html! { <div class="st-list">{ for links.iter().map(entry) }</div> },
            } }
            <SharedClips />
        </>
    }
}
