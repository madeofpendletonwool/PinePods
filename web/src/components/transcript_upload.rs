//! Uploading, replacing and removing a user's own transcript of an episode.

use crate::components::context::{AppState, NotificationState};
use crate::components::i18n::use_translation;
use crate::components::modal::ConfirmModal;
use crate::requests::pod_req::{call_remove_uploaded_transcript, call_upload_transcript, StoredTranscript, Transcript};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yewdux::prelude::*;

pub const UPLOAD_REL: &str = "upload";
const ACCEPT: &str = ".txt,.vtt,.srt,text/plain,text/vtt,application/x-subrip";

/// The entry that shows the user's uploaded transcript next to the feed's and the AI one. Without
/// times it is plain text, never markup.
pub fn uploaded_transcript_entry(episode_id: i32, uploaded: &StoredTranscript) -> Transcript {
    let timed = uploaded.segments.is_some();
    Transcript {
        url: format!("pinepods-internal://transcript/upload/{}", episode_id),
        mime_type: if timed { "application/srt" } else { "text/plain" }.to_string(),
        language: None,
        rel: Some(UPLOAD_REL.to_string()),
    }
}

pub fn is_upload(transcript: &Transcript) -> bool {
    transcript.rel.as_deref() == Some(UPLOAD_REL)
}

/// Controls for a user's own transcript. `dialogs` holds the file input and the question before
/// removing, and has to stay mounted while the buttons come and go.
pub struct TranscriptUpload {
    pub busy: bool,
    pub pick: Callback<MouseEvent>,
    pub ask_remove: Callback<MouseEvent>,
    pub dialogs: Html,
}

/// `on_change` gets the transcript now stored, None once removed.
#[hook]
pub fn use_transcript_upload(
    episode_id: i32,
    server_name: String,
    api_key: String,
    on_change: Callback<Option<StoredTranscript>>,
) -> TranscriptUpload {
    let (i18n, _) = use_translation();
    let user_id = use_selector(|s: &AppState| s.user_details.as_ref().map(|u| u.UserID));
    let user_id = *user_id;
    let input = use_node_ref();
    let busy = use_state(|| false);
    let confirming = use_state(|| false);

    let pick = {
        let input = input.clone();
        Callback::from(move |_: MouseEvent| {
            if let Some(el) = input.cast::<web_sys::HtmlInputElement>() {
                el.click();
            }
        })
    };
    let on_file = {
        let (server_name, api_key) = (server_name.clone(), api_key.clone());
        let (busy, on_change) = (busy.clone(), on_change.clone());
        let done = i18n.t("episode.transcript_uploaded");
        let failed = i18n.t("episode.transcript_upload_failed");
        Callback::from(move |e: Event| {
            let Some(el) = e.target().and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()) else { return };
            let file = el.files().and_then(|f| f.get(0));
            // So the same file can be picked again.
            el.set_value("");
            let (Some(file), Some(user_id)) = (file, user_id) else { return };
            let (server_name, api_key) = (server_name.clone(), api_key.clone());
            let (busy, on_change, done, failed) = (busy.clone(), on_change.clone(), done.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                let result = call_upload_transcript(&server_name, &api_key, user_id, episode_id, &file).await;
                busy.set(false);
                Dispatch::<NotificationState>::global().reduce_mut(|s| match &result {
                    Ok(_) => s.info_message = Some(done),
                    Err(e) => s.error_message = Some(format!("{}: {}", failed, e)),
                });
                if let Ok(stored) = result {
                    on_change.emit(Some(stored));
                }
            });
        })
    };
    let ask = { let confirming = confirming.clone(); Callback::from(move |_: MouseEvent| confirming.set(true)) };
    let close = { let confirming = confirming.clone(); Callback::from(move |_| confirming.set(false)) };
    let remove = {
        let (server_name, api_key) = (server_name.clone(), api_key.clone());
        let (busy, confirming, on_change) = (busy.clone(), confirming.clone(), on_change.clone());
        let failed = i18n.t("episode.transcript_remove_failed");
        Callback::from(move |_| {
            let Some(user_id) = user_id else { return };
            let (server_name, api_key) = (server_name.clone(), api_key.clone());
            let (busy, confirming, on_change, failed) = (busy.clone(), confirming.clone(), on_change.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                let result = call_remove_uploaded_transcript(&server_name, &api_key, user_id, episode_id).await;
                busy.set(false);
                confirming.set(false);
                match result {
                    Ok(()) => on_change.emit(None),
                    Err(e) => Dispatch::<NotificationState>::global()
                        .reduce_mut(|s| s.error_message = Some(format!("{}: {}", failed, e))),
                }
            });
        })
    };

    let dialogs = html! {
        <>
            <input ref={input} type="file" accept={ACCEPT} style="display:none;" onchange={on_file} aria-label={i18n.t("episode.upload_transcript")} />
            if *confirming {
                <ConfirmModal
                    title={i18n.t("episode.remove_transcript")}
                    message={Some(AttrValue::from(i18n.t("episode.remove_transcript_confirm")))}
                    confirm_label={i18n.t("episode.remove_transcript")}
                    danger={true}
                    busy={*busy}
                    on_confirm={remove}
                    on_close={close}
                />
            }
        </>
    };
    TranscriptUpload { busy: *busy, pick, ask_remove: ask, dialogs }
}
