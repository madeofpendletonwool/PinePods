# Fork gaps: Music Assistant start position (#1014), Podcasting 2.0 client fixes, desktop downloads, remote value splits

## Context

The maintainer asked three things about `brdweb/PinePods-extra` (`main` = `a30cab6b`, 0 behind / 90 ahead of upstream): what still needs implementing (including desktop and mobile), what upstream issue #1014 needs for Music Assistant (MA) timestamps, and whether any Podcasting 2.0 tag is still unimplemented. He then chose to fix four slices, each as its own squash-merged PR, and to deploy the result to the `pinepods-test` stack. Mobile parity work (channel funding, episode value recipients, native VTT) and a reply on #1014 were declined.

### Audit result (read this session)

- **Namespace:** `rust-api/src/services/podcasting2.rs` parses and serves every tag in the locked namespace (all 32 files under `docs/tags` of `Podcastindex-org/podcast-namespace`). No tag is unimplemented. `locked`, `block`, `txt`, `podping` and channel `guid` are deliberately not shown in any client.
- **Client gaps that this plan fixes:** see slices B1, B2, C, E.
- **Client gaps left as they are:** `podcast:medium` is a label only; `socialInteract` is a link, comments are not fetched; `liveValue` is parsed and unused; IPFS and torrent sources are listed, not played; integrity is not checked while streaming; desktop login has no OIDC or password reset (same as upstream); mobile has no Music Assistant (by design).
- **#1014:** not reproducible here (no MA). Reading `rust-api/src/services/music_assistant.rs` found the defects fixed in slice A.
- **Housekeeping:** fork `main` CI is green; both plans in `.omp/plans/` are fully landed; upstream PR #1114 is open, mergeable, no review yet. `origin/docs/handoff-status` no longer exists.

## Approach

Five file-disjoint slices. Each is one branch from `origin/main`, one PR against `brdweb/PinePods-extra` `main`, about 400 changed lines or less. They may be implemented in parallel in separate worktrees (`git worktree add /tmp/pinepods-wt/<branch-slug> -b <branch> origin/main`; never under `/home/hermes/AI`). Verification containers run **one at a time** (10 GiB cgroup cap, `docs/agent-mistakes.md`). Leave the untracked `.omp/` alone.

Every `gh` command passes `--repo brdweb/PinePods-extra`. Conventional Commits. No `Co-Authored-By` or AI attribution anywhere. PR body sections: Goal, Non-goals, Acceptance, Proof (pasted command output), Not done. None of these UI changes can be screenshotted here (no running app with data); say so under Not done.

### Slice A — `fix/ma-resume-seek`

PR title: `fix(music-assistant): land the resume seek when the speaker reports its duration late`

Defects, all in `rust-api/src/services/music_assistant.rs`:
- `land_resume_seek` (~3086) gives up after two 350 ms waits (`RESUME_SEEK_ATTEMPTS = 3`) when the queue has not reported a duration; the episode then plays from 0.
- `queue_duration` is only cleared by `forget` (~2729), so the previous episode's duration releases the seek for the next one.
- `write_track_progress` (~3882) writes the first sample of the new episode (position near 0) before the seek lands, overwriting the saved position.

Steps:

1. **Arm identity.** Replace `pending_resume: RwLock<HashMap<String, f64>>` in `SessionLive` (~2671) with `RwLock<HashMap<String, PendingResume>>` and add `resume_arms: AtomicU64` (init 0).
   ```rust
   /// A resume seek that has not landed yet. `arm` tells a newer `play_episode` from an older one.
   #[derive(Debug, Clone, Copy, PartialEq)]
   struct PendingResume { arm: u64, position_sec: f64 }
   ```
   - `async fn arm_resume(&self, queue_id: &str, position_sec: f64) -> Option<u64>`: always remove `queue_duration[queue_id]` first. If `position_sec >= 1.0`, insert `PendingResume { arm: self.resume_arms.fetch_add(1, Ordering::Relaxed) + 1, position_sec }` and return `Some(arm)`; otherwise remove the entry and return `None`.
   - `async fn pending_resume(&self, queue_id: &str) -> Option<PendingResume>` (read lock, copy).
   - `async fn finish_resume(&self, queue_id: &str, arm: u64)`: remove the entry only when its `arm` equals `arm`.
   - Delete `take_pending_resume`. `forget` keeps removing the entry.
2. **Planner.** Delete `RESUME_SEEK_ATTEMPTS` and `plan_seek_failure`. Add:
   ```rust
   /// Inline wait in the command response, then the same wait continues in the background.
   pub const RESUME_SEEK_INLINE: Duration = Duration::from_secs(1);
   pub const RESUME_SEEK_PATIENCE: Duration = Duration::from_secs(30);
   const RESUME_SEEK_POLL: Duration = Duration::from_millis(350);
   ```
   Change `plan_resume_seek` to `pub fn plan_resume_seek(position_sec: f64, duration_sec: f64, waited: Duration, patience: Duration) -> SeekPlan`: `Skip` when `position_sec < 1.0`; `Send(n)` when `resume_seek_command("queue", position_sec, duration_sec)` is `Some`; `GiveUp("queue without duration")` when `waited >= patience`; else `Wait`. Keep `seek_is_retryable` and `SeekPlan` unchanged.
3. **Seek driver.** Replace `land_resume_seek` with:
   ```rust
   #[derive(Debug, PartialEq)]
   enum ResumeSeek { Landed, Superseded, TimedOut, Failed(String) }

   async fn land_resume_seek(hub: &MusicAssistantHub, user_id: i32, queue_id: &str, arm: u64, patience: Duration) -> ResumeSeek
   ```
   Loop, with `started = Instant::now()`:
   - `hub.session_live(user_id)` is `None`, or `live.pending_resume(queue_id)` is not `Some` with this `arm` → return `Superseded` (a newer `play_episode` or a real stop owns the queue).
   - `plan_resume_seek(pending.position_sec, live.queue_duration(queue_id).await, started.elapsed(), patience)`:
     - `Skip` → `finish_resume`, `Landed`.
     - `Wait` → `tokio::time::sleep(RESUME_SEEK_POLL)`.
     - `GiveUp(_)` → return `TimedOut` (do **not** finish; the caller decides).
     - `Send(seconds)` → `hub.send_commands(user_id, vec![MaCommand { command: "player_queues/seek".into(), args: json!({ "queue_id": queue_id, "position": seconds }) }])`. `Ok` → `finish_resume`, `Landed`. `Err(e)`: when `seek_is_retryable(&e.to_string())` and `started.elapsed() < patience` → sleep `RESUME_SEEK_POLL` and loop; otherwise `finish_resume` and return `Failed(format!("player_queues/seek: {e}"))`.
4. **Callers.**
   - `prepare_play_episode` (~3128) returns `AppResult<(Vec<MaCommand>, Option<u64>)>`; the second value is what `live.arm_resume(queue_id, position).await` returned (`None` when there is no session). Its only caller is `play_on_queue` (~2912; confirm with `grep -n "prepare_play_episode(" rust-api/src/services/music_assistant.rs` → definition plus one call).
   - `play_on_queue`: after `send_commands` succeeds and `arm` is `Some(arm)`, run `land_resume_seek(&state.music_assistant, user_id, queue_id, arm, RESUME_SEEK_INLINE)`. `Failed(w)` → `outcome.warnings.push(w)`. `TimedOut` → `tokio::spawn` a task that owns a clone of the hub and the queue id and runs `land_resume_seek(.., arm, RESUME_SEEK_PATIENCE)`; there, on `TimedOut` call `live.finish_resume(queue_id, arm)` and `tracing::warn!("music assistant resume seek on {queue_id}: queue without duration")`, and on `Failed(w)` `tracing::warn!("music assistant resume seek on {queue_id}: {w}")`. `play_next` and `advance_queue` go through `play_on_queue` and need no change.
5. **Hold history while a resume is pending.** Change `should_write_progress` (~910) to `(prev, next, since_write, resume_pending: bool)`; return `false` first when `resume_pending`. Add `resume_pending: bool` to `write_track_progress` and pass it through. At its two call sites (end of `apply_progress` ~3876, and `tick_tracks` ~4025) pass `live.pending_resume(&queue_id).await.is_some()`. The sleep-timer write at ~3958 stays as it is.
6. **Web fallback** (`web/src/components/music_assistant.rs`, `web/src/requests/music_assistant.rs`). Today a failed metadata lookup sends an explicit `position_sec: 0.0` (~1231), which the server honours and so discards the saved position.
   - Add to `web/src/requests/music_assistant.rs` (no equivalent exists): `pub fn play_episode_args(episode_id: i32, is_youtube: bool, position_sec: Option<f64>) -> serde_json::Value` returning `{"episode_id", "is_youtube"}` plus `"position_sec"` only when `Some`.
   - `send_episode` (~1050) takes `position_sec: Option<f64>` and builds `args` with `play_episode_args`. Call sites (`grep -n "send_episode(" web/src/components/music_assistant.rs` → 5 calls): ~1184 `Some(position.max(0.0))`, ~1219 `Some(position_sec)`, ~1231 `None`, ~1302 and ~1317 wrap their existing value in `Some`.
7. **Tests.**
   - `mod tests` in `music_assistant.rs`:
     - Rewrite `resume_seek_retries_only_while_the_queue_is_not_ready` for the new signature: `(0.0, 0.0, ZERO, PATIENCE) == Skip`; `(12.5, 0.0, 5 s, PATIENCE) == Wait` (the old code gave up at 0.7 s); `(12.5, 0.0, PATIENCE, PATIENCE) == GiveUp("queue without duration")`; `(12.5, 3600.0, ZERO, PATIENCE) == Send(12)`; keep the three `seek_is_retryable` asserts; drop the `plan_seek_failure` asserts with the function.
     - Extend `progress_writes_are_throttled_until_pause_seek_or_interval`: every existing call gets `false`; add `assert!(!should_write_progress(None, &first, PROGRESS_WRITE_EVERY, true))` (the first sample of a new episode is not written while its resume seek is pending).
     - New `#[tokio::test] async fn a_new_episode_clears_the_old_duration_and_supersedes_the_old_seek`: on `SessionLive::new()`, `note_queue_duration("q", 1800.0)`, `let a = arm_resume("q", 90.0)`, assert `queue_duration("q") == 0.0`; `let b = arm_resume("q", 40.0)`; `finish_resume("q", a.unwrap())` leaves `pending_resume("q").unwrap().position_sec == 40.0`; `arm_resume("q", 0.5)` returns `None` and clears it.
     - New `#[tokio::test] async fn resume_seek_lands_when_the_duration_arrives_late`: build a hub in-module (`MusicAssistantHub::new()`, insert a `SessionSlot { outbound: tx, live, fingerprint: String::new(), cancel: watch::channel(false).0 }` for user 1 into `hub.inner.sessions`). Arm 90.0 on `"q"`, spawn `land_resume_seek(&hub, 1, "q", arm, Duration::from_secs(5))`, sleep 1200 ms, assert the outbound receiver is still empty (`try_recv` errors), call `live.note_queue_duration("q", 3600.0)`, receive the `Outbound` (timeout 2 s), assert `command == "player_queues/seek"` and `args == json!({"queue_id":"q","position":90})`, reply `Ok(Value::Null)` on its `reply`, await the task → `ResumeSeek::Landed`, and `live.pending_resume("q").await.is_none()`.
   - `mod tests` in `web/src/requests/music_assistant.rs` (use the `cfg_attr` wasm/native test pair already used there): `play_episode_args_omit_an_unknown_position`: `play_episode_args(4, false, None).get("position_sec").is_none()`, and `play_episode_args(4, true, Some(0.0))["position_sec"] == 0.0`.

### Slice B1 — `fix/p20-web-gaps`

PR title: `fix: Podcasting 2.0 gaps on web (JSON transcripts, hidden chapters, live item links)`

1. **JSON transcripts become cues.** The web cue parser (`parse_transcript_cues`, `web/src/requests/podcasting2.rs:665`) only reads `-->` lines, so a `application/json` transcript shows no cues. The server already joins word-level JSON into sentences (`parse_json`, `rust-api/src/services/feed_transcripts.rs:169`).
   - `rust-api/src/services/transcription.rs:449`: make `cue_timestamp` `pub(crate)`.
   - `feed_transcripts.rs`: add `pub fn json_as_srt(body: &str) -> Option<String>`: `parse_json(body)?`, `None` when `segments` is empty, else one SRT block per segment: `"{n}\n{cue_timestamp(start, ',')} --> {cue_timestamp(end, ',')}\n{text}\n\n"` with `n` from 1.
   - `rust-api/src/handlers/podcasts.rs` `fetch_transcript` (~2749): before building the success JSON, `let content = crate::services::feed_transcripts::json_as_srt(&content).unwrap_or(content);`. Response shape is unchanged, so `openapi.json` does not change.
   - Web: add `pub fn preferred_transcript(transcripts: &[Transcript]) -> Option<&Transcript>` to `web/src/requests/podcasting2.rs` (`Transcript` is `crate::requests::pod_req::Transcript`). Order: `text/vtt`; then `application/srt`, `application/x-subrip` or `text/srt`; then a `mime_type` containing `json`; then the first entry. Replace the two inline selections in `web/src/pages/episode.rs` (~302-306 and ~693-701) with it (`.cloned()`; both sit inside `if !transcripts.is_empty()`).
2. **Chapters with `toc: false` are hidden** (the spec uses them only to change artwork).
   - `web/src/requests/pod_req.rs` `Chapter` (~1790): add `#[serde(default, deserialize_with = "deserialize_toc")] pub toc: Option<bool>`. `deserialize_toc` accepts a JSON bool, the strings `"true"`/`"false"` (any case), or null/absent; anything else is `None`. Copy the shape of `deserialize_start_time` below it.
   - `web/src/requests/podcasting2.rs`: add `pub fn toc_chapters(chapters: &[Chapter]) -> Vec<Chapter>` keeping entries whose `toc != Some(false)`.
   - Apply it in: `web/src/components/chapter_list.rs` (~33: compute `let chapters = toc_chapters(&props.chapters);` and use it for `chapter_bounds`, the empty check and the loop); `web/src/pages/episode.rs` ~3097 (`chapter_count`) and ~3153 (the list); `web/src/components/audio.rs` ~1365 (add `.filter(|c| c.toc != Some(false))` before the `filter_map` that builds the tick list). Leave `chapter_image_at` and its callers on the full list.
   - Any other struct literal of `Chapter` (tests) gets `toc: None`.
3. **Live item cards show chat, comments and people.**
   - `web/src/requests/podcasting2.rs` `LiveItemTags` (~78): add `chat: Option<Chat>`, `social_interacts: Vec<SocialInteract>`, `people: Vec<LivePerson>` (all `#[serde(default)]` with the file's `skip_serializing_if` style). New `pub struct LivePerson { #[serde(default)] pub name: String, #[serde(default)] pub role: Option<String> }` with the same derives as `LiveItemTags`.
   - Add `pub fn live_people_line(people: &[LivePerson]) -> Option<String>`: trimmed non-empty names joined with `", "`, each as `Name (role)` when the trimmed role is non-empty; `None` when nothing remains.
   - `web/src/components/podcasting2.rs` live card (`<li class="p2-row">`, ~1338-1353): after the description add, in this order, a `<p class="p2-row-meta">` with `live_people_line`, `external_link(chat_url, i18n.t("podcasting2.join_chat"))` when `item.tags.chat.as_ref().and_then(chat_url)` is `Some`, and one `external_link(url, label)` per `social_url` hit, with the label rule already used at ~975-986 (`protocol`, or `podcasting2.comment_thread` when it is blank). No new translation keys.
4. **Remove the stale value note.** `web/src/components/podcasting2.rs`: delete `label_display_only` (~379) and `<p class="p2-disclaimer">` (~412). Delete `"display_only"` from the `podcasting2` object in `web/src/translations/en.json` (~1949; only `en.json` has it). In `web/static/styles.css` (~10920-10927) remove `.p2-disclaimer` from the shared selector and delete its own rule.
5. **Tests.**
   - `feed_transcripts.rs` tests: `json_transcripts_are_served_as_srt`: the word-level fixture already used by `joins_word_level_json_into_sentences` yields text starting `"1\n00:00:00,"`, containing `" --> "`, with as many blocks as joined segments; `json_as_srt("WEBVTT\n\n00:01.000 --> 00:02.000\nHi")` and `json_as_srt(r#"{"segments":[]}"#)` are `None`.
   - `web/src/requests/podcasting2.rs` tests (same attribute pair as the existing tests there): `preferred_transcript` picks JSON over HTML and `application/x-subrip` over JSON; `toc_chapters` drops `toc: false` given both `false` and `"false"` in the source JSON and keeps absent/`true`; a live item JSON with `tags.chat`, `tags.social_interacts` and `tags.people` deserializes and `live_people_line` returns `"Ada (host), Gus"`.

### Slice B2 — `fix/p20-mobile-gaps`

PR title: `fix(mobile): live item links, hidden chapters, and no stale value note`

1. `mobile/lib/ui/pinepods/podcasting2_section.dart` (~217-221): delete the `SizedBox(height: 8)` and the `Text(l10n?.value_display_only …)` that follows it. Delete `value_display_only` and `@value_display_only` from `mobile/lib/l10n/app_en.arb` (~668-671) and `value_display_only` from `app_de.arb` and `app_it.arb`.
2. `mobile/lib/entities/podcasting2_tags.dart`:
   - `LiveItem` (~162): add `final P2Chat? chat; final List<SocialInteract> socialInteracts; final List<String> people;` (defaults `null`, `const []`, `const []`). In `fromJson` read them from `tagMap`: `chat` through `P2Chat.fromJson` when it is a map; `social_interacts` through `SocialInteract.fromJson` for each map; `people` as `Name (role)` / `Name` strings with the same rule as `live_people_line` in slice B1.
   - `P2Chapter` (~259): add `final bool toc` (default `true`), parsed as `json['toc'] != false && '${json['toc']}'.toLowerCase() != 'false'`. `chaptersFromPodcasting2` (~942) adds `.where((c) => c.toc)`.
3. `mobile/lib/ui/widgets/podcasting2_panel.dart`, live section (~224-236): wrap each item in a `Column(crossAxisAlignment: CrossAxisAlignment.start)` holding the existing `_ClipRow`, then `Text(item.people.join(', '))` when not empty, `_LinkRow(url: item.chat!.link!, text: l10n.p2_join_chat)` when `item.chat?.link != null`, and one `_LinkRow` per social with a link, labelled like the channel rows at ~314-319 (`protocol`, else `l10n.p2_comment_thread`). No new ARB keys.
4. **Tests.** `mobile/test/ui/podcasting2_section_test.dart:60`: change the expectation to `findsNothing` (the note is gone). `mobile/test/entities/podcasting2_tags_test.dart`: a live item with chat, socials and people parses; `chaptersFromPodcasting2` drops `toc: false`. `mobile/test/ui/podcasting2_panel_test.dart`: a live item with chat and one social renders "Join chat" and the protocol label.

### Slice C — `fix/desktop-local-download`

PR title: `fix(web): desktop local downloads use the chosen version and the server's integrity check`

Today `on_local_episode_download` (`web/src/components/context_menu_button.rs` ~783-900) fetches `episodeurl` directly and saves `episode_{id}.mp3`: it ignores the chosen alternate enclosure, checks no hash, and mislabels non-MP3 files. The server route `GET /api/episodes/{id}/download` (`rust-api/src/handlers/episodes.rs:358`) already honours `media_option_id`, verifies integrity, uses feed credentials on the original enclosure, and names the file with the right extension. Route desktop downloads through it. Do not port hashing into Tauri.

1. New std-only module `web/src-tauri/src/local_files.rs` (no `tauri` imports; `mod local_files;` in `lib.rs`):
   - `pub const EPISODE_EXTENSIONS: [&str; 9] = ["mp3", "m4a", "opus", "ogg", "flac", "wav", "webm", "mkv", "mp4"];` (exactly what `alternate_media::file_extension` can return).
   - `pub fn extension_from_disposition(content_disposition: Option<&str>) -> &'static str`: take the text after the last `.` of the `filename="…"` value, lowercase it, return the matching entry of `EPISODE_EXTENSIONS`, else `"mp3"`.
   - `pub fn episode_filename(episode_id: i32, requested: Option<&str>) -> String`: `requested` when it equals `episode_{id}.{ext}` for an `ext` in `EPISODE_EXTENSIONS`; else `episode_{id}.mp3`.
   - `#[cfg(test)] mod tests` covering: `attachment; filename="2026-01-01_Show_-_Ep.m4a"` → `m4a`; missing header, no dot, or `.exe` → `mp3`; `episode_filename(7, Some("episode_7.opus"))` kept; `Some("../x.mp3")`, `Some("episode_8.opus")` and `None` → `episode_7.mp3`.
2. `web/src-tauri/src/lib.rs`:
   - New `#[command] async fn download_episode(url: String, episode_id: i32, api_key: String) -> Result<String, String>`: same `spawn_blocking` + `ureq` agent as `download_file` (~103), with `.header("Api-Key", &api_key)`. Do not print the URL or key. Read `Content-Disposition`, compute the extension, write to `episode_{id}.{ext}.part` in the data dir, rename to `episode_{id}.{ext}` on success, remove the `.part` file on error, return the final file name. Register it in `generate_handler!` (~597-618).
   - `update_local_db` (~181): add `filename: Option<String>`; `downloadedlocation = data_dir.join(episode_filename(episode_info.episodeid, filename.as_deref()))`.
   - `remove_from_local_db` (~260) and `remove_multiple_from_local_db` (~214): delete `episode_{id}.{ext}` for every `ext` in `EPISODE_EXTENSIONS` instead of only `.mp3`.
3. `web/src/pages/downloads_tauri.rs`: add `pub async fn download_episode(url: String, episode_id: i32, api_key: String) -> Result<String, JsValue>` (copy the invoke plumbing of `download_file` ~35-60, args `url`, `episodeId`, `apiKey`; return the resolved string; when `__TAURI__` is absent return `Ok(String::new())`). `update_local_database` (~101) takes a second `filename: Option<String>` and passes it as `filename`.
4. `web/src/components/context_menu_button.rs` `on_local_episode_download`:
   - Non-YouTube episodes: build `format!("{server_name}/api/episodes/{episode_id}/download")`, append `?media_option_id=<js_sys::encode_uri_component>` when `preferred_media_option(episode_id)` (already imported for the server download at ~683) is `Some`, and call `download_episode(url, episode_id, api_key)`. Keep the returned file name for `update_local_database(episode_info.clone(), Some(name))`.
   - YouTube episodes (`episode.is_youtube`): keep the existing `download_file(audio_url, "episode_{id}.mp3")` call and pass `None` as the file name.
   - On a download error: `EpisodeStatusState` `downloaded_episodes.remove_local(episode_id)`, show the existing "Failed to download episode audio: …" message, and return without touching the local databases (today a failed download is still recorded as downloaded).
   - The artwork download and the podcast-details update are unchanged.
5. Proxying through the PinePods server is intended: it is what makes credentials, version choice and the hash check work.

### Slice E — `feat/v4v-remote-splits`

PR title: `feat: pay the remote value block during a remote time split`

Today a `podcast:valueTimeSplit` that only names a `podcast:remoteItem` leaves the sats on the local recipients (`allocate`, `rust-api/src/services/value4value.rs:527`, sets `remote_feed_not_loaded`). Resolve the remote block. A failed lookup must never block or fail a payment: it falls back to today's behaviour.

1. **Search service** (`Backend/pinepods_backend/src/main.rs` ~203): add a match arm `"guid" => format!("https://api.podcastindex.org/api/1.0/podcasts/byguid?guid={}", encoded_search_term)` beside `"person"`. `proxy_search` in rust-api already forwards `search_type`. A service without this arm falls through to `search/byterm` and returns no match, which is the fallback path.
2. **Allocation** (`value4value.rs`): `pub fn allocate(total_sats: u64, block: &ValueBlock, position_seconds: Option<i64>, remote: Option<&[ValueRecipient]>) -> Allocation`. In the matching-split branch:
   - split has inline recipients → unchanged.
   - split has none, has a `remote_item`, and `remote` is `Some` and non-empty → `pct` as today (default 100, clamped); `remote_portion = share_of(remainder, pct, FULL_SPLIT)`; pay the remote block out of that portion with its own fees first: `fee_split(remote_portion, remote)`, then `split_portion(remote_portion - fee_paid - fee_withheld, remote, false)`; `remote_shares` = fee shares then normal shares; `withheld_remote` = that `split_portion` remainder plus `fee_withheld`; extend `skipped`; `remainder -= remote_portion`. `remote_feed_not_loaded` stays `false`.
   - split has none and `remote` is `None`/empty → today's behaviour (`remote_feed_not_loaded = split.remote_item.is_some()`).
   - Callers: `preview_episode` (~947) passes `None`; `dispatch` passes the resolved list; the six test calls pass `None`. Boostagram TLV fields are unchanged.
3. **Resolver** (new private items in `value4value.rs`):
   - `fn recipients_from_feed(xml: &str, feed_guid: &str, item_guid: Option<&str>) -> Option<Vec<ValueRecipient>>`: `podcasting2::parse(xml)`; `None` when the feed declares a `podcast_guid` that differs from `feed_guid` (trimmed, ASCII case-insensitive); item = the entry of `tags.items` whose `guid` equals the trimmed `item_guid`; `select_block(item value or &[], &tags.extras.value)`; return its `recipients` when non-empty. The remote block's own `time_splits` are ignored (spec).
   - `fn feed_url_from_search(body: &serde_json::Value, feed_guid: &str) -> Option<String>`: `body["feed"]` when its `podcastGuid` matches, else the first of `body["feeds"]` whose `podcastGuid` matches; return its `url` when it starts with `http://` or `https://`.
   - `async fn local_feed_url(db: &DatabasePool, feed_guid: &str) -> AppResult<Option<String>>` with `dialect_match!` like `load_episode` in the same file. pg arm: `SELECT feedurl AS url FROM "Podcasts" WHERE lower(podcastguid) = lower($1) AND feedurl IS NOT NULL LIMIT 1`. mysql arm: `SELECT FeedURL AS url FROM Podcasts WHERE LOWER(PodcastGUID) = LOWER(?) AND FeedURL IS NOT NULL LIMIT 1`.
   - `async fn remote_recipients(state: &AppState, http: &dyn LnurlHttp, item: &RemoteItem) -> Option<Vec<ValueRecipient>>`:
     1. Cache: `static REMOTE_VALUE: LazyLock<Mutex<HashMap<(String, String), (Instant, Option<Vec<ValueRecipient>>)>>>` keyed by lowercase trimmed `feed_guid` and trimmed `item_guid` (or `""`). A hit younger than 6 h (`Some`) or 10 min (`None`) is returned. Clear the map when it holds more than 512 entries before inserting. Never hold the mutex across an `await`.
     2. Feed URL, first that yields one: `item.feed_url` when it is http(s); `local_feed_url`; the search service: `reqwest::Client::new().get(&state.config.api.search_api_url).query(&[("query", guid), ("index", "podcastindex"), ("search_type", "guid")])` with a 15 s timeout, parsed with `feed_url_from_search` (this URL is operator config and may be an internal host, so it is not run through the public-URL guard, same as `proxy_search`).
     3. `http.get_text(&url)` (guarded), then `recipients_from_feed`. Any error → `None`. Store the result in the cache.
   - `GuardedHttp::get_text` (~1212): cap the body at 8 MiB by reading with `response.chunk()` and returning `Err("response too large")` past the cap (remote feeds are attacker-chosen URLs).
4. **Dispatch** (~1054): move `let http = GuardedHttp;` above the allocation; `let position = playback_seconds(position_seconds);` then, when `matching_split(block, position)` has no inline recipients and a `remote_item`, `remote_recipients(state, &http, item).await`; call `allocate(amount, block, Some(position), remote.as_deref())`.
5. **Tests** (`mod tests` in `value4value.rs`, helpers `recipient` and `lightning_block` exist):
   - `remote_item_split_pays_the_remote_block`: local `host` 90 and `app` 10 `fee=true`; one split `0`..`30`, `remote_percentage "50"`, `remote_item { feed_guid: "abc" }`; remote list `artist` 95 and `label` 5 `fee=true` (addresses `02artist`, `02label`, kind `node`). `allocate(1000, &block, Some(5), Some(&remote))` → sats by name: `app` 100, `label` 22, `artist` 428, `host` 450; sum 1000; `unallocated_sats == 0`; `!remote_feed_not_loaded`. With `Some(40)` (outside the split) → `app` 100, `host` 900.
   - Keep the existing "stayed local" assertions with `None`, and add the same expectation for `Some(&[])`.
   - `recipients_from_feed`: a feed XML with `podcast:guid` `abc`, a channel value block (recipient `chan`) and an item `guid` `track-1` with its own block (recipient `artist`, plus a nested `valueTimeSplit`) → `Some("track-1")` gives `artist` only; `Some("missing")` and `None` give `chan`; `feed_guid "other"` gives `None`.
   - `feed_url_from_search`: `{"feed":{"podcastGuid":"ABC","url":"https://x/rss"}}` with `abc` → the URL; `{"feeds":[{"podcastGuid":"zzz","url":"https://y"}]}` → `None`; a matching entry whose `url` is `ftp://…` → `None`.

### Merge gate (each PR)

1. Run that slice's commands from **Verification**, paste the output into the PR body, push, `gh pr create --base main`.
2. `gh pr checks <N> --repo brdweb/PinePods-extra --watch`. Every check must pass or be skipped (required: `frontend-tests`, `test-mysql-compatibility`, `test-postgresql-compatibility`; branch protection is not strict, so no rebase is needed between these PRs).
3. No unresolved review threads (`gh pr view <N> --repo brdweb/PinePods-extra --json reviewDecision,comments`; no reviewer runs automatically).
4. `gh pr merge <N> --repo brdweb/PinePods-extra --squash` (the maintainer approved these five squash merges; the head branch is deleted automatically). Confirm `state == MERGED`, then `git switch main && git pull --ff-only` in the main worktree and remove the slice's worktree.

A check that fails for a reason unrelated to the diff: `gh run rerun <id> --failed --repo brdweb/PinePods-extra` once; if it fails again, stop before merging and report the job and log excerpt.

### Deploy to `pinepods-test` (after all five PRs are merged)

Only the `pinepods-test` stack changes. The production `pinepods` stack stays on `pinepods-extra:20261112-a30cab6`.

1. Build on `yoda-docker`, one heavy stage at a time (`<sha>` = `origin/main` head, `<short>` = its first 7 characters, `<date>` = `TZ=UTC git log -1 --format=%cd --date=format-local:%Y%m%d <sha>`, tag `pinepods-extra:<date>-<short>`):
   ```sh
   ssh yoda-docker 'cd ~/src/PinePods-extra && git fetch --prune origin main && git checkout --detach origin/main && git clean -fdx && git rev-parse HEAD'
   ssh yoda-docker 'cd ~/src/PinePods-extra && sudo docker build --pull --target builder -f dockerfile .'
   ssh yoda-docker 'cd ~/src/PinePods-extra && sudo docker build --target rust-api-builder -f dockerfile .'
   ssh yoda-docker 'cd ~/src/PinePods-extra && sudo docker build -f dockerfile --build-arg PINEPODS_VERSION=extra-<date>-<short> --label org.opencontainers.image.source=https://github.com/brdweb/PinePods-extra --label org.opencontainers.image.revision=<sha> -t pinepods-extra:<date>-<short> .'
   ssh yoda-docker 'sudo docker save pinepods-extra:<date>-<short>' | ssh xwing-docker 'sudo docker load'
   ```
   Each build can take up to an hour; run them as background jobs with a 3600 s timeout, never two at once.
2. `/home/hermes/AI/homelab-docker`: in `stacks/xwing-docker/pinepods-test/compose.yaml` change `image: pinepods-extra:20261112-a30cab6` to the new tag, and in `stacks/xwing-docker/pinepods-test/build-image.sh` set `commit="<sha>"`. Commit `feat(pinepods-test): build PinePods-extra <short> (MA resume seek, P2.0 client fixes, remote value splits)` and push `main`.
3. `/home/hermes/AI/homelab-nix` (currently 4 commits behind `origin/master`): `git pull --ff-only`, then `scripts/deploy.sh --update-docker --build-only xwing-docker` (the diff must touch only `compose-pinepods-test`), then `scripts/deploy.sh --update-docker xwing-docker`. The script commits and pushes the lock bump after an accepted deploy; confirm with `git log -1 --oneline` (`chore: bump homelab-docker to <sha>`). If it did not, commit it with that subject and push.
4. Verify: `ssh xwing-docker 'sudo docker ps --filter name=pinepods --format "{{.Names}} {{.Image}} {{.Status}}"'` shows `pinepods-test` on the new tag and healthy and `pinepods` unchanged; `curl -fsS http://192.168.40.80:8041/api/health` succeeds.

## Critical files & anchors

- `rust-api/src/services/music_assistant.rs`: `SessionLive` (~2659), `land_resume_seek` (~3086), `play_on_queue` (~2912), `prepare_play_episode` (~3128), `should_write_progress` (~910), `write_track_progress` call sites (~3876, ~4025), test harness pieces (`SessionSlot` ~2769, `Outbound` ~1842).
- `rust-api/src/services/value4value.rs`: `allocate` (~527), `fee_split` (~475), `split_portion` (~418), `dispatch` (~1026), `GuardedHttp` (~1209), `LnurlHttp` + `MockHttp` (~146, ~1837).
- `rust-api/src/handlers/episodes.rs:358` `download_episode_file`: the route slice C downloads from; it defines the `Content-Disposition` file name the Tauri command parses.
- `web/src/components/context_menu_button.rs` ~783-900: `on_local_episode_download`, compiled only without `server_build`.
- `web/src/components/podcasting2.rs` ~1284-1356 (live card) and `web/src/requests/podcasting2.rs` ~55-83 (`LiveItem`, `LiveItemTags`).

## Verification

All Rust and Flutter commands run in containers; the host has no toolchain. Replace `$WT` with the slice's worktree. The named volumes already hold Rust 1.99, `wasm-pack` and Flutter 3.47.9.

**Web tests** (slices A, B1, C):
```sh
docker run --rm -v "$WT:/src" -w /src/web \
  -v pinepods-cargo:/root/.cargo -v pinepods-rustup:/root/.rustup -v pinepods-web-target:/target \
  -e CARGO_TARGET_DIR=/target node:22-bookworm bash -euc '. /root/.cargo/env
  RUSTFLAGS="--cfg=web_sys_unstable_apis" wasm-pack test --node -- --features server_build'
```
Expected: all pass, including `play_episode_args_omit_an_unknown_position` (A) and the `preferred_transcript`, `toc_chapters` and live item tests (B1).

**Desktop compile** (slice C; `downloads_tauri.rs` and the local-download code only compile without `server_build`), same container: `RUSTFLAGS="--cfg=web_sys_unstable_apis --cfg getrandom_backend=\"wasm_js\"" cargo check --target wasm32-unknown-unknown` in `/src/web`. Expected: no errors in files this slice touched.

**Tauri helpers** (slice C): in the same image with `-v pinepods-tauri-target:/target`, `apt-get install -qy libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libsoup-3.0-dev`, `mkdir -p /src/web/dist && touch /src/web/dist/index.html` when `dist` is missing, then `cargo test --manifest-path /src/web/src-tauri/Cargo.toml --lib local_files`. Expected: the `local_files` tests pass. Remove the placeholder `web/dist` afterwards.

**rust-api unit tests** (slices A, B1, E):
```sh
docker run --rm -v "$WT:/src" -w /src/rust-api \
  -v pinepods-cargo:/root/.cargo -v pinepods-rustup:/root/.rustup -v pinepods-api-target:/target \
  -e CARGO_TARGET_DIR=/target -e CARGO_BUILD_JOBS=4 node:22-bookworm bash -euc '. /root/.cargo/env
  cargo test --lib --bins'
```
Expected, by slice: A — `resume_seek_lands_when_the_duration_arrives_late`, `a_new_episode_clears_the_old_duration_and_supersedes_the_old_seek`, `resume_seek_retries_only_while_the_queue_is_not_ready`, `progress_writes_are_throttled_until_pause_seek_or_interval`; B1 — `json_transcripts_are_served_as_srt`; E — `remote_item_split_pays_the_remote_block` with the sats listed above, plus the `recipients_from_feed` and `feed_url_from_search` tests. Then, same container: `cargo run --quiet -- --dump-openapi openapi.json` and `git -C /src diff --exit-code rust-api/openapi.json` (expected: no diff in every slice). The Postgres, MariaDB and SQLite integration suites and the mobile contract tests run in the PR's `rust-api tests` workflow.

**Search backend** (slice E): `cargo check` in `/src/Backend/pinepods_backend` in the same container with `-v pinepods-backend-target:/target`.

**Mobile** (slice B2):
```sh
docker run --rm -v "$WT:/src" -w /src/mobile \
  -v pinepods-flutter:/opt/flutter -v pinepods-pub-cache:/root/.pub-cache node:22-bookworm bash -euc '
  git config --global --add safe.directory /opt/flutter; export PATH=/opt/flutter/bin:$PATH
  flutter pub get && flutter analyze --no-fatal-infos --no-fatal-warnings && flutter test'
```
Expected: analyze exits 0; all tests pass, including the changed `podcasting2_section_test.dart` expectation.

**i18n** (repo root of the worktree, host `python3`): slices A, B1, C — `git diff origin/main...HEAD -- 'web/src/**/*.rs' | python3 .github/scripts/check_i18n.py --diff` and the same diff into `check_i18n_coverage.py --diff`; slice B2 — `git diff origin/main...HEAD -- 'mobile/lib/**/*.dart' | python3 .github/scripts/check_i18n_dart.py --diff`. All exit 0.

**Fail-before** for each new test: state it from the deleted code in the PR body (for example, the old `plan_resume_seek(12.5, 0.0, 2)` returned `GiveUp` after 0.7 s; the old `should_write_progress(None, …)` returned `true`). Tests that call new signatures cannot compile against the old code; do not run revert experiments.

**Live check on `pinepods-test` after the deploy** (needs the maintainer's login and a Music Assistant speaker; report it as not run, and hand him this list):
1. Speaker idle for 10 minutes, episode with a saved position past 5:00 → Play on speaker → Resume. Audio reaches the saved position within a few seconds; the bar shows it; pause after 30 s and the episode page shows the paused position, not a few seconds.
2. While that plays, start a second episode with a different saved position on the same speaker → it starts at its own position.
3. Start over → starts at 0, or at the intro skip.
4. Play locally to a known time, send to the speaker → it continues from that time.
5. Next, and the automatic advance at the end, land on an episode with a saved position → it resumes there.
6. `ssh xwing-docker 'sudo docker logs --since 10m pinepods-test 2>&1 | grep -i "resume seek"'` → no lines. A line names the queue and the reason.
7. An episode whose only transcript is JSON shows timed cues; a chapter list no longer shows `toc: false` entries.

## Assumptions & contingencies

- **Search service.** GUID-only remote items resolve only when `SEARCH_API_URL` points at a search service that has the new `guid` type. The stacks use `https://search.pinepods.online/api/search`, which does not have it yet, so on `pinepods-test` those splits keep paying the local recipients until upstream deploys it or the service is self-hosted. Remote items with a `feedUrl`, or whose feed this server already has, work immediately.
- **30 s patience.** If the speaker never reports a duration within 30 s the seek is abandoned with a warning in the server log, and history then follows the real position.
- **Seek warnings.** A seek that fails after the first second is logged, not returned in the command response; the response only carries a failure seen within `RESUME_SEEK_INLINE`.
- **Container contingencies.** If a toolchain container fails for an environment reason (missing system library, Tauri context needing built assets, `Backend/` not building on Rust 1.99) after one corrective attempt, record the command and its output under Not done in the PR body and rely on CI for that surface. For slice C the fallback proof of the helpers is `rustc --edition 2021 --test web/src-tauri/src/local_files.rs -o /tmp/local_files_test && /tmp/local_files_test` in the Rust container (the module is std-only for this reason).
- **PR size.** If a slice exceeds about 400 changed lines, split tests-with-code by step into two PRs in step order rather than trimming tests.
- **Deploy blockers.** If `deploy.sh --build-only` shows a diff beyond `compose-pinepods-test`, or the health gate rolls back, stop, leave production untouched, and report the output.
