//! Speaker diarization, persistent per-podcast voiceprints, and LLM-assisted speaker naming.
//!
//! Runs right after ASR transcription while the local episode audio is on disk:
//! 1. Sends the full audio file to `{asr.url}/audio/diarize` (or `PINEPODS_DIARIZE_URL`).
//!    If the configured ASR backend does not expose `/audio/diarize`, falls back silently.
//! 2. Aligns diarization turns onto transcript segments (`AiSegment.speaker`).
//! 3. Matches speaker 256-dim embeddings against `PodcastVoiceprints` for the podcast's feed.
//! 4. Asks the configured LLM to name any remaining speakers using show/episode metadata,
//!    Podcasting 2.0 hosts/guests, voiceprint hints, and representative utterances.
//! 5. Persists newly confirmed named speakers (non-generic, ≥15 s speaking time) back into
//!    `PodcastVoiceprints` via running weighted centroid averaging.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use reqwest::multipart::{Form, Part};
use serde::Deserialize;
use sqlx::Row;
use tracing::{debug, info, warn};

use crate::database::dialect::dialect_match;
use crate::database::DatabasePool;
use crate::services::ai_client::AiSegment;
use crate::services::{ad_detection_llm, ai_settings};

/// Per-episode diarization timeout (CPU diarization runs ~15-25x RT; allow plenty of headroom).
const DIARIZE_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Maximum distance (seconds) to snap a segment with zero overlap to its nearest turn.
const NEAREST_TURN_MAX_GAP: f64 = 1.5;
/// Minimum cosine similarity to auto-accept a stored voiceprint without LLM confirmation.
const VOICEPRINT_ACCEPT_THRESHOLD: f64 = 0.68;
/// Required margin over the runner-up voiceprint for auto-acceptance.
const VOICEPRINT_ACCEPT_MARGIN: f64 = 0.06;
/// Minimum cosine similarity to pass as a soft hint to the LLM.
const VOICEPRINT_HINT_THRESHOLD: f64 = 0.55;
/// Minimum similarity with an existing voiceprint before blending a new episode into it.
const VOICEPRINT_BLEND_MIN_SIM: f64 = 0.45;
/// Minimum speaking seconds in an episode before saving/updating a speaker's voiceprint.
const MIN_VOICEPRINT_SPEAKING_SECONDS: f64 = 15.0;
/// Cap per-episode weight when updating a running centroid average.
const MAX_EPISODE_WEIGHT_SECONDS: f64 = 600.0;

const SPEAKER_NAMING_SYSTEM_PROMPT: &str = "\
You identify who each diarized speaker (SPEAKER_00, SPEAKER_01, ...) is in a podcast or video \
transcript using the show metadata, credited hosts/guests, optional voiceprint hints, and \
representative utterances.

Rules:
- Respond ONLY with JSON of the form {\"speakers\": {\"SPEAKER_00\": \"Full Name\", ...}}.
- Use a person's real name whenever it is supported by introductions, how speakers address each \
other, show/episode metadata, credits, or voiceprint hints.
- Never invent or guess a real name that does not appear in the provided metadata or transcript.
- Never assign the same person's name to two different speaker IDs.
- If a speaker is clearly an unnamed host, guest, narrator, or sponsor/ad reader, you may use a \
short role label like \"Host\", \"Guest\", or \"Sponsor\".
- If you cannot tell who a speaker is, omit them or set their value to null.";

#[derive(Debug, Clone, Deserialize)]
pub struct DiarizeTurn {
    pub start: f64,
    pub end: f64,
    pub speaker: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DiarizeSpeaker {
    pub id: String,
    #[serde(default)]
    pub speaking_seconds: f64,
    #[serde(default)]
    pub embedding: Option<Vec<f32>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DiarizeResponse {
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub turns: Vec<DiarizeTurn>,
    #[serde(default)]
    pub speakers: Vec<DiarizeSpeaker>,
}

#[derive(Debug, Clone)]
struct Voiceprint {
    id: i64,
    name: String,
    name_normalized: String,
    embedding: Vec<f32>,
    sample_count: i32,
    speaking_seconds: f64,
}

#[derive(Debug, Default, Clone)]
struct MediaContext {
    scope_key: Option<String>,
    podcast_name: String,
    podcast_author: String,
    podcast_description: String,
    episode_title: String,
    episode_description: String,
    hosts: Vec<String>,
    guests: Vec<String>,
}

/// Fetch raw speaker diarization turns and embeddings from the configured diarization endpoint.
/// Returns `None` when diarization is unconfigured, unsupported, or fails (all non-fatal).
pub async fn fetch_diarization(
    db_pool: &DatabasePool,
    episode_id: i32,
    file_path: &str,
) -> Option<DiarizeResponse> {
    let Some((url, api_key)) = resolve_diarize_endpoint(db_pool).await else {
        debug!("No diarization endpoint configured for episode {}", episode_id);
        return None;
    };

    match request_diarization(&url, api_key.as_deref(), file_path).await {
        Ok(Some(resp)) => Some(resp),
        Ok(None) => {
            debug!("Diarization endpoint {} not supported; skipping for episode {}", url, episode_id);
            None
        }
        Err(e) => {
            warn!("Diarization failed for episode {} (continuing without speakers): {}", episode_id, e);
            None
        }
    }
}

/// Enrich `segments` in-place with speaker labels via local diarization + voiceprints + LLM naming.
/// Returns `true` if speaker labels were attached. Any diarization error is non-fatal and logged.
pub async fn diarize_and_name_segments(
    db_pool: &DatabasePool,
    episode_id: i32,
    file_path: &str,
    segments: &mut [AiSegment],
) -> bool {
    if segments.is_empty() {
        return false;
    }
    let Some(response) = fetch_diarization(db_pool, episode_id, file_path).await else {
        return false;
    };
    apply_diarization(db_pool, episode_id, response, segments).await
}

/// Align pre-fetched diarization turns onto `segments`, resolve speaker names via stored
/// voiceprints + LLM naming, and persist updated voiceprints.
pub async fn apply_diarization(
    db_pool: &DatabasePool,
    episode_id: i32,
    response: DiarizeResponse,
    segments: &mut [AiSegment],
) -> bool {
    if segments.is_empty() {
        return false;
    }

    if response.turns.is_empty() {
        debug!("Diarization returned 0 turns for episode {}", episode_id);
        return false;
    }

    // 1. Assign raw SPEAKER_XX labels to segments.
    let raw_labels = assign_turns(segments, &response.turns);
    if raw_labels.iter().all(Option::is_none) {
        return false;
    }

    // Collect speaking seconds & embeddings per diarized speaker ID.
    let mut speaker_info: HashMap<String, DiarizeSpeaker> = response
        .speakers
        .into_iter()
        .map(|s| (s.id.clone(), s))
        .collect();
    // Ensure any speaker seen in turns has an entry even if omitted from `speakers`.
    for turn in &response.turns {
        let entry = speaker_info.entry(turn.speaker.clone()).or_insert_with(|| DiarizeSpeaker {
            id: turn.speaker.clone(),
            speaking_seconds: 0.0,
            embedding: None,
        });
        if entry.speaking_seconds <= 0.0 {
            entry.speaking_seconds += (turn.end - turn.start).max(0.0);
        }
    }

    // 2. Load podcast/episode context + stored voiceprints.
    let ctx = load_media_context(db_pool, episode_id).await;
    let voiceprints = match ctx.scope_key.as_deref() {
        Some(scope) => load_voiceprints(db_pool, scope).await.unwrap_or_default(),
        None => Vec::new(),
    };

    // 3. Match speaker embeddings against persistent voiceprints.
    let vp_match = match_voiceprints(&speaker_info, &voiceprints);
    let mut resolved: HashMap<String, String> = vp_match
        .accepted
        .iter()
        .map(|(spk, (name, _))| (spk.clone(), name.clone()))
        .collect();

    // 4. Use the configured LLM to name any unresolved speakers.
    let active_speaker_ids: Vec<String> = ordered_unique_speakers(&raw_labels);
    let has_unresolved = active_speaker_ids.iter().any(|id| !resolved.contains_key(id));
    if has_unresolved && ai_settings::ad_route(db_pool).await == ai_settings::AiRoute::Remote {
        match ai_settings::resolve_llm_spec(db_pool).await {
            Ok(llm) => {
                let prompt = build_naming_prompt(
                    &ctx,
                    &active_speaker_ids,
                    &speaker_info,
                    segments,
                    &raw_labels,
                    &vp_match.accepted,
                    &vp_match.hints,
                );
                match ad_detection_llm::chat(&llm, SPEAKER_NAMING_SYSTEM_PROMPT, &prompt).await {
                    Ok(reply) => {
                        let llm_names = parse_llm_speaker_map(&reply, &active_speaker_ids, &resolved);
                        for (spk, name) in llm_names {
                            resolved.entry(spk).or_insert(name);
                        }
                    }
                    Err(e) => warn!("LLM speaker naming failed for episode {}: {}", episode_id, e),
                }
            }
            Err(e) => debug!("Skipping LLM speaker naming for episode {}: {}", episode_id, e),
        }
    }

    // 5. Persist / refine voiceprints for non-generic named speakers with enough speech.
    if let Some(scope) = ctx.scope_key.as_deref() {
        for (spk_id, name) in &resolved {
            if is_generic_speaker_label(name) {
                continue;
            }
            let Some(info) = speaker_info.get(spk_id) else { continue };
            if info.speaking_seconds < MIN_VOICEPRINT_SPEAKING_SECONDS {
                continue;
            }
            let Some(emb) = info.embedding.as_deref().and_then(normalize_vec) else { continue };
            if let Err(e) = upsert_voiceprint(db_pool, scope, name, &emb, info.speaking_seconds).await {
                warn!("Failed to persist voiceprint '{}' for {}: {}", name, scope, e);
            }
        }
    }

    // 6. Format friendly fallback labels ("Speaker 1", "Speaker 2", ...) for any remaining IDs.
    let mut fallback_idx = 1usize;
    let mut final_names: HashMap<String, String> = HashMap::new();
    let used_lower: HashSet<String> = resolved.values().map(|n| normalize_speaker_name(n)).collect();
    for spk_id in &active_speaker_ids {
        if let Some(name) = resolved.get(spk_id) {
            final_names.insert(spk_id.clone(), name.clone());
        } else {
            loop {
                let label = format!("Speaker {}", fallback_idx);
                fallback_idx += 1;
                if !used_lower.contains(&normalize_speaker_name(&label)) {
                    final_names.insert(spk_id.clone(), label);
                    break;
                }
            }
        }
    }

    // 7. Attach resolved labels to segments.
    let mut labeled = 0usize;
    for (seg, raw) in segments.iter_mut().zip(raw_labels.iter()) {
        if let Some(raw_id) = raw {
            if let Some(name) = final_names.get(raw_id) {
                seg.speaker = Some(name.clone());
                labeled += 1;
            }
        }
    }

    info!(
        "Diarized episode {} ({} speakers, {}/{} segments labeled, {} voiceprint hits)",
        episode_id,
        active_speaker_ids.len(),
        labeled,
        segments.len(),
        vp_match.accepted.len(),
    );
    labeled > 0
}

async fn resolve_diarize_endpoint(db_pool: &DatabasePool) -> Option<(String, Option<String>)> {
    if let Ok(explicit) = std::env::var("PINEPODS_DIARIZE_URL") {
        let trimmed = explicit.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            let url = if trimmed.ends_with("/diarize") {
                trimmed.to_string()
            } else {
                format!("{}/audio/diarize", trimmed)
            };
            return Some((url, None));
        }
    }
    if ai_settings::asr_route(db_pool).await != ai_settings::AiRoute::Remote {
        return None;
    }
    let asr = ai_settings::remote_asr(db_pool).await.ok()?;
    let url = format!("{}/audio/diarize", asr.url.trim_end_matches('/'));
    Some((url, asr.api_key))
}

async fn request_diarization(
    url: &str,
    api_key: Option<&str>,
    file_path: &str,
) -> Result<Option<DiarizeResponse>, String> {
    let bytes = tokio::fs::read(file_path)
        .await
        .map_err(|e| format!("reading audio file {}: {}", file_path, e))?;
    let file_name = std::path::Path::new(file_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("episode.mp3")
        .to_string();

    let part = Part::bytes(bytes).file_name(file_name);
    let form = Form::new().part("file", part);

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(DIARIZE_TIMEOUT)
        .build()
        .map_err(|e| e.to_string())?;

    let mut req = client.post(url).multipart(form);
    if let Some(key) = api_key.filter(|k| !k.is_empty()) {
        req = req.bearer_auth(key);
    }

    let resp = req.send().await.map_err(|e| format!("POST {} failed: {}", url, e))?;
    let status = resp.status();
    if matches!(status.as_u16(), 404 | 405 | 501) {
        return Ok(None);
    }
    let body = resp.text().await.map_err(|e| format!("reading diarization response: {}", e))?;
    if !status.is_success() {
        let preview: String = body.trim().chars().take(240).collect();
        return Err(format!("{} returned {}: {}", url, status, preview));
    }
    let parsed: DiarizeResponse =
        serde_json::from_str(&body).map_err(|e| format!("invalid diarization JSON: {}", e))?;
    Ok(Some(parsed))
}

/// Align diarization turns to transcript segments by maximum accumulated temporal overlap,
/// falling back to the nearest turn within `NEAREST_TURN_MAX_GAP`.
pub fn assign_turns(segments: &[AiSegment], turns: &[DiarizeTurn]) -> Vec<Option<String>> {
    segments
        .iter()
        .map(|seg| {
            let seg_end = seg.end.max(seg.start);
            let mut overlaps: HashMap<&str, f64> = HashMap::new();
            let mut best_near: Option<(&str, f64)> = None;

            for turn in turns {
                if turn.end <= turn.start {
                    continue;
                }
                let ov = (seg_end.min(turn.end) - seg.start.max(turn.start)).max(0.0);
                if ov > 0.0 {
                    *overlaps.entry(turn.speaker.as_str()).or_insert(0.0) += ov;
                } else {
                    let gap = if turn.end < seg.start {
                        seg.start - turn.end
                    } else {
                        turn.start - seg_end
                    };
                    if gap <= NEAREST_TURN_MAX_GAP
                        && best_near.is_none_or(|(_, best_gap)| gap < best_gap)
                    {
                        best_near = Some((turn.speaker.as_str(), gap));
                    }
                }
            }

            if let Some((spk, _)) = overlaps
                .into_iter()
                .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(a.0)))
            {
                Some(spk.to_string())
            } else {
                best_near.map(|(spk, _)| spk.to_string())
            }
        })
        .collect()
}

fn ordered_unique_speakers(raw_labels: &[Option<String>]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut ordered = Vec::new();
    for spk in raw_labels.iter().flatten() {
        if seen.insert(spk.clone()) {
            ordered.push(spk.clone());
        }
    }
    ordered
}

pub fn normalize_vec(v: &[f32]) -> Option<Vec<f32>> {
    if v.is_empty() || v.iter().any(|x| !x.is_finite()) {
        return None;
    }
    let norm = v.iter().map(|&x| (x as f64) * (x as f64)).sum::<f64>().sqrt();
    if norm <= 1e-8 {
        return None;
    }
    Some(v.iter().map(|&x| (x as f64 / norm) as f32).collect())
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> Option<f64> {
    if a.is_empty() || a.len() != b.len() {
        return None;
    }
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for (&x, &y) in a.iter().zip(b.iter()) {
        let (x, y) = (x as f64, y as f64);
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom <= 1e-8 {
        None
    } else {
        Some(dot / denom)
    }
}

pub fn blend_embeddings(old: &[f32], old_weight: f64, new: &[f32], new_weight: f64) -> Option<Vec<f32>> {
    if old.len() != new.len() || old.is_empty() {
        return None;
    }
    let w1 = old_weight.max(1.0);
    let w2 = new_weight.clamp(1.0, MAX_EPISODE_WEIGHT_SECONDS);
    let combined: Vec<f32> = old
        .iter()
        .zip(new.iter())
        .map(|(&a, &b)| ((a as f64 * w1 + b as f64 * w2) / (w1 + w2)) as f32)
        .collect();
    normalize_vec(&combined)
}

#[derive(Debug, Default)]
struct VoiceprintMatchResult {
    /// speaker_id -> (name, similarity)
    accepted: HashMap<String, (String, f64)>,
    /// speaker_id -> (candidate_name, similarity)
    hints: HashMap<String, (String, f64)>,
}

fn match_voiceprints(
    speakers: &HashMap<String, DiarizeSpeaker>,
    voiceprints: &[Voiceprint],
) -> VoiceprintMatchResult {
    if voiceprints.is_empty() {
        return VoiceprintMatchResult::default();
    }

    // Score each speaker against every voiceprint.
    let mut candidates: Vec<(String, String, f64, f64)> = Vec::new();
    let mut hints = HashMap::new();

    for (spk_id, spk) in speakers {
        let Some(emb) = spk.embedding.as_deref() else { continue };
        let mut scores: Vec<(&Voiceprint, f64)> = voiceprints
            .iter()
            .filter_map(|vp| cosine_similarity(emb, &vp.embedding).map(|s| (vp, s)))
            .collect();
        scores.sort_by(|a, b| b.1.total_cmp(&a.1));

        let Some(&(best_vp, best_sim)) = scores.first() else { continue };
        let runner_up = scores.get(1).map(|(_, s)| *s).unwrap_or(-1.0);
        let margin = best_sim - runner_up;

        if best_sim >= VOICEPRINT_ACCEPT_THRESHOLD
            && (voiceprints.len() == 1 || margin >= VOICEPRINT_ACCEPT_MARGIN)
        {
            candidates.push((spk_id.clone(), best_vp.name.clone(), best_sim, margin));
        } else if best_sim >= VOICEPRINT_HINT_THRESHOLD {
            hints.insert(spk_id.clone(), (best_vp.name.clone(), best_sim));
        }
    }

    // Greedy 1-to-1 assignment by highest similarity.
    candidates.sort_by(|a, b| b.2.total_cmp(&a.2));
    let mut accepted = HashMap::new();
    let mut used_names = HashSet::new();
    for (spk_id, name, sim, _) in candidates {
        let norm = normalize_speaker_name(&name);
        if used_names.insert(norm) {
            accepted.insert(spk_id, (name, sim));
        }
    }

    VoiceprintMatchResult { accepted, hints }
}

pub fn normalize_speaker_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

pub fn is_generic_speaker_label(name: &str) -> bool {
    let norm = normalize_speaker_name(name);
    if norm.is_empty() {
        return true;
    }
    if norm.starts_with("speaker ") || norm.starts_with("speaker_") {
        return true;
    }
    matches!(
        norm.as_str(),
        "host"
            | "co-host"
            | "cohost"
            | "guest"
            | "narrator"
            | "announcer"
            | "sponsor"
            | "advertiser"
            | "ad"
            | "ad read"
            | "interviewer"
            | "interviewee"
            | "caller"
            | "moderator"
            | "panelist"
            | "voice"
            | "unknown"
            | "unidentified"
    )
}

fn strip_html_and_truncate(raw: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_chars));
    let mut in_tag = false;
    let mut prev_space = true;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
            }
            _ if in_tag => {}
            c if c.is_whitespace() => {
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
            }
            c => {
                out.push(c);
                prev_space = false;
            }
        }
        if out.chars().count() >= max_chars {
            break;
        }
    }
    out.trim().to_string()
}

fn format_mm_ss(seconds: f64) -> String {
    let total = seconds.max(0.0).floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{}:{:02}:{:02}", h, m, s)
    } else {
        format!("{:02}:{:02}", m, s)
    }
}

fn build_naming_prompt(
    ctx: &MediaContext,
    speaker_ids: &[String],
    speaker_info: &HashMap<String, DiarizeSpeaker>,
    segments: &[AiSegment],
    raw_labels: &[Option<String>],
    accepted: &HashMap<String, (String, f64)>,
    hints: &HashMap<String, (String, f64)>,
) -> String {
    let mut p = String::new();
    if !ctx.podcast_name.is_empty() {
        p.push_str(&format!("Podcast: {}\n", ctx.podcast_name));
    }
    if !ctx.podcast_author.is_empty() {
        p.push_str(&format!("Author: {}\n", ctx.podcast_author));
    }
    if !ctx.hosts.is_empty() {
        p.push_str(&format!("Known show hosts: {}\n", ctx.hosts.join(", ")));
    }
    if !ctx.guests.is_empty() {
        p.push_str(&format!("Credited episode guests/people: {}\n", ctx.guests.join(", ")));
    }
    if !ctx.podcast_description.is_empty() {
        p.push_str(&format!("Show description: {}\n", ctx.podcast_description));
    }
    if !ctx.episode_title.is_empty() {
        p.push_str(&format!("Episode title: {}\n", ctx.episode_title));
    }
    if !ctx.episode_description.is_empty() {
        p.push_str(&format!("Episode description: {}\n", ctx.episode_description));
    }

    p.push_str("\nSpeakers to identify:\n");
    for id in speaker_ids {
        let secs = speaker_info.get(id).map(|s| s.speaking_seconds).unwrap_or(0.0);
        if let Some((name, sim)) = accepted.get(id) {
            p.push_str(&format!(
                "- {} ({:.0}s speaking): ALREADY IDENTIFIED as \"{}\" (voiceprint {:.2})\n",
                id, secs, name, sim
            ));
        } else if let Some((name, sim)) = hints.get(id) {
            p.push_str(&format!(
                "- {} ({:.0}s speaking): possible voiceprint match \"{}\" ({:.2}, verify from transcript)\n",
                id, secs, name, sim
            ));
        } else {
            p.push_str(&format!("- {} ({:.0}s speaking)\n", id, secs));
        }
    }

    // Opening dialogue (first ~20 segments, where hosts introduce themselves and guests).
    p.push_str("\nOpening transcript excerpt:\n");
    for (seg, raw) in segments.iter().zip(raw_labels.iter()).take(22) {
        let spk = raw.as_deref().unwrap_or("UNKNOWN");
        let text: String = seg.text.trim().chars().take(220).collect();
        if !text.is_empty() {
            p.push_str(&format!("[{}] {}: {}\n", format_mm_ss(seg.start), spk, text));
        }
    }

    // Representative utterances per unnamed speaker (first appearances + longest substantive lines).
    p.push_str("\nSample utterances per speaker:\n");
    for id in speaker_ids {
        let spk_segs: Vec<&AiSegment> = segments
            .iter()
            .zip(raw_labels.iter())
            .filter_map(|(s, r)| (r.as_deref() == Some(id.as_str())).then_some(s))
            .collect();
        if spk_segs.is_empty() {
            continue;
        }
        p.push_str(&format!("--- {} ---\n", id));
        let mut chosen: Vec<usize> = (0..spk_segs.len().min(3)).collect();
        let mut by_len: Vec<(usize, usize)> = spk_segs
            .iter()
            .enumerate()
            .skip(3)
            .map(|(idx, s)| (idx, s.text.len()))
            .collect();
        by_len.sort_by(|a, b| b.1.cmp(&a.1));
        for (idx, _) in by_len.into_iter().take(5) {
            chosen.push(idx);
        }
        chosen.sort_unstable();
        for idx in chosen {
            let seg = spk_segs[idx];
            let text: String = seg.text.trim().chars().take(240).collect();
            p.push_str(&format!("[{}] {}\n", format_mm_ss(seg.start), text));
        }
    }

    p.push_str("\nReturn JSON mapping speaker IDs to names.");
    p
}

fn parse_llm_speaker_map(
    reply: &str,
    valid_ids: &[String],
    already_resolved: &HashMap<String, String>,
) -> HashMap<String, String> {
    let Some(json) = ad_detection_llm::extract_json(reply) else {
        return HashMap::new();
    };
    let map_obj = json
        .get("speakers")
        .and_then(|v| v.as_object())
        .or_else(|| json.as_object());
    let Some(obj) = map_obj else {
        return HashMap::new();
    };

    let valid: HashSet<&str> = valid_ids.iter().map(String::as_str).collect();
    let mut used_names: HashSet<String> = already_resolved
        .values()
        .filter(|n| !is_generic_speaker_label(n))
        .map(|n| normalize_speaker_name(n))
        .collect();

    let mut out = HashMap::new();
    for (k, v) in obj {
        if !valid.contains(k.as_str()) || already_resolved.contains_key(k) {
            continue;
        }
        let Some(raw_name) = v.as_str() else { continue };
        let cleaned = raw_name.split_whitespace().collect::<Vec<_>>().join(" ");
        if cleaned.is_empty() || cleaned.len() > 80 {
            continue;
        }
        let norm = normalize_speaker_name(&cleaned);
        if matches!(norm.as_str(), "null" | "none" | "n/a" | "unknown" | "unidentified" | "?") {
            continue;
        }
        if !is_generic_speaker_label(&cleaned) && !used_names.insert(norm) {
            continue;
        }
        out.insert(k.clone(), cleaned);
    }
    out
}

async fn load_media_context(db_pool: &DatabasePool, episode_id: i32) -> MediaContext {
    let mut ctx = MediaContext::default();
    let row = dialect_match!(db_pool, {
        pg(pool) => q::query(r#"
            SELECT e.podcastid, COALESCE(e.feedid, p.feedid) AS feedid,
                   e.episodetitle, e.episodedescription,
                   p.podcastname, p.author, p.description
            FROM "Episodes" e
            LEFT JOIN "Podcasts" p ON p.podcastid = e.podcastid
            WHERE e.episodeid = $1
            LIMIT 1
        "#)
        .bind(episode_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .map(|r| (
            r.try_get::<Option<i32>, _>("podcastid").ok().flatten(),
            r.try_get::<Option<i32>, _>("feedid").ok().flatten(),
            r.try_get::<Option<String>, _>("episodetitle").ok().flatten().unwrap_or_default(),
            r.try_get::<Option<String>, _>("episodedescription").ok().flatten().unwrap_or_default(),
            r.try_get::<Option<String>, _>("podcastname").ok().flatten().unwrap_or_default(),
            r.try_get::<Option<String>, _>("author").ok().flatten().unwrap_or_default(),
            r.try_get::<Option<String>, _>("description").ok().flatten().unwrap_or_default(),
        )),
        mysql(pool) => sqlx::query(r#"
            SELECT e.PodcastID, COALESCE(e.FeedID, p.FeedID) AS FeedID,
                   e.EpisodeTitle, e.EpisodeDescription,
                   p.PodcastName, p.Author, p.Description
            FROM Episodes e
            LEFT JOIN Podcasts p ON p.PodcastID = e.PodcastID
            WHERE e.EpisodeID = ?
            LIMIT 1
        "#)
        .bind(episode_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .map(|r| (
            r.try_get::<Option<i32>, _>("PodcastID").ok().flatten(),
            r.try_get::<Option<i32>, _>("FeedID").ok().flatten(),
            r.try_get::<Option<String>, _>("EpisodeTitle").ok().flatten().unwrap_or_default(),
            r.try_get::<Option<String>, _>("EpisodeDescription").ok().flatten().unwrap_or_default(),
            r.try_get::<Option<String>, _>("PodcastName").ok().flatten().unwrap_or_default(),
            r.try_get::<Option<String>, _>("Author").ok().flatten().unwrap_or_default(),
            r.try_get::<Option<String>, _>("Description").ok().flatten().unwrap_or_default(),
        )),
    });
    let (podcast_id, feed_id) = if let Some((pid, fid, et, ed, pn, pa, pd)) = row {
        ctx.episode_title = et;
        ctx.episode_description = strip_html_and_truncate(&ed, 1200);
        ctx.podcast_name = pn;
        ctx.podcast_author = pa;
        ctx.podcast_description = strip_html_and_truncate(&pd, 600);
        (pid, fid)
    } else {
        (None, None)
    };

    ctx.scope_key = feed_id
        .map(|f| format!("feed:{}", f))
        .or_else(|| podcast_id.map(|p| format!("podcast:{}", p)));

    // Load Podcasting 2.0 hosts & episode guests if available.
    if let Some(pid) = podcast_id {
        let hosts: Vec<String> = dialect_match!(db_pool, {
            pg(pool) => q::query(r#"
                SELECT DISTINCT pe.name, pp.role
                FROM "PodcastPeople" pp
                JOIN "Persons" pe ON pe.personid = pp.personid
                WHERE pp.podcastid = $1
            "#)
            .bind(pid)
            .fetch_all(pool)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter_map(|r| {
                let name: String = r.try_get("name").ok()?;
                let role: String = r.try_get("role").unwrap_or_default();
                Some(if role.is_empty() { name } else { format!("{} ({})", name, role) })
            })
            .collect(),
            mysql(pool) => sqlx::query(r#"
                SELECT DISTINCT pe.Name, pp.Role
                FROM PodcastPeople pp
                JOIN Persons pe ON pe.PersonID = pp.PersonID
                WHERE pp.PodcastID = ?
            "#)
            .bind(pid)
            .fetch_all(pool)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter_map(|r| {
                let name: String = r.try_get("Name").ok()?;
                let role: String = r.try_get("Role").unwrap_or_default();
                Some(if role.is_empty() { name } else { format!("{} ({})", name, role) })
            })
            .collect(),
        });
        ctx.hosts = hosts;
    }

    let guests: Vec<String> = dialect_match!(db_pool, {
        pg(pool) => q::query(r#"
            SELECT DISTINCT pe.name, ep.role
            FROM "EpisodePeople" ep
            JOIN "Persons" pe ON pe.personid = ep.personid
            WHERE ep.episodeid = $1
        "#)
        .bind(episode_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| {
            let name: String = r.try_get("name").ok()?;
            let role: String = r.try_get("role").unwrap_or_default();
            Some(if role.is_empty() { name } else { format!("{} ({})", name, role) })
        })
        .collect(),
        mysql(pool) => sqlx::query(r#"
            SELECT DISTINCT pe.Name, ep.Role
            FROM EpisodePeople ep
            JOIN Persons pe ON pe.PersonID = ep.PersonID
            WHERE ep.EpisodeID = ?
        "#)
        .bind(episode_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| {
            let name: String = r.try_get("Name").ok()?;
            let role: String = r.try_get("Role").unwrap_or_default();
            Some(if role.is_empty() { name } else { format!("{} ({})", name, role) })
        })
        .collect(),
    });
    ctx.guests = guests;

    ctx
}

async fn load_voiceprints(db_pool: &DatabasePool, scope_key: &str) -> Result<Vec<Voiceprint>, String> {
    let rows = dialect_match!(db_pool, {
        pg(pool) => q::query(r#"
            SELECT voiceprintid, speakername, namenormalized, embedding, samplecount, speakingseconds
            FROM "PodcastVoiceprints"
            WHERE scopekey = $1
        "#)
        .bind(scope_key)
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter_map(|r| {
            let emb_json: String = r.try_get("embedding").ok()?;
            let embedding: Vec<f32> = serde_json::from_str(&emb_json).ok()?;
            Some(Voiceprint {
                id: r.try_get::<i64, _>("voiceprintid")
                    .or_else(|_| r.try_get::<i32, _>("voiceprintid").map(i64::from))
                    .ok()?,
                name: r.try_get("speakername").ok()?,
                name_normalized: r.try_get("namenormalized").ok()?,
                embedding,
                sample_count: r.try_get::<i32, _>("samplecount").unwrap_or(1),
                speaking_seconds: r.try_get::<f64, _>("speakingseconds").unwrap_or(0.0),
            })
        })
        .collect(),
        mysql(pool) => sqlx::query(r#"
            SELECT VoiceprintID, SpeakerName, NameNormalized, Embedding, SampleCount, SpeakingSeconds
            FROM PodcastVoiceprints
            WHERE ScopeKey = ?
        "#)
        .bind(scope_key)
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter_map(|r| {
            let emb_json: String = r.try_get("Embedding").ok()?;
            let embedding: Vec<f32> = serde_json::from_str(&emb_json).ok()?;
            Some(Voiceprint {
                id: r.try_get::<i64, _>("VoiceprintID")
                    .or_else(|_| r.try_get::<i32, _>("VoiceprintID").map(i64::from))
                    .ok()?,
                name: r.try_get("SpeakerName").ok()?,
                name_normalized: r.try_get("NameNormalized").ok()?,
                embedding,
                sample_count: r.try_get::<i32, _>("SampleCount").unwrap_or(1),
                speaking_seconds: r.try_get::<f64, _>("SpeakingSeconds").unwrap_or(0.0),
            })
        })
        .collect(),
    });
    Ok(rows)
}

async fn upsert_voiceprint(
    db_pool: &DatabasePool,
    scope_key: &str,
    speaker_name: &str,
    embedding: &[f32],
    speaking_seconds: f64,
) -> Result<(), String> {
    static VOICEPRINT_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = VOICEPRINT_LOCK.lock().await;

    let norm_name = normalize_speaker_name(speaker_name);
    let existing = load_voiceprints(db_pool, scope_key)
        .await?
        .into_iter()
        .find(|v| v.name_normalized == norm_name);

    if let Some(vp) = existing {
        let Some(sim) = cosine_similarity(&vp.embedding, embedding) else {
            return Ok(());
        };
        if sim < VOICEPRINT_BLEND_MIN_SIM {
            debug!(
                "Skipping voiceprint update for '{}' in {} (sim {:.2} < {:.2})",
                speaker_name, scope_key, sim, VOICEPRINT_BLEND_MIN_SIM
            );
            return Ok(());
        }
        let Some(blended) = blend_embeddings(&vp.embedding, vp.speaking_seconds, embedding, speaking_seconds) else {
            return Ok(());
        };
        let emb_json = serde_json::to_string(&blended).map_err(|e| e.to_string())?;
        let new_count = vp.sample_count + 1;
        let new_secs = vp.speaking_seconds + speaking_seconds.min(MAX_EPISODE_WEIGHT_SECONDS);

        dialect_match!(db_pool, {
            pg(pool) => {
                q::query(r#"
                    UPDATE "PodcastVoiceprints"
                    SET embedding = $1, samplecount = $2, speakingseconds = $3, updatedat = CURRENT_TIMESTAMP
                    WHERE voiceprintid = $4
                "#)
                .bind(&emb_json)
                .bind(new_count)
                .bind(new_secs)
                .bind(vp.id)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            },
            mysql(pool) => {
                sqlx::query(r#"
                    UPDATE PodcastVoiceprints
                    SET Embedding = ?, SampleCount = ?, SpeakingSeconds = ?, UpdatedAt = CURRENT_TIMESTAMP
                    WHERE VoiceprintID = ?
                "#)
                .bind(&emb_json)
                .bind(new_count)
                .bind(new_secs)
                .bind(vp.id)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            },
        });
    } else {
        let emb_json = serde_json::to_string(embedding).map_err(|e| e.to_string())?;
        let capped_secs = speaking_seconds.min(MAX_EPISODE_WEIGHT_SECONDS);
        dialect_match!(db_pool, {
            pg(pool) => {
                q::query(r#"
                    INSERT INTO "PodcastVoiceprints"
                        (scopekey, speakername, namenormalized, embedding, samplecount, speakingseconds)
                    VALUES ($1, $2, $3, $4, 1, $5)
                "#)
                .bind(scope_key)
                .bind(speaker_name)
                .bind(&norm_name)
                .bind(&emb_json)
                .bind(capped_secs)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            },
            mysql(pool) => {
                sqlx::query(r#"
                    INSERT INTO PodcastVoiceprints
                        (ScopeKey, SpeakerName, NameNormalized, Embedding, SampleCount, SpeakingSeconds)
                    VALUES (?, ?, ?, ?, 1, ?)
                "#)
                .bind(scope_key)
                .bind(speaker_name)
                .bind(&norm_name)
                .bind(&emb_json)
                .bind(capped_secs)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            },
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(start: f64, end: f64, text: &str) -> AiSegment {
        AiSegment { start, end, text: text.to_string(), speaker: None }
    }

    fn turn(start: f64, end: f64, speaker: &str) -> DiarizeTurn {
        DiarizeTurn { start, end, speaker: speaker.to_string() }
    }

    #[test]
    fn assign_turns_picks_max_overlap_and_nearest_fallback() {
        let segments = vec![
            seg(0.0, 5.0, "intro"),
            seg(5.0, 9.0, "cross boundary"),
            seg(10.0, 11.0, "tiny gap after turn"),
            seg(30.0, 32.0, "far away"),
        ];
        let turns = vec![
            turn(0.2, 5.5, "SPEAKER_00"),
            turn(6.0, 9.5, "SPEAKER_01"),
        ];
        let assigned = assign_turns(&segments, &turns);
        assert_eq!(assigned[0].as_deref(), Some("SPEAKER_00"));
        assert_eq!(assigned[1].as_deref(), Some("SPEAKER_01"));
        assert_eq!(assigned[2].as_deref(), Some("SPEAKER_01"));
        assert_eq!(assigned[3], None);
    }

    #[test]
    fn match_voiceprints_accepts_high_confidence_and_avoids_collisions() {
        let vp_a = Voiceprint {
            id: 1,
            name: "Alice".into(),
            name_normalized: "alice".into(),
            embedding: normalize_vec(&[1.0, 0.0, 0.0]).unwrap(),
            sample_count: 3,
            speaking_seconds: 300.0,
        };
        let vp_b = Voiceprint {
            id: 2,
            name: "Bob".into(),
            name_normalized: "bob".into(),
            embedding: normalize_vec(&[0.0, 1.0, 0.0]).unwrap(),
            sample_count: 2,
            speaking_seconds: 200.0,
        };

        let mut speakers = HashMap::new();
        speakers.insert(
            "SPEAKER_00".into(),
            DiarizeSpeaker {
                id: "SPEAKER_00".into(),
                speaking_seconds: 100.0,
                embedding: normalize_vec(&[0.98, 0.1, 0.0]),
            },
        );
        // Second speaker also somewhat close to Alice, but weaker: must not steal Alice.
        speakers.insert(
            "SPEAKER_01".into(),
            DiarizeSpeaker {
                id: "SPEAKER_01".into(),
                speaking_seconds: 50.0,
                embedding: normalize_vec(&[0.80, 0.45, 0.3]),
            },
        );
        // Borderline hint for Bob (~0.60).
        speakers.insert(
            "SPEAKER_02".into(),
            DiarizeSpeaker {
                id: "SPEAKER_02".into(),
                speaking_seconds: 40.0,
                embedding: normalize_vec(&[0.0, 0.60, 0.80]),
            },
        );

        let m = match_voiceprints(&speakers, &[vp_a, vp_b]);
        assert_eq!(m.accepted.get("SPEAKER_00").map(|(n, _)| n.as_str()), Some("Alice"));
        assert!(!m.accepted.contains_key("SPEAKER_01"));
        assert_eq!(m.hints.get("SPEAKER_02").map(|(n, _)| n.as_str()), Some("Bob"));
    }

    #[test]
    fn generic_labels_excluded_from_voiceprints() {
        assert!(is_generic_speaker_label("Host"));
        assert!(is_generic_speaker_label("Speaker 1"));
        assert!(is_generic_speaker_label("SPEAKER_00"));
        assert!(is_generic_speaker_label("Sponsor"));
        assert!(!is_generic_speaker_label("Ben Thompson"));
        assert!(!is_generic_speaker_label("Dr. Jane Doe"));
    }

    #[test]
    fn parse_llm_speaker_map_handles_think_and_dedupes() {
        let reply = "<think>reasoning</think>\n```json\n{\"speakers\": {\"SPEAKER_00\": \"Alice\", \"SPEAKER_01\": \"Bob\", \"SPEAKER_02\": \"Alice\", \"SPEAKER_03\": \"unknown\"}}\n```";
        let ids = vec!["SPEAKER_00".into(), "SPEAKER_01".into(), "SPEAKER_02".into(), "SPEAKER_03".into()];
        let parsed = parse_llm_speaker_map(reply, &ids, &HashMap::new());
        assert_eq!(parsed.get("SPEAKER_00").map(String::as_str), Some("Alice"));
        assert_eq!(parsed.get("SPEAKER_01").map(String::as_str), Some("Bob"));
        assert!(!parsed.contains_key("SPEAKER_02"));
        assert!(!parsed.contains_key("SPEAKER_03"));
    }
}