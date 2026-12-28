// src/components/setting_components/playback_settings.rs

use super::sponsorblock_settings::SponsorBlockSettings;
use super::ui::{row, use_saved, NumberInput};
use crate::components::i18n::use_translation;
use crate::components::recap::RecapSettings;
use crate::requests::setting_reqs::{
    call_get_auto_complete_seconds, call_get_auto_play_queue, call_get_auto_queue_new_podcasts,
    call_get_default_volume, call_get_queue_add_position, call_update_auto_complete_seconds,
    call_update_auto_play_queue, call_update_auto_queue_new_podcasts, call_update_default_volume,
    call_update_queue_add_position,
};
use anyhow::Error;
use gloo_net::http::Request;
use serde::{Deserialize, Serialize};
use yew::prelude::*;

#[derive(Serialize, Deserialize, Debug)]
pub struct SetPlaybackSpeedRequest {
    pub user_id: i32,
    pub playback_speed: f64,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct GetPlaybackSpeedRequest {
    pub user_id: i32,
    pub podcast_id: Option<i32>,
}

#[derive(Deserialize, Debug)]
struct PlaybackSpeedResponse {
    detail: String,
}

#[derive(Deserialize, Debug)]
struct PlaybackSpeedGetResponse {
    playback_speed: f64,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct SetPlaybackSpeedUserRequest {
    pub user_id: i32,
    pub playback_speed: f64,
}

async fn call_set_user_playback_speed(
    server_name: &String,
    api_key: &Option<String>,
    user_id: i32,
    playback_speed: f64,
) -> Result<String, Error> {
    let url = format!("{}/api/data/user/set_playback_speed", server_name);
    let api_key_ref = api_key
        .as_deref()
        .ok_or_else(|| anyhow::Error::msg("API key is missing"))?;

    let request_data = SetPlaybackSpeedUserRequest {
        user_id,
        playback_speed,
    };

    let request_body = serde_json::to_string(&request_data)
        .map_err(|e| anyhow::Error::msg(format!("Serialization Error: {}", e)))?;

    let response = Request::post(&url)
        .header("Api-Key", api_key_ref)
        .header("Content-Type", "application/json")
        .body(request_body)?
        .send()
        .await?;

    if response.ok() {
        let response_body: PlaybackSpeedResponse =
            response.json().await.map_err(|e| anyhow::Error::new(e))?;
        Ok(response_body.detail)
    } else {
        let error_text = response
            .text()
            .await
            .unwrap_or_else(|_| String::from("Failed to read error message"));
        Err(anyhow::Error::msg(format!(
            "Failed to set playback speed: {} - {}",
            response.status_text(),
            error_text
        )))
    }
}

async fn call_get_user_playback_speed(
    server_name: &String,
    api_key: &Option<String>,
    user_id: i32,
) -> Result<f64, Error> {
    let url = format!("{}/api/data/get_playback_speed", server_name);
    let api_key_ref = api_key
        .as_deref()
        .ok_or_else(|| anyhow::Error::msg("API key is missing"))?;

    let request_data = GetPlaybackSpeedRequest {
        user_id,
        podcast_id: None, // This is None for user-wide settings
    };

    let request_body = serde_json::to_string(&request_data)
        .map_err(|e| anyhow::Error::msg(format!("Serialization Error: {}", e)))?;

    let response = Request::post(&url)
        .header("Api-Key", api_key_ref)
        .header("Content-Type", "application/json")
        .body(request_body)?
        .send()
        .await?;

    if response.ok() {
        let response_body: PlaybackSpeedGetResponse =
            response.json().await.map_err(|e| anyhow::Error::new(e))?;
        Ok(response_body.playback_speed)
    } else {
        let error_text = response
            .text()
            .await
            .unwrap_or_else(|_| String::from("Failed to read error message"));
        Err(anyhow::Error::msg(format!(
            "Failed to get playback speed: {} - {}",
            response.status_text(),
            error_text
        )))
    }
}

#[function_component(PlaybackSettings)]
pub fn playback_settings() -> Html {
    let (i18n, _) = use_translation();
    let saved = || Some(i18n.t("settings_ui.saved"));
    let speed = use_saved(
        |server, key, user_id| async move { call_get_user_playback_speed(&server, &Some(key), user_id).await },
        |server, key, user_id, speed| async move {
            call_set_user_playback_speed(&server, &Some(key), user_id, speed).await
        },
        saved(),
    );
    let volume = use_saved(call_get_default_volume, call_update_default_volume, saved());
    let complete_at = use_saved(call_get_auto_complete_seconds, call_update_auto_complete_seconds, saved());
    // Where Add to queue puts an episode by default
    let queue_position = use_saved(call_get_queue_add_position, call_update_queue_add_position, None);
    // Whether the next queued episode starts when one ends (#754)
    let auto_play_queue = use_saved(call_get_auto_play_queue, call_update_auto_play_queue, None);
    // Whether new subscriptions start with auto-queue on (#648)
    let auto_queue_new = use_saved(call_get_auto_queue_new_podcasts, call_update_auto_queue_new_podcasts, None);

    let speed_label = i18n.t("playback_settings.default_playback_speed");
    let volume_label = i18n.t("playback_settings.default_volume");
    let complete_label = i18n.t("playback_settings.auto_complete_episode_threshold");
    html! {
        <>
            { row(speed_label.clone(), Some(i18n.t("playback_settings.range")), html! {
                <NumberInput label={speed_label} value={speed.value.unwrap_or(1.0)} min=0.5 max=3.0 step=0.1 unit="×"
                    disabled={speed.value.is_none()} on_save={speed.set.clone()} />
            }) }
            { row(volume_label.clone(), Some(i18n.t("playback_settings.default_volume_range")), html! {
                <NumberInput label={volume_label} value={volume.value.unwrap_or(100) as f64} min=0.0 max=100.0 unit="%"
                    disabled={volume.value.is_none()} on_save={volume.set.reform(|n: f64| n as i32)} />
            }) }
            { row(complete_label.clone(), Some(i18n.t("playback_settings.auto_complete_description")), html! {
                <NumberInput label={complete_label} value={complete_at.value.unwrap_or(0) as f64} min=0.0 max=3600.0
                    unit={i18n.t("playback_settings.seconds")} disabled={complete_at.value.is_none()}
                    on_save={complete_at.set.reform(|n: f64| n as i32)} />
            }) }
            { queue_position.select_row(i18n.t("playback_settings.queue_add_position"),
                Some(i18n.t("playback_settings.queue_add_position_description")),
                &[("bottom", i18n.t("playback_settings.queue_add_bottom")), ("top", i18n.t("playback_settings.queue_add_top"))]) }
            { auto_play_queue.switch_row(i18n.t("playback_settings.auto_play_queue"),
                Some(i18n.t("playback_settings.auto_play_queue_description"))) }
            { auto_queue_new.switch_row(i18n.t("playback_settings.auto_queue_new_podcasts"),
                Some(i18n.t("playback_settings.auto_queue_new_podcasts_description"))) }
            <SponsorBlockSettings />
            <RecapSettings />
        </>
    }
}
