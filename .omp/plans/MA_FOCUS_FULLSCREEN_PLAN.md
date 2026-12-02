# Web: player bar follows the last started player, one player bar on every page, centered fullscreen player

## Context

Bug report: stop playback on a Music Assistant (MA) speaker, play something else locally, pause it, then press Play. The speaker starts playing instead of the local episode.

Cause: `show_ma_now_playing` (`web/src/requests/music_assistant.rs:588`) shows the speaker bar whenever this browser is not playing and any speaker still has an episode loaded. A Music Assistant stop keeps the episode loaded on purpose (`rust-api/src/services/music_assistant.rs:833`). `focus_device_id` still points at the speaker, and nothing clears it when local playback starts. So pausing local playback swaps `AudioPlayerBar` to `MaNowPlayingBar`, and its Play button sends `play` to the speaker.

The user chose these outcomes:
1. **Most recent start wins.** Starting local playback focuses local. Sending audio to a speaker focuses that speaker. So does a speaker starting to play, even from another device. While local is focused and has an episode loaded, a paused local bar stays put.
2. **Unify the player bar.** Every page renders `<AudioPlayerBar />` instead of `<AudioPlayer>` directly. Delete the speed-gating workaround in `AudioPlayer` that this makes dead, the unused `focus_player`, and the `PlaybackCandidate` construction copied in three places.
3. **Fullscreen player orientation.** Center the items that are visibly off in the fullscreen layouts (`.player-fs`) of both the local player and the speaker player.

Work on a new local branch: `git switch -c fix/web-ma-focus-and-fullscreen` from `main`. Leave the untracked `.omp/` alone. The user did not ask for side effects, so do not commit, push, or open a PR. Report the diff at the end.

## Approach

### 1. Playback focus model (`web/src/requests/music_assistant.rs`)

Steps 1–3 must land together. Step 1 changes signatures that steps 2 and 3 update.

- After `PendingEpisode` (~line 107), add:
  ```rust
  /// Who the bottom bar follows while this browser is not playing. The last
  /// start wins: this browser starting playback, the user sending audio to a
  /// speaker, or a speaker starting to play.
  #[derive(Debug, Clone, Default, PartialEq, Eq)]
  pub enum PlaybackFocus {
      /// Nothing has started this session.
      #[default]
      Unset,
      Local,
      /// Now-playing `device_id` of the speaker.
      Speaker(String),
  }

  impl PlaybackFocus {
      pub fn speaker_id(&self) -> Option<&str> {
          match self {
              PlaybackFocus::Speaker(id) => Some(id.as_str()),
              _ => None,
          }
      }
  }
  ```
- In `MusicAssistantState` (~line 123), replace `focus_device_id: Option<String>` and its doc with:
  ```rust
  /// Which player the bottom bar follows while this browser is not playing.
  pub focus: PlaybackFocus,
  ```
- Delete `pub fn focus_player` (~lines 229–233). It has no callers (`grep -rn focus_player web/src` shows only the definition).
- After `struct PlaybackCandidate` (~line 526), add `impl From<&crate::requests::now_playing::NowPlayingDevice> for PlaybackCandidate`. It copies `device_id`, `device_type`, `episode_id`, `playing` and `updated_at`. No equivalent exists.
- Replace the block from the doc comment at ~583 through `show_playback_speed` at ~608:
  - Delete `show_playback_speed` (callers go away in step 3).
  - Move the doc lines "Which MA device the now-playing bar should show. Prefers the speaker the user last targeted, then one that is playing, then the freshest snapshot that has an episode loaded." onto `choose_playback`. Its signature stays `(devices, focus_device_id: Option<&str>)`.
  - New `show_ma_now_playing`:
    ```rust
    /// The bar follows a Music Assistant speaker when the bridge is on, this
    /// browser is not playing, a speaker has an episode loaded, and this
    /// browser did not start the episode it still has loaded more recently.
    pub fn show_ma_now_playing(
        enabled: bool,
        local_playing: bool,
        local_loaded: bool,
        devices: &[PlaybackCandidate],
        focus: &PlaybackFocus,
    ) -> bool {
        enabled
            && !local_playing
            && !(local_loaded && *focus == PlaybackFocus::Local)
            && choose_playback(devices, focus.speaker_id()).is_some()
    }
    ```
  - New pure helpers, placed right after it:
    ```rust
    /// Device ids of speakers the relay reports playing an episode, sorted.
    pub fn playing_speakers(devices: &[crate::requests::now_playing::NowPlayingDevice]) -> Vec<String> {
        let mut ids: Vec<String> = devices
            .iter()
            .filter(|d| is_music_assistant(&d.device_type) && d.episode_id != 0 && d.playing)
            .map(|d| d.device_id.clone())
            .collect();
        ids.sort();
        ids
    }

    /// A speaker playing in `now` that was not playing in `before`: it just started.
    pub fn started_speaker<'a>(before: &[String], now: &'a [String]) -> Option<&'a str> {
        now.iter().find(|id| !before.contains(id)).map(String::as_str)
    }
    ```
- Tests (same file, `mod tests`; follow the `#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]` + `#[cfg_attr(not(target_arch = "wasm32"), test)]` pair used at ~1316):
  - In `choose_playback_prefers_focus_then_playing`, replace lines ~1338–1344. Delete the `show_playback_speed` asserts. Rewrite the three `show_ma_now_playing` asserts with the new signature: `(true, false, false, &devices, &PlaybackFocus::Unset)` is true, `(true, true, false, …Unset)` is false, `(false, false, false, …Unset)` is false.
  - New `bar_follows_the_last_started_player`. `let stopped = vec![candidate("ma:1:kitchen", 4, false, 10)];` is a stopped speaker that keeps its episode. Assert:
    - `(true, false, true, &stopped, &Local)` is **false**. This is the reported bug.
    - `(true, false, false, &stopped, &Local)` is true: nothing is loaded here.
    - `(true, false, true, &stopped, &Speaker("ma:1:kitchen".into()))` is true.
    - `(true, false, true, &stopped, &Unset)` is true: unchanged behavior when no choice has been made yet.
    - `(true, true, true, &stopped, &Speaker(..))` is false.
  - New `speaker_start_is_a_new_playing_id`:
    - `started_speaker(&[], &["ma:1:kitchen"])` is `Some("ma:1:kitchen")`.
    - Same set before and after: `None`.
    - `["ma:1:kitchen"]` → `["ma:1:den","ma:1:kitchen"]`: `Some("ma:1:den")`.
    - `["ma:1:den","ma:1:kitchen"]` → `["ma:1:kitchen"]`: `None`.
    - Anything → `[]`: `None`.
    - `playing_speakers` on `NowPlayingDevice { device_id, device_type, episode_id, playing, ..Default::default() }` values. Input: `"ma:1:den"` (music_assistant, ep 3, playing), `"ma:1:bed"` (ep 0, playing), `"ma:1:attic"` (ep 5, not playing), `"web-1"` (device_type `"Web"`, ep 2, playing). Result: `["ma:1:den"]`. A second playing MA id `"ma:1:bath"` must come back sorted as `["ma:1:bath","ma:1:den"]`.

### 2. Track focus changes and update callers (`web/src/components/music_assistant.rs`, `web/src/main.rs`)

- In `send_episode` (~line 1054), change `s.focus_device_id = Some(device_id);` to `s.focus = PlaybackFocus::Speaker(device_id);`.
- In `MaNowPlayingBar` (~318–338), build `candidates` with `np.ma_devices.iter().map(PlaybackCandidate::from).collect()` and call `choose_playback(&candidates, ma.focus.speaker_id())`.
- Add a new component in the same file, after `MusicAssistantHost`:
  ```rust
  /// Keeps `MusicAssistantState::focus` on the player that started last.
  /// Mounted once at the app root: `MusicAssistantHost` remounts with every
  /// page, which would re-report speakers that were already playing as new
  /// starts.
  #[function_component(PlaybackFocusTracker)]
  pub fn playback_focus_tracker() -> Html {
      let local_playing = use_selector(|s: &UIState| s.audio_playing == Some(true));
      use_effect_with(*local_playing, |playing| {
          if *playing {
              Dispatch::<MusicAssistantState>::global().reduce_mut(|s| s.focus = PlaybackFocus::Local);
          }
          || ()
      });
      let speakers_playing = use_selector(|s: &NowPlayingState| playing_speakers(&s.ma_devices));
      let seen = use_mut_ref(Vec::<String>::new);
      use_effect_with((*speakers_playing).clone(), move |now| {
          let started = started_speaker(&seen.borrow(), now).map(str::to_string);
          if let Some(id) = started {
              Dispatch::<MusicAssistantState>::global().reduce_mut(|s| s.focus = PlaybackFocus::Speaker(id));
          }
          *seen.borrow_mut() = now.clone();
          || ()
      });
      html! {}
  }
  ```
  Add `PlaybackFocus, playing_speakers, started_speaker` to the `crate::requests::music_assistant::{…}` import (~line 24). Ordering is safe: sending to a speaker sets `Speaker` before `run_http` pauses local, and a pause never sets `Local`.
- In `web/src/main.rs` `LanguageManager`'s `html!` (~line 255), add `<crate::components::music_assistant::PlaybackFocusTracker />` right after `<CollectionPickerModal />`.

### 3. `AudioPlayerBar` on every page; delete dead speed gating

- `web/src/components/audio_player_bar.rs`:
  - Build `candidates` with `PlaybackCandidate::from`.
  - Call `show_ma_now_playing(ma.enabled, local_playing, audio_state.currently_playing.is_some(), &candidates, &ma.focus)`.
  - Doc comment lines 13–14 become: "While this browser is not playing, the bar follows a Music Assistant speaker when `show_ma_now_playing` says so (see `PlaybackFocus`)."
- Replace the direct `<AudioPlayer …/>` block in each of these 11 pages with `<AudioPlayerBar />` at the same position. Pages: `web/src/pages/{downloads,downloads_tauri,episode,home,person,playlists,podcast_layout,podcasts,search,settings,shared_episode}.rs`.
  - In 9 of them the block is `{ if let Some(audio_props) = &audio_state.currently_playing { html!{ <AudioPlayer…/> } } else { html!{} } }`. In `home.rs` (~638) and `playlists.rs` (~1575) it is the macro form `if let … { <AudioPlayer…/> }`.
  - In each page, replace `use crate::components::audio::AudioPlayer;` with `use crate::components::audio_player_bar::AudioPlayerBar;`. Keep other `crate::components::audio::…` imports, such as `on_play_click` in `episode.rs` and `on_play_click_shared` in `shared_episode.rs`.
  - Delete the page's `let (audio_state, …) = use_store::<UIState>();` line and `UIState` from its `crate::components::context::{…}` import in these 8 files: `downloads.rs:103`, `home.rs:328` (import is multi-line at ~5), `person.rs:68`, `playlists.rs:590`, `podcast_layout.rs:63`, `podcasts.rs:322`, `search.rs:118`, `settings.rs:110`. Their only other use was the removed block.
  - Keep `audio_state` in `episode.rs`, `shared_episode.rs` and `downloads_tauri.rs`, which use it elsewhere.
  - After the edit, `grep -rn "<AudioPlayer\b" web/src` must list only `components/audio_player_bar.rs`.
- `web/src/components/audio.rs`. With every mount going through `AudioPlayerBar`, `AudioPlayer` is only mounted while the bar is not following a speaker:
  - Delete the `ma_enabled` and `ma_loaded` selectors and their comment (~182–194).
  - Delete `speed_candidates` and `show_speed` (~1681–1696).
  - Render `<PlaybackControl …/>` unconditionally by removing the `if show_speed {` wrapper (~1850–1855). The comment at ~1847 becomes `// Footer: speed, volume, shownotes.`
  - In `update_playback_speed` (~1466–1474), delete the `if !local_speed_changes_allowed() { return; }` guard. Its comment becomes `// Adjust the playback speed based on a slider value.`
  - **Keep the keyboard guard.** The keydown listener effect (~684–780) is never removed: its cleanup calls `keydown_handler.forget()`, so listeners from earlier mounts still fire while the speaker bar shows. Rename `local_speed_changes_allowed` (~2051–2077) to `bar_follows_speaker` with the body below, and change its one remaining caller at ~704 from `if !local_speed_changes_allowed() {` to `if bar_follows_speaker() {`:
    ```rust
    /// Whether the bottom bar is following a Music Assistant speaker. Keydown
    /// listeners from earlier player mounts stay registered (the effect's
    /// cleanup forgets them), so they check this before touching local media.
    fn bar_follows_speaker() -> bool {
        let ma = Dispatch::<crate::requests::music_assistant::MusicAssistantState>::global().get();
        let np = Dispatch::<crate::requests::now_playing::NowPlayingState>::global().get();
        let ui = Dispatch::<UIState>::global().get();
        let devices: Vec<crate::requests::music_assistant::PlaybackCandidate> =
            np.ma_devices.iter().map(Into::into).collect();
        crate::requests::music_assistant::show_ma_now_playing(
            ma.enabled,
            ui.audio_playing == Some(true),
            ui.currently_playing.is_some(),
            &devices,
            &ma.focus,
        )
    }
    ```
    Leave the listener leak itself alone. Fixing it is a separate upstream bug.
- After this step, `grep -rn "focus_device_id\|show_playback_speed\|local_speed_changes_allowed\|focus_player" web/src` must return nothing.

### 4. Center the fullscreen player (`web/static/styles.css`, `web/src/components/music_assistant.rs`)

What is off, with offsets measured from the viewport center:
- **Top bar eyebrow.** `justify-content: space-between` puts the eyebrow between a 36px left button and a 76px right group (116px or more on the speaker player). That moves it about 20px left locally and 40px left on the speaker player.
- **Speaker transport.** The right group holds skip-forward, next and stop (184px) against 120px on the left. The big Play button sits about 32px left of center. At 390px wide the row (400px) overflows the 342px content box.
- **Sleep button.** Its timer label overflows the fixed 36px `.player-btn` width (`.player-btn` at 7242 comes after `.ma-sleep-btn` at 6519, so its width wins) and overlaps the speakers button.
- **Volume sliders.** In the speaker fullscreen volume rows, label widths vary (`min-width: 72px` only), so the sliders start at different x positions.

Edits:
- Replace `.player-fs-topbar` and `.player-fs-eyebrow` (~8108–8116) with:
  ```css
  .player-fs-topbar {
      display: grid;
      grid-template-columns: 1fr minmax(0, auto) 1fr;
      align-items: center;
      gap: 8px;
      margin-bottom: 6px;
      flex-shrink: 0;
  }
  .player-fs-topbar > :first-child { justify-self: start; }
  .player-fs-eyebrow {
      font-size: 12px; letter-spacing: .12em; text-transform: uppercase;
      color: var(--text-secondary-color);
      min-width: 0; text-align: center;
      overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
  }
  ```
  Then add `justify-self: end;` to `.player-fs-topbar-right` (~6546).
  On narrow screens where the side groups differ in width (the speaker player at 390px), the eyebrow sits between them and truncates rather than overlapping. Exact centering there is not possible without hiding the eyebrow.
- Replace `.ma-sleep-btn { … }` (~6519) with `.player-btn.ma-sleep-btn { display: inline-flex; align-items: center; gap: 4px; width: auto; min-width: 36px; padding: 0 6px; }`. Only `music_assistant.rs:819` uses the class.
- After `.ma-now .player-fs-footer.ma-fs-footer { … }` (~6527–6530), add:
  ```css
  .ma-fs-footer .ma-volume > .ma-volume-label {
    flex: 0 0 96px; min-width: 0;
    overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
  }
  ```
  This is scoped with `.ma-volume >` so the `.ma-members` heading (also `.ma-volume-label`) and the remote-devices panel are untouched.
- In `MaNowPlayingBar`'s fullscreen controls (~861–891), move the `if device.supports("stop") { <button … on_stop.clone() …> }` block (~885–889) out of the right `.player-fs-side-btns`. Put it first inside `.player-fs-side-btns--left`, before the `skip_back` button. Both side groups are then at most 2 × 56 + 8 = 120px, matching the existing `min-width: 120px`, so Play is centered and the row fits 342px. Leave the collapsed `.player-bar` button order alone; it is not part of the fullscreen layout.

## Critical files & anchors

- `web/src/requests/music_assistant.rs`: `MusicAssistantState` (~112), `show_ma_now_playing`/`choose_playback` (~583–631), tests (~1316–1345). This is the focus model and the regression tests.
- `web/src/components/music_assistant.rs`: `send_episode` (~1031), `MaNowPlayingBar` candidates (~318) and fullscreen controls (~861), `MusicAssistantHost` (~973; the new tracker goes after it).
- `web/src/components/audio.rs`: keydown effect (~684–780, leaks listeners by design), `local_speed_changes_allowed` (~2053), speed render gate (~1681, ~1850).
- `web/src/main.rs` `LanguageManager` `html!` (~249–257): root mount for `PlaybackFocusTracker`.
- `web/static/styles.css`: fullscreen block (~8085–8199), MA rules (~6509–6546).

## Verification

There is no `cargo`/`rustup`/`wasm-pack` on the host (NixOS). Docker works. Run all Rust checks in a container from `/home/hermes/AI/pinepods-extra`. The named volumes keep the toolchain and target out of the tree:

1. Web tests (CI `frontend-tests`):
   ```sh
   docker run --rm -v "$PWD:/src" -w /src/web \
     -v pinepods-cargo:/root/.cargo -v pinepods-rustup:/root/.rustup -v pinepods-web-target:/target \
     -e CARGO_TARGET_DIR=/target node:22-bookworm bash -euc '
     [ -x /root/.cargo/bin/rustup ] || curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.99
     . /root/.cargo/env
     rustup target add wasm32-unknown-unknown
     command -v wasm-pack >/dev/null || { curl -L --proto =https --tlsv1.2 -sSf https://raw.githubusercontent.com/cargo-bins/cargo-binstall/main/install-from-binstall-release.sh | bash; cargo binstall wasm-pack -y; }
     RUSTFLAGS="--cfg=web_sys_unstable_apis" wasm-pack test --node -- --features server_build'
   ```
   Expected: all tests pass, including `choose_playback_prefers_focus_then_playing`, `bar_follows_the_last_started_player` and `speaker_start_is_a_new_playing_id`. If toolchain 1.99 is not installable, use `stable` and say so.
   Fail-before: under the old predicate `enabled && !local_playing && choose_playback(..).is_some()`, the bug case (stopped speaker with an episode, local paused after a local start) returned true. The new test asserts false. The test calls the new 5-argument signature, so it cannot compile against the old code. Explain this from the deleted code; do not run a revert experiment.
2. Build without `server_build`. `downloads_tauri.rs` only compiles here; it is the `trunk serve` path for Tauri dev. Same container, with `cargo check --target wasm32-unknown-unknown` (RUSTFLAGS `--cfg=web_sys_unstable_apis --cfg getrandom_backend="wasm_js"`) in `/src/web`. If it fails only in files this change did not touch, record that as pre-existing and continue.
3. Release build (CI `backwards-compatibility`): `docker build -f dockerfile -t pinepods-current:test .` from the repo root (timeout 3600). Expected: success.
4. i18n (no new keys expected), in the repo root with host `python3`:
   `git diff origin/main -- 'web/src/**/*.rs' | python3 .github/scripts/check_i18n.py --diff` and the same diff piped into `check_i18n_coverage.py --diff`. Expected: both pass.
5. Grep checks from step 3: only `audio_player_bar.rs` mounts `<AudioPlayer`, and the removed symbols return nothing.
6. Visual check of the fullscreen layout. A static mock of both fullscreen layouts that loads the real `web/static/styles.css` is at `local://fs-mock.html` (absolute: `/home/hermes/.omp/agent/sessions/-AI-pinepods-extra/2026-11-05T18-26-50-449Z_01a1acf6-afd1-7172-907a-fe96eb4bf9b0/local/fs-mock.html`; `#local` and `#ma` pick the variant). The shared browser daemon could not start here and there is no Chromium binary, so:
   - Start one in Docker, mounting the mock dir and `web/static` at their host paths:
     `docker run -d --rm --name fs-chrome --network host -v <mockdir>:<mockdir>:ro -v $PWD/web/static:$PWD/web/static:ro zenika/alpine-chrome --no-sandbox --remote-debugging-address=127.0.0.1 --remote-debugging-port=9222 about:blank`
   - Attach with `browser.open({ name: "fsmock", app: { cdp_url: "http://127.0.0.1:9222" }, url: "file://<mockdir>/fs-mock.html#ma" })`.
   - In the mock, move the `ph-stop` `.player-fs-ctrl` button into the left `.player-fs-side-btns--left` group, before rewind, to match the markup change.
   - For `#local` and `#ma` at 1280×900 and 390×844, evaluate `getBoundingClientRect()` centers relative to `innerWidth/2`.
   - Expected:
     - `.player-fs-ctrl-big`: |offset| ≤ 2px in all four cases.
     - `.player-fs-eyebrow`: |offset| ≤ 2px for both at 1280 and for `#local` at 390.
     - `.player-fs-controls`: left ≥ 24 and right ≤ innerWidth − 24 at 390.
     - `.ma-sleep-btn`: its right edge ≤ the left edge of the next `.player-btn`.
     - The three `.ma-fs-footer .ma-volume input` elements share the same `left`.
   - Take screenshots for the report, then `docker stop fs-chrome`.
   - If CDP Chromium cannot be started, report that the visual check was not run, and ask the user for a screenshot of the real fullscreen player.
7. A live end-to-end check needs a running PinePods backend and a Music Assistant speaker, and neither is available here. Report that. The steps for the user: play on a speaker → Stop → play an episode locally → pause → press Play. Local playback should resume, and the bar should stay local.

## Assumptions & contingencies

- `PlaybackFocus::Unset` keeps today's behavior: right after a page load, a paused local episode with a loaded speaker shows the speaker bar until something starts.
- A speaker that starts playing from another device (phone, Music Assistant UI) takes the focus. A speaker relay that flips `playing` off and on, for example at an auto-advance, counts as a new start.
- If `use_mut_ref` or `use_selector` is not in scope through `yew::prelude::*`/`yewdux::prelude::*` in `components/music_assistant.rs`, import it explicitly. Do not restructure the tracker.
- If a migrated page still needs `UIState` for something the greps missed, the compiler will flag it. Keep the binding in that page and remove only the `AudioPlayer` block.
