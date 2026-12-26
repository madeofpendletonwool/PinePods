use ammonia::Builder;
use argon2::{password_hash::PasswordHasher, Argon2};
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use gloo_timers::callback::Timeout;
use std::collections::HashMap;
use std::str::FromStr;
use wasm_bindgen::JsCast;
use web_sys::{DomParser, HtmlElement, SupportedType, TouchEvent};
use yew::prelude::*;

// Gravatar URL generation functions (outside of use_effect_with)
pub fn calculate_gravatar_hash(email: &String) -> String {
    format!("{:x}", md5::compute(email.to_lowercase()))
}

/// The `category` a library or Discover address asks for.
pub fn category_from_query(query: &str) -> Option<String> {
    let value = web_sys::UrlSearchParams::new_with_str(query).ok()?.get("category")?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// `path` filtered to a category, or unfiltered.
pub fn category_url(path: &str, category: Option<&str>) -> String {
    match category {
        Some(c) => format!("{path}?category={}", js_sys::encode_uri_component(c)),
        None => path.to_string(),
    }
}

pub fn generate_gravatar_url(email: &Option<String>, size: usize) -> String {
    let hash = calculate_gravatar_hash(&email.clone().unwrap_or_default());
    format!("https://gravatar.com/avatar/{}?s={}", hash, size)
}

pub fn format_date(date_str: &str) -> String {
    // Try parsing with the MySQL format
    let date = chrono::NaiveDateTime::parse_from_str(date_str, "%Y-%m-%dT%H:%M:%S")
        // If that fails, try the PostgreSQL format
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(date_str, "%Y-%m-%dT%H:%M:%S%.f"))
        // If both parsing attempts fail, fallback to the Unix epoch
        .unwrap_or_else(|_| {
            DateTime::<Utc>::from_timestamp(0, 0)
                .map(|dt| dt.naive_utc())
                .expect("invalid timestamp")
        });

    date.format("%m-%d-%Y").to_string()
}

#[derive(Clone)]
pub enum DateFormat {
    MDY,
    DMY,
    YMD,
    JUL,
    ISO,
    USA,
    EUR,
    JIS,
}

pub fn match_date_format(date_format: Option<&str>) -> DateFormat {
    let date_format = match date_format {
        Some("MDY") => DateFormat::MDY,
        Some("DMY") => DateFormat::DMY,
        Some("YMD") => DateFormat::YMD,
        Some("JUL") => DateFormat::JUL,
        Some("ISO") => DateFormat::ISO,
        Some("USA") => DateFormat::USA,
        Some("EUR") => DateFormat::EUR,
        Some("JIS") => DateFormat::JIS,
        _ => DateFormat::ISO, // default to ISO if the format is not recognized
    };
    date_format
}

pub fn parse_date(date_str: &str, user_tz: &Option<String>) -> DateTime<Tz> {
    // Try parsing as RFC 3339 first (most common for podcast feeds)
    let datetime_utc = if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(date_str) {
        dt.with_timezone(&Utc)
    } else {
        // Fall back to parsing as RFC 2822 or ISO 8601 without timezone
        let naive_datetime = NaiveDateTime::parse_from_str(date_str, "%a, %d %b %Y %H:%M:%S %z")
            .or_else(|_| NaiveDateTime::parse_from_str(date_str, "%Y-%m-%dT%H:%M:%S"))
            .unwrap_or_else(|_| Utc::now().naive_utc());

        Utc.from_utc_datetime(&naive_datetime)
    };

    let tz: Tz = user_tz
        .as_ref()
        .and_then(|tz| Tz::from_str(tz).ok())
        .unwrap_or_else(|| chrono_tz::UTC);
    datetime_utc.with_timezone(&tz)
}

pub fn format_datetime(
    datetime: &DateTime<Tz>,
    hour_preference: &Option<i16>,
    date_format: DateFormat,
) -> String {
    let format_str = match date_format {
        DateFormat::MDY => "%m-%d-%Y",
        DateFormat::DMY => "%d-%m-%Y",
        DateFormat::YMD => "%Y-%m-%d",
        DateFormat::JUL => "%y/%j",
        DateFormat::ISO => "%Y-%m-%d",
        DateFormat::USA => "%m/%d/%Y",
        DateFormat::EUR => "%d.%m.%Y",
        DateFormat::JIS => "%Y-%m-%d",
    };

    match hour_preference {
        Some(12) => datetime
            .format(&format!("{} %l:%M %p", format_str))
            .to_string(),
        _ => datetime
            .format(&format!("{} %H:%M", format_str))
            .to_string(),
    }
}

pub fn truncate_description(description: String, max_length: usize) -> (String, bool) {
    let is_truncated = description.chars().count() > max_length;

    let truncated_html = if is_truncated {
        description.chars().take(max_length).collect::<String>() + "..."
    } else {
        description.to_string()
    };

    (truncated_html, is_truncated)
}

/// Sets 'target=_blank' for all <a> elements in html text
pub fn sanitize_html_with_blank_target(html: &str) -> String {
    // Create the inner HashMap for attribute "target" with value "_blank"
    let mut attribute_values = HashMap::new();
    attribute_values.insert("target", "_blank");

    // Create the outer HashMap for tag "a"
    let mut tag_attribute_values = HashMap::new();
    tag_attribute_values.insert("a", attribute_values);

    // Configure the builder with the correct attribute values
    let mut builder = Builder::default();
    builder.add_tags(&["a"]); // ensure <a> tags are allowed
    builder.add_tag_attributes("a", &["href", "target"]); // allow href and target attributes on <a> tags
    builder.set_tag_attribute_values(tag_attribute_values); // set target="_blank" on all <a> tags

    // Clean the input HTML with the specified builder
    builder.clean(html).to_string()
}

/// A card's description: sanitized like [`sanitize_html_with_blank_target`] with images
/// dropped, cached so a card scrolled back into view doesn't sanitize it again.
pub fn card_description(html: &str) -> std::rc::Rc<str> {
    use std::cell::RefCell;
    use std::hash::{Hash, Hasher};
    thread_local! {
        static CACHE: RefCell<HashMap<u64, std::rc::Rc<str>>> = RefCell::new(HashMap::new());
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    html.hash(&mut hasher);
    let key = hasher.finish();
    if let Some(hit) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return hit;
    }
    let mut attribute_values = HashMap::new();
    attribute_values.insert("target", "_blank");
    let mut tag_attribute_values = HashMap::new();
    tag_attribute_values.insert("a", attribute_values);
    let mut builder = Builder::default();
    builder.add_tags(&["a"]);
    builder.add_tag_attributes("a", &["href", "target"]);
    builder.set_tag_attribute_values(tag_attribute_values);
    builder.rm_tags(&["img"]);
    let clean: std::rc::Rc<str> = builder.clean(html).to_string().into();
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= 2000 {
            c.clear();
        }
        c.insert(key, clean.clone());
    });
    clean
}

/// Text from a feed description that may carry HTML. Block tags become spaces; inline
/// ones vanish so "<b>word</b>," stays "word,".
pub fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut tag = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let name: String = tag
                    .trim_start_matches('/')
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .collect::<String>()
                    .to_lowercase();
                if matches!(name.as_str(), "p" | "br" | "hr" | "div" | "li" | "ul" | "ol" | "h1" | "h2" | "h3" | "h4" | "blockquote") {
                    out.push(' ');
                }
            }
            _ if in_tag => tag.push(c),
            _ => out.push(c),
        }
    }
    out.replace("&amp;", "&")
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn encode_password(password: &str) -> Result<String, argon2::password_hash::Error> {
    // Argon2id with default params; the salt is generated internally via getrandom.
    let password_hash: argon2::PasswordHash = Argon2::default().hash_password(password.as_bytes())?;
    Ok(password_hash.to_string())
}

#[derive(Debug, PartialEq)]
pub enum ValidationError {
    UsernameTooShort,
    PasswordTooShort,
    InvalidEmail,
}

pub fn validate_user_input(username: &str, password: &str, email: &str) -> Vec<ValidationError> {
    let mut errors = Vec::new();

    if username.trim().is_empty() {
        errors.push(ValidationError::UsernameTooShort);
    }

    if password.len() < 6 {
        errors.push(ValidationError::PasswordTooShort);
    }

    let email_regex = regex::Regex::new(r"^[^@\s]+@[^@\s]+\.[^@\s]+$").unwrap();
    if !email_regex.is_match(email) {
        errors.push(ValidationError::InvalidEmail);
    }

    errors
}

pub fn unix_timestamp_to_datetime_string(timestamp: i64) -> String {
    // Convert Unix timestamp to DateTime<Utc>, then to NaiveDateTime
    let datetime = DateTime::<Utc>::from_timestamp(timestamp, 0)
        .unwrap_or_else(|| Utc::now())
        .naive_utc();

    // Format with milliseconds padding
    format!("{}.000", datetime.format("%Y-%m-%d %H:%M:%S"))
}

pub fn validate_username(username: &str) -> Vec<ValidationError> {
    let mut errors = Vec::new();

    if username.trim().is_empty() {
        errors.push(ValidationError::UsernameTooShort);
    }

    errors
}

#[allow(dead_code)]
pub fn validate_password(password: &str) -> Vec<ValidationError> {
    let mut errors = Vec::new();

    if password.len() < 6 {
        errors.push(ValidationError::PasswordTooShort);
    }

    errors
}

pub fn validate_email(email: &str) -> Vec<ValidationError> {
    let mut errors = Vec::new();

    let email_regex = regex::Regex::new(r"^[^@\s]+@[^@\s]+\.[^@\s]+$").unwrap();
    if !email_regex.is_match(email) {
        errors.push(ValidationError::InvalidEmail);
    }

    errors
}

pub fn parse_opml(opml_content: &str) -> Vec<(String, String)> {
    let parser = DomParser::new().unwrap();
    let doc = parser
        .parse_from_string(opml_content, SupportedType::TextXml)
        .unwrap()
        .dyn_into::<web_sys::Document>()
        .unwrap();

    let mut podcasts = Vec::new();
    let outlines = doc.query_selector_all("outline").unwrap();
    for i in 0..outlines.length() {
        if let Some(outline) = outlines
            .item(i)
            .and_then(|o| o.dyn_into::<web_sys::Element>().ok())
        {
            let title = outline.get_attribute("title").unwrap_or_default();
            let text = outline.get_attribute("text").unwrap_or_default();
            let final_title = if title.is_empty() { text } else { title };
            let xml_url = outline.get_attribute("xmlUrl").unwrap_or_default();
            podcasts.push((final_title, xml_url));
        }
    }
    podcasts
}

/// Hand `content` to the browser as a download named `file_name`.
pub fn save_bytes(file_name: &str, mime_type: &str, content: &[u8]) {
    let parts = js_sys::Array::new();
    parts.push(&js_sys::Uint8Array::from(content));
    let options = web_sys::BlobPropertyBag::new();
    options.set_type(mime_type);
    let Ok(blob) = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options) else { return };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else { return };
    if let Some(document) = web_sys::window().and_then(|w| w.document()) {
        if let Ok(a) = document.create_element("a") {
            let a: web_sys::HtmlAnchorElement = a.unchecked_into();
            a.set_href(&url);
            a.set_download(file_name);
            a.click();
        }
    }
    // Firefox cancels the download if the URL goes away in the same tick.
    Timeout::new(1_000, move || {
        let _ = web_sys::Url::revoke_object_url(&url);
    })
    .forget();
}

/// Format time in seconds to HH:MM:SS
pub fn format_time(time_in_seconds: i32) -> String {
    // regular integer division rounds toward zero
    let hours = time_in_seconds / 3600;
    let minutes = (time_in_seconds % 3600) / 60;
    let seconds = time_in_seconds % 60;
    format!("{:02}:{:02}:{:02}", hours, minutes, seconds)
}

/// Format time in seconds to HH:MM:SS or MM:SS if hours is 0
pub fn format_time_rm_hour(time_in_seconds: i32) -> String {
    let hours = time_in_seconds / 3600;
    let minutes = (time_in_seconds % 3600) / 60;
    let seconds = time_in_seconds % 60;

    if hours > 0 {
        format!("{:02}:{:02}:{:02}", hours, minutes, seconds)
    } else {
        format!("{:02}:{:02}", minutes, seconds)
    }
}

/// Format time in minutes to HH:MM
pub fn format_time_mins(time_in_minutes: i32) -> String {
    let hours = time_in_minutes / 60;
    let minutes = time_in_minutes % 60;
    format!("{:02}:{:02}", hours, minutes)
}

/// Parse time formatted as HH:MM:SS into seconds
pub fn convert_time_to_seconds(time: &str) -> Result<u32, Box<dyn std::error::Error>> {
    let parts: Vec<&str> = time.split(':').collect();

    match parts.len() {
        3 => {
            let hours: u32 = parts[0].parse()?;
            let minutes: u32 = parts[1].parse()?;
            let seconds: u32 = parts[2].parse()?;
            Ok(hours * 3600 + minutes * 60 + seconds)
        }
        2 => {
            let minutes: u32 = parts[0].parse()?;
            let seconds: u32 = parts[1].parse()?;
            Ok(minutes * 60 + seconds)
        }
        1 => {
            let seconds: u32 = parts[0].parse()?;
            Ok(seconds)
        }
        _ => Err("Invalid time format".into()),
    }
}

#[hook]
pub fn use_long_press(
    on_long_press: Callback<TouchEvent>,
    delay_ms: Option<u32>,
) -> (
    Callback<TouchEvent>,
    Callback<TouchEvent>,
    Callback<TouchEvent>,
    UseStateHandle<bool>,
    UseStateHandle<bool>,
) {
    let timeout_handle = use_state(|| None::<Timeout>);
    let is_long_press = use_state(|| false);
    let start_position = use_state(|| None::<(i32, i32)>);
    let is_pressing = use_state(|| false);

    // Configure the threshold for movement that cancels a long press
    let movement_threshold = 10; // pixels
    let delay = delay_ms.unwrap_or(600); // Increased to 600ms for better iOS compatibility

    let on_touch_start = {
        let timeout_handle = timeout_handle.clone();
        let is_long_press = is_long_press.clone();
        let start_position = start_position.clone();
        let is_pressing = is_pressing.clone();
        let on_long_press = on_long_press.clone();

        Callback::from(move |event: TouchEvent| {
            // Don't prevent default on touch start - let iOS handle it naturally

            // Disable text selection for iOS
            if let Some(target) = event.target() {
                if let Ok(element) = target.dyn_into::<web_sys::HtmlElement>() {
                    let _ = element.style().set_property("user-select", "none");
                    let _ = element.style().set_property("-webkit-user-select", "none");
                    let _ = element
                        .style()
                        .set_property("-webkit-touch-callout", "none");
                }
            }

            // Store the initial touch position
            if let Some(touch) = event.touches().get(0) {
                start_position.set(Some((touch.client_x(), touch.client_y())));
            }

            // Set pressing state for visual feedback
            is_pressing.set(true);

            // Reset long press state
            is_long_press.set(false);

            // Clear any existing timeout
            timeout_handle.set(None);

            // Create a timeout that will trigger the long press
            let on_long_press_clone = on_long_press.clone();
            let event_clone = event.clone();
            let is_long_press_clone = is_long_press.clone();

            let timeout = Timeout::new(delay, move || {
                is_long_press_clone.set(true);
                on_long_press_clone.emit(event_clone);
            });

            timeout_handle.set(Some(timeout));
        })
    };

    let on_touch_end = {
        let timeout_handle = timeout_handle.clone();
        let is_pressing = is_pressing.clone();

        Callback::from(move |event: TouchEvent| {
            // Clear the timeout if the touch ends before the long press is triggered
            timeout_handle.set(None);

            // Clear pressing state
            is_pressing.set(false);

            // Re-enable text selection
            if let Some(target) = event.target() {
                if let Ok(element) = target.dyn_into::<web_sys::HtmlElement>() {
                    let _ = element.style().remove_property("user-select");
                    let _ = element.style().remove_property("-webkit-user-select");
                    let _ = element.style().remove_property("-webkit-touch-callout");
                }
            }
        })
    };

    let on_touch_move = {
        let timeout_handle = timeout_handle.clone();
        let start_position = start_position.clone();
        let is_pressing = is_pressing.clone();

        Callback::from(move |event: TouchEvent| {
            // If the touch moves too much, cancel the long press
            if let Some((start_x, start_y)) = *start_position {
                if let Some(touch) = event.touches().get(0) {
                    let current_x = touch.client_x();
                    let current_y = touch.client_y();

                    let distance_x = (current_x - start_x).abs();
                    let distance_y = (current_y - start_y).abs();

                    if distance_x > movement_threshold || distance_y > movement_threshold {
                        // Movement exceeded threshold, cancel the long press
                        timeout_handle.set(None);
                        is_pressing.set(false);

                        // Re-enable text selection
                        if let Some(target) = event.target() {
                            if let Ok(element) = target.dyn_into::<web_sys::HtmlElement>() {
                                let _ = element.style().remove_property("user-select");
                                let _ = element.style().remove_property("-webkit-user-select");
                                let _ = element.style().remove_property("-webkit-touch-callout");
                            }
                        }
                    }
                }
            }
        })
    };

    (
        on_touch_start,
        on_touch_end,
        on_touch_move,
        is_long_press,
        is_pressing,
    )
}

/// A hook for setting up a context menu triggered by long press.
///
/// # Returns
/// - State tracking if the context menu is open
/// - State tracking the position of the context menu
/// - A reference to attach to the context button
/// - A callback to handle touchstart events
/// - A callback to handle touchend events
/// - A callback to handle touchmove events
/// - A callback to close the context menu
#[hook]
pub fn use_context_menu_long_press(
    delay_ms: Option<u32>,
) -> (
    UseStateHandle<bool>,
    UseStateHandle<(i32, i32)>,
    NodeRef,
    Callback<TouchEvent>,
    Callback<TouchEvent>,
    Callback<TouchEvent>,
    Callback<()>,
    bool,
) {
    let show_context_menu = use_state(|| false);
    let context_menu_position = use_state(|| (0, 0));
    let context_button_ref = use_node_ref();

    // Long press handler - simulate clicking the context button or show menu
    let on_long_press = {
        let context_button_ref = context_button_ref.clone();
        let show_context_menu = show_context_menu.clone();
        let context_menu_position = context_menu_position.clone();

        Callback::from(move |event: TouchEvent| {
            if let Some(touch) = event.touches().get(0) {
                // Record position for the context menu
                context_menu_position.set((touch.client_x(), touch.client_y()));

                // Find and click the context button (if it exists)
                if let Some(button) = context_button_ref.cast::<HtmlElement>() {
                    button.click();
                } else {
                    // If the button doesn't exist (maybe on mobile where it's hidden)
                    // we'll just set our state to show the menu
                    show_context_menu.set(true);
                }
            }
        })
    };

    // Setup long press detection
    let (on_touch_start, on_touch_end, on_touch_move, is_long_press_state, is_pressing_state) =
        use_long_press(on_long_press, delay_ms); // default to 600ms for long press

    let is_long_press = is_long_press_state;
    let is_pressing = is_pressing_state;

    // When long press is detected through the hook, update our state
    {
        let show_context_menu = show_context_menu.clone();
        use_effect_with(is_long_press.clone(), move |is_pressed| {
            if **is_pressed {
                show_context_menu.set(true);
            }
            || ()
        });
    }

    // Close context menu callback
    let close_context_menu = {
        let show_context_menu = show_context_menu.clone();
        Callback::from(move |_| {
            show_context_menu.set(false);
        })
    };

    (
        show_context_menu,
        context_menu_position,
        context_button_ref,
        on_touch_start,
        on_touch_end,
        on_touch_move,
        close_context_menu,
        *is_pressing,
    )
}

use serde_json::Value;

/// Format error messages to be more user-friendly
/// This function attempts to extract meaningful messages from error responses
pub fn format_error_message(error: &str) -> String {
    // Check if the error is in JSON format
    if let Ok(json) = serde_json::from_str::<Value>(error) {
        // Try to extract detail field from JSON
        if let Some(detail) = json.get("detail") {
            if let Some(detail_str) = detail.as_str() {
                return detail_str.to_string();
            }
        }

        // Try to extract message field from JSON
        if let Some(message) = json.get("message") {
            if let Some(message_str) = message.as_str() {
                return message_str.to_string();
            }
        }

        // Try to extract error field from JSON
        if let Some(error_field) = json.get("error") {
            if let Some(error_str) = error_field.as_str() {
                return error_str.to_string();
            }
        }
    }

    // If we can't parse as JSON or find specific fields, check for common patterns
    if error.contains("Error sending test notification:") {
        return error
            .replace("Error sending test notification:", "")
            .trim()
            .to_string();
    }

    // Check if error contains nested JSON strings and try to clean them up
    if error.contains("{\"") && error.contains("\"}") {
        let mut cleaned = error.to_string();
        // Remove common wrapper phrases
        let patterns = ["Error:", "Failed:", "Error sending", "Failed to"];
        for pattern in &patterns {
            cleaned = cleaned.replace(pattern, "");
        }

        // Try to parse any JSON strings within the error
        if let Ok(json) = serde_json::from_str::<Value>(&cleaned.trim()) {
            if let Some(detail) = json.get("detail") {
                if let Some(detail_str) = detail.as_str() {
                    return detail_str.to_string();
                }
            }
        }
    }

    // Return the original error as a fallback
    error.to_string()
}

// Local storage utilities for filtering preferences
pub fn get_filter_preference(page_type: &str) -> Option<String> {
    if let Some(window) = web_sys::window() {
        if let Ok(Some(storage)) = window.local_storage() {
            let key = format!("{}_sort_preference", page_type);
            if let Ok(Some(value)) = storage.get_item(&key) {
                return Some(value);
            }
        }
    }
    None
}

pub fn set_filter_preference(page_type: &str, sort_direction: &str) {
    if let Some(window) = web_sys::window() {
        if let Ok(Some(storage)) = window.local_storage() {
            let key = format!("{}_sort_preference", page_type);
            let _ = storage.set_item(&key, sort_direction);
        }
    }
}

pub fn get_default_sort_direction() -> &'static str {
    "newest"
}
