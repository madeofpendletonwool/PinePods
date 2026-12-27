//! Playing HLS (`.m3u8`) streams. Browsers with their own HLS play them directly; the others get
//! hls.js (`static/hls/`), loaded the first time a stream needs it. A stream that is still going
//! has no length: it isn't resumed, seeked or finished, and no length is stored for it.

use std::cell::RefCell;
use std::collections::HashSet;

use wasm_bindgen::prelude::*;
use web_sys::HtmlMediaElement;

#[wasm_bindgen(inline_js = r#"
const SCRIPT = '/static/hls/hls.min.js';
const HLS_TYPE = 'application/vnd.apple.mpegurl';
const RETRY_MS = [1000, 3000, 8000, 20000];
// No worker: the content security policy doesn't allow one from a blob.
const OPTIONS = { enableWorker: false, liveDurationInfinity: true, autoStartLoad: false };
let library = null;
// Streams the browser says it plays, but doesn't.
const nativeFails = new Set();
const players = new WeakMap();

function load() {
    if (window.Hls) return Promise.resolve(window.Hls);
    if (!library) {
        library = new Promise((resolve, reject) => {
            const script = document.createElement('script');
            script.src = SCRIPT;
            script.onload = () => window.Hls ? resolve(window.Hls) : reject(new Error('hls.js did not load'));
            script.onerror = () => { library = null; script.remove(); reject(new Error('hls.js did not load')); };
            document.head.appendChild(script);
        });
    }
    return library;
}

function native(url) {
    return !nativeFails.has(url) && document.createElement('audio').canPlayType(HLS_TYPE) !== '';
}

function nativeLength(url) {
    return new Promise((resolve) => {
        const audio = document.createElement('audio');
        const done = (value) => {
            clearTimeout(timer);
            audio.onloadedmetadata = audio.onerror = null;
            audio.removeAttribute('src');
            audio.load();
            resolve(value);
        };
        const timer = setTimeout(() => done(NaN), 15000);
        audio.onloadedmetadata = () => done(audio.duration);
        audio.onerror = () => { nativeFails.add(url); done(NaN); };
        audio.preload = 'metadata';
        audio.src = url;
        audio.load();
    });
}

function libraryLength(Hls, url) {
    return new Promise((resolve) => {
        const hls = new Hls(OPTIONS);
        const done = (value) => { clearTimeout(timer); hls.destroy(); resolve(value); };
        const timer = setTimeout(() => done(NaN), 15000);
        hls.on(Hls.Events.MANIFEST_PARSED, () => hls.startLoad(-1));
        hls.on(Hls.Events.LEVEL_LOADED, (_, data) => done(data.details.live ? Infinity : data.details.totalduration));
        hls.on(Hls.Events.ERROR, (_, data) => { if (data.fatal) done(NaN); });
        hls.loadSource(url);
    });
}

// Seconds, Infinity for a live stream, NaN when it can't be told.
export async function hls_length(url) {
    try {
        if (native(url)) {
            const length = await nativeLength(url);
            if (!nativeFails.has(url)) return length;
        }
        const Hls = await load();
        return Hls.isSupported() ? await libraryLength(Hls, url) : NaN;
    } catch (e) {
        return NaN;
    }
}

function drop(player) {
    clearTimeout(player.retry);
    if (player.hls) player.hls.destroy();
    player.hls = null;
}

export function hls_release(element) {
    const player = players.get(element);
    if (!player) return;
    drop(player);
    players.delete(element);
}

// Whether hls.js runs this element, so its source and errors aren't the caller's to handle.
export function hls_owns(element) {
    return players.has(element);
}

function giveUp(element, player) {
    drop(player);
    player.failed = true;
    player.wanted = false;
    element.pause();
    element.dispatchEvent(new Event('pause'));
}

async function open(element, player) {
    player.failed = false;
    let Hls;
    try { Hls = await load(); } catch (e) { Hls = null; }
    if (players.get(element) !== player) return;
    if (!Hls || !Hls.isSupported()) { giveUp(element, player); return; }
    drop(player);
    const hls = player.hls = new Hls(OPTIONS);
    let retries = 0, repairs = 0;
    hls.on(Hls.Events.MANIFEST_PARSED, () => {
        hls.startLoad(player.start > 0 ? player.start : -1);
        element.playbackRate = player.rate;
        if (player.wanted || !element.paused) element.play().catch(() => {});
    });
    hls.on(Hls.Events.FRAG_BUFFERED, () => { retries = 0; });
    hls.on(Hls.Events.ERROR, (_, data) => {
        if (!data.fatal || player.hls !== hls) return;
        if (data.type === Hls.ErrorTypes.NETWORK_ERROR && retries < RETRY_MS.length) {
            player.retry = setTimeout(() => {
                if (player.hls !== hls) return;
                if (hls.levels && hls.levels.length) hls.startLoad(); else hls.loadSource(player.url);
            }, RETRY_MS[retries++]);
        } else if (data.type === Hls.ErrorTypes.MEDIA_ERROR && repairs < 2) {
            repairs++;
            hls.recoverMediaError();
        } else {
            if (element.duration !== Infinity) player.start = element.currentTime;
            giveUp(element, player);
        }
    });
    hls.loadSource(player.url);
    hls.attachMedia(element);
}

export function hls_attach(element, url) {
    hls_release(element);
    if (native(url)) {
        element.src = url;
        const settle = () => {
            element.removeEventListener('loadedmetadata', settle);
            element.removeEventListener('error', failed);
        };
        const failed = () => {
            settle();
            if (element.src !== new URL(url, location.href).href) return;
            nativeFails.add(url);
            take(element, url, !element.paused);
        };
        element.addEventListener('loadedmetadata', settle);
        element.addEventListener('error', failed);
        return;
    }
    take(element, url, false);
}

function take(element, url, wanted) {
    element.pause();
    element.removeAttribute('src');
    element.load();
    const player = { url, wanted, start: 0, rate: 1, hls: null, retry: 0, failed: false };
    players.set(element, player);
    open(element, player);
}

export function hls_play(element) {
    const player = players.get(element);
    player.wanted = true;
    if (player.failed) open(element, player);
    // Before the stream is there, playing starts once it is.
    return element.readyState > 0 ? element.play() : Promise.resolve();
}

export function hls_pause(element) {
    const player = players.get(element);
    player.wanted = false;
    element.pause();
}

// True when the stream isn't there yet and will start at `seconds` itself.
export function hls_start_at(element, seconds) {
    const player = players.get(element);
    if (!player || element.readyState > 0) return false;
    player.start = seconds;
    return true;
}

export function hls_set_rate(element, rate) {
    const player = players.get(element);
    if (player) player.rate = rate;
}
"#)]
extern "C" {
    #[wasm_bindgen(catch)]
    async fn hls_length(url: &str) -> Result<JsValue, JsValue>;
    fn hls_release(element: &HtmlMediaElement);
    fn hls_attach(element: &HtmlMediaElement, url: &str);
    fn hls_owns(element: &HtmlMediaElement) -> bool;
    fn hls_play(element: &HtmlMediaElement) -> js_sys::Promise;
    fn hls_pause(element: &HtmlMediaElement);
    fn hls_start_at(element: &HtmlMediaElement, seconds: f64) -> bool;
    fn hls_set_rate(element: &HtmlMediaElement, rate: f64);
}

thread_local! {
    /// Streams found to be live.
    static LIVE: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

/// Whether `url` is an HLS playlist, by its name.
pub fn is_hls(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    path.to_ascii_lowercase().ends_with(".m3u8") && (url.starts_with("http://") || url.starts_with("https://"))
}

/// What a stream's own playlist says about its length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    Seconds(f64),
    Live,
    Unknown,
}

impl Length {
    fn of(seconds: f64) -> Self {
        match seconds {
            s if s.is_nan() || s <= 0.0 => Length::Unknown,
            s if s.is_infinite() => Length::Live,
            s => Length::Seconds(s),
        }
    }

    /// The length to record for an episode: 0 for a live stream, None to keep what's known.
    pub fn recorded(self) -> Option<f64> {
        match self {
            Length::Seconds(s) => Some(s),
            Length::Live => Some(0.0),
            Length::Unknown => None,
        }
    }
}

/// Ask the stream at `url` how long it is, and remember whether it's live.
pub async fn length(url: &str) -> Length {
    let length = Length::of(hls_length(url).await.ok().and_then(|v| v.as_f64()).unwrap_or(f64::NAN));
    LIVE.with(|live| {
        let mut live = live.borrow_mut();
        match length {
            Length::Live => live.insert(url.to_string()),
            Length::Seconds(_) => live.remove(url),
            Length::Unknown => false,
        }
    });
    length
}

/// Whether the stream at `url` was live when it was opened.
pub fn is_live(url: &str) -> bool {
    LIVE.with(|live| live.borrow().contains(url))
}

/// Whether what's in the player is a live stream.
pub fn playing_live() -> bool {
    let state = yewdux::prelude::Dispatch::<crate::components::context::UIState>::global().get();
    state.currently_playing.as_ref().is_some_and(|p| is_live(&p.src))
}

/// Put `src` in `element`, through hls.js where that's needed.
pub fn set_src(element: &HtmlMediaElement, src: &str) {
    if is_hls(src) {
        hls_attach(element, src);
    } else {
        hls_release(element);
        element.set_src(src);
    }
}

/// Whether hls.js runs `element`: it loads and retries by itself.
pub fn owns(element: &HtmlMediaElement) -> bool {
    hls_owns(element)
}

pub fn play(element: &HtmlMediaElement) -> js_sys::Promise {
    hls_play(element)
}

pub fn pause(element: &HtmlMediaElement) {
    hls_pause(element);
}

/// True when the stream hasn't loaded yet and will start at `seconds` by itself.
pub fn start_at(element: &HtmlMediaElement, seconds: f64) -> bool {
    hls_start_at(element, seconds)
}

pub fn set_rate(element: &HtmlMediaElement, rate: f64) {
    hls_set_rate(element, rate);
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::wasm_bindgen_test;

    #[wasm_bindgen_test]
    fn playlists_by_name() {
        assert!(is_hls("https://radio.example/live/stream.m3u8"));
        assert!(is_hls("http://radio.example/a.M3U8?token=x.mp3"));
        assert!(!is_hls("https://radio.example/a.mp3?next=b.m3u8"));
        assert!(!is_hls("https://radio.example/list.m3u"));
        assert!(!is_hls("local:///a.m3u8"));
    }

    #[wasm_bindgen_test]
    fn lengths() {
        assert_eq!(Length::of(f64::INFINITY), Length::Live);
        assert_eq!(Length::of(90.5), Length::Seconds(90.5));
        assert_eq!(Length::of(f64::NAN), Length::Unknown);
        assert_eq!(Length::of(0.0), Length::Unknown);
    }
}
