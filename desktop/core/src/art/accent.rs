//! A cover's accent colour: its most prominent saturated hue, picked the way the web
//! app does so a podcast tints the same everywhere. Worked out off the async runtime
//! and remembered in memory and in `accents.json` beside the cached covers.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use image::imageops::FilterType;

use super::Artwork;

/// Accents remembered on disk; older ones are dropped past this.
const DISK_ENTRIES: usize = 1000;
/// Covers are shrunk to this many pixels square before picking.
const SAMPLE_SIDE: u32 = 40;
const FILE: &str = "accents.json";

/// An sRGB colour.
pub type Rgb = [u8; 3];

/// Accents by cover URL; `None` for a cover without a usable colour.
#[derive(Default)]
pub(super) struct Accents {
    loaded: bool,
    known: HashMap<String, Option<Rgb>>,
    /// Insertion order, oldest first, for trimming.
    order: Vec<String>,
}

impl Accents {
    fn load(&mut self, dir: Option<&Path>) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let Some(bytes) = dir.and_then(|d| fs::read(d.join(FILE)).ok()) else {
            return;
        };
        let saved: Vec<(String, Option<Rgb>)> = serde_json::from_slice(&bytes).unwrap_or_default();
        for (url, rgb) in saved {
            self.remember(url, rgb);
        }
    }

    fn remember(&mut self, url: String, rgb: Option<Rgb>) {
        if self.known.insert(url.clone(), rgb).is_none() {
            self.order.push(url);
        }
        while self.order.len() > DISK_ENTRIES {
            let old = self.order.remove(0);
            self.known.remove(&old);
        }
    }

    fn snapshot(&self) -> Vec<(String, Option<Rgb>)> {
        self.order
            .iter()
            .map(|u| (u.clone(), self.known.get(u).copied().flatten()))
            .collect()
    }
}

impl Artwork {
    /// The accent of the cover at `url`, waiting for the cover if needed. `None` when
    /// the cover has no real colour (greys, black and white) or couldn't be fetched.
    pub async fn accent(&self, url: &str) -> Option<Rgb> {
        let url = url.trim().to_string();
        if url.is_empty() {
            return None;
        }
        let dir = self.inner.dir.clone();
        {
            let mut accents = self
                .inner
                .accents
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !accents.loaded {
                // Reading a small JSON file; fine to do inline the first time.
                accents.load(dir.as_deref());
            }
            if let Some(known) = accents.known.get(&url) {
                return *known;
            }
        }
        // A cover that fails to load isn't remembered, so it's tried again later.
        let cover = self.inner.load(&url).await.ok()?;
        let rgb = tokio::task::spawn_blocking(move || {
            let small = cover
                .image
                .resize_exact(SAMPLE_SIDE, SAMPLE_SIDE, FilterType::Triangle)
                .to_rgba8();
            pick(small.as_raw())
        })
        .await
        .ok()?;
        let snapshot = {
            let mut accents = self
                .inner
                .accents
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            accents.remember(url, rgb);
            accents.snapshot()
        };
        if let Some(dir) = dir {
            tokio::task::spawn_blocking(move || save(&dir, &snapshot));
        }
        rgb
    }
}

/// One writer at a time, so two finished covers don't interleave their files.
static SAVING: Mutex<()> = Mutex::new(());

fn save(dir: &Path, accents: &[(String, Option<Rgb>)]) {
    let _guard = SAVING.lock();
    let Ok(json) = serde_json::to_vec(accents) else {
        return;
    };
    let path: PathBuf = dir.join(FILE);
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, json)
        .and_then(|()| fs::rename(&tmp, &path))
        .is_err()
    {
        tracing::debug!("couldn't save cover accents to {}", path.display());
    }
}

/// The most prominent saturated hue in RGBA `pixels`, as a mid-tone colour; `None`
/// when there's hardly any colour at all.
pub fn pick(pixels: &[u8]) -> Option<Rgb> {
    #[derive(Default, Clone, Copy)]
    struct Bin {
        weight: f32,
        r: f32,
        g: f32,
        b: f32,
    }
    let mut bins = [Bin::default(); 24];
    let count = pixels.len() / 4;
    for p in pixels.as_chunks::<4>().0 {
        if p[3] < 200 {
            continue;
        }
        let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
        let (h, s, l) = rgb_to_hsl(r, g, b);
        if s < 0.22 || !(0.12..=0.92).contains(&l) {
            continue;
        }
        let w = s * (1.0 - (l - 0.5).abs() * 1.4);
        let bin = &mut bins[(h / 15.0) as usize % 24];
        bin.weight += w;
        bin.r += r * w;
        bin.g += g * w;
        bin.b += b * w;
    }
    let best = bins
        .iter()
        .copied()
        .max_by(|a, b| a.weight.total_cmp(&b.weight))?;
    // A few stray coloured pixels on otherwise grey artwork don't count.
    if best.weight <= 0.0 || best.weight < count as f32 * 0.02 {
        return None;
    }
    let (h, s, _) = rgb_to_hsl(
        best.r / best.weight,
        best.g / best.weight,
        best.b / best.weight,
    );
    Some(hsl_to_rgb(h, s.clamp(0.5, 0.85), 0.5))
}

/// Hue in degrees, saturation and lightness 0–1, from 0–255 channels.
fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let (r, g, b) = (r / 255.0, g / 255.0, b / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> Rgb {
    let a = s * l.min(1.0 - l);
    let f = |n: f32| {
        let k = (n + h / 30.0) % 12.0;
        let v = l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (v * 255.0).round().clamp(0.0, 255.0) as u8
    };
    [f(0.0), f(8.0), f(4.0)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(rgb: Rgb, n: usize) -> Vec<u8> {
        std::iter::repeat_n([rgb[0], rgb[1], rgb[2], 255], n)
            .flatten()
            .collect()
    }

    #[test]
    fn greys_have_no_accent() {
        assert_eq!(pick(&solid([128, 128, 128], 1600)), None);
        assert_eq!(pick(&solid([0, 0, 0], 1600)), None);
        assert_eq!(pick(&[]), None);
    }

    #[test]
    fn a_red_cover_is_red() {
        let [r, g, b] = pick(&solid([200, 30, 30], 1600)).unwrap();
        assert!(r > 150 && g < 80 && b < 80, "{r} {g} {b}");
    }

    #[test]
    fn the_biggest_hue_wins_over_stray_pixels() {
        let mut pixels = solid([30, 60, 200], 1500);
        pixels.extend(solid([220, 200, 20], 100));
        let [r, _, b] = pick(&pixels).unwrap();
        assert!(b > r);
    }

    #[test]
    fn hsl_round_trips() {
        let (h, s, l) = rgb_to_hsl(255.0, 0.0, 0.0);
        assert_eq!(hsl_to_rgb(h, s, l), [255, 0, 0]);
        let (h, s, l) = rgb_to_hsl(0.0, 128.0, 255.0);
        let back = hsl_to_rgb(h, s, l);
        assert!(back[1].abs_diff(128) <= 1 && back[2] == 255);
    }

    #[test]
    fn remembered_accents_are_trimmed_oldest_first() {
        let mut accents = Accents::default();
        for i in 0..DISK_ENTRIES + 5 {
            accents.remember(i.to_string(), None);
        }
        assert_eq!(accents.order.len(), DISK_ENTRIES);
        assert!(!accents.known.contains_key("0"));
        assert!(accents.known.contains_key(&(DISK_ENTRIES + 4).to_string()));
    }
}
