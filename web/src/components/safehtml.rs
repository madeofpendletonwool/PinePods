use crate::components::audio::AudioPlayerProps;
use crate::components::context::{AppState, NotificationState, UIState};
use crate::components::gen_funcs::sanitize_html_with_blank_target;
use crate::requests::episode::Episode;
use crate::components::i18n::use_translation;
use regex::Regex;
use gloo_events::{EventListener, EventListenerOptions, EventListenerPhase};
use std::cell::{Cell, RefCell};
use std::sync::OnceLock;
use wasm_bindgen::JsCast;
use web_sys::{Element, Node};
use yew::prelude::*;
use yewdux::prelude::*;

static TIMECODE_REGEXES: OnceLock<Vec<Regex>> = OnceLock::new();

fn get_timecode_regexes() -> &'static Vec<Regex> {
    TIMECODE_REGEXES.get_or_init(|| {
        [
            r"\((\d{1,2}):(\d{2}):(\d{2})\)",
            r"\[(\d{1,2}):(\d{2}):(\d{2})\]",
            r"\((\d{1,2}):(\d{2})\)",
            r"\[(\d{1,2}):(\d{2})\]",
            r"\b(\d{1,2}):(\d{2}):(\d{2})\b",
            r"\b(\d{1,2}):(\d{2})\b",
            r"(\d{1,2})h\s*(\d{1,2})m\s*(\d{1,2})s",
            r"(\d{1,2})h\s*(\d{1,2})m",
            r"(\d{1,2})m\s*(\d{1,2})s",
        ]
        .iter()
        .filter_map(|p| Regex::new(p).ok())
        .collect()
    })
}

// Original SafeHtml component properties
#[derive(Properties, PartialEq)]
pub struct Props {
    pub html: String,
    #[prop_or(true)]
    pub process_timecodes: bool,

    // Optional props for episode details when processing timecodes
    #[prop_or(None)]
    pub episode_url: Option<String>,
    #[prop_or(None)]
    pub episode_title: Option<String>,
    #[prop_or(None)]
    pub episode_description: Option<String>,
    #[prop_or(None)]
    pub episode_release_date: Option<String>,
    #[prop_or(None)]
    pub episode_artwork: Option<String>,
    #[prop_or(None)]
    pub episode_duration: Option<i32>,
    #[prop_or(None)]
    pub episode_id: Option<i32>,
    #[prop_or(None)]
    pub listen_duration: Option<i32>,
    #[prop_or(None)]
    pub is_youtube: Option<bool>,
    #[prop_or(None)]
    pub is_video: Option<bool>,
}

// Function to convert timecode to seconds
fn timecode_to_seconds(hours: Option<&str>, minutes: &str, seconds: Option<&str>) -> i32 {
    let h = hours.map_or(0, |h| h.parse::<i32>().unwrap_or(0));
    let m = minutes.parse::<i32>().unwrap_or(0);
    let s = seconds.map_or(0, |s| s.parse::<i32>().unwrap_or(0));

    h * 3600 + m * 60 + s
}

// Add these debug functions at the top of your file
fn log_debug(message: &str) {
    web_sys::console::log_1(&format!("[DEBUG] {}", message).into());
}

fn log_error(message: &str) {
    web_sys::console::error_1(&format!("[ERROR] {}", message).into());
}

/// Shown when a timecode is clicked; kept in the current language by each render.
#[derive(Clone, Default)]
struct TimecodeMessages {
    start_episode_first: String,
    start_episode_first_audio: String,
    starting_episode: String,
}

thread_local! {
    static TIMECODE_MESSAGES: RefCell<TimecodeMessages> = RefCell::default();
    static LISTENING: Cell<bool> = const { Cell::new(false) };
}

/// Handle clicks on timecodes, for the whole page. The rendered HTML is inserted as text, so the
/// spans can't carry listeners, and the content security policy rules out inline ones.
fn listen_for_timecode_clicks() {
    if LISTENING.with(|l| l.replace(true)) {
        return;
    }
    let Some(window) = web_sys::window() else { return };
    // Capture on the window comes before Yew's own listener, so the click doesn't also reach
    // whatever the description sits in.
    let options = EventListenerOptions { phase: EventListenerPhase::Capture, passive: false };
    EventListener::new_with_options(&window, "click", options, |event| {
        let span = event
            .target()
            .and_then(|t| t.dyn_into::<Element>().ok())
            .and_then(|e| e.closest("[data-timecode]").ok().flatten());
        if let Some(span) = span {
            event.prevent_default();
            event.stop_propagation();
            play_timecode(&span);
        }
    })
    .forget();
}

/// Seek to a timecode, starting its episode if another (or none) is playing.
fn play_timecode(span: &Element) {
    let number = |name: &str| span.get_attribute(name).and_then(|v| v.parse::<i32>().ok());
    let flag = |name: &str| span.get_attribute(name).as_deref() == Some("true");
    let Some(seconds) = number("data-timecode") else { return };
    let episode_id = number("data-episode-id").unwrap_or(-1);
    let ep_url = span.get_attribute("data-episode-url");
    let ep_title = span.get_attribute("data-episode-title").unwrap_or_default();
    let ep_artwork = span.get_attribute("data-episode-artwork").unwrap_or_default();
    let ep_duration = number("data-episode-duration").unwrap_or(0);
    let ev_is_youtube = flag("data-is-youtube");
    let ev_is_video = flag("data-is-video");
    if crate::requests::now_playing::speaker_plays_from(episode_id, ev_is_youtube, f64::from(seconds)) {
        return;
    }
    let messages = TIMECODE_MESSAGES.with(|m| m.borrow().clone());
    let dispatch = Dispatch::<UIState>::global();

    // Check current state
    let mut is_current_episode = false;
    let mut has_media = false;

    dispatch.reduce_mut(|state| {
        has_media = state.media_element.is_some() || state.audio_element.is_some();

        if let Some(current) = &state.currently_playing {
            is_current_episode = current.episode_id == episode_id;
        }
    });

    if is_current_episode && has_media {
        // Seek in the currently playing episode
        dispatch.reduce_mut(|state| {
            let t = seconds as f64;
            if let Some(media) = &state.media_element {
                media.set_current_time(t);
                state.current_time_seconds = t;
                if !state.audio_playing.unwrap_or(false) {
                    let _ = media.play();
                    state.audio_playing = Some(true);
                }
            } else if let Some(audio) = &state.audio_element {
                audio.set_current_time(t);
                state.current_time_seconds = t;
                if !state.audio_playing.unwrap_or(false) {
                    let _ = audio.play();
                    state.audio_playing = Some(true);
                }
            }
        });
    } else if !is_current_episode {
        if let Some(url) = ep_url {
            // Auto-play the episode from the timecode
            let dispatch_for_media = dispatch.clone();
            let url_clone = url.clone();
            let ep_title_clone = ep_title.clone();
            let ep_artwork_clone = ep_artwork.clone();
            let starting_msg = messages.starting_episode.clone();
            dispatch.reduce_mut(move |state| {
                state.audio_playing = Some(true);
                state.playback_speed = 1.0;
                // Keep the live session volume; do NOT reset on episode switch (#775).
                state.offline = Some(false);
                let ep = Episode {
                    episodeid: episode_id,
                    episodeurl: url_clone.clone(),
                    episodetitle: ep_title_clone.clone(),
                    episodeartwork: ep_artwork_clone.clone(),
                    episodeduration: ep_duration,
                    is_youtube: ev_is_youtube,
                    is_video: ev_is_video,
                    ..Episode::default()
                };
                state.currently_playing = Some(AudioPlayerProps {
                    episode: ep,
                    src: url_clone.clone(),
                    title: ep_title_clone.clone(),
                    description: String::new(),
                    release_date: String::new(),
                    artwork_url: ep_artwork_clone.clone(),
                    duration: ep_duration.to_string(),
                    episode_id: episode_id,
                    duration_sec: ep_duration as f64,
                    start_pos_sec: seconds as f64,
                    end_pos_sec: 0.0,
                    offline: false,
                    is_youtube: ev_is_youtube,
                    is_video: ev_is_video,
                });
                state.set_media_source(url_clone.clone(), ev_is_video, dispatch_for_media);
                let session_vol = state.effective_volume();
                if let Some(media) = &state.media_element {
                    media.set_current_time(seconds as f64);
                    // Apply the live session volume to the new element (#828/#775)
                    media.set_volume(session_vol / 100.0);
                    let _ = media.play();
                }
            });
            Dispatch::<NotificationState>::global().reduce_mut(move |ns| {
                ns.info_message = Some(starting_msg);
            });
        } else {
            // No URL available
            let msg = messages.start_episode_first.clone();
            Dispatch::<NotificationState>::global().reduce_mut(move |ns| {
                ns.info_message = Some(msg);
            });
        }
    } else {
        // is_current_episode but no media element yet
        let msg = messages.start_episode_first_audio.clone();
        Dispatch::<NotificationState>::global().reduce_mut(move |ns| {
            ns.info_message = Some(msg);
        });
    }
}

/// `html_content` with its timecodes made clickable.
fn process_timecodes(
    html_content: &str,
    episode_props: &Props,
) -> String {
    // If the content is empty, return early
    if html_content.is_empty() {
        log_debug("html_content is empty, returning early");
        return String::new();
    }

    // Create a temporary div to hold the HTML content
    let document = match web_sys::window().and_then(|win| win.document()) {
        Some(doc) => doc,
        None => {
            log_error("Failed to get document");
            return html_content.to_string();
        }
    };

    let temp_div = match document.create_element("div") {
        Ok(div) => div,
        Err(e) => {
            log_error(format!("Failed to create div: {:?}", e).as_str());
            return html_content.to_string();
        }
    };

    temp_div.set_inner_html(html_content);

    // Process all text nodes recursively
    process_node(
        &temp_div,
        get_timecode_regexes(),
        &document,
        episode_props,
    );

    // Return the processed HTML
    let result = temp_div.inner_html();
    result
}

// Helper function to process nodes recursively with error handling
fn process_node(
    node: &Node,
    patterns: &[Regex],
    document: &web_sys::Document,
    episode_props: &Props,
) {
    // Skip processing if node is a script, style, or already a link
    if let Some(element) = node.dyn_ref::<Element>() {
        let tag_name = element.tag_name().to_lowercase();
        if tag_name == "script" || tag_name == "style" || tag_name == "a" {
            return;
        }
    }

    // Process text nodes
    if let Some(text) = node.node_value() {
        if !text.trim().is_empty() {
            let mut has_timecode = false;
            let mut replacements = vec![];

            // Try each pre-compiled pattern
            for (idx, regex) in patterns.iter().enumerate() {
                if regex.is_match(&text) {
                    for cap in regex.captures_iter(&text) {
                        let full_match = match cap.get(0) {
                            Some(m) => m,
                            None => continue,
                        };

                        let start_idx = full_match.start();
                        let end_idx = full_match.end();
                        // ADD THE URL CHECK RIGHT HERE! - Before checking for duplicates
                        let text_before = if start_idx > 0 {
                            &text[..start_idx]
                        } else {
                            ""
                        };
                        let text_after = if end_idx < text.len() {
                            &text[end_idx..]
                        } else {
                            ""
                        };

                        // Skip if this looks like part of a URL
                        if text_before.ends_with("http://")
                            || text_before.ends_with("https://")
                            || text_before.ends_with("www.")
                            || text_after.starts_with(".com")
                            || text_after.starts_with(".net")
                            || text_after.starts_with(".org")
                            || text_after.starts_with(".online")
                        {
                            // Added .online for your specific case
                            continue;
                        }

                        // Check if this timecode has already been processed
                        // (Avoid duplicating the same timecode in overlapping matches)
                        if replacements.iter().any(|(s, e, _, _)| {
                            (*s <= start_idx && *e > start_idx) || (*s < end_idx && *e >= end_idx)
                        }) {
                            continue;
                        }

                        // Extract time components — dispatch by index matching get_timecode_regexes order:
                        // 0,1,4,6 → h:m:s   2,3,5,8 → m:s   7 → h:m
                        let (hours, minutes, seconds) = match idx {
                            0 | 1 | 4 | 6 => {
                                let hrs = cap.get(1).map(|m| m.as_str());
                                let mins = cap.get(2).map(|m| m.as_str()).unwrap_or("0");
                                let secs = cap.get(3).map(|m| m.as_str());
                                (hrs, mins, secs)
                            }
                            7 => {
                                let hrs = cap.get(1).map(|m| m.as_str());
                                let mins = cap.get(2).map(|m| m.as_str()).unwrap_or("0");
                                (hrs, mins, None)
                            }
                            _ => {
                                let mins = cap.get(1).map(|m| m.as_str()).unwrap_or("0");
                                let secs = cap.get(2).map(|m| m.as_str());
                                (None, mins, secs)
                            }
                        };

                        let total_seconds = timecode_to_seconds(hours, minutes, seconds);

                        replacements.push((
                            start_idx,
                            end_idx,
                            text[start_idx..end_idx].to_string(),
                            total_seconds,
                        ));
                        has_timecode = true;
                    }
                }
            }
            if has_timecode && !replacements.is_empty() {
                // Sort replacements by start position (normal order, not reverse)
                replacements.sort_by(|a, b| a.0.cmp(&b.0));

                // Get the parent node to replace the text node
                if let Some(parent) = node.parent_node() {
                    // Create a new document fragment
                    let fragment = document.create_document_fragment();

                    let mut last_end = 0;

                    // Process each replacement
                    for (start, end, match_text, seconds) in &replacements {
                        // Add text before this timecode
                        if *start > last_end {
                            let before_text = document.create_text_node(&text[last_end..*start]);
                            match fragment.append_child(&before_text) {
                                Ok(_) => {}
                                Err(e) => log_error(
                                    format!("Failed to append before_text: {:?}", e).as_str(),
                                ),
                            }
                        }

                        // Create span element for the timecode
                        let span = match document.create_element("span") {
                            Ok(el) => el,
                            Err(e) => {
                                log_error(
                                    format!("Failed to create span element: {:?}", e).as_str(),
                                );
                                continue;
                            }
                        };

                        span.set_text_content(Some(match_text));

                        // Style and attributes
                        match span.set_attribute(
                            "style",
                            "color: #3498db; cursor: pointer; text-decoration: none; display: inline-block;",
                        ) {
                            Ok(_) => {},
                            Err(e) => log_error(format!("Failed to set style attribute: {:?}", e).as_str()),
                        }

                        match span.set_attribute("data-timecode", &seconds.to_string()) {
                            Ok(_) => {}
                            Err(e) => log_error(
                                format!("Failed to set data-timecode attribute: {:?}", e).as_str(),
                            ),
                        }

                        // Episode metadata for auto-play when not currently playing
                        if let Some(url) = &episode_props.episode_url {
                            let _ = span.set_attribute("data-episode-url", url);
                        }
                        if let Some(title) = &episode_props.episode_title {
                            let _ = span.set_attribute("data-episode-title", title);
                        }
                        if let Some(artwork) = &episode_props.episode_artwork {
                            let _ = span.set_attribute("data-episode-artwork", artwork);
                        }
                        if let Some(dur) = &episode_props.episode_duration {
                            let _ = span.set_attribute("data-episode-duration", &dur.to_string());
                        }
                        let _ = span.set_attribute("data-is-youtube", &episode_props.is_youtube.unwrap_or(false).to_string());
                        let _ = span.set_attribute("data-is-video", &episode_props.is_video.unwrap_or(false).to_string());

                        match span.set_attribute("role", "button") {
                            Ok(_) => {}
                            Err(e) => {
                                log_error(format!("Failed to set role attribute: {:?}", e).as_str())
                            }
                        }

                        match span.set_attribute("tabindex", "0") {
                            Ok(_) => {}
                            Err(e) => log_error(
                                format!("Failed to set tabindex attribute: {:?}", e).as_str(),
                            ),
                        }

                        match span.set_attribute("class", "timecode-link") {
                            Ok(_) => {}
                            Err(e) => log_error(
                                format!("Failed to set class attribute: {:?}", e).as_str(),
                            ),
                        }

                        if let Some(id) = episode_props.episode_id {
                            let _ = span.set_attribute("data-episode-id", &id.to_string());
                        }

                        // Add the span to the fragment
                        match fragment.append_child(&span) {
                            Ok(_) => {}
                            Err(e) => log_error(format!("Failed to append span: {:?}", e).as_str()),
                        }

                        last_end = *end;
                    }

                    // Add any remaining text after the last replacement
                    if last_end < text.len() {
                        let after_text = document.create_text_node(&text[last_end..]);
                        match fragment.append_child(&after_text) {
                            Ok(_) => {}
                            Err(e) => {
                                log_error(format!("Failed to append after_text: {:?}", e).as_str())
                            }
                        }
                    }

                    // Replace the original text node with our fragment
                    match parent.replace_child(&fragment, node) {
                        Ok(_) => {}
                        Err(e) => log_error(format!("Failed to replace node: {:?}", e).as_str()),
                    }
                } else {
                    log_error("No parent node found for replacement");
                }
            }
        }
    } else if node.has_child_nodes() {
        // Process child nodes recursively (but create a copy to avoid mutation during iteration)
        let child_count = node.child_nodes().length();
        let mut children = Vec::with_capacity(child_count as usize);

        for i in 0..child_count {
            if let Some(child) = node.child_nodes().get(i) {
                children.push(child);
            }
        }

        for child in children {
            process_node(
                &child,
                patterns,
                document,
                episode_props,
            );
        }
    }
}

// Hook-free HTML renderer for the common "just display this sanitized HTML" case. Does not sanitize:
// the caller must have already.
// Use this instead of `SafeHtml` when you do NOT need timecode processing — it skips the
// four hook registrations (use_translation / use_store / use_selector / use_dispatch) that
// SafeHtml installs unconditionally. Critical for hot lists (EpisodeListItem renders ~50+
// of these per page, where the SafeHtml hook overhead is significant).
//
// Props are PartialEq so Yew will skip re-rendering when the html string is unchanged —
// meaning no new <div> allocation when the parent re-renders with the same content.
#[derive(Properties, PartialEq)]
pub struct RawHtmlProps {
    pub html: String,
}

#[function_component(RawHtml)]
pub fn raw_html(props: &RawHtmlProps) -> Html {
    let div = match gloo_utils::document().create_element("div") {
        Ok(el) => el,
        Err(_) => gloo_utils::document().create_element("span").unwrap(),
    };
    div.set_inner_html(&props.html);
    Html::VRef(div.into())
}

// Also update the SafeHtml component to add logging
#[function_component(SafeHtml)]
pub fn safe_html(props: &Props) -> Html {
    let (i18n, _) = use_translation();
    let (state, _dispatch) = use_store::<AppState>();
    // Descriptions come straight from feeds and search results.
    let clean_html = use_memo(props.html.clone(), |html| sanitize_html_with_blank_target(html));
    let signed_in = state.auth_details.as_ref().is_some_and(|a| a.api_key.is_some()) && state.user_details.is_some();

    let processed_html = if props.process_timecodes && signed_in {
        TIMECODE_MESSAGES.with(|m| {
            *m.borrow_mut() = TimecodeMessages {
                start_episode_first: i18n.t("safehtml.start_episode_first"),
                start_episode_first_audio: i18n.t("safehtml.start_episode_first_audio"),
                starting_episode: i18n.t("safehtml.starting_episode_for_timecode"),
            }
        });
        listen_for_timecode_clicks();
        process_timecodes(&clean_html, props)
    } else {
        (*clean_html).clone()
    };

    // Create the div just like the original implementation
    let div = match gloo_utils::document().create_element("div") {
        Ok(el) => el,
        Err(e) => {
            log_error(format!("Failed to create div: {:?}", e).as_str());
            // Fallback - we need to return something
            gloo_utils::document().create_element("span").unwrap()
        }
    };

    div.set_inner_html(&processed_html);

    // Return the VRef just like the original implementation
    Html::VRef(div.into())
}
