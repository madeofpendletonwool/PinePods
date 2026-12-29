//! Settings: downloads kept on the server, and the files written beside them (#451/#533/#658).

use super::ui::use_saved;
use crate::components::i18n::use_translation;
use crate::components::server_downloads::ServerDownloads;
use crate::requests::setting_reqs::{
    call_download_status, call_enable_disable_downloads, call_get_download_metadata_settings,
    call_set_download_metadata_settings, DownloadMetadataSettings as Files,
};
use yew::prelude::*;

#[function_component(DownloadSettings)]
pub fn download_settings() -> Html {
    let (i18n, _) = use_translation();
    let downloads = use_saved(
        |server, key, _| call_download_status(server, key),
        // The server flips it.
        |server, key, _, on: bool| async move {
            let saved = call_enable_disable_downloads(server, key).await;
            if saved.is_ok() {
                yewdux::Dispatch::<ServerDownloads>::global().reduce_mut(|s| s.enabled = on);
            }
            saved
        },
        None,
    );
    let files = use_saved(
        |server, key, _| call_get_download_metadata_settings(server, key),
        |server, key, _, files: Files| async move { call_set_download_metadata_settings(server, key, &files).await },
        None,
    );
    let file_switch = |name: &str, about: bool, get: fn(&Files) -> bool, set: fn(&mut Files, bool)| {
        let about = about.then(|| i18n.t(&format!("download_settings.{name}_description")));
        files.map(get, set).switch_row(i18n.t(&format!("download_settings.{name}_label")), about)
    };
    let format = files.map(|f| f.metadata_format.clone(), |f, format| f.metadata_format = format);
    html! {
        <>
            { downloads.switch_row(i18n.t("download_settings.enable_server_downloads"), None) }
            if files.value.as_ref().is_none_or(|f| f.track_numbers.is_some()) {
                { file_switch("track_numbers", true, |f| f.track_numbers == Some(true), |f, on| f.track_numbers = Some(on)) }
            }
            { file_switch("folder_cover", true, |f| f.folder_cover, |f, on| f.folder_cover = on) }
            { file_switch("episode_cover", true, |f| f.episode_cover, |f, on| f.episode_cover = on) }
            { file_switch("metadata_sidecar", true, |f| f.metadata_sidecar, |f, on| f.metadata_sidecar = on) }
            // Only about the metadata files.
            if files.value.as_ref().is_some_and(|f| f.metadata_sidecar) {
                { format.select_row(i18n.t("download_settings.metadata_format_label"), None, &[
                    ("json", i18n.t("download_settings.metadata_format_json")),
                    ("xml", i18n.t("download_settings.metadata_format_xml")),
                    ("ffmetadata", i18n.t("download_settings.metadata_format_ffmetadata")),
                    ("both", i18n.t("download_settings.metadata_format_both")),
                ]) }
                { file_switch("metadata_subfolder", false, |f| f.metadata_subfolder, |f, on| f.metadata_subfolder = on) }
            }
        </>
    }
}
