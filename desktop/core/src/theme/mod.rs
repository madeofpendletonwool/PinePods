//! The web app's colour themes as plain tokens, for any client to paint with.
//!
//! The server stores a user's theme by name, so the names match the web app's.

mod builtin;

use crate::api::CustomTheme;
pub use builtin::BUILTIN;

pub const DEFAULT_THEME: &str = "Nordic";

/// One theme's colours, as `0xRRGGBB`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tokens {
    pub name: &'static str,
    pub background: u32,
    pub container: u32,
    pub button: u32,
    pub button_text: u32,
    pub text: u32,
    pub text_secondary: u32,
    pub border: u32,
    pub prog_bar: u32,
    pub error: u32,
    pub standout: u32,
    pub hover: u32,
    pub link: u32,
}

impl Tokens {
    /// Every built-in theme name, in the web app's order.
    pub fn names() -> impl Iterator<Item = &'static str> {
        BUILTIN.iter().map(|t| t.name)
    }

    /// The built-in theme called `name` (any case).
    pub fn builtin(name: &str) -> Option<&'static Tokens> {
        BUILTIN.iter().find(|t| t.name.eq_ignore_ascii_case(name))
    }

    /// The built-in theme called `name`, or the default.
    pub fn named(name: &str) -> &'static Tokens {
        Self::builtin(name)
            .or_else(|| Self::builtin(DEFAULT_THEME))
            .expect("the default theme is built in")
    }

    /// A user's custom theme from the server. `None` if its background isn't a colour.
    /// The name is left empty: custom names aren't `'static`.
    pub fn from_custom(custom: &CustomTheme) -> Option<Tokens> {
        let background = css_hex(&custom.background_color)?;
        let text = css_hex(&custom.text_color).unwrap_or(if luminance(background) < 0.2 {
            0xFFFFFF
        } else {
            0x000000
        });
        let or = |value: &str, fallback: u32| css_hex(value).unwrap_or(fallback);
        Some(Tokens {
            name: "",
            background,
            container: or(&custom.container_background, background),
            button: or(&custom.button_color, background),
            button_text: or(&custom.button_text_color, text),
            text,
            text_secondary: or(&custom.text_secondary_color, text),
            border: or(&custom.border_color, text),
            prog_bar: or(&custom.prog_bar_color, text),
            error: or(&custom.error_color, 0xE5484D),
            standout: or(&custom.standout_color, text),
            hover: or(&custom.hover_color, text),
            link: or(&custom.link_color, text),
        })
    }

    pub fn is_dark(&self) -> bool {
        luminance(self.background) < 0.4
    }
}

/// Relative luminance, 0 (black) to 1 (white).
pub fn luminance(rgb: u32) -> f32 {
    let channel = |shift: u32| {
        let c = ((rgb >> shift) & 0xFF) as f32 / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
}

pub fn css_hex(value: &str) -> Option<u32> {
    let hex = value.trim().strip_prefix('#')?;
    let full: String = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 => hex.to_string(),
        _ => return None,
    };
    u32::from_str_radix(&full, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_web_theme_is_built_in() {
        assert_eq!(BUILTIN.len(), 25);
        assert_eq!(Tokens::named("nope").name, DEFAULT_THEME);
        assert!(Tokens::named("Dark").is_dark());
        assert!(!Tokens::named("Light").is_dark());
    }

    #[test]
    fn short_hex_expands() {
        assert_eq!(css_hex("#abc"), Some(0xAABBCC));
        assert_eq!(css_hex("teal"), None);
    }
}
