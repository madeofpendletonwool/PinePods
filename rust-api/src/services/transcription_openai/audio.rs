//! Audio preparation for the OpenAI-compatible backend: decode an episode to 16 kHz mono PCM with
//! ffmpeg, cut it into chunks at quiet points so words aren't split, and wrap each chunk in a WAV.

use tokio::io::AsyncReadExt;

pub const SAMPLE_RATE: usize = 16_000;
/// Cut points are chosen among 100 ms frames.
const FRAME: usize = SAMPLE_RATE / 10;
/// How far before a nominal cut the quietest frame is looked for (also capped at a quarter chunk).
const SEARCH_WINDOW: usize = 30 * SAMPLE_RATE;
/// Bytes of ffmpeg's stderr kept for an error message.
const STDERR_LIMIT: usize = 4096;

/// Decode `path` to 16 kHz mono signed 16-bit PCM. Reads the file itself (not a pipe), since
/// containers like m4a need seeking; ffmpeg's output is streamed straight into the sample buffer.
pub async fn decode_pcm(path: &str) -> Result<Vec<i16>, String> {
    let mut child = tokio::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-nostats", "-nostdin", "-loglevel", "error"])
        .args(crate::services::ffmpeg::EPISODE_FILE)
        .arg("-i")
        .arg(crate::services::ffmpeg::input(std::path::Path::new(path)))
        .args(["-vn", "-ac", "1", "-ar", "16000", "-f", "s16le", "-acodec", "pcm_s16le", "pipe:1"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("failed to spawn ffmpeg: {}", e))?;
    let mut stdout = child.stdout.take().ok_or("ffmpeg has no stdout")?;
    let mut stderr = child.stderr.take().ok_or("ffmpeg has no stderr")?;
    // Drained concurrently so a chatty ffmpeg can't block on a full stderr pipe.
    let errors = tokio::spawn(async move {
        let mut text = Vec::new();
        let mut buf = [0u8; 1024];
        while let Ok(n) = stderr.read(&mut buf).await {
            if n == 0 {
                break;
            }
            if text.len() < STDERR_LIMIT {
                text.extend_from_slice(&buf[..n]);
            }
        }
        String::from_utf8_lossy(&text).into_owned()
    });

    let mut pcm: Vec<i16> = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut odd: Option<u8> = None;
    loop {
        let n = stdout.read(&mut buf).await.map_err(|e| format!("reading ffmpeg output: {}", e))?;
        if n == 0 {
            break;
        }
        let mut bytes = &buf[..n];
        if let Some(lo) = odd.take() {
            pcm.push(i16::from_le_bytes([lo, bytes[0]]));
            bytes = &bytes[1..];
        }
        let pairs = bytes.chunks_exact(2);
        odd = pairs.remainder().first().copied();
        pcm.extend(pairs.map(|p| i16::from_le_bytes([p[0], p[1]])));
    }
    let status = child.wait().await.map_err(|e| format!("waiting for ffmpeg: {}", e))?;
    let stderr = errors.await.unwrap_or_default();
    if !status.success() {
        let last = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
        return Err(format!("ffmpeg could not decode the audio ({}): {}", status, last));
    }
    if pcm.is_empty() {
        return Err("ffmpeg decoded no audio".to_string());
    }
    Ok(pcm)
}

/// Split `len` samples into `[start, end)` ranges of about `chunk` samples. Each cut but the last
/// moves back to the middle of the quietest 100 ms frame within the last `min(30 s, chunk / 4)`
/// before its nominal position, so it falls in a pause rather than mid-word.
pub fn chunk_bounds(pcm: &[i16], chunk: usize) -> Vec<(usize, usize)> {
    let chunk = chunk.max(FRAME);
    let mut bounds = Vec::new();
    let mut start = 0;
    while pcm.len() - start > chunk {
        let nominal = start + chunk;
        let window = SEARCH_WINDOW.min(chunk / 4);
        let cut = quietest_point(pcm, nominal - window, nominal);
        bounds.push((start, cut));
        start = cut;
    }
    bounds.push((start, pcm.len()));
    bounds
}

/// The middle of the lowest-energy whole frame in `[from, to)`; the later one on a tie, keeping
/// chunks close to their nominal length. `to` when the range holds no whole frame.
fn quietest_point(pcm: &[i16], from: usize, to: usize) -> usize {
    let energy = |f: usize| pcm[f..f + FRAME].iter().map(|&s| (s as i64 * s as i64) as u64).sum::<u64>();
    let mut best: Option<(u64, usize)> = None;
    let mut f = from;
    while f + FRAME <= to {
        let e = energy(f);
        if best.is_none_or(|(b, _)| e <= b) {
            best = Some((e, f));
        }
        f += FRAME;
    }
    best.map_or(to, |(_, f)| f + FRAME / 2)
}

/// A RIFF WAV (PCM, 16 kHz, mono, 16-bit) holding `samples`.
pub fn wav(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&(SAMPLE_RATE as u32).to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE as u32 * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Loud everywhere except silence over `[gap_start, gap_end)` (seconds).
    fn loud_with_gap(seconds: usize, gap_start: f64, gap_end: f64) -> Vec<i16> {
        (0..seconds * SAMPLE_RATE)
            .map(|i| {
                let t = i as f64 / SAMPLE_RATE as f64;
                if t >= gap_start && t < gap_end { 0 } else if i % 2 == 0 { 8000 } else { -8000 }
            })
            .collect()
    }

    #[test]
    fn audio_shorter_than_a_chunk_is_one_chunk() {
        let pcm = loud_with_gap(5, 0.0, 0.0);
        assert_eq!(chunk_bounds(&pcm, 10 * SAMPLE_RATE), vec![(0, pcm.len())]);
    }

    #[test]
    fn a_cut_moves_back_to_the_pause_before_it() {
        // 100 s chunks search the last 25 s; the pause at 80.3-80.7 s is inside that window.
        let pcm = loud_with_gap(150, 80.3, 80.7);
        let bounds = chunk_bounds(&pcm, 100 * SAMPLE_RATE);
        assert_eq!(bounds.len(), 2, "{bounds:?}");
        let cut = bounds[0].1 as f64 / SAMPLE_RATE as f64;
        assert!((80.3..80.7).contains(&cut), "cut at {cut}s");
        assert_eq!(bounds[1], (bounds[0].1, pcm.len()));
    }

    #[test]
    fn a_pause_outside_the_search_window_is_ignored() {
        // The window for 100 s chunks starts at 75 s.
        let pcm = loud_with_gap(150, 60.0, 61.0);
        let cut = chunk_bounds(&pcm, 100 * SAMPLE_RATE)[0].1 as f64 / SAMPLE_RATE as f64;
        assert!((75.0..=100.0).contains(&cut), "cut at {cut}s");
    }

    #[test]
    fn the_search_window_is_capped_at_thirty_seconds() {
        // 600 s chunks would search 150 s back; the cap keeps it to 570-600 s.
        let pcm = loud_with_gap(700, 500.0, 501.0);
        let cut = chunk_bounds(&pcm, 600 * SAMPLE_RATE)[0].1 as f64 / SAMPLE_RATE as f64;
        assert!((570.0..=600.0).contains(&cut), "cut at {cut}s");
    }

    #[test]
    fn chunks_cover_the_audio_contiguously() {
        let pcm = loud_with_gap(25, 0.0, 0.0);
        let bounds = chunk_bounds(&pcm, 10 * SAMPLE_RATE);
        assert_eq!(bounds.len(), 3, "{bounds:?}");
        assert_eq!(bounds[0].0, 0);
        assert_eq!(bounds.last().unwrap().1, pcm.len());
        for pair in bounds.windows(2) {
            assert_eq!(pair[0].1, pair[1].0);
            let len = pair[0].1 - pair[0].0;
            assert!((7 * SAMPLE_RATE + SAMPLE_RATE / 2..=10 * SAMPLE_RATE).contains(&len), "{bounds:?}");
        }
    }

    #[test]
    fn wav_header_describes_16khz_mono_pcm() {
        let out = wav(&[1, -2, 3]);
        assert_eq!(out.len(), 44 + 6);
        assert_eq!(&out[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(out[4..8].try_into().unwrap()), 36 + 6);
        assert_eq!(&out[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes(out[20..22].try_into().unwrap()), 1, "PCM");
        assert_eq!(u16::from_le_bytes(out[22..24].try_into().unwrap()), 1, "mono");
        assert_eq!(u32::from_le_bytes(out[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u32::from_le_bytes(out[28..32].try_into().unwrap()), 32_000);
        assert_eq!(u16::from_le_bytes(out[34..36].try_into().unwrap()), 16);
        assert_eq!(&out[36..40], b"data");
        assert_eq!(u32::from_le_bytes(out[40..44].try_into().unwrap()), 6);
        assert_eq!(&out[44..], &[1, 0, 0xfe, 0xff, 3, 0]);
    }
}
