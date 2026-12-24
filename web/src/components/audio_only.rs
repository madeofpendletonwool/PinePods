//! Playing video episodes without their picture: the podcast's setting and the player's button.

use yew::prelude::*;
use yewdux::prelude::*;

use crate::components::audio::get_actual_duration;
use crate::components::context::{AppState, NotificationState, UIState};
use crate::components::i18n::use_translation;
use crate::requests::episode::Episode;
use crate::requests::inbox_req::{get, send};
use crate::requests::notify::toast_error;
use crate::requests::pod_req::call_get_podcast_id_from_ep;
use serde::{Deserialize, Serialize};

const SOUND_PARAM: &str = "&audio_only=true";

/// The address that sends only a video's sound. Only the server's own copies have one: a file on
/// the feed's host always arrives whole.
pub fn sound_src(src: &str) -> Option<String> {
    (src.contains("/api/data/stream/") && !src.contains("type=youtube")).then(|| format!("{}{SOUND_PARAM}", video_src(src)))
}

/// The address of the video itself.
fn video_src(src: &str) -> String {
    src.replace(SOUND_PARAM, "")
}

#[derive(Serialize, Deserialize)]
struct AudioOnly {
    audio_only: bool,
}

async fn call_get_audio_only(server: &str, api_key: &str, podcast_id: i32) -> anyhow::Result<bool> {
    Ok(get::<AudioOnly>(&format!("{server}/api/data/podcast/{podcast_id}/audio_only"), api_key).await?.audio_only)
}

async fn call_set_audio_only(server: &str, api_key: &str, podcast_id: i32, audio_only: bool) -> anyhow::Result<bool> {
    let url = format!("{server}/api/data/podcast/{podcast_id}/audio_only");
    Ok(send::<_, AudioOnly>("PUT", &url, api_key, &AudioOnly { audio_only }).await?.audio_only)
}

/// Whether this episode's podcast is set to play without the picture. False when it can't be told.
pub async fn plays_audio_only(server: &str, api_key: &str, user_id: i32, episode: &Episode) -> bool {
    if !episode.is_video || episode.is_youtube || episode.episodeid == 0 {
        return false;
    }
    let key = Some(api_key.to_string());
    match call_get_podcast_id_from_ep(server, &key, episode.episodeid, user_id, Some(false)).await {
        Ok(podcast_id) => call_get_audio_only(server, api_key, podcast_id).await.unwrap_or(false),
        Err(_) => false,
    }
}

/// Go on playing the current episode with or without its picture, from the same place.
async fn show_picture(show: bool) {
    let dispatch = Dispatch::<UIState>::global();
    let Some(current) = dispatch.get().currently_playing.clone() else { return };
    let video = video_src(&current.src);
    let mut src = video.clone();
    if !show {
        // The server may still have to take the sound out: play on until it's ready.
        if let Some(sound) = sound_src(&video) {
            if get_actual_duration(&sound).await.is_some() {
                src = sound;
            }
        }
    }
    let media_dispatch = dispatch.clone();
    dispatch.reduce_mut(move |state| {
        let Some(playing) = state.currently_playing.as_mut() else { return };
        // Another episode was started, or the button pressed again, in the meantime.
        if playing.episode_id != current.episode_id || playing.is_video == show {
            return;
        }
        let Some(old) = state.media_element.clone() else { return };
        let old = old.as_media_element().clone();
        let (position, paused, rate) = (old.current_time(), old.paused(), old.playback_rate());
        playing.src = src.clone();
        playing.is_video = show;
        state.set_media_source(src, show, media_dispatch);
        let volume = state.effective_volume();
        if let Some(media) = &state.media_element {
            // What happens at the end belongs to the episode, not the element.
            media.set_onended(old.onended().as_ref());
            // A live stream goes on from now.
            if !crate::components::hls::playing_live() {
                media.set_current_time(position);
            }
            media.set_playback_rate(rate);
            media.set_volume(volume / 100.0);
            if !paused {
                let _ = media.play();
            }
        }
    });
}

/// Turns the picture of the video episode that's playing off and on.
#[function_component(PictureButton)]
pub fn picture_button() -> Html {
    let (i18n, _) = use_translation();
    let playing = use_selector(|s: &UIState| {
        s.currently_playing
            .as_ref()
            .filter(|p| p.episode.is_video && !p.is_youtube && !p.offline)
            .map(|p| p.is_video)
    });
    let busy = use_state(|| false);
    let Some(picture) = *playing else { return html! {} };
    let label = if picture { i18n.t("audio.picture_off") } else { i18n.t("audio.picture_on") };
    let onclick = {
        let busy = busy.clone();
        Callback::from(move |_: MouseEvent| {
            let busy = busy.clone();
            busy.set(true);
            wasm_bindgen_futures::spawn_local(async move {
                show_picture(!picture).await;
                busy.set(false);
            });
        })
    };
    let icon = match (*busy, picture) {
        (true, _) => "ph-spinner animate-spin",
        (false, true) => "ph-video-camera-slash",
        (false, false) => "ph-video-camera",
    };
    html! {
        <button {onclick} class="player-btn" disabled={*busy} title={label.to_string()} aria-label={label.to_string()}>
            <i class={format!("ph {icon}")}></i>
        </button>
    }
}

#[derive(Properties, PartialEq)]
pub struct AudioOnlySettingProps {
    pub podcast_id: i32,
    pub has_video: bool,
}

/// The switch in Podcast Options, for podcasts with video episodes.
#[function_component(AudioOnlySetting)]
pub fn audio_only_setting(props: &AudioOnlySettingProps) -> Html {
    let (i18n, _) = use_translation();
    let auth = use_selector(|s: &AppState| s.auth_details.clone());
    // None until the server has answered; an older one never does.
    let status = use_state(|| None::<bool>);
    let credentials = auth.as_ref().as_ref().and_then(|a| Some((a.server_name.clone(), a.api_key.clone()?)));
    {
        let (status, credentials) = (status.clone(), credentials.clone());
        use_effect_with(props.podcast_id, move |&podcast_id| {
            if let (Some((server, key)), true) = (credentials, podcast_id > 0) {
                wasm_bindgen_futures::spawn_local(async move {
                    status.set(call_get_audio_only(&server, &key, podcast_id).await.ok());
                });
            }
        });
    }
    let Some(enabled) = *status else { return html! {} };
    if !props.has_video && !enabled {
        return html! {};
    }
    let onclick = {
        let podcast_id = props.podcast_id;
        Callback::from(move |_: MouseEvent| {
            let Some((server, key)) = credentials.clone() else { return };
            let status = status.clone();
            wasm_bindgen_futures::spawn_local(async move {
                match call_set_audio_only(&server, &key, podcast_id, !enabled).await {
                    Ok(now) => status.set(Some(now)),
                    Err(e) => toast_error(&Dispatch::<NotificationState>::global(), e.to_string()),
                }
            });
        })
    };
    html! {
        <label class="pm-setting">
            <span class="pm-setting-text">
                <span class="pm-setting-title">{ i18n.t("episodes_layout.audio_only") }</span>
                <span class="pm-setting-desc">{ i18n.t("episodes_layout.audio_only_description") }</span>
            </span>
            <span class="toggle">
                <input type="checkbox" id="audio_only" checked={enabled} {onclick} />
                <span class="toggle-track"><span class="toggle-thumb"></span></span>
            </span>
        </label>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    #[wasm_bindgen_test]
    fn only_the_servers_videos_have_a_sound_address() {
        let video = "https://pods.example.com/api/data/stream/5?api_key=k&user_id=2";
        let sound = sound_src(video).unwrap();
        assert_eq!(sound, format!("{video}&audio_only=true"));
        assert_eq!(sound_src(&sound), Some(sound.clone()));
        assert_eq!(video_src(&sound), video);
        assert_eq!(sound_src("https://cdn.example.com/ep5.mp4"), None);
        assert_eq!(sound_src(&format!("{video}&type=youtube")), None);
    }
}
