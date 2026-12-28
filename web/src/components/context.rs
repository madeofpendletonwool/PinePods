use crate::components::audio::AudioPlayerProps;
use crate::components::hls;
use crate::components::notification_center::TaskProgress;
use crate::pages::podcast_layout::ClickedFeedURL;
use crate::pages::podcasts::PodcastLayout;
use crate::requests::episode::Episode;
use crate::requests::login_requests::GetUserDetails;
use crate::requests::login_requests::LoginServerRequest;
use crate::requests::login_requests::GetApiDetails;
use crate::requests::pod_req::PodcastResponseExtra;

use crate::requests::pod_req::{
    Chapter, Funding, HomeOverview, Playlist, PodcastResponse, PodrollItem, QueuedEpisodesResponse,
    RefreshProgress, SharedEpisodeResponse, Transcript, Value,
};
use crate::requests::people_req::CreditedPerson;
use crate::requests::search_pods::{
    PodcastFeedResult, PodcastSearchResult, SearchResponse, YouTubeChannel,
    YouTubeSearchResults,
};
use crate::requests::stat_reqs::{UserStats, ExtendedUserStats};
use serde::Deserialize;
use serde_json::{from_str, json};
use std::collections::HashSet;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::window;
use web_sys::{HtmlAudioElement, HtmlVideoElement, HtmlMediaElement};
use yewdux::prelude::*;
use js_sys;

#[allow(dead_code)]
pub enum AppStateMsg {
    UpdateSelectedEpisodesForDeletion(i32),
    DeleteSelectedEpisodes,
}

impl Reducer<AppState> for AppStateMsg {
    fn apply(self, mut state: Rc<AppState>) -> Rc<AppState> {
        let state_mut = Rc::make_mut(&mut state);

        match self {
            AppStateMsg::UpdateSelectedEpisodesForDeletion(episode_id) => {
                state_mut.selected_episodes_for_deletion.insert(episode_id);
            }
            AppStateMsg::DeleteSelectedEpisodes => {
                state_mut.selected_episodes_for_deletion.clear();
            }
        }

        state
    }
}

#[derive(Default, PartialEq, Clone, Store)]
pub struct ExpandedDescriptions {
    pub expanded_descriptions: HashSet<String>,
}

#[derive(Default, Clone, PartialEq, Store)]
#[allow(dead_code)]
pub struct PlaylistState {
    pub include_unplayed: bool,
    pub include_partially_played: bool,
    pub include_played: bool,
    pub name: String,
    pub description: String,
    pub min_duration: String,
    pub max_duration: String,
    pub sort_order: String,
    pub group_by_podcast: bool,
    pub max_episodes: String,
    pub icon_name: String,
    pub play_progress_min: String,
    pub play_progress_max: String,
    pub time_filter_hours: String,
}

#[derive(Default, Deserialize, Clone, PartialEq, Store, Debug)]
pub struct AppState {
    pub user_details: Option<GetUserDetails>,
    pub auth_details: Option<LoginServerRequest>,
    pub server_details: Option<GetApiDetails>,
    #[serde(default)]
    pub selected_episodes_for_deletion: HashSet<i32>,
    pub reload_occured: Option<bool>,
}

/// Episode navigation state kept separate from AppState to prevent re-renders on every episode
/// navigation (clicking to view an episode page sets these before audio starts playing).
/// Distinct from UIState.currently_playing, which tracks what is *playing*, not what is *viewed*.
#[derive(Default, Deserialize, Clone, PartialEq, Store, Debug)]
pub struct EpisodeNavigationState {
    pub selected_episode_id: Option<i32>,
    pub selected_episode_url: Option<String>,
    pub selected_episode_audio_url: Option<String>,
    pub selected_podcast_title: Option<String>,
    #[serde(default)]
    pub selected_is_youtube: bool,
}

/// Podcast feed state kept separate from AppState so that podcast browsing
/// and add/remove actions do not trigger re-renders across all ~50 AppState subscribers.
#[derive(Default, Deserialize, Clone, PartialEq, Store, Debug)]
pub struct PodcastFeedState {
    pub clicked_podcast_info: Option<ClickedFeedURL>,
    pub podcast_feed_return: Option<PodcastResponse>,
    pub podcast_feed_return_extra: Option<PodcastResponseExtra>,
    pub podcast_added: Option<bool>,
}

/// Episode detail state kept separate from AppState so that episode page navigation
/// does not trigger re-renders across all ~50 AppState subscribers.
#[derive(Default, Deserialize, Clone, PartialEq, Store, Debug)]
pub struct EpisodeDetailState {
    pub fetched_episode: Option<Episode>,
    pub shared_fetched_episode: Option<SharedEpisodeResponse>,
    pub person_episode: Option<bool>,
}

/// Search-specific state kept separate from AppState so that search keystrokes
/// (which mutate on every character typed) do not trigger re-renders across all
/// ~50 AppState subscribers.
#[derive(Default, Deserialize, Clone, PartialEq, Store, Debug)]
pub struct SearchState {
    pub search_results: Option<PodcastSearchResult>,
    pub podcast_feed_results: Option<PodcastFeedResult>,
    pub search_episodes: Option<SearchResponse>,
    pub youtube_search_results: Option<YouTubeSearchResults>,
    pub selected_youtube_channel: Option<YouTubeChannel>,
    pub is_youtube_loading: Option<bool>,
}

/// User preference state kept separate from AppState so that settings changes
/// do not trigger re-renders across all ~50 AppState subscribers.
#[derive(Default, Deserialize, Clone, PartialEq, Store, Debug)]
pub struct UserPreferencesState {
    pub user_tz: Option<String>,
    pub hour_preference: Option<i16>,
    pub date_format: Option<String>,
    pub selected_theme: Option<String>,
    pub podcast_layout: Option<PodcastLayout>,
    pub gravatar_url: Option<String>,
}


/// Home page state kept separate from AppState so that home page data loading does not
/// trigger re-renders across all ~50 AppState subscribers.
#[derive(Default, Deserialize, Clone, PartialEq, Store, Debug)]
pub struct HomePageState {
    pub home_overview: Option<HomeOverview>,
}

/// Playlist data state kept separate from AppState so that playlist mutations do not
/// trigger re-renders across all ~50 AppState subscribers.
#[derive(Default, Deserialize, Clone, PartialEq, Store, Debug)]
pub struct PlaylistDataState {
    pub playlists: Option<Vec<Playlist>>,
}

/// A durable, no-progress notification ("message"/"alert") shown in the Activity
/// center's Messages / "Needs attention" sections. Mirrors the backend
/// `InAppNotification` (rust-api `services/task_manager.rs`). Distinct from a
/// `TaskProgress` (which has progress + a lifecycle) and from a transient toast.
#[derive(Deserialize, Clone, PartialEq, Debug)]
pub struct NotificationMessage {
    pub id: String,
    pub user_id: i32,
    pub category: String,
    /// "info" | "success" | "warning" | "error". `warning`/`error` count toward
    /// the bell badge.
    pub severity: String,
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub episode_id: Option<i32>,
    #[serde(default)]
    pub podcast_id: Option<i32>,
    #[serde(default)]
    pub art_url: Option<String>,
    #[serde(default)]
    pub link: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub read: bool,
    #[serde(default)]
    pub expires_at: Option<String>,
}

/// Notification-only state, kept separate from AppState so that episode list pages
/// do not re-render when a toast fires.
///
/// Three tiers (see the notification redesign):
/// - `active_tasks` — ongoing, progress-bearing background operations.
/// - `messages` — durable server-side alerts (survive reload, cleared explicitly).
/// - `info_message`/`error_message` — transient toast feedback for client-initiated
///   actions (flash and gone; never persisted, never in the drawer).
#[derive(Default, Clone, PartialEq, Store, Debug)]
pub struct NotificationState {
    pub info_message: Option<String>,
    pub error_message: Option<String>,
    pub active_tasks: Option<Vec<TaskProgress>>,
    pub messages: Vec<NotificationMessage>,
    /// Notices this client raises itself (ids start with `local:`). Shown with `messages`, but
    /// kept apart because server refreshes replace `messages` wholesale.
    pub local_messages: Vec<NotificationMessage>,
    pub refresh_progress: Option<RefreshProgress>,
}

/// localStorage key remembering a dismissed local notice's title, so it stays hidden until
/// its text changes (for example the count it reports).
fn dismissed_notice_key(id: &str) -> String {
    format!("pinepods_dismissed_{id}")
}

impl NotificationState {
    /// Show a client-side notice in the Activity center unless this exact text was dismissed.
    pub fn show_local_notice(&mut self, notice: NotificationMessage) {
        let storage = window().and_then(|w| w.local_storage().ok().flatten());
        let dismissed = storage
            .and_then(|s| s.get_item(&dismissed_notice_key(&notice.id)).ok().flatten())
            .map_or(false, |title| title == notice.title);
        self.local_messages.retain(|m| m.id != notice.id);
        if !dismissed {
            self.local_messages.insert(0, notice);
        }
    }

    /// Dismiss a client-side notice and remember it. Returns false for server messages.
    pub fn dismiss_local_notice(&mut self, id: &str) -> bool {
        let Some(pos) = self.local_messages.iter().position(|m| m.id == id) else {
            return false;
        };
        let notice = self.local_messages.remove(pos);
        if let Some(storage) = window().and_then(|w| w.local_storage().ok().flatten()) {
            let _ = storage.set_item(&dismissed_notice_key(id), &notice.title);
        }
        true
    }
}

/// Drives the global "Add to Collection" picker overlay. Kept as its own store so a
/// single modal instance lives at the app root (not inside each row's context menu),
/// which avoids remount/flicker when the episode list re-renders.
#[derive(Default, Clone, PartialEq, Store, Debug)]
pub struct CollectionModalState {
    pub open: bool,
    pub episode: Option<Episode>,
    /// Multi-select mode: `(episode_id, is_youtube)` for every selected episode. When non-empty
    /// the picker adds them all to the chosen collection instead of toggling `episode`.
    pub bulk_episodes: Vec<(i32, bool)>,
    /// Broadcast when an episode is removed from a collection via this global picker modal, so a
    /// collection page currently showing that collection can drop the card live without a refetch.
    /// `(episode_id, collection_id, nonce)`; the nonce distinguishes repeated removals so a
    /// subscriber processes each exactly once.
    pub last_removed: Option<(i32, i32, u32)>,
}

/// Coordinates which episode "more options" context menu is currently open so
/// that opening one closes any other. Holds the unique instance id of the open
/// menu, or None when all are closed.
#[derive(Default, Clone, PartialEq, Store, Debug)]
pub struct ContextMenuState {
    pub open_id: Option<u64>,
}

/// Episode-specific status state kept separate from AppState so that the
/// ~50+ components subscribing to AppState do NOT re-render on every
/// save/download/queue/complete action.
#[derive(Default, Deserialize, Clone, PartialEq, Store, Debug)]
pub struct EpisodeStatusState {
    #[serde(default)]
    pub saved_episodes: Vec<Episode>,
    #[serde(default)]
    pub downloaded_episodes: DownloadedEpisodeRecords,
    pub queued_episodes: Option<QueuedEpisodesResponse>,
    pub queued_episode_ids: Option<Vec<i32>>,
    #[serde(default)]
    pub completed_episodes: HashSet<i32>,
}

impl EpisodeStatusState {
    pub fn saved_episode_ids(&self) -> impl Iterator<Item = i32> + '_ {
        self.saved_episodes.iter().map(|e| e.episodeid)
    }
}

/// Loading state kept separate from AppState so that the ~50+ components
/// subscribing to AppState do NOT re-render on every page navigation or fetch.
#[derive(Default, Deserialize, Clone, PartialEq, Store, Debug)]
pub struct PageLoadState {
    pub is_loading: Option<bool>,
    pub is_refreshing: Option<bool>,
}

/// A collection of records for episodes downloaded either locally or on the server.
/// Mutating this collection does not affect the filesystem and episodes will need
/// to be downloaded or deleted to match changes made here.
#[derive(Default, Deserialize, Clone, PartialEq, Debug)]
pub struct DownloadedEpisodeRecords {
    episodes: Vec<Episode>,
    local_ids: HashSet<i32>,
    server_ids: HashSet<i32>,
}

#[allow(dead_code)]
impl DownloadedEpisodeRecords {
    /// Creates an iterator of all downloaded &Episode
    pub fn episodes(&self) -> impl Iterator<Item = &Episode> + '_ {
        self.episodes.iter()
    }

    /// Creates an unordered iterator over ids for episodes downloaded locally
    pub fn local_ids(&self) -> impl Iterator<Item = i32> + '_ {
        self.local_ids.iter().map(|id| id.clone())
    }

    /// Creates an unordered iterator over ids for episodes downloaded to the server
    pub fn server_ids(&self) -> impl Iterator<Item = i32> + '_ {
        self.server_ids.iter().map(|id| id.clone())
    }

    /// Checks if episode is downloaded to the server
    pub fn is_server_download(&self, id: i32) -> bool {
        self.server_ids.contains(&id)
    }

    /// Checks if episode is downloaded to the server
    pub fn is_local_download(&self, id: i32) -> bool {
        self.local_ids.contains(&id)
    }

    /// Checks if episode is downloaded to either the server or locally
    pub fn is_download(&self, id: i32) -> bool {
        return self.is_local_download(id) || self.is_server_download(id);
    }

    /// Add a record of an Episode downloaded locally
    pub fn push_local(&mut self, episode: Episode) {
        let id = episode.episodeid;
        // only add Episode if the id doesn't exist in either set
        if !self.server_ids.contains(&episode.episodeid)
            && !self.local_ids.contains(&episode.episodeid)
        {
            self.episodes.push(episode);
        }

        self.local_ids.insert(id);
    }

    /// Add a record of an Episode downloaded to the server
    pub fn push_server(&mut self, episode: Episode) {
        let id = episode.episodeid;
        // only add Episode if the id doesn't exist in either set
        if !self.server_ids.contains(&episode.episodeid)
            && !self.local_ids.contains(&episode.episodeid)
        {
            self.episodes.push(episode);
        }

        self.server_ids.insert(id);
    }

    /// Remove the record of an Episode downloaded locally
    pub fn remove_local(&mut self, id: i32) {
        self.local_ids.remove(&id);

        // remove the ep if it isn't also downloaded on the server
        if !self.server_ids.contains(&id) {
            self.episodes.retain(|ep| ep.episodeid != id);
        }
    }

    /// Remove the record of an Episode downloaded on the server
    pub fn remove_server(&mut self, id: i32) {
        self.server_ids.remove(&id);

        // remove the ep if it isn't also downloaded locally
        if !self.local_ids.contains(&id) {
            self.episodes.retain(|ep| ep.episodeid != id);
        }
    }

    pub fn clear(&mut self) {
        self.episodes.clear();
        self.server_ids.clear();
        self.local_ids.clear();
    }

    /// Remove all records of episodes downloaded locally
    pub fn clear_local(&mut self) {
        for id in self.local_ids.drain() {
            if !self.server_ids.contains(&id) {
                self.episodes.retain(|ep| ep.episodeid != id);
            }
        }
    }

    /// Remove all records of episodes downloaded on the server
    pub fn clear_server(&mut self) {
        for id in self.local_ids.drain() {
            if !self.server_ids.contains(&id) {
                self.episodes.retain(|ep| ep.episodeid != id);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.episodes.len()
    }
}

#[derive(Default, Deserialize, Clone, PartialEq, Store, Debug)]
pub struct UserStatsStore {
    pub stats: Option<UserStats>,
    pub extended_stats: Option<ExtendedUserStats>,
    pub pinepods_version: Option<String>,
}

#[derive(Default, Deserialize, Clone, PartialEq, Store, Debug)]
pub struct SettingsState {
    pub active_tab: Option<String>,
}

// MediaElement wrapper to handle both audio and video elements polymorphically
#[derive(Clone, PartialEq, Debug)]
pub enum MediaElement {
    Audio(HtmlAudioElement),
    Video(HtmlVideoElement),
}

impl MediaElement {
    pub fn as_media_element(&self) -> &HtmlMediaElement {
        match self {
            MediaElement::Audio(audio) => audio.unchecked_ref(),
            MediaElement::Video(video) => video.unchecked_ref(),
        }
    }

    pub fn current_time(&self) -> f64 {
        self.as_media_element().current_time()
    }

    pub fn set_current_time(&self, time: f64) {
        let element = self.as_media_element();
        // A live stream has nowhere to go.
        if element.duration().is_infinite() && hls::playing_live() {
            return;
        }
        if hls::owns(element) && hls::start_at(element, time) {
            return;
        }
        element.set_current_time(time);
    }

    pub fn duration(&self) -> f64 {
        self.as_media_element().duration()
    }

    pub fn pause(&self) -> Result<(), JsValue> {
        let element = self.as_media_element();
        if hls::owns(element) {
            hls::pause(element);
            return Ok(());
        }
        element.pause()
    }

    pub fn play(&self) -> Result<js_sys::Promise, JsValue> {
        let element = self.as_media_element();
        if hls::owns(element) {
            return Ok(hls::play(element));
        }
        // After an error (the connection dropped) play() alone can't succeed: load the source
        // again, from the same place.
        if element.error().is_some() {
            let (src, position, rate) = (element.src(), element.current_time(), element.playback_rate());
            element.set_src(&src);
            element.set_current_time(position);
            element.set_playback_rate(rate);
        }
        element.play()
    }

    pub fn set_src(&self, src: &str) {
        hls::set_src(self.as_media_element(), src);
    }

    pub fn set_volume(&self, volume: f64) {
        self.as_media_element().set_volume(volume);
    }

    pub fn set_playback_rate(&self, rate: f64) {
        hls::set_rate(self.as_media_element(), rate);
        self.as_media_element().set_playback_rate(rate);
    }

    pub fn set_onended(&self, callback: Option<&js_sys::Function>) {
        self.as_media_element().set_onended(callback);
    }

    pub fn dispatch_event(&self, event: &web_sys::Event) -> Result<bool, JsValue> {
        self.as_media_element().dispatch_event(event)
    }

    pub fn add_event_listener_with_callback(
        &self,
        event: &str,
        callback: &js_sys::Function,
    ) -> Result<(), JsValue> {
        self.as_media_element()
            .add_event_listener_with_callback(event, callback)
    }
}

/// Waits before each attempt to continue after a playback error.
const RECOVERY_DELAYS_MS: [u32; 4] = [1_000, 3_000, 8_000, 20_000];

/// Show the episode as paused and say that it can't be played.
fn give_up(element: &HtmlMediaElement, dispatch: &Dispatch<UIState>) {
    crate::components::progress::play_failed();
    let _ = element.pause();
    let wanted = dispatch.get().audio_playing == Some(true);
    dispatch.reduce_mut(|state| {
        state.audio_playing = Some(false);
        state.loading_episode_id = None;
    });
    if wanted {
        let message = crate::components::i18n::current().t("audio.could_not_play");
        Dispatch::<NotificationState>::global().reduce_mut(|state| state.error_message = Some(message));
    }
}

/// Continue from the same place when the connection to the episode drops: browsers give up on
/// the element at the first network error. After the last attempt it shows as paused, and play
/// tries again.
fn recover_from_errors(element: &HtmlMediaElement, dispatch: Dispatch<UIState>) {
    let attempts = std::rc::Rc::new(std::cell::Cell::new(0usize));
    // Playing on for a while means the connection is back.
    let settled = attempts.clone();
    let recovered_at = std::rc::Rc::new(std::cell::Cell::new(0.0));
    let started = recovered_at.clone();
    gloo_events::EventListener::new(element, "timeupdate", move |event| {
        if settled.get() == 0 {
            return;
        }
        let position = event.target().and_then(|t| t.dyn_into::<HtmlMediaElement>().ok()).map_or(0.0, |e| e.current_time());
        if position - started.get() > 10.0 {
            settled.set(0);
        }
    })
    .forget();
    gloo_events::EventListener::new(element, "error", move |event| {
        let Some(element) = event.target().and_then(|t| t.dyn_into::<HtmlMediaElement>().ok()) else { return };
        let ours = |state: &UIState| state.media_element.as_ref().is_some_and(|m| m.as_media_element() == &element);
        let position = element.current_time();
        // Released.
        if !ours(&dispatch.get()) || hls::owns(&element) {
            return;
        }
        // Nothing of it ever loaded, so there is no connection to win back.
        if attempts.get() == 0 && element.ready_state() == 0 {
            give_up(&element, &dispatch);
            return;
        }
        if position <= 0.0 {
            return;
        }
        let Some(delay) = RECOVERY_DELAYS_MS.get(attempts.get()).copied() else {
            attempts.set(0);
            give_up(&element, &dispatch);
            return;
        };
        if dispatch.get().audio_playing != Some(true) {
            return;
        }
        attempts.set(attempts.get() + 1);
        recovered_at.set(position);
        let (src, dispatch) = (element.src(), dispatch.clone());
        gloo_timers::callback::Timeout::new(delay, move || {
            let state = dispatch.get();
            let Some(media) = state.media_element.as_ref().filter(|m| m.as_media_element() == &element) else { return };
            // Another episode was started, or the user paused, in the meantime.
            if element.src() == src && element.error().is_some() && state.audio_playing == Some(true) {
                if let Ok(playing) = media.play() {
                    // A failed load is reported by the error event.
                    wasm_bindgen_futures::spawn_local(async move {
                        let _ = wasm_bindgen_futures::JsFuture::from(playing).await;
                    });
                }
            }
        })
        .forget();
    })
    .forget();
}

/// The episode currently loaded on this device, as a queue anchor for "add to
/// queue → play next". A loaded episode counts whether it's playing OR paused —
/// it's still the current episode (it sits at queue position 1), so adds should
/// land under it. Returns `(None, None)` only when no episode is loaded, so the
/// server inserts at the top of the queue instead.
pub fn current_playing_anchor() -> (Option<i32>, Option<bool>) {
    let state = yewdux::prelude::Dispatch::<UIState>::global().get();
    if let Some(cp) = state.currently_playing.as_ref() {
        return (Some(cp.episode_id), Some(cp.is_youtube));
    }
    (None, None)
}

#[derive(Default, Clone, PartialEq, Store, Debug)]
pub struct UIState {
    pub audio_playing: Option<bool>,
    pub currently_playing: Option<AudioPlayerProps>,
    pub audio_element: Option<HtmlAudioElement>,
    pub media_element: Option<MediaElement>,
    pub current_time_seconds: f64,
    pub current_time_formatted: String,
    pub duration: f64,
    pub duration_formatted: String,
    // pub error_message: Option<String>,
    // pub info_message: Option<String>,
    pub is_expanded: bool,
    pub episode_in_db: Option<bool>,
    pub playback_speed: f64,
    pub audio_volume: f64,
    // The user's saved default volume (0-100), fetched once per app session (#828/#775).
    // Doubles as the "session volume seeded" marker: None means not-yet-seeded, so a fresh
    // player (after a full reload) re-applies the default. `audio_volume` holds the live
    // session volume and is seeded from this on first load, then only changed by the user.
    pub default_volume: Option<f64>,
    pub start_skip_sec: f64,
    pub end_skip_sec: f64,
    pub offline: Option<bool>,
    pub app_offline_mode: Option<bool>,
    pub local_download_increment: Option<i32>,
    pub episode_chapters: Option<Vec<Chapter>>,
    pub current_chapter_index: Option<usize>,
    // Auto-skip ranges (silence #727; later ads #790) for the currently-playing episode.
    pub skip_segments: Option<Vec<crate::requests::pod_req::SkipSegment>>,
    // Which audio copy the ad ranges fit (dynamically inserted ads move between copies).
    pub ad_audio: Option<crate::requests::pod_req::AdAudio>,
    pub podcast_people: Option<Vec<CreditedPerson>>,
    pub podcast_guests: Option<Vec<CreditedPerson>>,
    pub episode_people: Option<Vec<CreditedPerson>>,
    pub episode_transcript: Option<Vec<Transcript>>,
    pub episode_page_people: Option<Vec<CreditedPerson>>,
    pub episode_page_transcript: Option<Vec<Transcript>>,
    pub episode_page_chapters: Option<Vec<Chapter>>,
    /// Where those are from, and whether their times may be off (see `Podcasting2Data`).
    pub episode_page_chapters_from: Option<String>,
    pub episode_page_chapters_approximate: bool,
    pub podcast_funding: Option<Vec<Funding>>,
    pub podcast_podroll: Option<Vec<PodrollItem>>,
    pub podcast_value4value: Option<Vec<Value>>,
    pub is_mobile: Option<bool>,
    pub loading_episode_id: Option<i32>,
    pub queue_panel_open: bool,
    pub current_playlist_id: Option<i32>,
}

impl UIState {
    pub fn update_current_time(&mut self, new_time_seconds: f64) {
        self.current_time_seconds = new_time_seconds;

        // Calculate formatted time
        let hours = (new_time_seconds / 3600.0).floor() as i32;
        let minutes = ((new_time_seconds % 3600.0) / 60.0).floor() as i32;
        let seconds = (new_time_seconds % 60.0).floor() as i32;
        self.current_time_formatted = format!("{:02}:{:02}:{:02}", hours, minutes, seconds);
    }
    pub fn toggle_playback(&mut self) {
        // Support both new media_element and legacy audio_element
        if let Some(media) = &self.media_element {
            if self.audio_playing.unwrap_or(false) {
                let _ = media.pause();
                self.audio_playing = Some(false);
            } else {
                let _ = media.play();
                self.audio_playing = Some(true);
            }
        } else if let Some(audio) = &self.audio_element {
            if self.audio_playing.unwrap_or(false) {
                let _ = audio.pause();
                self.audio_playing = Some(false);
            } else {
                let _ = audio.play();
                self.audio_playing = Some(true);
            }
        }
    }

    /// Volume (0-100) to apply to a freshly-created element. Until the per-user default
    /// has been seeded (`default_volume == None`), fall back to full volume instead of the
    /// derive(Default) 0.0 so first playback is never silent (#828/#775).
    pub fn effective_volume(&self) -> f64 {
        if self.default_volume.is_none() {
            100.0
        } else {
            self.audio_volume
        }
    }

    pub fn set_audio_source(&mut self, src: String) {
        if self.audio_element.is_none() {
            self.audio_element = HtmlAudioElement::new().ok();
            if let Some(audio) = &self.audio_element {
                let closure = Closure::wrap(Box::new(move || {
                    // Code to handle the audio being ready to play
                }) as Box<dyn Fn()>);
                audio
                    .add_event_listener_with_callback("canplay", closure.as_ref().unchecked_ref())
                    .unwrap();
                closure.forget(); // Prevents the closure from being garbage collected
            }
        }
        if let Some(audio) = &self.audio_element {
            hls::set_src(audio, &src);
        }
    }

    pub fn set_media_source(&mut self, src: String, is_video: bool, dispatch: Dispatch<UIState>) {
        // If the existing element is the wrong type (audio when we need video, or vice-versa),
        // release it so a fresh element of the correct type gets created below.
        let type_mismatch = matches!(
            (&self.media_element, is_video),
            (Some(MediaElement::Audio(_)), true) | (Some(MediaElement::Video(_)), false)
        );
        if type_mismatch {
            if let Some(media) = &self.media_element {
                let _ = media.pause();
                media.set_src("");
            }
            self.media_element = None;
        }

        if self.media_element.is_none() {
            self.media_element = if is_video {
                // Create video element using DOM API
                if let Some(window) = window() {
                    if let Some(document) = window.document() {
                        document.create_element("video")
                            .ok()
                            .and_then(|elem| elem.dyn_into::<HtmlVideoElement>().ok())
                            .map(MediaElement::Video)
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                HtmlAudioElement::new().ok().map(MediaElement::Audio)
            };

            if let Some(media) = &self.media_element {
                // Canplay event
                let canplay_closure = Closure::wrap(Box::new(move || {
                    // Code to handle the media being ready to play
                }) as Box<dyn Fn()>);
                let _ = media.add_event_listener_with_callback("canplay", canplay_closure.as_ref().unchecked_ref());
                canplay_closure.forget();

                // Play event - update state when media starts playing
                let play_dispatch = dispatch.clone();
                let play_closure = {
                    Closure::wrap(Box::new(move || {
                        play_dispatch.reduce_mut(|state| {
                            state.audio_playing = Some(true);
                            state.loading_episode_id = None;
                        });
                    }) as Box<dyn Fn()>)
                };
                let _ = media.add_event_listener_with_callback("play", play_closure.as_ref().unchecked_ref());
                play_closure.forget();

                // Pause event - update state when media pauses
                let pause_dispatch = dispatch.clone();
                let pause_closure = {
                    Closure::wrap(Box::new(move || {
                        pause_dispatch.reduce_mut(|state| {
                            state.audio_playing = Some(false);
                        });
                    }) as Box<dyn Fn()>)
                };
                let _ = media.add_event_listener_with_callback("pause", pause_closure.as_ref().unchecked_ref());
                pause_closure.forget();

                let playing_closure = Closure::wrap(Box::new(crate::components::progress::play_started) as Box<dyn Fn()>);
                let _ = media.add_event_listener_with_callback("playing", playing_closure.as_ref().unchecked_ref());
                playing_closure.forget();

                recover_from_errors(media.as_media_element(), dispatch.clone());
            }
        }

        if let Some(media) = &self.media_element {
            media.set_src(&src);
        }
    }

    pub fn toggle_expanded(&mut self) {
        self.is_expanded = !self.is_expanded;
    }
}

impl AppState {
    pub fn deserialize(serialized_state: &str) -> Result<Self, serde_json::Error> {
        from_str(serialized_state)
    }

    pub fn store_app_state(&self) {
        let user_state = json!({ "user_details": self.user_details }).to_string();
        let auth_state = json!({"auth_details": self.auth_details}).to_string();
        let server_state = json!({"server_details":self.server_details}).to_string();

        // Try to use Tauri storage first (for desktop/Flatpak)
        if Self::is_tauri() {
            wasm_bindgen_futures::spawn_local(async move {
                use wasm_bindgen::prelude::*;

                #[wasm_bindgen]
                extern "C" {
                    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], js_name = invoke)]
                    async fn invoke(cmd: &str, args: JsValue) -> JsValue;
                }

                let _ = invoke("store_credentials",
                    serde_wasm_bindgen::to_value(&serde_json::json!({
                        "key": "userState",
                        "value": user_state
                    })).unwrap()
                ).await;

                let _ = invoke("store_credentials",
                    serde_wasm_bindgen::to_value(&serde_json::json!({
                        "key": "userAuthState",
                        "value": auth_state
                    })).unwrap()
                ).await;

                let _ = invoke("store_credentials",
                    serde_wasm_bindgen::to_value(&serde_json::json!({
                        "key": "serverState",
                        "value": server_state
                    })).unwrap()
                ).await;
            });
        } else {
            // Fall back to localStorage for web version
            if let Some(window) = window() {
                if let Some(local_storage) = window.local_storage().unwrap() {
                    let _ = local_storage.set_item("userState", &user_state);
                    let _ = local_storage.set_item("userAuthState", &auth_state);
                    let _ = local_storage.set_item("serverState", &server_state);
                }
            }
        }
    }

    fn is_tauri() -> bool {
        if let Some(window) = window() {
            let result = js_sys::Reflect::get(&window, &JsValue::from_str("__TAURI__"));
            result.is_ok() && !result.unwrap().is_undefined()
        } else {
            false
        }
    }

    /// Copy the desktop app's saved login into localStorage, where the startup auto-login
    /// reads it. Runs before the app renders; does nothing outside Tauri.
    pub async fn load_tauri_credentials() {
        if !Self::is_tauri() {
            return;
        }
        let Some(storage) = window().and_then(|w| w.local_storage().ok().flatten()) else { return };
        for key in ["userState", "userAuthState", "serverState"] {
            let args = serde_wasm_bindgen::to_value(&json!({ "key": key })).unwrap();
            if let Ok(value) = tauri_invoke("get_credentials", args).await {
                if let Some(value) = value.as_string() {
                    let _ = storage.set_item(key, &value);
                }
            }
        }
    }

    /// Delete the desktop app's saved login so the next launch starts signed out.
    pub async fn clear_tauri_credentials() {
        if Self::is_tauri() {
            let _ = tauri_invoke("clear_all_credentials", JsValue::NULL).await;
        }
    }
}

#[wasm_bindgen::prelude::wasm_bindgen]
extern "C" {
    // Rejects when the command fails (e.g. no saved credential yet).
    #[wasm_bindgen(catch, js_namespace = ["window", "__TAURI__", "core"], js_name = invoke)]
    async fn tauri_invoke(cmd: &str, args: JsValue) -> Result<JsValue, JsValue>;
}

#[derive(Default, Clone, PartialEq, Store, Debug)]
#[allow(dead_code)]
pub struct FilterState {
    pub selected_category: Option<String>,
    pub category_filter_list: Option<Vec<String>>,
    pub favorites_only: bool,
}

// Add this alongside your other state structs
#[derive(Default, Clone, PartialEq, Store)]
#[allow(dead_code)]
pub struct PodcastState {
    pub added_podcast_urls: HashSet<String>,
}

/// What the server has turned on: the search service (search, Discover), PodPeopleDB and plugins.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ServerFeatures {
    pub search: bool,
    pub people: bool,
    pub plugins: bool,
}

#[yew::hook]
pub fn use_server_features() -> ServerFeatures {
    let features = yewdux::prelude::use_selector(|state: &AppState| {
        state
            .server_details
            .as_ref()
            .map(|d| (d.search_enabled, d.people_enabled, d.plugins_enabled))
            .unwrap_or((true, true, false))
    });
    ServerFeatures { search: features.0, people: features.1, plugins: features.2 }
}
