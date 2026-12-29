use crate::requests::pod_req::Podcast;
use anyhow::Error;
use gloo_net::http::Request;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use web_sys::FormData;

/// The fixed theme, and the ones to follow the system with. Older servers send only `theme`.
#[derive(Serialize, Deserialize, Debug, Default, PartialEq, Clone)]
pub struct ThemeSettings {
    pub theme: String,
    #[serde(default)]
    pub match_system: Option<bool>,
    #[serde(default)]
    pub light_theme: Option<String>,
    #[serde(default)]
    pub dark_theme: Option<String>,
}
pub async fn call_get_theme(
    server_name: String,
    api_key: String,
    user_id: &i32,
) -> Result<ThemeSettings, anyhow::Error> {
    let url = format!("{}/api/data/get_theme/{}", server_name, user_id);
    let api_key_ref = api_key.as_str();

    let response = Request::get(&url)
        .header("Api-Key", api_key_ref)
        .header("Content-Type", "application/json")
        .send()
        .await?;

    if response.ok() {
        Ok(response.json::<ThemeSettings>().await?)
    } else {
        Err(Error::msg(format!(
            "Error getting theme. Is the server reachable? Server Response: {}",
            response.status_text()
        )))
    }
}

/// Changes to the match-system settings; `None` leaves a field as it is.
#[derive(Serialize, Debug, Default, PartialEq, Clone)]
pub struct UpdateThemeSettingsRequest {
    pub user_id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_system: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_theme: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dark_theme: Option<String>,
}

/// A server that predates the endpoint answers 404: the choice then stays in this browser.
pub async fn call_update_theme_settings(
    server_name: &str,
    api_key: &str,
    request: &UpdateThemeSettingsRequest,
) -> Result<(), Error> {
    let url = format!("{}/api/data/user/theme_settings", server_name);
    let response = Request::put(&url)
        .header("Api-Key", api_key)
        .header("Content-Type", "application/json")
        .body(serde_json::to_string(request)?)?
        .send()
        .await?;
    if response.ok() || response.status() == 404 {
        Ok(())
    } else {
        Err(Error::msg(format!("Error updating theme: {}", response.status_text())))
    }
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Clone)]
pub struct SetThemeRequest {
    pub(crate) user_id: i32,
    pub(crate) new_theme: String,
}
#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct SetThemeResponse {
    message: String,
}

pub async fn call_set_theme(
    server_name: &Option<String>,
    api_key: &Option<String>,
    set_theme: &SetThemeRequest,
) -> Result<bool, Error> {
    let server = server_name.clone().unwrap();
    let url = format!("{}/api/data/user/set_theme", server);
    let api_key_ref = api_key
        .as_deref()
        .ok_or_else(|| Error::msg("API key is missing"))?;

    // Serialize `added_podcast` into JSON
    let json_body = serde_json::to_string(set_theme)?;

    let response = Request::put(&url)
        .header("Api-Key", api_key_ref)
        .header("Content-Type", "application/json")
        .body(json_body)?
        .send()
        .await?;

    if response.ok() {
        let response_body = response.json::<SetThemeResponse>().await?;
        Ok(response_body.message == "Success")
    } else {
        Err(Error::msg(format!(
            "Error updating theme: {}",
            response.status_text()
        )))
    }
}

// Admin Only API Calls

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct UserInfoResponse {
    user_info: HashMap<String, String>,
}
#[derive(Deserialize, Debug, PartialEq, Clone)]
#[allow(non_snake_case)]
#[serde(rename_all = "lowercase")]
pub struct SettingsUser {
    pub userid: i32,
    pub fullname: String,
    pub username: String,
    pub email: String,
    pub isadmin: i32,
}

pub async fn call_get_user_info(
    server_name: String,
    api_key: String,
) -> Result<Vec<SettingsUser>, anyhow::Error> {
    let url = format!("{}/api/data/get_user_info", server_name);
    let api_key_ref = api_key.as_str();

    let response = Request::get(&url)
        .header("Api-Key", api_key_ref)
        .header("Content-Type", "application/json")
        .send()
        .await?;

    if response.ok() {
        let response_text = response.text().await?;
        let users: Vec<SettingsUser> = serde_json::from_str(&response_text)?;
        Ok(users)
    } else {
        Err(Error::msg(format!(
            "Error getting user info. Is the server reachable? Server Response: {}",
            response.status_text()
        )))
    }
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
#[allow(non_snake_case)]
pub struct MyUserInfo {
    pub userid: i32,
    pub fullname: String,
    pub username: String,
    pub email: String,
    pub isadmin: i32,
    pub timezone: String,
    pub timeformat: i32,
    pub dateformat: String,
    pub language: String,
}

pub async fn call_get_my_user_info(
    server_name: &String,
    api_key: String,
    user_id: i32,
) -> Result<MyUserInfo, anyhow::Error> {
    let url = format!("{}/api/data/my_user_info/{}", server_name, user_id);

    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .send()
        .await?;

    if response.ok() {
        let response_text = response.text().await?;
        let user_info: MyUserInfo = serde_json::from_str(&response_text)?;
        Ok(user_info)
    } else {
        Err(Error::msg(format!(
            "Error getting user info. Status: {}",
            response.status_text()
        )))
    }
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Clone)]
pub struct AddSettingsUserRequest {
    pub(crate) fullname: String,
    pub(crate) username: String,
    pub(crate) email: String,
    pub(crate) hash_pw: String,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct AddUserResponse {
    detail: String,
    user_id: Option<i32>,
}

#[derive(Deserialize, Debug)]
struct ErrorResponse {
    detail: String,
}

pub async fn call_add_user(
    server_name: String,
    api_key: String,
    add_user: &AddSettingsUserRequest,
) -> Result<bool, Error> {
    let server = server_name.clone();
    let url = format!("{}/api/data/add_user", server);
    let json_body = serde_json::to_string(&add_user)?;

    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .body(json_body)?
        .send()
        .await?;

    if response.ok() {
        let response_body = response.json::<AddUserResponse>().await?;
        Ok(response_body.detail == "Success")
    } else {
        // Try to get a detailed error message
        let error_text = response.text().await?;

        // Try to parse as JSON error response
        match serde_json::from_str::<ErrorResponse>(&error_text) {
            Ok(error_response) => Err(Error::msg(error_response.detail)),
            Err(_) => {
                // If we can't parse the JSON, return the raw error text
                Err(Error::msg(error_text))
            }
        }
    }
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Clone)]
pub struct DetailResponse {
    detail: String,
}

pub async fn call_set_fullname(
    server_name: String,
    api_key: String,
    user_id: i32,
    new_name: String,
) -> Result<DetailResponse, Error> {
    let url = format!(
        "{}/api/data/set_fullname/{}?new_name={}",
        server_name,
        user_id,
        js_sys::encode_uri_component(&new_name)
    );
    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<DetailResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error setting fullname: {}",
            response.status_text()
        )))
    }
}

pub async fn call_set_password(
    server_name: String,
    api_key: String,
    user_id: i32,
    hash_pw: String,
) -> Result<DetailResponse, Error> {
    let url = format!("{}/api/data/set_password/{}", server_name, user_id);
    let body = serde_json::json!({ "hash_pw": hash_pw });

    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .body(body.to_string())?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<DetailResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error setting password: {}",
            response.status_text()
        )))
    }
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
pub struct DeleteUserResponse {
    pub status: String,
}

pub async fn call_delete_user(
    server_name: String,
    api_key: String,
    user_id: i32,
) -> Result<DeleteUserResponse, Error> {
    let url = format!("{}/api/data/user/delete/{}", server_name, user_id);

    let response = Request::delete(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<DeleteUserResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        let status = response.status();
        let error_text = response.text().await.unwrap_or_default();
        Err(Error::msg(format!(
            "Error deleting user - Status: {}, Body: {}",
            status, error_text
        )))
    }
}

pub async fn call_set_email(
    server_name: String,
    api_key: String,
    user_id: i32,
    new_email: String,
) -> Result<DetailResponse, Error> {
    let url = format!("{}/api/data/user/set_email", server_name);
    let body = serde_json::json!({ "user_id": user_id, "new_email": new_email });

    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .body(&body.to_string())?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<DetailResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error setting email: {}",
            response.status_text()
        )))
    }
}

pub async fn call_set_username(
    server_name: String,
    api_key: String,
    user_id: i32,
    new_username: String,
) -> Result<DetailResponse, Error> {
    let url = format!("{}/api/data/user/set_username", server_name);
    let body = serde_json::json!({ "user_id": user_id, "new_username": new_username });

    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .body(&body.to_string())?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<DetailResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error setting username: {}",
            response.status_text()
        )))
    }
}
#[allow(dead_code)]
pub async fn call_set_isadmin(
    server_name: String,
    api_key: String,
    user_id: i32,
    isadmin: bool,
) -> Result<DetailResponse, Error> {
    let url = format!("{}/api/data/user/set_isadmin", server_name);
    let body = serde_json::json!({ "user_id": user_id, "isadmin": isadmin });

    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .body(&body.to_string())?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<DetailResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error setting admin status: {}",
            response.status_text()
        )))
    }
}

#[derive(Deserialize, PartialEq)]
pub struct FinalAdminResponse {
    pub(crate) final_admin: bool,
}

#[allow(dead_code)]
pub async fn call_check_admin(
    server_name: String,
    api_key: String,
    user_id: i32,
) -> Result<FinalAdminResponse, Error> {
    let url = format!("{}/api/data/user/final_admin/{}", server_name, user_id);

    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<FinalAdminResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error getting admin status: {}",
            response.status_text()
        )))
    }
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Clone)]
pub struct EditSettingsUserRequest {
    pub(crate) fullname: String,
    pub(crate) new_username: String,
    pub(crate) email: String,
    pub(crate) hash_pw: String,
    pub(crate) admin_status: bool,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct EditUserResponse {
    detail: String,
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Clone)]
pub struct SuccessResponse {
    success: bool,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct RssToggleResponse {
    pub(crate) success: bool,
    pub(crate) enabled: bool,
}

pub async fn call_enable_disable_downloads(
    server_name: String,
    api_key: String,
) -> Result<SuccessResponse, Error> {
    let url = format!("{}/api/data/enable_disable_downloads", server_name);

    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<SuccessResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error enabling/disabling downloads: {}",
            response.status_text()
        )))
    }
}

pub async fn call_enable_disable_self_service(
    server_name: String,
    api_key: String,
) -> Result<SuccessResponse, Error> {
    let url = format!("{}/api/data/enable_disable_self_service", server_name);

    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<SuccessResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error enabling/disabling self service: {}",
            response.status_text()
        )))
    }
}

// setting_reqs.rs

pub async fn call_rss_feed_status(server_name: String, api_key: String) -> Result<bool, Error> {
    let url = format!("{}/api/data/rss_feed_status", server_name);
    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<bool>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error getting RSS feed status: {}",
            response.status_text()
        )))
    }
}

pub async fn call_toggle_rss_feeds(
    server_name: String,
    api_key: String,
) -> Result<RssToggleResponse, Error> {
    let url = format!("{}/api/data/toggle_rss_feeds", server_name);
    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<RssToggleResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error toggling RSS feeds: {}",
            response.status_text()
        )))
    }
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct DownloadStatusResponse {
    download_status: bool,
}

pub async fn call_download_status(server_name: String, api_key: String) -> Result<bool, Error> {
    let url = format!("{}/api/data/download_status", server_name);

    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<bool>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error fetching download status: {}",
            response.status_text()
        )))
    }
}

// Admin download-metadata settings (#451/#533/#658). Used for both GET and POST.
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub struct DownloadMetadataSettings {
    pub folder_cover: bool,
    pub episode_cover: bool,
    pub metadata_sidecar: bool,
    pub metadata_format: String,
    pub metadata_subfolder: bool,
    /// None from a server that doesn't know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_numbers: Option<bool>,
}

pub async fn call_get_download_metadata_settings(
    server_name: String,
    api_key: String,
) -> Result<DownloadMetadataSettings, Error> {
    let url = format!("{}/api/data/download_metadata_settings", server_name);
    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<DownloadMetadataSettings>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error fetching download metadata settings: {}",
            response.status_text()
        )))
    }
}

pub async fn call_set_download_metadata_settings(
    server_name: String,
    api_key: String,
    settings: &DownloadMetadataSettings,
) -> Result<SuccessResponse, Error> {
    let url = format!("{}/api/data/download_metadata_settings", server_name);
    let body = serde_json::to_string(settings)
        .map_err(|e| Error::msg(format!("Error serializing settings: {}", e)))?;

    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .body(body)
        .map_err(|e| Error::msg(format!("Error building request: {}", e)))?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<SuccessResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error saving download metadata settings: {}",
            response.status_text()
        )))
    }
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct SelfServiceStatusResponse {
    status: bool,
}

pub async fn call_self_service_status(server_name: String, api_key: String) -> Result<bool, Error> {
    let url = format!("{}/api/data/self_service_status", server_name);

    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        let status_response: SelfServiceStatusResponse = response
            .json()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))?;
        Ok(status_response.status)
    } else {
        Err(Error::msg(format!(
            "Error fetching self service status: {}",
            response.status_text()
        )))
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct EmailSettingsRequest {
    email_settings: EmailSettings,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct EmailSettings {
    pub(crate) server_name: String,
    pub(crate) server_port: String,
    pub(crate) from_email: String,
    pub(crate) send_mode: String,
    pub(crate) encryption: String,
    pub(crate) auth_required: bool,
    pub(crate) email_username: String,
    pub(crate) email_password: String,
}

pub async fn call_save_email_settings(
    server_name: String,
    api_key: String,
    email_settings: EmailSettings,
) -> Result<DetailResponse, Error> {
    let url = format!("{}/api/data/save_email_settings", server_name);
    let body = EmailSettingsRequest { email_settings };

    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .body(serde_json::to_string(&body)?)?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<DetailResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error saving email settings: {}",
            response.status_text()
        )))
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct TestEmailSettings {
    pub(crate) server_name: String,
    pub(crate) server_port: String,
    pub(crate) from_email: String,
    pub(crate) send_mode: String,
    pub(crate) encryption: String,
    pub(crate) auth_required: bool,
    pub(crate) email_username: String,
    pub(crate) email_password: String,
    pub(crate) to_email: String,
    pub(crate) message: String,
}

#[derive(Deserialize, Debug)]
pub struct EmailSendResponse {
    #[allow(dead_code)]
    email_status: String,
}

pub async fn call_send_test_email(
    server_name: String,
    api_key: String,
    email_settings: TestEmailSettings,
) -> Result<EmailSendResponse, Error> {
    let url = format!("{}/api/data/send_test_email", server_name);
    let body = serde_json::to_string(&email_settings)?;

    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .body(&body)?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<EmailSendResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error sending email: {}",
            response.status_text()
        )))
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SendEmailSettings {
    pub(crate) to_email: String,
    pub(crate) subject: String,
    pub(crate) message: String,
}

#[allow(dead_code)]
pub async fn call_send_email(
    server_name: String,
    api_key: String,
    email_settings: SendEmailSettings,
) -> Result<EmailSendResponse, Error> {
    let url = format!("{}/api/data/send_email", server_name);
    let body = email_settings;

    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .body(serde_json::to_string(&body)?)?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<EmailSendResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error sending email: {}",
            response.status_text()
        )))
    }
}

#[derive(Deserialize, Debug, PartialEq, Clone, Default)]
#[allow(non_snake_case)]
#[serde(rename_all = "PascalCase")]
pub struct EmailSettingsResponse {
    pub(crate) Emailsettingsid: i32,
    pub(crate) ServerName: String,
    pub(crate) ServerPort: i32,
    pub(crate) FromEmail: String,
    pub(crate) SendMode: String,
    pub(crate) Encryption: String,
    pub(crate) AuthRequired: i32,
    pub(crate) Username: String,
    pub(crate) Password: String,
}

pub async fn call_get_email_settings(
    server_name: String,
    api_key: String,
) -> Result<EmailSettingsResponse, Error> {
    let url = format!("{}/api/data/get_email_settings", server_name);

    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        let response_text = response
            .text()
            .await
            .map_err(|e| Error::msg(format!("Error getting response text: {}", e)))?;
        serde_json::from_str::<EmailSettingsResponse>(&response_text)
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error retrieving email settings: {}",
            response.status_text()
        )))
    }
}

// User Setting Requests

#[derive(Deserialize, Debug, PartialEq, Clone)]
#[serde(rename_all = "lowercase")]
pub struct APIInfo {
    pub apikeyid: i32,
    pub userid: i32,
    pub username: String,
    pub lastfourdigits: String,
    pub created: String,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct APIInfoResponse {
    pub(crate) api_info: Vec<APIInfo>,
}

pub async fn call_get_api_info(
    server_name: String,
    user_id: i32,
    api_key: String,
) -> Result<APIInfoResponse, Error> {
    let url = format!("{}/api/data/get_api_info/{}", server_name, user_id);

    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<APIInfoResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error retrieving API info: {}",
            response.status_text()
        )))
    }
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct CreateAPIKeyResponse {
    pub api_key: String,
}

pub async fn call_create_api_key(
    server_name: &str,
    user_id: i32,
    api_key: &str,
) -> Result<CreateAPIKeyResponse, anyhow::Error> {
    let url = format!("{}/api/data/create_api_key", server_name);
    let request_body = serde_json::json!({
        "user_id": user_id,
        "rssonly": false
    });

    let response = Request::post(&url)
        .header("Content-Type", "application/json")
        .header("Api-Key", api_key)
        .body(serde_json::to_string(&request_body)?)?
        .send()
        .await
        .map_err(anyhow::Error::msg)?;

    if response.ok() {
        response
            .json::<CreateAPIKeyResponse>()
            .await
            .map_err(anyhow::Error::msg)
    } else {
        Err(anyhow::Error::msg("Error creating API key"))
    }
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct DeleteAPIKeyResponse {
    pub detail: String,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct DeleteAPIRequest {
    pub(crate) api_id: String,
    pub(crate) user_id: String,
}

pub async fn call_delete_api_key(
    server_name: &str,
    request_body: DeleteAPIRequest,
    api_key: &str,
) -> Result<DeleteAPIKeyResponse, anyhow::Error> {
    let url = format!("{}/api/data/delete_api_key", server_name);
    let body = request_body;

    let response = Request::delete(&url)
        .header("Content-Type", "application/json")
        .header("Api-Key", api_key)
        .body(serde_json::to_string(&body)?)?
        .send()
        .await
        .map_err(anyhow::Error::msg)?;

    if response.ok() {
        response
            .json::<DeleteAPIKeyResponse>()
            .await
            .map_err(anyhow::Error::msg)
    } else {
        // If the response is not ok(), read the response body to extract the error message
        let error_message = response
            .text()
            .await
            .unwrap_or_else(|_| "Unknown error".to_string());
        Err(anyhow::Error::msg(format!(
            "Error deleting API key: {}",
            error_message
        )))
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct BackupUserRequest {
    pub user_id: i32,
}

pub async fn call_backup_user(
    server_name: &str,
    user_id: i32,
    api_key: &str,
) -> Result<String, anyhow::Error> {
    // Assuming the OPML content is returned as a plain string
    let url = format!("{}/api/data/backup_user", server_name);
    let request_body = BackupUserRequest { user_id };

    let response = Request::post(&url)
        .header("Content-Type", "application/json")
        .header("Api-Key", api_key)
        .body(serde_json::to_string(&request_body)?)?
        .send()
        .await
        .map_err(anyhow::Error::msg)?;

    if response.ok() {
        response.text().await.map_err(anyhow::Error::msg)
    } else {
        Err(anyhow::Error::msg("Error backing up user data"))
    }
}

pub async fn call_backup_server(
    server_name: &str,
    database_pass: &str,
    api_key: &str,
) -> Result<String, anyhow::Error> {
    let url = format!("{}/api/data/backup_server", server_name);
    let request_body = serde_json::json!({
        "database_pass": database_pass
    });

    let response = Request::post(&url)
        .header("Content-Type", "application/json")
        .header("Api-Key", api_key)
        .body(serde_json::to_string(&request_body)?)?
        .send()
        .await
        .map_err(anyhow::Error::msg)?;

    if response.ok() {
        response.text().await.map_err(anyhow::Error::msg)
    } else {
        // Body is the server's JSON error; format_error_message pulls out its message.
        let status_text = response.status_text();
        let body = response.text().await.unwrap_or_default();
        if body.is_empty() {
            Err(anyhow::Error::msg(format!(
                "Error backing up server data: {}",
                status_text
            )))
        } else {
            Err(anyhow::Error::msg(body))
        }
    }
}

pub async fn call_restore_server(
    server_name: &str,
    form_data: FormData,
    api_key: &str,
) -> Result<String, Error> {
    let url = format!("{}/api/data/restore_server", server_name);

    let response = Request::post(&url)
        .header("Api-Key", api_key)
        // Using form_data directly here instead of JSON
        .body(form_data)?
        .send()
        .await
        .map_err(Error::msg)?;

    if response.ok() {
        response.text().await.map_err(Error::msg)
    } else {
        Err(Error::msg(format!(
            "Error restoring server data: {}",
            response.status_text()
        )))
    }
}

#[derive(Deserialize, Debug)]
pub struct RestoreStatusResponse {
    pub restore_in_progress: bool,
}

/// Polls the lightweight, DB-free restore-status probe. Stays responsive even while a
/// restore holds DB locks, so the UI can show a "restore in progress" overlay.
pub async fn call_restore_status(server_name: &str) -> Result<bool, Error> {
    let url = format!("{}/api/data/restore_status", server_name);

    let response = Request::get(&url).send().await.map_err(Error::msg)?;

    if response.ok() {
        let data: RestoreStatusResponse = response.json().await.map_err(Error::msg)?;
        Ok(data.restore_in_progress)
    } else {
        Err(Error::msg(format!(
            "Error getting restore status: {}",
            response.status_text()
        )))
    }
}

#[derive(Deserialize, Debug)]
pub struct GenerateMFAResponse {
    pub(crate) secret: String,
    pub(crate) qr_code_svg: String,
}

// Then adjust the function to return this struct:
pub async fn call_generate_mfa_secret(
    server_name: String,
    api_key: String,
    user_id: i32,
) -> Result<GenerateMFAResponse, anyhow::Error> {
    let url = format!("{}/api/data/generate_mfa_secret/{}", server_name, user_id);
    let api_key_ref = &api_key;

    let response = Request::get(&url)
        .header("Api-Key", api_key_ref)
        .header("Content-Type", "application/json")
        .send()
        .await?;

    if response.ok() {
        let response_body = response.json::<GenerateMFAResponse>().await?;
        Ok(response_body)
    } else {
        Err(anyhow::Error::msg(format!(
            "Error generating MFA secret. Server Response: {}",
            response.status_text()
        )))
    }
}

#[derive(Serialize)]
struct VerifyTempMFABody {
    user_id: i32,
    mfa_code: String,
}

#[derive(Deserialize, Debug)]
pub struct VerifyTempMFAResponse {
    pub verified: bool,
}

pub async fn call_verify_temp_mfa(
    server_name: &str,
    api_key: &str,
    user_id: i32,
    mfa_code: String,
) -> Result<VerifyTempMFAResponse, Error> {
    let url = format!("{}/api/data/verify_temp_mfa", server_name);
    let body = VerifyTempMFABody { user_id, mfa_code };
    let request_body = serde_json::to_string(&body).map_err(Error::msg)?;

    let response = Request::post(&url)
        .header("Content-Type", "application/json")
        .header("Api-Key", api_key)
        .body(request_body)?
        .send()
        .await
        .map_err(Error::msg)?;

    if response.ok() {
        response
            .json::<VerifyTempMFAResponse>()
            .await
            .map_err(Error::msg)
    } else {
        let status_text = response.status_text();
        let error_text = response.text().await.unwrap_or_default();
        Err(Error::msg(format!(
            "Error verifying temp MFA: {} - {}",
            status_text, error_text
        )))
    }
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct GetMFAResponse {
    mfa_enabled: bool,
}
pub async fn call_mfa_settings(
    server_name: String,
    api_key: String,
    user_id: i32,
) -> Result<bool, anyhow::Error> {
    let url = format!("{}/api/data/check_mfa_enabled/{}", server_name, user_id);
    let api_key_ref = api_key.as_str();

    let response = Request::get(&url)
        .header("Api-Key", api_key_ref)
        .header("Content-Type", "application/json")
        .send()
        .await?;

    if response.ok() {
        let response_body = response.json::<GetMFAResponse>().await?;
        Ok(response_body.mfa_enabled)
    } else {
        Err(Error::msg(format!(
            "Error getting MFA status. Is the server reachable? Server Response: {}",
            response.status_text()
        )))
    }
}

#[derive(Serialize, Debug)]
pub struct SaveMFASecretRequest {
    pub(crate) user_id: i32,
    pub(crate) mfa_secret: String,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct SaveMFASecretResponse {
    pub(crate) status: String,
}
#[allow(dead_code)]
pub async fn call_save_mfa_secret(
    server_name: &String,
    api_key: &String,
    user_id: i32,
    mfa_secret: String,
) -> Result<SaveMFASecretResponse, anyhow::Error> {
    let url = format!("{}/api/data/save_mfa_secret", server_name);
    let api_key_ref = api_key.as_str();
    let body = SaveMFASecretRequest {
        user_id,
        mfa_secret,
    };
    let json_body = serde_json::to_string(&body)?;

    let response = Request::post(&url)
        .header("Api-Key", api_key_ref)
        .header("Content-Type", "application/json")
        .body(json_body)?
        .send()
        .await?;

    if response.ok() {
        let response_body = response.json::<SaveMFASecretResponse>().await?;
        Ok(response_body)
    } else {
        Err(Error::msg(format!(
            "Error saving MFA secret. Is the server reachable? Server Response: {}",
            response.status_text()
        )))
    }
}

#[derive(Serialize)]
pub struct DeleteMFARequest {
    pub user_id: i32,
}

#[allow(dead_code)]
#[derive(Deserialize, Debug)]
pub struct DeleteMFAResponse {
    pub deleted: bool,
}

#[allow(dead_code)]
pub async fn call_disable_mfa(
    server_name: &String,
    api_key: &String,
    user_id: i32,
) -> Result<DeleteMFAResponse, anyhow::Error> {
    let url = format!("{}/api/data/delete_mfa", server_name);
    let api_key_ref = api_key.as_str();
    let body = DeleteMFARequest { user_id };
    let json_body = serde_json::to_string(&body)?;

    let response = Request::delete(&url)
        .header("Api-Key", api_key_ref)
        .header("Content-Type", "application/json")
        .body(json_body)?
        .send()
        .await?;

    if response.ok() {
        let response_body = response.json::<DeleteMFAResponse>().await?;
        Ok(response_body)
    } else {
        Err(Error::msg(format!(
            "Error disabling MFA. Is the server reachable? Server Response: {}",
            response.status()
        )))
    }
}

// #[derive(Deserialize, Debug, PartialEq, Clone)]
// pub struct NextcloudInitiateResponse {
//     pub(crate) token: String,
//     pub(crate) poll_endpoint: String,
//     pub(crate) nextcloud_url: String,
// }

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct Poll {
    pub(crate) token: String,
    pub(crate) endpoint: String,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct NextcloudInitiateResponse {
    pub(crate) poll: Poll,
    pub(crate) login: String,
}

#[derive(Serialize, Debug)]
pub struct LoginInitiateRequest {
    user_id: i32,
    nextcloud_url: String,
}

pub async fn initiate_nextcloud_login(
    nextcloud_url: &str,
    server_name: &str,
    api_key: &str,
    user_id: i32,
) -> Result<NextcloudInitiateResponse, Error> {
    // Construct the URL with query parameters
    let url = format!("{}/api/data/initiate_nextcloud_login", server_name);
    let request_body = LoginInitiateRequest {
        user_id,
        nextcloud_url: nextcloud_url.to_string(),
    };
    let json_body = serde_json::to_string(&request_body)
        .map_err(|e| Error::msg(format!("Failed to serialize request body: {}", e)))?;

    let response = Request::post(&url)
        .header("Content-Type", "application/json")
        .header("Api-Key", api_key)
        .body(json_body)?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    // Get the response body as text
    let response_body = response.text().await?;

    // Parse the JSON response into the NextcloudLoginResponse struct
    if response.ok() {
        serde_json::from_str::<NextcloudInitiateResponse>(&response_body)
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error initiating Nextcloud login: {}",
            response.status_text()
        )))
    }
}

#[derive(Serialize)]
pub struct NextcloudAuthRequest {
    pub(crate) user_id: i32,
    pub(crate) token: String,
    pub(crate) poll_endpoint: String,
    pub(crate) nextcloud_url: String,
}

#[derive(Deserialize, Debug)]
pub struct NextcloudAuthResponse {
    // Define additional fields as needed
}

pub async fn call_add_nextcloud_server(
    server_name: &String,
    api_key: &String,
    auth_request: NextcloudAuthRequest,
) -> Result<NextcloudAuthResponse, anyhow::Error> {
    let url = format!("{}/api/data/add_nextcloud_server", server_name);
    let api_key_ref = api_key.as_str();
    let request_body = serde_json::to_string(&auth_request)?;

    let response = Request::post(&url)
        .header("Content-Type", "application/json")
        .header("Api-Key", api_key_ref)
        .body(request_body)?
        .send()
        .await?;

    if response.ok() {
        let response_body = response.json::<NextcloudAuthResponse>().await?;
        Ok(response_body)
    } else {
        Err(Error::msg(format!(
            "Error saving Nextcloud Server Info. Is the server reachable? Server Response: {}",
            response.status_text()
        )))
    }
}

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
pub struct AdminCheckResponse {
    pub is_admin: bool,
}

#[allow(dead_code)]
pub async fn call_user_admin_check(
    server_name: &String,
    api_key: &String,
    user_id: i32,
) -> Result<AdminCheckResponse, anyhow::Error> {
    let url = format!("{}/api/data/user_admin_check/{}", server_name, user_id);
    let api_key_ref = api_key.as_str();

    let response = Request::get(&url)
        .header("Content-Type", "application/json")
        .header("Api-Key", api_key_ref)
        .send()
        .await?;

    if response.ok() {
        let response_body = response.json::<AdminCheckResponse>().await?;
        Ok(response_body)
    } else {
        Err(anyhow::Error::msg(format!(
            "Error checking admin status. Is the server reachable? Server Response: {}",
            response.status_text()
        )))
    }
}

#[derive(Serialize, Deserialize)]
struct CustomFeedRequest {
    feed_url: String,
    user_id: i32,
    username: Option<String>,
    password: Option<String>,
    youtube_channel: Option<bool>,
    feed_cutoff: Option<i32>,
}

#[derive(Serialize, Deserialize)]
struct AddCustomPodcastResponse {
    data: Podcast,
}

pub async fn call_add_custom_feed(
    server_name: &str,
    feed_url: &str,
    user_id: &i32,
    api_key: &str,
    username: Option<String>,
    password: Option<String>,
    youtube_channel: Option<bool>,
    feed_cutoff: Option<i32>,
) -> Result<Podcast, Error> {
    let url = format!("{}/api/data/add_custom_podcast", server_name);
    let request_body = CustomFeedRequest {
        feed_url: feed_url.to_string(),
        user_id: *user_id,
        username,
        password,
        youtube_channel,
        feed_cutoff,
    };

    let response = Request::post(&url)
        .header("Content-Type", "application/json")
        .header("Api-Key", api_key)
        .body(serde_json::to_string(&request_body)?)?
        .send()
        .await
        .map_err(Error::msg)?;

    if response.ok() {
        let response_text = response.text().await.map_err(Error::msg)?;

        let add_custom_podcast_response: AddCustomPodcastResponse =
            serde_json::from_str(&response_text).map_err(Error::msg)?;
        Ok(add_custom_podcast_response.data)
    } else {
        Err(Error::msg(format!(
            "Error adding feed: {}",
            response.status_text()
        )))
    }
}

#[derive(Serialize, Deserialize)]
struct AddLocalPodcastRequest {
    user_id: i32,
    directory_path: String,
    podcast_name: String,
    description: Option<String>,
    author: Option<String>,
    explicit: Option<bool>,
    auto_refresh: Option<bool>,
}

#[derive(Serialize, Deserialize)]
struct AddLocalPodcastResponse {
    data: crate::requests::pod_req::Podcast,
}

pub async fn call_add_local_podcast(
    server_name: &str,
    user_id: i32,
    directory_path: &str,
    podcast_name: &str,
    description: Option<String>,
    author: Option<String>,
    explicit: Option<bool>,
    auto_refresh: bool,
    api_key: &str,
) -> Result<crate::requests::pod_req::Podcast, Error> {
    let url = format!("{}/api/data/add_local_podcast", server_name);
    let request_body = AddLocalPodcastRequest {
        user_id,
        directory_path: directory_path.to_string(),
        podcast_name: podcast_name.to_string(),
        description,
        author,
        explicit,
        auto_refresh: Some(auto_refresh),
    };

    let response = Request::post(&url)
        .header("Content-Type", "application/json")
        .header("Api-Key", api_key)
        .body(serde_json::to_string(&request_body)?)?
        .send()
        .await
        .map_err(Error::msg)?;

    if response.ok() {
        let response_text = response.text().await.map_err(Error::msg)?;
        let parsed: AddLocalPodcastResponse =
            serde_json::from_str(&response_text).map_err(Error::msg)?;
        Ok(parsed.data)
    } else {
        let error_text = response.text().await.unwrap_or_else(|_| "Unknown error".to_string());
        Err(Error::msg(format!("Error adding local podcast: {}", error_text)))
    }
}

pub async fn call_add_local_podcast_artwork(
    server_name: &str,
    api_key: &str,
    form_data: FormData,
) -> Result<String, Error> {
    let url = format!("{}/api/data/add_local_podcast_artwork", server_name);

    let response = Request::post(&url)
        .header("Api-Key", api_key)
        .body(form_data)?
        .send()
        .await
        .map_err(Error::msg)?;

    if response.ok() {
        let response_text = response.text().await.map_err(Error::msg)?;
        let parsed: serde_json::Value =
            serde_json::from_str(&response_text).map_err(Error::msg)?;
        Ok(parsed["artwork_url"]
            .as_str()
            .unwrap_or("")
            .to_string())
    } else {
        let error_text = response.text().await.unwrap_or_else(|_| "Unknown error".to_string());
        Err(Error::msg(format!("Error uploading artwork: {}", error_text)))
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct LocalDirEntry {
    pub name: String,
    pub path: String,
    pub audio_count: usize,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct LocalDirListing {
    pub current_path: String,
    pub directories: Vec<LocalDirEntry>,
}

pub async fn call_list_local_directories(
    server_name: &str,
    api_key: &str,
    path: &str,
) -> Result<LocalDirListing, Error> {
    let encoded = urlencoding::encode(path);
    let url = format!(
        "{}/api/data/list_local_directories?path={}",
        server_name, encoded
    );

    let response = Request::get(&url)
        .header("Api-Key", api_key)
        .send()
        .await
        .map_err(Error::msg)?;

    if response.ok() {
        let response_text = response.text().await.map_err(Error::msg)?;
        Ok(serde_json::from_str(&response_text).map_err(Error::msg)?)
    } else {
        let error_text = response
            .text()
            .await
            .unwrap_or_else(|_| "Unknown error".to_string());
        Err(Error::msg(format!("Error listing directories: {}", error_text)))
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct DetectCoverResponse {
    pub artwork_url: Option<String>,
}

pub async fn call_detect_local_cover(
    server_name: &str,
    api_key: &str,
    path: &str,
) -> Result<Option<String>, Error> {
    let encoded = urlencoding::encode(path);
    let url = format!(
        "{}/api/data/detect_local_cover?path={}",
        server_name, encoded
    );

    let response = Request::get(&url)
        .header("Api-Key", api_key)
        .send()
        .await
        .map_err(Error::msg)?;

    if response.ok() {
        let response_text = response.text().await.map_err(Error::msg)?;
        let parsed: DetectCoverResponse =
            serde_json::from_str(&response_text).map_err(Error::msg)?;
        Ok(parsed.artwork_url)
    } else {
        let error_text = response
            .text()
            .await
            .unwrap_or_else(|_| "Unknown error".to_string());
        Err(Error::msg(format!("Error detecting cover: {}", error_text)))
    }
}

pub async fn call_podcast_opml_import(
    server_name: &str,
    api_key: &Option<String>,
    user_id: i32,
    podcasts: Vec<String>,
) -> Result<(), Error> {
    let url = format!("{}/api/data/import_opml", server_name);
    let api_key_ref = api_key
        .as_deref()
        .ok_or_else(|| Error::msg("API key is missing"))?;

    let request_body = serde_json::json!({
        "podcasts": podcasts,
        "user_id": user_id
    });

    let response = Request::post(&url)
        .header("Api-Key", api_key_ref)
        .header("Content-Type", "application/json")
        .body(serde_json::to_string(&request_body)?)?
        .send()
        .await?;

    if response.ok() {
        Ok(())
    } else {
        Err(Error::msg(format!(
            "Error importing OPML: {}",
            response.status_text()
        )))
    }
}

#[derive(Debug, Deserialize)]
pub struct ImportProgressResponse {
    current: i32,
    total: i32,
    current_podcast: String,
}

pub async fn fetch_import_progress(
    server_name: &str,
    api_key: &Option<String>,
    user_id: i32,
) -> Result<(i32, i32, String), Error> {
    let url = format!("{}/api/data/import_progress/{}", server_name, user_id);
    let api_key_ref = api_key
        .as_deref()
        .ok_or_else(|| Error::msg("API key is missing"))?;

    let response = Request::get(&url)
        .header("Api-Key", api_key_ref)
        .send()
        .await?;
    if response.ok() {
        let progress_response: ImportProgressResponse = response.json().await?;
        Ok((
            progress_response.current,
            progress_response.total,
            progress_response.current_podcast,
        ))
    } else {
        Err(Error::msg(format!(
            "Error fetching import progress: {}",
            response.status_text()
        )))
    }
}

// Notification Calls

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct NotificationSettings {
    pub platform: String,
    pub enabled: bool,
    pub ntfy_topic: Option<String>,
    pub ntfy_server_url: Option<String>,
    pub ntfy_username: Option<String>,
    pub ntfy_password: Option<String>,
    pub ntfy_access_token: Option<String>,
    pub gotify_url: Option<String>,
    pub gotify_token: Option<String>,
    pub http_url: Option<String>,
    pub http_token: Option<String>,
    pub http_method: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct NotificationSettingsResponse {
    pub settings: Vec<NotificationSettings>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct NotificationResponse {
    pub detail: String,
}

// Fetch user's notification settings
// In notification_reqs.rs
pub async fn call_get_notification_settings(
    server_name: String,
    api_key: String,
    user_id: i32,
) -> Result<NotificationSettingsResponse, Error> {
    let url = format!(
        "{}/api/data/user/notification_settings?user_id={}",
        server_name, user_id
    ); // Added user_id as query param
    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<NotificationSettingsResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        let error_text = response.text().await.unwrap_or_default();
        Err(Error::msg(format!(
            "Error fetching notification settings: {}",
            error_text
        )))
    }
}

// Update notification settings
pub async fn call_update_notification_settings(
    server_name: String,
    api_key: String,
    user_id: i32,
    settings: NotificationSettings,
) -> Result<NotificationResponse, Error> {
    let url = format!("{}/api/data/user/notification_settings", server_name);
    let body = serde_json::json!({
        "user_id": user_id,
        "platform": settings.platform,
        "enabled": settings.enabled,
        "ntfy_topic": settings.ntfy_topic,
        "ntfy_server_url": settings.ntfy_server_url,
        "ntfy_username": settings.ntfy_username,
        "ntfy_password": settings.ntfy_password,
        "ntfy_access_token": settings.ntfy_access_token,
        "gotify_url": settings.gotify_url,
        "gotify_token": settings.gotify_token,
        "http_url": settings.http_url,
        "http_token": settings.http_token,
        "http_method": settings.http_method,
    });

    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .body(body.to_string())
        .map_err(|e| Error::msg(format!("Failed to create request: {}", e)))?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<NotificationResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        let error_text = response.text().await.unwrap_or_default();
        Err(Error::msg(format!(
            "Error updating notification settings: {}",
            error_text
        )))
    }
}

pub async fn call_test_notification(
    server_name: String,
    api_key: String,
    user_id: i32,
    platform: String,
) -> Result<DetailResponse, Error> {
    let url = format!("{}/api/data/user/test_notification", server_name);
    let body = serde_json::json!({
        "user_id": user_id,
        "platform": platform,
    });

    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .body(body.to_string())
        .map_err(|e| Error::msg(format!("Failed to create request: {}", e)))?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<DetailResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        let error_text = response.text().await.unwrap_or_default();
        Err(Error::msg(format!(
            "Error sending test notification: {}",
            error_text
        )))
    }
}

// OIDC Settings

#[derive(Debug, Serialize)]
pub struct AddOIDCProviderRequest {
    pub provider_name: String,
    pub client_id: String,
    pub client_secret: String,
    pub authorization_url: String,
    pub token_url: String,
    pub user_info_url: String,
    pub button_text: String,
    pub scope: Option<String>,
    pub button_color: Option<String>,
    pub button_text_color: Option<String>,
    pub icon_svg: Option<String>,
    pub name_claim: Option<String>,
    pub email_claim: Option<String>,
    pub username_claim: Option<String>,
    pub roles_claim: Option<String>,
    pub user_role: Option<String>,
    pub admin_role: Option<String>,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[allow(dead_code)]
pub struct OIDCProvider {
    pub provider_id: i32,
    pub provider_name: String,
    pub client_id: String,
    pub authorization_url: String,
    pub token_url: String,
    pub user_info_url: String,
    pub button_text: String,
    pub scope: String,
    pub button_color: String,
    pub button_text_color: String,
    pub icon_svg: Option<String>,
    pub name_claim: Option<String>,
    pub email_claim: Option<String>,
    pub username_claim: Option<String>,
    pub roles_claim: Option<String>,
    pub user_role: Option<String>,
    pub admin_role: Option<String>,
    pub enabled: bool,
    pub initialized_from_env: bool,
}

#[derive(Deserialize, Debug, Clone)]
pub struct OIDCDiscovery {
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub userinfo_endpoint: String,
}

pub async fn call_discover_oidc_provider(
    server_name: String,
    api_key: String,
    discovery_url: String,
) -> Result<OIDCDiscovery, Error> {
    let url = format!("{}/api/data/oidc_discovery", server_name);
    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .json(&serde_json::json!({ "url": discovery_url }))?
        .send()
        .await?;

    if response.ok() {
        Ok(response.json().await?)
    } else {
        let body: serde_json::Value = response.json().await.unwrap_or_default();
        Err(Error::msg(body["message"].as_str().unwrap_or("Discovery request failed").to_string()))
    }
}

pub async fn call_add_oidc_provider(
    server_name: String,
    api_key: String,
    provider: AddOIDCProviderRequest,
) -> Result<i32, Error> {
    let url = format!("{}/api/data/add_oidc_provider", server_name);
    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .json(&provider)?
        .send()
        .await?;

    if response.ok() {
        let result: serde_json::Value = response.json().await?;
        let provider_id = result["provider_id"]
            .as_i64()
            .ok_or_else(|| Error::msg("No provider ID in response"))?;
        Ok(provider_id as i32)
    } else {
        Err(Error::msg(format!(
            "Failed to add OIDC provider: {}",
            response.status_text()
        )))
    }
}

pub async fn call_update_oidc_provider(
    server_name: String,
    api_key: String,
    provider_id: i32,
    provider: AddOIDCProviderRequest,
) -> Result<(), Error> {
    let url = format!(
        "{}/api/data/update_oidc_provider/{}",
        server_name, provider_id
    );
    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .json(&provider)?
        .send()
        .await?;

    if response.ok() {
        Ok(())
    } else {
        Err(Error::msg(format!(
            "Failed to update OIDC provider: {}",
            response.status_text()
        )))
    }
}

pub async fn call_remove_oidc_provider(
    server_name: String,
    api_key: String,
    provider_id: i32,
) -> Result<(), Error> {
    let url = format!("{}/api/data/remove_oidc_provider", server_name);
    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .json(&provider_id)? // Send the provider_id directly
        .send()
        .await?;
    if response.ok() {
        Ok(())
    } else {
        Err(Error::msg(format!(
            "Failed to remove OIDC provider: {}",
            response.status_text()
        )))
    }
}

// First, create a struct to match the actual JSON structure
#[derive(Deserialize)]
struct OIDCProvidersResponse {
    providers: Vec<OIDCProvider>,
}

pub async fn call_list_oidc_providers(
    server_name: String,
    api_key: String,
) -> Result<Vec<OIDCProvider>, Error> {
    let url = format!("{}/api/data/list_oidc_providers", server_name);
    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .send()
        .await?;
    if response.ok() {
        let response_data: OIDCProvidersResponse = response.json().await?;
        Ok(response_data.providers)
    } else {
        Err(Error::msg(format!(
            "Failed to list OIDC providers: {}",
            response.status_text()
        )))
    }
}

// First, create a struct to match the JSON response for getting startpage
#[derive(Deserialize)]
#[allow(non_snake_case)]
struct StartPageResponse {
    StartPage: String,
}

// Function to get the user's startpage
pub async fn call_get_startpage(
    server_name: &str,
    api_key: &str,
    user_id: &i32,
) -> Result<String, Error> {
    let url = format!("{}/api/data/startpage?user_id={}", server_name, user_id);
    let response = Request::get(&url).header("Api-Key", api_key).send().await?;

    if response.ok() {
        let response_data: StartPageResponse = response.json().await?;
        Ok(response_data.StartPage)
    } else {
        Err(Error::msg(format!(
            "Failed to get startpage: {}",
            response.status_text()
        )))
    }
}

#[derive(Serialize, Deserialize)]
pub struct SetStartPageRequest {
    pub user_id: i32,
    pub new_startpage: String,
}

// Struct for the set startpage response
#[derive(Deserialize)]
#[allow(non_snake_case)]
#[allow(dead_code)]
struct SetStartPageResponse {
    success: bool,
    message: String,
}

// Function to set the user's startpage
pub async fn call_set_startpage(
    server_name: &str,
    api_key: &str,
    user_id: &i32,
    startpage: &str,
) -> Result<bool, Error> {
    // Build the URL with query parameters
    let url = format!(
        "{}/api/data/startpage?user_id={}&startpage={}",
        server_name, user_id, startpage
    );

    let response = Request::post(&url)
        .header("Api-Key", api_key)
        .send()
        .await?;

    if response.ok() {
        let response_data: SetStartPageResponse = response.json().await?;
        Ok(response_data.success)
    } else {
        Err(Error::msg(format!(
            "Failed to set startpage: {}",
            response.status_text()
        )))
    }
}

// RSS Key Requests

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct GetRssKeyResponse {
    pub rss_key: String,
}

pub async fn call_get_rss_key(
    server_name: String,
    api_key: String,
    user_id: i32,
) -> Result<String, Error> {
    let url = format!("{}/api/data/get_rss_key?user_id={}", server_name, user_id);

    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        let response_data: GetRssKeyResponse = response.json().await?;
        Ok(response_data.rss_key)
    } else {
        Err(Error::msg(format!(
            "Error getting RSS key: {}",
            response.status_text()
        )))
    }
}

// Timezone, Date Format, and Time Format Update Requests

#[derive(Serialize, Debug)]
pub struct UpdateTimezoneRequest {
    pub user_id: i32,
    pub timezone: String,
}

#[derive(Serialize, Debug)]
pub struct UpdateDateFormatRequest {
    pub user_id: i32,
    pub date_format: String,
}

#[derive(Serialize, Debug)]
pub struct UpdateTimeFormatRequest {
    pub user_id: i32,
    pub hour_pref: i32,
}
#[derive(Serialize, Debug)]
pub struct UpdateAutoCompleteSecondsRequest {
    pub user_id: i32,
    pub seconds: i32,
}

#[derive(Deserialize, Debug)]
pub struct AutoCompleteSecondsResponse {
    pub auto_complete_seconds: i32,
}

#[derive(Serialize, Debug)]
pub struct GetDefaultVolumeRequest {
    pub user_id: i32,
}

#[derive(Serialize, Debug)]
pub struct SetDefaultVolumeRequest {
    pub user_id: i32,
    pub volume: i32,
}

#[derive(Deserialize, Debug)]
pub struct DefaultVolumeResponse {
    pub default_volume: i32,
}

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
pub struct UpdateSettingResponse {
    pub success: bool,
    pub message: String,
}

pub async fn call_update_timezone(
    server_name: String,
    api_key: String,
    user_id: i32,
    timezone: String,
) -> Result<bool, Error> {
    let url = format!("{}/api/data/update_timezone", server_name);

    let request_body = UpdateTimezoneRequest { user_id, timezone };

    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .json(&request_body)
        .map_err(|e| Error::msg(format!("Failed to serialize request: {}", e)))?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        let response_data: UpdateSettingResponse = response.json().await?;
        Ok(response_data.success)
    } else {
        Err(Error::msg(format!(
            "Error updating timezone: {}",
            response.status_text()
        )))
    }
}

pub async fn call_update_date_format(
    server_name: String,
    api_key: String,
    user_id: i32,
    date_format: String,
) -> Result<bool, Error> {
    let url = format!("{}/api/data/update_date_format", server_name);

    let request_body = UpdateDateFormatRequest {
        user_id,
        date_format,
    };

    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .json(&request_body)
        .map_err(|e| Error::msg(format!("Failed to serialize request: {}", e)))?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        let response_data: UpdateSettingResponse = response.json().await?;
        Ok(response_data.success)
    } else {
        Err(Error::msg(format!(
            "Error updating date format: {}",
            response.status_text()
        )))
    }
}

pub async fn call_update_time_format(
    server_name: String,
    api_key: String,
    user_id: i32,
    hour_pref: i32,
) -> Result<bool, Error> {
    let url = format!("{}/api/data/update_time_format", server_name);

    let request_body = UpdateTimeFormatRequest { user_id, hour_pref };

    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .json(&request_body)
        .map_err(|e| Error::msg(format!("Failed to serialize request: {}", e)))?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        let response_data: UpdateSettingResponse = response.json().await?;
        Ok(response_data.success)
    } else {
        Err(Error::msg(format!(
            "Error updating time format: {}",
            response.status_text()
        )))
    }
}

pub async fn call_get_auto_complete_seconds(
    server_name: String,
    api_key: String,
    user_id: i32,
) -> Result<i32, Error> {
    let url = format!(
        "{}/api/data/get_auto_complete_seconds/{}",
        server_name, user_id
    );

    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        let response_data: AutoCompleteSecondsResponse = response.json().await?;
        Ok(response_data.auto_complete_seconds)
    } else {
        Err(Error::msg(format!(
            "Error getting auto complete seconds: {}",
            response.status_text()
        )))
    }
}

pub async fn call_update_auto_complete_seconds(
    server_name: String,
    api_key: String,
    user_id: i32,
    seconds: i32,
) -> Result<bool, Error> {
    let url = format!("{}/api/data/update_auto_complete_seconds", server_name);

    let request_body = UpdateAutoCompleteSecondsRequest { user_id, seconds };

    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .json(&request_body)
        .map_err(|e| Error::msg(format!("Failed to serialize request: {}", e)))?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        let response_data: UpdateSettingResponse = response.json().await?;
        Ok(response_data.success)
    } else {
        Err(Error::msg(format!(
            "Error updating auto complete seconds: {}",
            response.status_text()
        )))
    }
}

#[derive(Serialize, Deserialize, Debug)]
pub struct QueueAddPositionSetting {
    pub user_id: i32,
    pub position: String,
}

/// Where Add to queue puts an episode when no side is picked: "top" or "bottom".
pub async fn call_get_queue_add_position(
    server_name: String,
    api_key: String,
    user_id: i32,
) -> Result<String, Error> {
    let url = format!("{}/api/data/get_queue_add_position/{}", server_name, user_id);
    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;
    if !response.ok() {
        return Err(Error::msg(format!("Error getting queue position: {}", response.status_text())));
    }
    let setting: QueueAddPositionSetting = response.json().await?;
    Ok(setting.position)
}

pub async fn call_update_queue_add_position(
    server_name: String,
    api_key: String,
    user_id: i32,
    position: String,
) -> Result<(), Error> {
    let url = format!("{}/api/data/update_queue_add_position", server_name);
    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .json(&QueueAddPositionSetting { user_id, position })
        .map_err(|e| Error::msg(format!("Failed to serialize request: {}", e)))?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;
    if !response.ok() {
        return Err(Error::msg(format!("Error updating queue position: {}", response.status_text())));
    }
    Ok(())
}

#[derive(Serialize, Deserialize, Debug)]
pub struct PodcastCountDisplaySetting {
    pub user_id: i32,
    pub display: String,
}

/// Which episode count the Podcasts page shows: "total" or "unplayed".
pub async fn call_get_podcast_count_display(
    server_name: String,
    api_key: String,
    user_id: i32,
) -> Result<String, Error> {
    let url = format!("{}/api/data/get_podcast_count_display/{}", server_name, user_id);
    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;
    if !response.ok() {
        return Err(Error::msg(format!("Error getting podcast count setting: {}", response.status_text())));
    }
    let setting: PodcastCountDisplaySetting = response.json().await?;
    Ok(setting.display)
}

pub async fn call_update_podcast_count_display(
    server_name: String,
    api_key: String,
    user_id: i32,
    display: String,
) -> Result<(), Error> {
    let url = format!("{}/api/data/update_podcast_count_display", server_name);
    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .json(&PodcastCountDisplaySetting { user_id, display })
        .map_err(|e| Error::msg(format!("Failed to serialize request: {}", e)))?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;
    if !response.ok() {
        return Err(Error::msg(format!("Error updating podcast count setting: {}", response.status_text())));
    }
    Ok(())
}

/// Whether a podcast the user subscribes to starts with auto-queue on (#648).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct AutoQueueNewPodcastsSetting {
    pub user_id: i32,
    pub enabled: bool,
}

pub async fn call_get_auto_queue_new_podcasts(
    server_name: String,
    api_key: String,
    user_id: i32,
) -> Result<bool, Error> {
    let url = format!("{}/api/data/get_auto_queue_new_podcasts/{}", server_name, user_id);
    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;
    if !response.ok() {
        return Err(Error::msg(format!("Error getting the auto-queue default: {}", response.status_text())));
    }
    let setting: AutoQueueNewPodcastsSetting = response.json().await?;
    Ok(setting.enabled)
}

pub async fn call_update_auto_queue_new_podcasts(
    server_name: String,
    api_key: String,
    user_id: i32,
    enabled: bool,
) -> Result<(), Error> {
    let url = format!("{}/api/data/update_auto_queue_new_podcasts", server_name);
    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .json(&AutoQueueNewPodcastsSetting { user_id, enabled })
        .map_err(|e| Error::msg(format!("Failed to serialize request: {}", e)))?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;
    if !response.ok() {
        return Err(Error::msg(format!("Error updating the auto-queue default: {}", response.status_text())));
    }
    Ok(())
}

/// Whether the next episode in the queue starts when one ends (#754).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct AutoPlayQueueSetting {
    pub user_id: i32,
    pub enabled: bool,
}

pub async fn call_get_auto_play_queue(
    server_name: String,
    api_key: String,
    user_id: i32,
) -> Result<bool, Error> {
    let url = format!("{}/api/data/get_auto_play_queue/{}", server_name, user_id);
    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;
    if !response.ok() {
        return Err(Error::msg(format!("Error getting queue auto-play: {}", response.status_text())));
    }
    let setting: AutoPlayQueueSetting = response.json().await?;
    AUTO_PLAY_QUEUE.with(|v| v.set(setting.enabled));
    Ok(setting.enabled)
}

pub async fn call_update_auto_play_queue(
    server_name: String,
    api_key: String,
    user_id: i32,
    enabled: bool,
) -> Result<(), Error> {
    let url = format!("{}/api/data/update_auto_play_queue", server_name);
    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .json(&AutoPlayQueueSetting { user_id, enabled })
        .map_err(|e| Error::msg(format!("Failed to serialize request: {}", e)))?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;
    if !response.ok() {
        return Err(Error::msg(format!("Error updating queue auto-play: {}", response.status_text())));
    }
    AUTO_PLAY_QUEUE.with(|v| v.set(enabled));
    Ok(())
}

thread_local! {
    static AUTO_PLAY_QUEUE: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// The setting as the server has it now, or as last seen when it can't be asked.
pub async fn queue_plays_on(server_name: &str, api_key: &str, user_id: i32) -> bool {
    match call_get_auto_play_queue(server_name.to_string(), api_key.to_string(), user_id).await {
        Ok(enabled) => enabled,
        Err(_) => AUTO_PLAY_QUEUE.with(std::cell::Cell::get),
    }
}

/// A user's SponsorBlock settings.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SponsorBlockSettings {
    /// False when the server has SponsorBlock turned off.
    #[serde(default)]
    pub available: bool,
    pub enabled: bool,
    #[serde(default)]
    pub categories: Vec<String>,
}

async fn sponsorblock_response(response: gloo_net::http::Response) -> Result<SponsorBlockSettings, Error> {
    if !response.ok() {
        let text = response.text().await.unwrap_or_default();
        return Err(Error::msg(crate::components::gen_funcs::format_error_message(&text)));
    }
    Ok(response.json().await?)
}

pub async fn call_get_sponsorblock_settings(
    server_name: &str,
    api_key: &str,
    user_id: i32,
) -> Result<SponsorBlockSettings, Error> {
    let url = format!("{}/api/data/sponsorblock_settings?user_id={}", server_name, user_id);
    sponsorblock_response(Request::get(&url).header("Api-Key", api_key).send().await?).await
}

/// Saves the settings and returns them as the server stored them.
pub async fn call_update_sponsorblock_settings(
    server_name: &str,
    api_key: &str,
    user_id: i32,
    settings: &SponsorBlockSettings,
) -> Result<SponsorBlockSettings, Error> {
    let url = format!("{}/api/data/update_sponsorblock_settings", server_name);
    let body = serde_json::json!({
        "user_id": user_id,
        "enabled": settings.enabled,
        "categories": settings.categories,
    });
    let response = Request::post(&url).header("Api-Key", api_key).json(&body)?.send().await?;
    sponsorblock_response(response).await
}

/// The options a podcast starts with when the user subscribes (#592).
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(default)]
pub struct NewPodcastDefaults {
    pub auto_download: bool,
    pub auto_queue: bool,
    pub notifications: bool,
    pub auto_play_next: bool,
    pub trim_silence: bool,
}

impl NewPodcastDefaults {
    fn field(&mut self, option: &str) -> Option<&mut bool> {
        match option {
            "auto_download" => Some(&mut self.auto_download),
            "auto_queue" => Some(&mut self.auto_queue),
            "notifications" => Some(&mut self.notifications),
            "auto_play_next" => Some(&mut self.auto_play_next),
            "trim_silence" => Some(&mut self.trim_silence),
            _ => None,
        }
    }

    pub fn get(&self, option: &str) -> bool {
        self.clone().field(option).is_some_and(|value| *value)
    }

    pub fn set(&mut self, option: &str, enabled: bool) {
        if let Some(value) = self.field(option) {
            *value = enabled;
        }
    }
}

async fn option_request(
    request: gloo_net::http::RequestBuilder,
    api_key: &Option<String>,
    body: Option<serde_json::Value>,
) -> Result<gloo_net::http::Response, Error> {
    let api_key = api_key.as_deref().ok_or_else(|| Error::msg("API key is missing"))?;
    let request = request.header("Api-Key", api_key);
    let response = match body {
        Some(body) => request.json(&body)?.send().await?,
        None => request.send().await?,
    };
    if !response.ok() {
        return Err(Error::msg(response.text().await.unwrap_or_else(|_| response.status_text())));
    }
    Ok(response)
}

pub async fn call_get_new_podcast_defaults(
    server_name: &str,
    api_key: &Option<String>,
    user_id: i32,
) -> Result<NewPodcastDefaults, Error> {
    let url = format!("{}/api/data/new_podcast_defaults/{}", server_name, user_id);
    Ok(option_request(Request::get(&url), api_key, None).await?.json().await?)
}

/// Returns all the defaults as they are now.
pub async fn call_set_new_podcast_default(
    server_name: &str,
    api_key: &Option<String>,
    user_id: i32,
    option: &str,
    enabled: bool,
) -> Result<NewPodcastDefaults, Error> {
    let url = format!("{}/api/data/new_podcast_defaults", server_name);
    let body = serde_json::json!({ "user_id": user_id, "option": option, "enabled": enabled });
    Ok(option_request(Request::put(&url), api_key, Some(body)).await?.json().await?)
}

/// Change an option on every podcast the user has; returns how many changed.
pub async fn call_apply_option_to_podcasts(
    server_name: &str,
    api_key: &Option<String>,
    user_id: i32,
    option: &str,
    enabled: bool,
) -> Result<i64, Error> {
    let url = format!("{}/api/data/apply_option_to_podcasts", server_name);
    let body = serde_json::json!({ "user_id": user_id, "option": option, "enabled": enabled });
    let result: serde_json::Value = option_request(Request::post(&url), api_key, Some(body)).await?.json().await?;
    Ok(result["updated"].as_i64().unwrap_or(0))
}

pub async fn call_get_default_volume(
    server_name: String,
    api_key: String,
    user_id: i32,
) -> Result<i32, Error> {
    let url = format!("{}/api/data/get_default_volume", server_name);

    let request_body = GetDefaultVolumeRequest { user_id };

    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .json(&request_body)
        .map_err(|e| Error::msg(format!("Failed to serialize request: {}", e)))?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        let response_data: DefaultVolumeResponse = response.json().await?;
        Ok(response_data.default_volume)
    } else {
        Err(Error::msg(format!(
            "Error getting default volume: {}",
            response.status_text()
        )))
    }
}

pub async fn call_update_default_volume(
    server_name: String,
    api_key: String,
    user_id: i32,
    volume: i32,
) -> Result<bool, Error> {
    let url = format!("{}/api/data/user/set_default_volume", server_name);

    let request_body = SetDefaultVolumeRequest { user_id, volume };

    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .json(&request_body)
        .map_err(|e| Error::msg(format!("Failed to serialize request: {}", e)))?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        Ok(true)
    } else {
        Err(Error::msg(format!(
            "Error updating default volume: {}",
            response.status_text()
        )))
    }
}

// Scheduled backup functions
#[derive(Serialize, Deserialize)]
pub struct ScheduleBackupRequest {
    pub user_id: i32,
    pub cron_schedule: String,
    pub enabled: bool,
    // Number of scheduled backups to keep; None/0 = keep all
    pub retention_count: Option<i32>,
}

#[derive(Serialize, Deserialize)]
pub struct DeleteBackupFileRequest {
    pub user_id: i32,
    pub backup_filename: String,
}

#[derive(Serialize, Deserialize)]
pub struct GetScheduledBackupRequest {
    pub user_id: i32,
}

#[derive(Serialize, Deserialize)]
pub struct ListBackupFilesRequest {
    pub user_id: i32,
}

#[derive(Serialize, Deserialize)]
pub struct RestoreBackupFileRequest {
    pub user_id: i32,
    pub backup_filename: String,
}

// Schedule backup
pub async fn call_schedule_backup(
    server_name: &str,
    api_key: &str,
    user_id: i32,
    cron_schedule: &str,
    enabled: bool,
    retention_count: Option<i32>,
) -> Result<serde_json::Value, Error> {
    let url = format!("{}/api/data/schedule_backup", server_name);
    let request_data = ScheduleBackupRequest {
        user_id,
        cron_schedule: cron_schedule.to_string(),
        enabled,
        retention_count,
    };

    let response = Request::post(&url)
        .header("Api-Key", api_key)
        .header("Content-Type", "application/json")
        .json(&request_data)?
        .send()
        .await?;

    if response.ok() {
        response.json().await.map_err(|e| Error::msg(e.to_string()))
    } else {
        Err(Error::msg(format!(
            "Error scheduling backup: {}",
            response.status_text()
        )))
    }
}

// Get scheduled backup
pub async fn call_get_scheduled_backup(
    server_name: &str,
    api_key: &str,
    user_id: i32,
) -> Result<serde_json::Value, Error> {
    let url = format!("{}/api/data/get_scheduled_backup", server_name);
    let request_data = GetScheduledBackupRequest { user_id };

    let response = Request::post(&url)
        .header("Api-Key", api_key)
        .header("Content-Type", "application/json")
        .json(&request_data)?
        .send()
        .await?;

    if response.ok() {
        response.json().await.map_err(|e| Error::msg(e.to_string()))
    } else {
        Err(Error::msg(format!(
            "Error getting scheduled backup: {}",
            response.status_text()
        )))
    }
}

// List backup files
pub async fn call_list_backup_files(
    server_name: &str,
    api_key: &str,
    user_id: i32,
) -> Result<serde_json::Value, Error> {
    let url = format!("{}/api/data/list_backup_files", server_name);
    let request_data = ListBackupFilesRequest { user_id };

    let response = Request::post(&url)
        .header("Api-Key", api_key)
        .header("Content-Type", "application/json")
        .json(&request_data)?
        .send()
        .await?;

    if response.ok() {
        response.json().await.map_err(|e| Error::msg(e.to_string()))
    } else {
        Err(Error::msg(format!(
            "Error listing backup files: {}",
            response.status_text()
        )))
    }
}

// Restore from backup file
pub async fn call_restore_backup_file(
    server_name: &str,
    api_key: &str,
    user_id: i32,
    backup_filename: &str,
) -> Result<serde_json::Value, Error> {
    let url = format!("{}/api/data/restore_backup_file", server_name);
    let request_data = RestoreBackupFileRequest {
        user_id,
        backup_filename: backup_filename.to_string(),
    };

    let response = Request::post(&url)
        .header("Api-Key", api_key)
        .header("Content-Type", "application/json")
        .json(&request_data)?
        .send()
        .await?;

    if response.ok() {
        response.json().await.map_err(|e| Error::msg(e.to_string()))
    } else {
        Err(Error::msg(format!(
            "Error restoring from backup file: {}",
            response.status_text()
        )))
    }
}

// Delete a backup file from the server backup directory
pub async fn call_delete_backup_file(
    server_name: &str,
    api_key: &str,
    user_id: i32,
    backup_filename: &str,
) -> Result<serde_json::Value, Error> {
    let url = format!("{}/api/data/delete_backup_file", server_name);
    let request_data = DeleteBackupFileRequest {
        user_id,
        backup_filename: backup_filename.to_string(),
    };

    let response = Request::post(&url)
        .header("Api-Key", api_key)
        .header("Content-Type", "application/json")
        .json(&request_data)?
        .send()
        .await?;

    if response.ok() {
        response.json().await.map_err(|e| Error::msg(e.to_string()))
    } else {
        Err(Error::msg(format!(
            "Error deleting backup file: {}",
            response.status_text()
        )))
    }
}

// Request struct for manual backup to directory
#[derive(Serialize)]
pub struct ManualBackupRequest {
    pub user_id: i32,
}

// Manual backup to directory
pub async fn call_manual_backup_to_directory(
    server_name: &str,
    api_key: &str,
    user_id: i32,
) -> Result<serde_json::Value, Error> {
    let url = format!("{}/api/data/manual_backup_to_directory", server_name);
    let request_data = ManualBackupRequest { user_id };

    let response = Request::post(&url)
        .header("Api-Key", api_key)
        .header("Content-Type", "application/json")
        .json(&request_data)?
        .send()
        .await?;

    if response.ok() {
        response.json().await.map_err(|e| Error::msg(e.to_string()))
    } else {
        Err(Error::msg(format!(
            "Error creating manual backup: {}",
            response.status_text()
        )))
    }
}

#[derive(Serialize)]
struct GetUnmatchedPodcastsRequest {
    user_id: i32,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub struct UnmatchedPodcast {
    pub podcast_id: i32,
    pub podcast_name: String,
    pub artwork_url: Option<String>,
    pub author: Option<String>,
    pub description: Option<String>,
    pub feed_url: String,
}

#[derive(Deserialize, Debug)]
pub struct GetUnmatchedPodcastsResponse {
    pub podcasts: Vec<UnmatchedPodcast>,
}

pub async fn call_get_unmatched_podcasts(
    server_name: String,
    api_key: String,
    user_id: i32,
) -> Result<GetUnmatchedPodcastsResponse, Error> {
    let url = format!("{}/api/data/get_unmatched_podcasts", server_name);
    let request_body = GetUnmatchedPodcastsRequest { user_id };

    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .json(&request_body)?
        .send()
        .await?;

    if response.ok() {
        let response_body = response.json::<GetUnmatchedPodcastsResponse>().await?;
        Ok(response_body)
    } else {
        Err(Error::msg(format!(
            "Error fetching unmatched podcasts: {}",
            response.status_text()
        )))
    }
}

#[derive(Serialize)]
struct UpdatePodcastIndexIdRequest {
    user_id: i32,
    podcast_id: i32,
    podcast_index_id: i32,
}

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
pub struct UpdatePodcastIndexIdResponse {
    pub detail: String,
}

pub async fn call_update_podcast_index_id(
    server_name: String,
    api_key: String,
    user_id: i32,
    podcast_id: i32,
    podcast_index_id: i32,
) -> Result<UpdatePodcastIndexIdResponse, Error> {
    let url = format!("{}/api/data/update_podcast_index_id", server_name);
    let request_body = UpdatePodcastIndexIdRequest {
        user_id,
        podcast_id,
        podcast_index_id,
    };

    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .json(&request_body)?
        .send()
        .await?;

    if response.ok() {
        let response_body = response.json::<UpdatePodcastIndexIdResponse>().await?;
        Ok(response_body)
    } else {
        Err(Error::msg(format!(
            "Error updating podcast index ID: {}",
            response.status_text()
        )))
    }
}

// Request struct for ignoring podcast index ID
#[derive(Serialize)]
pub struct IgnorePodcastIndexIdRequest {
    pub user_id: i32,
    pub podcast_id: i32,
    pub ignore: bool,
}

// Response struct for ignoring podcast index ID
#[derive(Deserialize)]
#[allow(dead_code)]
pub struct IgnorePodcastIndexIdResponse {
    pub detail: String,
}

// Function to ignore/unignore a podcast index ID
pub async fn call_ignore_podcast_index_id(
    server_name: String,
    api_key: String,
    user_id: i32,
    podcast_id: i32,
    ignore: bool,
) -> Result<IgnorePodcastIndexIdResponse, Error> {
    let url = format!("{}/api/data/ignore_podcast_index_id", server_name);
    let request_body = IgnorePodcastIndexIdRequest {
        user_id,
        podcast_id,
        ignore,
    };

    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .json(&request_body)?
        .send()
        .await?;

    if response.ok() {
        let result = response.json::<IgnorePodcastIndexIdResponse>().await?;
        Ok(result)
    } else {
        Err(Error::msg(format!(
            "Error ignoring podcast index ID: {}",
            response.status_text()
        )))
    }
}

// Request struct for getting ignored podcasts
#[derive(Serialize)]
pub struct GetIgnoredPodcastsRequest {
    pub user_id: i32,
}

// Response struct for getting ignored podcasts
#[derive(Deserialize)]
pub struct GetIgnoredPodcastsResponse {
    pub podcasts: Vec<UnmatchedPodcast>,
}

// Function to get ignored podcasts
pub async fn call_get_ignored_podcasts(
    server_name: String,
    api_key: String,
    user_id: i32,
) -> Result<GetIgnoredPodcastsResponse, Error> {
    let url = format!("{}/api/data/get_ignored_podcasts", server_name);
    let request_body = GetIgnoredPodcastsRequest { user_id };

    let response = Request::post(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .json(&request_body)?
        .send()
        .await?;

    if response.ok() {
        let result = response.json::<GetIgnoredPodcastsResponse>().await?;
        Ok(result)
    } else {
        Err(Error::msg(format!(
            "Error getting ignored podcasts: {}",
            response.status_text()
        )))
    }
}

// Language preference requests
#[derive(Serialize, Debug)]
pub struct UpdateUserLanguageRequest {
    pub user_id: i32,
    pub language: String,
}

#[derive(Deserialize, Debug)]
pub struct UserLanguageResponse {
    pub language: String,
}

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
pub struct UpdateUserLanguageResponse {
    pub language: String,
    pub success: bool,
}

#[derive(Deserialize, Debug)]
pub struct AvailableLanguage {
    pub code: String,
    pub name: String,
}

#[derive(Deserialize, Debug)]
pub struct AvailableLanguagesResponse {
    pub languages: Vec<AvailableLanguage>,
}

#[allow(dead_code)]
pub async fn call_get_user_language(
    server_name: String,
    api_key: String,
    user_id: i32,
) -> Result<String, Error> {
    let url = format!(
        "{}/api/data/get_user_language?user_id={}",
        server_name, user_id
    );

    let response = Request::get(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        let response_data: UserLanguageResponse = response.json().await?;
        Ok(response_data.language)
    } else {
        Err(Error::msg(format!(
            "Error getting user language: {}",
            response.status_text()
        )))
    }
}

pub async fn call_update_user_language(
    server_name: String,
    api_key: String,
    user_id: i32,
    language: String,
) -> Result<bool, Error> {
    let url = format!("{}/api/data/update_user_language", server_name);

    let request_body = UpdateUserLanguageRequest { user_id, language };

    let response = Request::put(&url)
        .header("Api-Key", &api_key)
        .header("Content-Type", "application/json")
        .json(&request_body)
        .map_err(|e| Error::msg(format!("Failed to serialize request: {}", e)))?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        let response_data: UpdateUserLanguageResponse = response.json().await?;
        Ok(response_data.success)
    } else {
        Err(Error::msg(format!(
            "Error updating user language: {}",
            response.status_text()
        )))
    }
}

pub async fn call_get_available_languages(
    server_name: String,
) -> Result<Vec<AvailableLanguage>, Error> {
    let url = format!("{}/api/data/get_available_languages", server_name);

    let response = Request::get(&url)
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        let response_data: AvailableLanguagesResponse = response.json().await?;
        Ok(response_data.languages)
    } else {
        Err(Error::msg(format!(
            "Error getting available languages: {}",
            response.status_text()
        )))
    }
}

#[derive(Deserialize)]
#[allow(dead_code)]
pub struct ServerDefaultLanguageResponse {
    #[allow(dead_code)]
    pub default_language: String,
}

#[allow(dead_code)]
pub async fn call_get_server_default_language(server_name: String) -> Result<String, Error> {
    let url = format!("{}/api/data/get_server_default_language", server_name);

    let response = Request::get(&url)
        .header("Content-Type", "application/json")
        .send()
        .await?;

    if response.ok() {
        let response_data: ServerDefaultLanguageResponse = response.json().await?;
        Ok(response_data.default_language)
    } else {
        Err(Error::msg(format!(
            "Error getting server default language: {}",
            response.status_text()
        )))
    }
}

// Podcast Cover Preference Requests

#[derive(Serialize, Debug)]
pub struct SetGlobalPodcastCoverPreferenceRequest {
    pub user_id: i32,
    pub use_podcast_covers: bool,
    pub podcast_id: Option<i32>,
}

#[derive(Deserialize, Debug)]
pub struct SetGlobalPodcastCoverPreferenceResponse {
    pub detail: String,
}

pub async fn call_set_global_podcast_cover_preference(
    server_name: &str,
    api_key: &str,
    user_id: i32,
    use_podcast_covers: bool,
    podcast_id: Option<i32>,
) -> Result<String, Error> {
    let url = format!(
        "{}/api/data/user/set_global_podcast_cover_preference",
        server_name
    );

    let request_body = SetGlobalPodcastCoverPreferenceRequest {
        user_id,
        use_podcast_covers,
        podcast_id,
    };

    let response = Request::post(&url)
        .header("Api-Key", api_key)
        .header("Content-Type", "application/json")
        .json(&request_body)
        .map_err(|e| Error::msg(format!("Failed to serialize request: {}", e)))?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        let response_data: SetGlobalPodcastCoverPreferenceResponse = response.json().await?;
        Ok(response_data.detail)
    } else {
        Err(Error::msg(format!(
            "Error setting global podcast cover preference: {}",
            response.status_text()
        )))
    }
}

#[derive(Deserialize, Debug)]
pub struct GetPodcastCoverPreferenceResponse {
    pub use_podcast_covers: bool,
}

pub async fn call_get_podcast_cover_preference(
    server_name: &str,
    api_key: &str,
    user_id: i32,
    podcast_id: Option<i32>,
) -> Result<bool, Error> {
    let url = if let Some(podcast_id) = podcast_id {
        format!(
            "{}/api/data/user/get_podcast_cover_preference?user_id={}&podcast_id={}",
            server_name, user_id, podcast_id
        )
    } else {
        format!(
            "{}/api/data/user/get_podcast_cover_preference?user_id={}",
            server_name, user_id
        )
    };

    let response = Request::get(&url)
        .header("Api-Key", api_key)
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        let response_data: GetPodcastCoverPreferenceResponse = response.json().await?;
        Ok(response_data.use_podcast_covers)
    } else {
        Err(Error::msg(format!(
            "Error getting podcast cover preference: {}",
            response.status_text()
        )))
    }
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct SharedLink {
    pub share_code: String,
    pub expiration_date: String,
    pub episode_title: String,
    pub podcast_name: String,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct SharedLinksResponse {
    pub shared_links: Vec<SharedLink>,
}

pub async fn call_get_user_shared_links(
    server_name: &str,
    user_id: i32,
    api_key: &str,
) -> Result<SharedLinksResponse, Error> {
    let url = format!("{}/api/data/get_user_shared_links/{}", server_name, user_id);

    let response = Request::get(&url)
        .header("Api-Key", api_key)
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        response
            .json::<SharedLinksResponse>()
            .await
            .map_err(|e| Error::msg(format!("Error parsing JSON: {}", e)))
    } else {
        Err(Error::msg(format!(
            "Error retrieving shared links: {}",
            response.status_text()
        )))
    }
}

pub async fn call_delete_shared_link(
    server_name: &str,
    share_code: &str,
    api_key: &str,
) -> Result<(), Error> {
    let url = format!("{}/api/data/delete_shared_link", server_name);
    let body = serde_json::json!({ "share_code": share_code });

    let response = Request::delete(&url)
        .header("Content-Type", "application/json")
        .header("Api-Key", api_key)
        .body(serde_json::to_string(&body).map_err(Error::msg)?)
        .map_err(Error::msg)?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        Ok(())
    } else {
        Err(Error::msg(format!(
            "Error deleting shared link: {}",
            response.status_text()
        )))
    }
}

pub async fn call_extend_shared_link(
    server_name: &str,
    share_code: &str,
    days: i64,
    api_key: &str,
) -> Result<(), Error> {
    let url = format!("{}/api/data/extend_shared_link", server_name);
    let body = serde_json::json!({ "share_code": share_code, "days": days });

    let response = Request::put(&url)
        .header("Content-Type", "application/json")
        .header("Api-Key", api_key)
        .body(serde_json::to_string(&body).map_err(Error::msg)?)
        .map_err(Error::msg)?
        .send()
        .await
        .map_err(|e| Error::msg(format!("Network error: {}", e)))?;

    if response.ok() {
        Ok(())
    } else {
        let error_text = response.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<serde_json::Value>(&error_text)
            .ok()
            .and_then(|v| v["message"].as_str().map(|s| s.to_string()))
            .unwrap_or(error_text);
        Err(Error::msg(msg))
    }
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Clone)]
pub struct CustomTheme {
    pub themeid: i32,
    pub name: String,
    pub background_color: String,
    pub button_color: String,
    pub container_button_color: String,
    pub button_text_color: String,
    pub text_color: String,
    pub text_secondary_color: String,
    pub border_color: String,
    pub accent_color: String,
    pub prog_bar_color: String,
    pub error_color: String,
    pub bonus_color: String,
    pub secondary_background: String,
    pub container_background: String,
    pub standout_color: String,
    pub hover_color: String,
    pub link_color: String,
    pub thumb_color: String,
    pub unfilled_color: String,
    pub check_box_color: String,
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Clone)]
pub struct CreateCustomThemeRequest {
    pub user_id: i32,
    pub name: String,
    pub background_color: String,
    pub button_color: String,
    pub container_button_color: String,
    pub button_text_color: String,
    pub text_color: String,
    pub text_secondary_color: String,
    pub border_color: String,
    pub accent_color: String,
    pub prog_bar_color: String,
    pub error_color: String,
    pub bonus_color: String,
    pub secondary_background: String,
    pub container_background: String,
    pub standout_color: String,
    pub hover_color: String,
    pub link_color: String,
    pub thumb_color: String,
    pub unfilled_color: String,
    pub check_box_color: String,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
struct GetCustomThemesResponse {
    themes: Vec<CustomTheme>,
}

pub async fn call_get_custom_themes(
    server_name: &str,
    api_key: &str,
    user_id: i32,
) -> Result<Vec<CustomTheme>, Error> {
    let url = format!("{}/api/data/user/custom_themes/{}", server_name, user_id);

    let response = Request::get(&url)
        .header("Api-Key", api_key)
        .header("Content-Type", "application/json")
        .send()
        .await?;

    if response.ok() {
        let body = response.json::<GetCustomThemesResponse>().await?;
        Ok(body.themes)
    } else {
        Err(Error::msg(format!(
            "Error fetching custom themes: {}",
            response.status_text()
        )))
    }
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
struct CreateCustomThemeResponse {
    theme: CustomTheme,
}

pub async fn call_create_custom_theme(
    server_name: &str,
    api_key: &str,
    req: &CreateCustomThemeRequest,
) -> Result<CustomTheme, Error> {
    let url = format!("{}/api/data/user/custom_themes", server_name);
    let body = serde_json::to_string(req)?;

    let response = Request::post(&url)
        .header("Api-Key", api_key)
        .header("Content-Type", "application/json")
        .body(body)?
        .send()
        .await?;

    if response.ok() {
        let body = response.json::<CreateCustomThemeResponse>().await?;
        Ok(body.theme)
    } else {
        let error_text = response.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<serde_json::Value>(&error_text)
            .ok()
            .and_then(|v| v["message"].as_str().map(|s| s.to_string()))
            .unwrap_or(error_text);
        Err(Error::msg(msg))
    }
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Clone)]
pub struct DeleteCustomThemeRequest {
    pub user_id: i32,
    pub theme_id: i32,
}

pub async fn call_delete_custom_theme(
    server_name: &str,
    api_key: &str,
    req: &DeleteCustomThemeRequest,
) -> Result<(), Error> {
    let url = format!("{}/api/data/user/custom_themes", server_name);
    let body = serde_json::to_string(req)?;

    let response = Request::delete(&url)
        .header("Api-Key", api_key)
        .header("Content-Type", "application/json")
        .body(body)?
        .send()
        .await?;

    if response.ok() {
        Ok(())
    } else {
        let error_text = response.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<serde_json::Value>(&error_text)
            .ok()
            .and_then(|v| v["message"].as_str().map(|s| s.to_string()))
            .unwrap_or(error_text);
        Err(Error::msg(msg))
    }
}

// ---- Sync settings (/api/sync) -------------------------------------------------------------

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
pub struct SyncServerInfo {
    pub enabled: bool,
    pub username: String,
    pub server_url: String,
    pub server_url_configured: bool,
    pub notice: Option<String>,
    #[serde(default)]
    pub pinepods_feeds: bool,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct AppPasswordEntry {
    pub id: i32,
    pub label: String,
    pub created_at: Option<i64>,
    pub last_used_at: Option<i64>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct CreatedAppPassword {
    pub id: i32,
    pub label: String,
    pub password: String,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct SyncDeviceEntry {
    pub id: i32,
    pub name: String,
    pub caption: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub last_seen: Option<i64>,
    pub protected: bool,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct SyncTargetInfo {
    pub kind: String,
    pub url: String,
    pub username: String,
    pub device_name: Option<String>,
    pub enabled: bool,
    pub needs_full_sync: bool,
    pub last_attempt_at: Option<i64>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub consecutive_failures: i32,
    pub in_backoff: bool,
    pub retry_at: Option<i64>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct SyncTargetResponse {
    pub target: Option<SyncTargetInfo>,
}

#[derive(Serialize, Debug, Clone)]
pub struct SyncTargetCredentials {
    pub kind: String,
    pub url: String,
    pub username: String,
    pub password: Option<String>,
    pub device_name: Option<String>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct RemoteSyncDevice {
    pub id: String,
    pub caption: String,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct SyncTestResponse {
    pub success: bool,
    pub message: String,
    pub devices: Vec<RemoteSyncDevice>,
    pub device_name: Option<String>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct SaveSyncTargetResponse {
    pub target: SyncTargetInfo,
    pub task_id: Option<String>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct SyncRunResponse {
    pub success: bool,
    pub message: Option<String>,
    pub target: Option<SyncTargetInfo>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct SyncActionEntry {
    pub podcast: String,
    pub episode: String,
    pub action: String,
    pub timestamp: i64,
    pub position: Option<i32>,
    pub device: Option<String>,
    pub origin: String,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct SyncTargetQueue {
    pub kind: String,
    pub url: String,
    pub last_success_at: Option<i64>,
    pub pending_subscriptions: Option<i64>,
    pub pending_actions: Option<i64>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct SyncStats {
    pub server_enabled: bool,
    pub subscriptions: i64,
    pub devices: i64,
    pub total_episode_actions: i64,
    pub last_change: Option<i64>,
    pub recent_episode_actions: Vec<SyncActionEntry>,
    pub target: Option<SyncTargetQueue>,
}

/// The server's error message, or the HTTP status.
async fn sync_error(response: gloo_net::http::Response) -> Error {
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    let message = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(str::to_string))
        .map(|m| m.split_once(": ").map(|(_, rest)| rest.to_string()).unwrap_or(m))
        .unwrap_or_else(|| format!("HTTP {status}"));
    Error::msg(message)
}

pub(crate) async fn sync_send<T: serde::de::DeserializeOwned>(request: Result<Request, gloo_net::Error>) -> Result<T, Error> {
    let response = request?.send().await?;
    if response.ok() {
        Ok(response.json::<T>().await?)
    } else {
        Err(sync_error(response).await)
    }
}

fn sync_request(method: &str, server_name: &str, api_key: &str, path: &str) -> gloo_net::http::RequestBuilder {
    let url = format!("{}/api/sync{}", server_name, path);
    let builder = match method {
        "PUT" => Request::put(&url),
        "POST" => Request::post(&url),
        "DELETE" => Request::delete(&url),
        _ => Request::get(&url),
    };
    builder.header("Api-Key", api_key).header("Content-Type", "application/json")
}

pub async fn call_get_sync_server(server_name: &str, api_key: &str) -> Result<SyncServerInfo, Error> {
    sync_send(sync_request("GET", server_name, api_key, "/server").build()).await
}

pub async fn call_set_sync_server(server_name: &str, api_key: &str, enabled: bool) -> Result<SyncServerInfo, Error> {
    sync_send(sync_request("PUT", server_name, api_key, "/server").json(&serde_json::json!({ "enabled": enabled }))).await
}

pub async fn call_set_sync_pinepods_feeds(
    server_name: &str,
    api_key: &str,
    enabled: bool,
) -> Result<SyncServerInfo, Error> {
    let body = serde_json::json!({ "enabled": enabled });
    sync_send(sync_request("PUT", server_name, api_key, "/server/pinepods-feeds").json(&body)).await
}

pub async fn call_dismiss_sync_notice(server_name: &str, api_key: &str) -> Result<serde_json::Value, Error> {
    sync_send(sync_request("DELETE", server_name, api_key, "/notice").build()).await
}

pub async fn call_list_app_passwords(server_name: &str, api_key: &str) -> Result<Vec<AppPasswordEntry>, Error> {
    sync_send(sync_request("GET", server_name, api_key, "/server/app-passwords").build()).await
}

pub async fn call_create_app_password(server_name: &str, api_key: &str, label: &str) -> Result<CreatedAppPassword, Error> {
    sync_send(sync_request("POST", server_name, api_key, "/server/app-passwords").json(&serde_json::json!({ "label": label }))).await
}

pub async fn call_revoke_app_password(server_name: &str, api_key: &str, id: i32) -> Result<serde_json::Value, Error> {
    sync_send(sync_request("DELETE", server_name, api_key, &format!("/server/app-passwords/{id}")).build()).await
}

pub async fn call_list_sync_devices(server_name: &str, api_key: &str) -> Result<Vec<SyncDeviceEntry>, Error> {
    sync_send(sync_request("GET", server_name, api_key, "/devices").build()).await
}

pub async fn call_rename_sync_device(server_name: &str, api_key: &str, id: i32, caption: &str) -> Result<serde_json::Value, Error> {
    sync_send(sync_request("PUT", server_name, api_key, &format!("/devices/{id}")).json(&serde_json::json!({ "caption": caption }))).await
}

pub async fn call_remove_sync_device(server_name: &str, api_key: &str, id: i32) -> Result<serde_json::Value, Error> {
    sync_send(sync_request("DELETE", server_name, api_key, &format!("/devices/{id}")).build()).await
}

pub async fn call_get_sync_target(server_name: &str, api_key: &str) -> Result<SyncTargetResponse, Error> {
    sync_send(sync_request("GET", server_name, api_key, "/target").build()).await
}

pub async fn call_test_sync_target(server_name: &str, api_key: &str, creds: &SyncTargetCredentials) -> Result<SyncTestResponse, Error> {
    sync_send(sync_request("POST", server_name, api_key, "/target/test").json(creds)).await
}

pub async fn call_save_sync_target(server_name: &str, api_key: &str, creds: &SyncTargetCredentials) -> Result<SaveSyncTargetResponse, Error> {
    sync_send(sync_request("PUT", server_name, api_key, "/target").json(creds)).await
}

pub async fn call_delete_sync_target(server_name: &str, api_key: &str) -> Result<serde_json::Value, Error> {
    sync_send(sync_request("DELETE", server_name, api_key, "/target").build()).await
}

pub async fn call_run_sync(server_name: &str, api_key: &str, full: bool) -> Result<SyncRunResponse, Error> {
    let path = if full { "/run?full=true" } else { "/run" };
    sync_send(sync_request("POST", server_name, api_key, path).build()).await
}

pub async fn call_get_sync_stats(server_name: &str, api_key: &str) -> Result<SyncStats, Error> {
    sync_send(sync_request("GET", server_name, api_key, "/stats").build()).await
}

// ---- feed problems (/api/data/feed_problems) ----------------------------------------------------

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct FailingFeed {
    pub podcast_id: i32,
    pub name: String,
    pub feed_url: String,
    pub artwork: Option<String>,
    /// gone | auth | not_feed | unreachable | server | throttled | other
    pub kind: String,
    pub error: Option<String>,
    pub failures: i32,
    pub failing_since: Option<i64>,
    pub last_attempt: Option<i64>,
    pub reported: bool,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct ImportFailure {
    pub id: i32,
    pub feed_url: String,
    /// client | target
    pub source: String,
    pub kind: String,
    pub error: Option<String>,
    pub attempts: i32,
    pub first_failed_at: i64,
    pub last_attempt_at: i64,
    pub next_attempt_at: Option<i64>,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
pub struct FeedProblems {
    pub feeds: Vec<FailingFeed>,
    pub imports: Vec<ImportFailure>,
}

fn feed_problems_request(method: &str, server_name: &str, api_key: &str, path: &str) -> gloo_net::http::RequestBuilder {
    let url = format!("{}/api/data/feed_problems{}", server_name, path);
    let builder = match method {
        "POST" => Request::post(&url),
        "DELETE" => Request::delete(&url),
        _ => Request::get(&url),
    };
    builder.header("Api-Key", api_key).header("Content-Type", "application/json")
}

pub async fn call_get_feed_problems(server_name: &str, api_key: &str) -> Result<FeedProblems, Error> {
    sync_send(feed_problems_request("GET", server_name, api_key, "").build()).await
}

pub async fn call_refresh_failing_feed(server_name: &str, api_key: &str, podcast_id: i32) -> Result<FeedProblems, Error> {
    sync_send(feed_problems_request("POST", server_name, api_key, &format!("/{podcast_id}/refresh")).build()).await
}

pub async fn call_retry_import(server_name: &str, api_key: &str, id: i32) -> Result<serde_json::Value, Error> {
    sync_send(feed_problems_request("POST", server_name, api_key, &format!("/imports/{id}/retry")).build()).await
}

pub async fn call_remove_import(server_name: &str, api_key: &str, id: i32) -> Result<serde_json::Value, Error> {
    sync_send(feed_problems_request("POST", server_name, api_key, &format!("/imports/{id}/remove")).build()).await
}

pub async fn call_dismiss_import(server_name: &str, api_key: &str, id: i32) -> Result<serde_json::Value, Error> {
    sync_send(feed_problems_request("DELETE", server_name, api_key, &format!("/imports/{id}")).build()).await
}

// ---- search service and Podping (/api/data/update_services, admin) -------------------------------

pub fn status_on() -> bool {
    true
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct SearchServiceStatus {
    /// False when the server has search turned off (older servers: on).
    #[serde(default = "crate::requests::setting_reqs::status_on")]
    pub enabled: bool,
    pub url: String,
    pub reachable: bool,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
pub struct PodpingClientStatus {
    pub last_poll_at: Option<i64>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub pings_seen: u64,
    pub feeds_refreshed: u64,
    pub last_refresh_at: Option<i64>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct PodpingInfo {
    pub enabled: bool,
    pub relay_url: String,
    pub relay: Option<serde_json::Value>,
    pub relay_error: Option<String>,
    pub client: PodpingClientStatus,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct UpdateServices {
    pub search: SearchServiceStatus,
    pub podping: PodpingInfo,
}

pub async fn call_get_update_services(server_name: &str, api_key: &str) -> Result<UpdateServices, Error> {
    let url = format!("{}/api/data/update_services", server_name);
    sync_send(Request::get(&url).header("Api-Key", api_key).build()).await
}

pub async fn call_set_podping(server_name: &str, api_key: &str, enabled: bool) -> Result<UpdateServices, Error> {
    let url = format!("{}/api/data/update_services/podping", server_name);
    sync_send(Request::put(&url).header("Api-Key", api_key).header("Content-Type", "application/json").json(&serde_json::json!({ "enabled": enabled }))).await
}

// Admin: private networks and host names the server may fetch from.
#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct TrustedNetwork {
    pub id: i32,
    pub value: String,
    pub label: Option<String>,
    /// "network", "host" or "host_suffix".
    pub kind: String,
    pub address_kind: Option<String>,
    pub first: Option<String>,
    pub last: Option<String>,
    pub prefix_len: Option<u8>,
    pub max_prefix_len: Option<u8>,
    pub address_count: Option<u64>,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct TrustedNetworks {
    pub entries: Vec<TrustedNetwork>,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct AddTrustedNetworkResult {
    pub entry: Option<TrustedNetwork>,
    pub error: Option<String>,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct AddressReport {
    pub ip: String,
    pub kind: String,
    pub block: Option<String>,
    /// "public", "trusted", "blocked" or "never".
    pub verdict: String,
    pub trusted_by: Option<String>,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct UrlReport {
    pub host: Option<String>,
    pub allowed: bool,
    pub error: Option<String>,
    pub addresses: Vec<AddressReport>,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct TrustSuggestion {
    /// "host", "address" or "block".
    pub kind: String,
    pub value: String,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct CheckUrlResult {
    pub report: UrlReport,
    pub suggestions: Vec<TrustSuggestion>,
}

pub async fn call_get_trusted_networks(server_name: &str, api_key: &str) -> Result<TrustedNetworks, Error> {
    let url = format!("{}/api/data/trusted_networks", server_name);
    sync_send(Request::get(&url).header("Api-Key", api_key).build()).await
}

pub async fn call_add_trusted_network(server_name: &str, api_key: &str, value: &str, label: Option<&str>) -> Result<AddTrustedNetworkResult, Error> {
    let url = format!("{}/api/data/trusted_networks", server_name);
    sync_send(Request::post(&url).header("Api-Key", api_key).header("Content-Type", "application/json").json(&serde_json::json!({ "value": value, "label": label }))).await
}

pub async fn call_remove_trusted_network(server_name: &str, api_key: &str, id: i32) -> Result<serde_json::Value, Error> {
    let url = format!("{}/api/data/trusted_networks/{}", server_name, id);
    sync_send(Request::delete(&url).header("Api-Key", api_key).build()).await
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct CastDevice {
    pub id: i32,
    /// "cast" or "upnp".
    pub kind: String,
    pub name: String,
    pub own_name: String,
    pub model: Option<String>,
    pub address: String,
    pub video: bool,
    pub enabled: bool,
    pub online: bool,
}

/// A device on a network that isn't trusted.
#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct BlockedCastDevice {
    pub name: Option<String>,
    pub address: String,
    pub suggestions: Vec<TrustSuggestion>,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct CastUser {
    pub user_id: i32,
    pub username: String,
    pub is_admin: bool,
    pub allowed: bool,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct CastSettings {
    pub enabled: bool,
    pub server_url: Option<String>,
    pub detected_url: Option<String>,
    pub searches: bool,
    pub devices: Vec<CastDevice>,
    pub blocked: Vec<BlockedCastDevice>,
    pub users: Vec<CastUser>,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct AddCastDeviceResult {
    pub id: Option<i32>,
    /// "invalid", "not_trusted" or "not_found".
    pub error: Option<String>,
    pub suggestions: Vec<TrustSuggestion>,
}

pub async fn call_get_cast(server_name: &str, api_key: &str) -> Result<CastSettings, Error> {
    let url = format!("{}/api/data/cast", server_name);
    sync_send(Request::get(&url).header("Api-Key", api_key).build()).await
}

/// Change something under `/cast` (`""`, `"/devices/1"`, `"/users/2"`); returns the settings now.
pub async fn call_update_cast(server_name: &str, api_key: &str, path: &str, change: &serde_json::Value) -> Result<CastSettings, Error> {
    let url = format!("{}/api/data/cast{}", server_name, path);
    sync_send(Request::put(&url).header("Api-Key", api_key).header("Content-Type", "application/json").json(change)).await
}

pub async fn call_search_cast(server_name: &str, api_key: &str) -> Result<CastSettings, Error> {
    let url = format!("{}/api/data/cast/search", server_name);
    sync_send(Request::post(&url).header("Api-Key", api_key).build()).await
}

pub async fn call_add_cast_device(server_name: &str, api_key: &str, address: &str) -> Result<AddCastDeviceResult, Error> {
    let url = format!("{}/api/data/cast/devices", server_name);
    sync_send(Request::post(&url).header("Api-Key", api_key).header("Content-Type", "application/json").json(&serde_json::json!({ "address": address }))).await
}

pub async fn call_remove_cast_device(server_name: &str, api_key: &str, id: i32) -> Result<CastSettings, Error> {
    let url = format!("{}/api/data/cast/devices/{}", server_name, id);
    sync_send(Request::delete(&url).header("Api-Key", api_key).build()).await
}

pub async fn call_check_trusted_url(server_name: &str, api_key: &str, target: &str) -> Result<CheckUrlResult, Error> {
    let url = format!("{}/api/data/trusted_networks/check", server_name);
    sync_send(Request::post(&url).header("Api-Key", api_key).header("Content-Type", "application/json").json(&serde_json::json!({ "url": target }))).await
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct NamingVariable {
    pub name: String,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct NamingPreset {
    pub id: String,
    pub template: String,
}

/// A podcast with a naming of its own.
#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct PodcastNaming {
    pub feed_id: i32,
    pub podcast: String,
    pub artwork: Option<String>,
    pub template: String,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct DownloadNaming {
    pub template: String,
    pub podcasts: Vec<PodcastNaming>,
    pub presets: Vec<NamingPreset>,
    pub variables: Vec<NamingVariable>,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct NamingError {
    pub code: String,
    pub text: String,
    /// In characters, counted from 0.
    pub position: usize,
    pub length: usize,
    pub message: String,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct NamingSample {
    pub path: String,
    pub title: String,
    pub reason: String,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct NamingPreview {
    pub error: Option<NamingError>,
    pub warnings: Vec<String>,
    pub samples: Vec<NamingSample>,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct RenameItem {
    pub from: String,
    pub to: String,
    /// rename, missing or outside.
    pub outcome: String,
    pub numbered: bool,
    pub shared: bool,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct RenamePreview {
    pub token: String,
    pub renamed: usize,
    pub unchanged: usize,
    pub numbered: usize,
    pub missing: usize,
    pub outside: usize,
    pub items: Vec<RenameItem>,
    pub renaming: bool,
}

async fn naming_post<T: serde::de::DeserializeOwned>(server_name: &str, api_key: &str, path: &str, body: serde_json::Value) -> Result<T, Error> {
    let url = format!("{}/api/data/download_naming{}", server_name, path);
    sync_send(Request::post(&url).header("Api-Key", api_key).json(&body)).await
}

pub async fn call_get_download_naming(server_name: &str, api_key: &str) -> Result<DownloadNaming, Error> {
    let url = format!("{}/api/data/download_naming", server_name);
    sync_send(Request::get(&url).header("Api-Key", api_key).build()).await
}

pub async fn call_set_download_naming(server_name: &str, api_key: &str, template: &str) -> Result<DownloadNaming, Error> {
    naming_post(server_name, api_key, "", serde_json::json!({ "template": template })).await
}

/// `template` None goes back to the server's naming.
pub async fn call_set_podcast_download_naming(server_name: &str, api_key: &str, feed_id: Option<i32>, podcast_id: Option<i32>, template: Option<&str>) -> Result<DownloadNaming, Error> {
    naming_post(server_name, api_key, "/podcast", serde_json::json!({ "feed_id": feed_id, "podcast_id": podcast_id, "template": template })).await
}

pub async fn call_preview_download_naming(server_name: &str, api_key: &str, template: &str, podcast_id: Option<i32>) -> Result<NamingPreview, Error> {
    naming_post(server_name, api_key, "/preview", serde_json::json!({ "template": template, "podcast_id": podcast_id })).await
}

pub async fn call_preview_download_renames(server_name: &str, api_key: &str, offset: usize, limit: usize) -> Result<RenamePreview, Error> {
    let url = format!("{}/api/data/download_naming/renames?offset={}&limit={}", server_name, offset, limit);
    sync_send(Request::get(&url).header("Api-Key", api_key).build()).await
}

pub async fn call_start_download_renames(server_name: &str, api_key: &str, token: &str) -> Result<serde_json::Value, Error> {
    naming_post(server_name, api_key, "/renames", serde_json::json!({ "token": token })).await
}
