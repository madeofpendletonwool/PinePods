//! Colours from cover art, for tinting the Now Playing view, the episode and podcast
//! headers and Home's cards. The core picks the colour off the UI thread and keeps it
//! on disk; this keeps what's been asked for in memory and turns it into colours that
//! stay readable in whatever theme is on.

use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::{App, Global, Hsla, rgb};
use pinepods_core::theme::{Tokens, luminance};

use crate::runtime;
use crate::session::Session;
use crate::theme::ActiveTheme;

enum Slot {
    Pending,
    Ready(Option<u32>),
}

#[derive(Default)]
struct ArtColors {
    slots: HashMap<String, Slot>,
    redraw_scheduled: bool,
}

impl Global for ArtColors {}

/// The cover's own colour as `0xRRGGBB`, once known. The first call starts working it
/// out and the windows redraw when it's ready.
pub fn raw(url: &str, cx: &mut App) -> Option<u32> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    if let Some(slot) = cx.try_global::<ArtColors>().and_then(|c| c.slots.get(url)) {
        return match slot {
            Slot::Ready(rgb) => *rgb,
            Slot::Pending => None,
        };
    }
    let artwork = cx.try_global::<Session>()?.services.artwork.clone();
    let key = url.to_string();
    cx.default_global::<ArtColors>()
        .slots
        .insert(key.clone(), Slot::Pending);
    let request = runtime::spawn({
        let url = key.clone();
        async move { artwork.accent(&url).await }
    });
    cx.spawn(async move |cx| {
        let rgb = request.await.ok().flatten();
        cx.update(|cx| {
            let colors = cx.default_global::<ArtColors>();
            colors.slots.insert(
                key,
                Slot::Ready(rgb.map(|[r, g, b]| u32::from_be_bytes([0, r, g, b]))),
            );
            // Covers tend to arrive together; one redraw for a batch.
            if !colors.redraw_scheduled {
                colors.redraw_scheduled = true;
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                    cx.update(|cx| {
                        cx.default_global::<ArtColors>().redraw_scheduled = false;
                        cx.refresh_windows();
                    });
                })
                .detach();
            }
        });
    })
    .detach();
    None
}

/// The cover's colour made readable as text or an accent on the theme's background:
/// for links, progress and buttons inside a tinted area.
pub fn accent(url: &str, cx: &mut App) -> Option<Hsla> {
    let art = raw(url, cx)?;
    let tokens = &cx.global::<ActiveTheme>().tokens;
    Some(rgb(readable_accent(art, tokens)).into())
}

/// A wash of the cover's colour for behind a header, as faint as it needs to be for
/// the theme's text on top to stay readable.
pub fn wash(url: &str, cx: &mut App) -> Option<Hsla> {
    let art = raw(url, cx)?;
    let tokens = &cx.global::<ActiveTheme>().tokens;
    let alpha = wash_alpha(art, tokens, 0.45);
    Some(Hsla::from(rgb(art)).opacity(alpha))
}

/// White or near-black, whichever reads better on `fill`.
pub fn text_on(fill: Hsla) -> Hsla {
    let c = fill.to_rgb();
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    let hex = (channel(c.r) << 16) | (channel(c.g) << 8) | channel(c.b);
    let dark = 0x111111;
    if contrast(0xFFFFFF, hex) >= contrast(dark, hex) {
        gpui_kit::white()
    } else {
        rgb(dark).into()
    }
}

/// `a` moved `amount` (0–1) of the way to `b`.
pub fn mix(a: u32, b: u32, amount: f32) -> u32 {
    let channel = |shift: u32| {
        let (x, y) = (((a >> shift) & 0xFF) as f32, ((b >> shift) & 0xFF) as f32);
        (x + (y - x) * amount).round().clamp(0.0, 255.0) as u32
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

/// WCAG contrast ratio between two colours.
pub fn contrast(a: u32, b: u32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Mostly the art colour, pulled toward the theme's text until it reads on the
/// background, as the web app does with `color-mix(art 72%, text)`. At worst it's the
/// text colour itself.
fn readable_accent(art: u32, t: &Tokens) -> u32 {
    let mut amount = 0.28;
    let mut color = mix(art, t.text, amount);
    while contrast(color, t.background) < 3.0 && amount < 1.0 {
        amount = (amount + 0.08).min(1.0);
        color = mix(art, t.text, amount);
    }
    color
}

/// How strongly the art colour can wash the background (up to `max`) with the text
/// still at 4.5:1 and the secondary text no worse than 3:1 (or than it already was).
fn wash_alpha(art: u32, t: &Tokens, max: f32) -> f32 {
    let muted_floor = contrast(t.text_secondary, t.background).min(3.0);
    let mut alpha = max;
    while alpha > 0.0 {
        let under = mix(t.background, art, alpha);
        if contrast(t.text, under) >= 4.5 && contrast(t.text_secondary, under) >= muted_floor {
            return alpha;
        }
        alpha -= 0.02;
    }
    0.0
}

#[cfg(test)]
mod tests {
    use super::{contrast, mix, readable_accent, wash_alpha};
    use pinepods_core::theme::BUILTIN;

    const ARTS: &[u32] = &[
        0xE02020, 0x20A040, 0x2050E0, 0xF0D020, 0x8020C0, 0xF08020, 0x10C0C0, 0xF040A0,
    ];

    #[test]
    fn accents_read_on_every_theme() {
        for t in BUILTIN {
            for &art in ARTS {
                let accent = readable_accent(art, t);
                // A theme whose own text is under 3:1 can't do better than its text.
                let floor = contrast(t.text, t.background).min(3.0);
                assert!(
                    contrast(accent, t.background) >= floor,
                    "{}: {art:06x} -> {accent:06x}",
                    t.name
                );
            }
        }
    }

    #[test]
    fn text_stays_readable_on_washes() {
        for t in BUILTIN {
            for &art in ARTS {
                let alpha = wash_alpha(art, t, 0.45);
                let under = mix(t.background, art, alpha);
                let floor = contrast(t.text, t.background).min(4.5);
                assert!(contrast(t.text, under) >= floor, "{} on {art:06x}", t.name);
            }
        }
    }

    #[test]
    fn mixing() {
        assert_eq!(mix(0x000000, 0xFFFFFF, 0.0), 0x000000);
        assert_eq!(mix(0x000000, 0xFFFFFF, 1.0), 0xFFFFFF);
        assert_eq!(mix(0x000000, 0xFF0000, 0.5), 0x800000);
    }
}
