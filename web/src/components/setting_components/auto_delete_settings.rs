// src/components/setting_components/auto_delete_settings.rs
//
// Global (per-user) default for auto-deleting server-side downloads after N days (#655).
// A value of 0 disables the feature. Per-podcast overrides live on the podcast page.
// Because this permanently deletes downloaded files from the server, the UI makes the
// destructive nature explicit with a warning.

use super::keep_latest_settings::KeepLatestDownloads;
use super::ui::{row, use_saved, NumberInput};
use crate::components::i18n::use_translation;
use crate::requests::pod_req::{call_get_auto_delete_on_complete, call_set_auto_delete_on_complete_user};
use anyhow::Error;
use gloo_net::http::Request;
use serde::{Deserialize, Serialize};
use yew::prelude::*;

#[derive(Serialize, Deserialize, Debug)]
pub struct SetAutoDeleteDaysUserRequest {
    pub user_id: i32,
    pub days: i32,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct GetAutoDeleteDaysRequest {
    pub user_id: i32,
    pub podcast_id: Option<i32>,
}

#[derive(Deserialize, Debug)]
struct AutoDeleteDaysSetResponse {
    detail: String,
}

#[derive(Deserialize, Debug)]
struct AutoDeleteDaysGetResponse {
    days: i32,
}

async fn call_set_user_auto_delete_days(
    server_name: &String,
    api_key: &Option<String>,
    user_id: i32,
    days: i32,
) -> Result<String, Error> {
    let url = format!("{}/api/data/user/set_auto_download_delete_days", server_name);
    let api_key_ref = api_key
        .as_deref()
        .ok_or_else(|| anyhow::Error::msg("API key is missing"))?;

    let request_data = SetAutoDeleteDaysUserRequest { user_id, days };

    let request_body = serde_json::to_string(&request_data)
        .map_err(|e| anyhow::Error::msg(format!("Serialization Error: {}", e)))?;

    let response = Request::post(&url)
        .header("Api-Key", api_key_ref)
        .header("Content-Type", "application/json")
        .body(request_body)?
        .send()
        .await?;

    if response.ok() {
        let response_body: AutoDeleteDaysSetResponse =
            response.json().await.map_err(|e| anyhow::Error::new(e))?;
        Ok(response_body.detail)
    } else {
        let error_text = response
            .text()
            .await
            .unwrap_or_else(|_| String::from("Failed to read error message"));
        Err(anyhow::Error::msg(format!(
            "Failed to set auto-delete days: {} - {}",
            response.status_text(),
            error_text
        )))
    }
}

async fn call_get_user_auto_delete_days(
    server_name: &String,
    api_key: &Option<String>,
    user_id: i32,
) -> Result<i32, Error> {
    let url = format!("{}/api/data/get_auto_download_delete_days", server_name);
    let api_key_ref = api_key
        .as_deref()
        .ok_or_else(|| anyhow::Error::msg("API key is missing"))?;

    let request_data = GetAutoDeleteDaysRequest {
        user_id,
        podcast_id: None, // None = user-wide default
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
        let response_body: AutoDeleteDaysGetResponse =
            response.json().await.map_err(|e| anyhow::Error::new(e))?;
        Ok(response_body.days)
    } else {
        let error_text = response
            .text()
            .await
            .unwrap_or_else(|_| String::from("Failed to read error message"));
        Err(anyhow::Error::msg(format!(
            "Failed to get auto-delete days: {} - {}",
            response.status_text(),
            error_text
        )))
    }
}

#[function_component(AutoDeleteSettings)]
pub fn auto_delete_settings() -> Html {
    let (i18n, _) = use_translation();
    let days = use_saved(
        |server, key, user_id| async move { call_get_user_auto_delete_days(&server, &Some(key), user_id).await },
        |server, key, user_id, days| async move {
            call_set_user_auto_delete_days(&server, &Some(key), user_id, days).await
        },
        Some(i18n.t("settings_ui.saved")),
    );
    let on_complete = use_saved(
        |server, key, user_id| async move {
            call_get_auto_delete_on_complete(&server, &Some(key), user_id, None).await.map(|(enabled, _)| enabled)
        },
        |server, key, user_id, enabled| async move {
            call_set_auto_delete_on_complete_user(&server, &Some(key), user_id, enabled).await
        },
        None,
    );
    let label = i18n.t("auto_delete_settings.label");
    html! {
        <>
            { row(label.clone(), Some(i18n.t("auto_delete_settings.description")), html! {
                <NumberInput {label} value={days.value.unwrap_or(0) as f64} min=0.0 max=3650.0
                    unit={i18n.t("auto_delete_settings.days")} disabled={days.value.is_none()}
                    on_save={days.set.reform(|n: f64| n as i32)} />
            }) }
            if days.value.is_some_and(|days| days > 0) {
                <div class="st-form">
                    <div class="pm-callout pm-callout--danger">
                        <i class="ph ph-warning-circle"></i>
                        <span>{ i18n.t("auto_delete_settings.warning") }</span>
                    </div>
                </div>
            }
            { on_complete.switch_row(i18n.t("auto_delete_settings.on_complete_label"),
                Some(i18n.t("auto_delete_settings.on_complete_description"))) }
            <KeepLatestDownloads />
        </>
    }
}
