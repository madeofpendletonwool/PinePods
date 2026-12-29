//! Downloading episodes to the server: whether the admin allows it, and the question asked
//! before a long list starts.

use crate::components::context::{AppState, NotificationState};
use crate::components::i18n::{use_translation, I18n};
use crate::components::modal::ConfirmModal;
use crate::requests::pod_req::{call_bulk_download_episodes, BulkEpisodeActionRequest};
use crate::requests::setting_reqs::call_download_status;
use yew::prelude::*;
use yewdux::prelude::*;

/// More episodes than this are confirmed first.
const CONFIRM_FROM: usize = 10;

/// 128 kbit/s, the most common rate for podcasts.
const TYPICAL_BYTES_PER_SECOND: f64 = 16_000.0;

/// Stands in for episodes whose feed gives no length.
const ASSUMED_SECONDS: f64 = 45.0 * 60.0;

/// The admin's switch, as the server last reported it. On until it says otherwise.
#[derive(Clone, PartialEq, Store)]
pub struct ServerDownloads {
    pub enabled: bool,
    asked_for: Option<String>,
}

impl Default for ServerDownloads {
    fn default() -> Self {
        Self { enabled: true, asked_for: None }
    }
}

/// Whether episodes can be downloaded to the server.
#[hook]
pub fn use_server_downloads() -> bool {
    let auth = use_selector(|s: &AppState| {
        s.auth_details.as_ref().and_then(|a| Some((a.server_name.clone(), a.api_key.clone()?)))
    });
    let state = use_store_value::<ServerDownloads>();
    use_effect_with(auth, |auth| {
        if let Some((server, key)) = (**auth).clone() {
            let store = Dispatch::<ServerDownloads>::global();
            if store.get().asked_for.as_ref() != Some(&server) {
                store.reduce_mut(|s| s.asked_for = Some(server.clone()));
                wasm_bindgen_futures::spawn_local(async move {
                    if let Ok(enabled) = call_download_status(server, key).await {
                        store.reduce_mut(|s| s.enabled = enabled);
                    }
                });
            }
        }
    });
    state.enabled
}

/// What downloading a list to the server comes to.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct DownloadSize {
    pub count: usize,
    pub bytes: f64,
}

impl DownloadSize {
    /// From the length in seconds of each episode that isn't on the server yet.
    pub fn of(durations: impl IntoIterator<Item = i32>) -> Self {
        durations.into_iter().fold(Self::default(), |size, seconds| Self {
            count: size.count + 1,
            bytes: size.bytes
                + TYPICAL_BYTES_PER_SECOND * if seconds > 0 { f64::from(seconds) } else { ASSUMED_SECONDS },
        })
    }

    /// Scaled up to `count` episodes, when only some of a podcast's episodes are loaded.
    pub fn grown_to(self, count: usize) -> Self {
        if count <= self.count {
            return self;
        }
        let each = if self.count == 0 { TYPICAL_BYTES_PER_SECOND * ASSUMED_SECONDS } else { self.bytes / self.count as f64 };
        Self { count, bytes: each * count as f64 }
    }

    pub fn needs_confirmation(self) -> bool {
        self.count > CONFIRM_FROM
    }

    pub fn text(self) -> String {
        let (value, unit) = if self.bytes >= 999.5e9 {
            (self.bytes / 1e12, "TB")
        } else if self.bytes >= 999.5e6 {
            (self.bytes / 1e9, "GB")
        } else {
            (self.bytes / 1e6, "MB")
        };
        if unit != "MB" && value < 9.95 { format!("{value:.1} {unit}") } else { format!("{value:.0} {unit}") }
    }

    /// "Download 300 episodes to the server?" and what that takes.
    pub fn question(self, i18n: &I18n) -> (String, String) {
        let fill = |key: &str| i18n.t(key).replace("{count}", &self.count.to_string()).replace("{size}", &self.text());
        (fill("server_downloads.confirm_title"), fill("server_downloads.confirm_message"))
    }
}

#[derive(Properties, PartialEq)]
pub struct BulkServerDownloadProps {
    pub episode_ids: Vec<i32>,
    pub size: DownloadSize,
    pub on_done: Callback<()>,
}

/// The "Download to server" button of a selection bar. Asks first when the list is long;
/// not there when the admin has turned server downloads off.
#[function_component(BulkServerDownload)]
pub fn bulk_server_download(props: &BulkServerDownloadProps) -> Html {
    let (i18n, _) = use_translation();
    let enabled = use_server_downloads();
    let asking = use_state(|| false);
    let state = use_store_value::<AppState>();
    if !enabled {
        return html! {};
    }

    let start = {
        let ids = props.episode_ids.clone();
        let on_done = props.on_done.clone();
        let asking = asking.clone();
        Callback::from(move |_: ()| {
            asking.set(false);
            let Some((server, key, user_id)) = state
                .auth_details
                .as_ref()
                .and_then(|a| Some((a.server_name.clone(), a.api_key.clone(), state.user_details.as_ref()?.UserID)))
            else {
                return;
            };
            let request =
                BulkEpisodeActionRequest { episode_ids: ids.clone(), user_id, is_youtube: None, position: None };
            let on_done = on_done.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let result = call_bulk_download_episodes(&server, &key, &request).await;
                let ok = result.is_ok();
                Dispatch::<NotificationState>::global().reduce_mut(|s| match result {
                    Ok(message) => s.info_message = Some(message),
                    Err(e) => s.error_message = Some(format!("Error: {e}")),
                });
                if ok {
                    on_done.emit(());
                }
            });
        })
    };
    let onclick = {
        let asking = asking.clone();
        let start = start.clone();
        let size = props.size;
        Callback::from(move |_: MouseEvent| if size.needs_confirmation() { asking.set(true) } else { start.emit(()) })
    };
    let (title, message) = props.size.question(&i18n);
    html! {
        <>
            <button {onclick} class="btn btn-secondary">
                <i class="ph ph-cloud-arrow-down"></i>
                { i18n.t("server_downloads.download_to_server") }
            </button>
            if *asking {
                <ConfirmModal
                    {title}
                    message={Some(AttrValue::from(message))}
                    confirm_label={i18n.t("server_downloads.confirm")}
                    icon={Some(AttrValue::Static("ph-cloud-arrow-down"))}
                    on_confirm={start}
                    on_close={let asking = asking.clone(); Callback::from(move |_: ()| asking.set(false))}
                />
            }
        </>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_counted_and_sized() {
        let size = DownloadSize::of([3600; 300]);
        assert_eq!((size.count, size.text().as_str()), (300, "17 GB"));
        assert_eq!(DownloadSize::of([600]).text(), "10 MB");
        assert_eq!(DownloadSize::of([3600; 40]).text(), "2.3 GB");
        assert!(DownloadSize::of([0]).bytes > 0.0);
    }

    #[test]
    fn only_long_lists_are_confirmed() {
        assert!(!DownloadSize::of([60; CONFIRM_FROM]).needs_confirmation());
        assert!(DownloadSize::of([60; CONFIRM_FROM + 1]).needs_confirmation());
    }

    #[test]
    fn episodes_that_are_not_loaded_still_count() {
        let size = DownloadSize::of([3600; 100]).grown_to(700);
        assert_eq!((size.count, size.text().as_str()), (700, "40 GB"));
        assert_eq!(DownloadSize::of([3600; 5]).grown_to(2).count, 5);
        assert!(DownloadSize::default().grown_to(3).bytes > 0.0);
    }
}
