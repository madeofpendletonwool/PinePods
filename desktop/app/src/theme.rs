//! Paints gpui-kit's theme with the web app's colour themes, so a user's theme looks
//! the same here as in the browser. The server stores the theme by name.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, SharedString, px, rgb};
use pinepods_core::api::ThemeSettings;
use pinepods_core::theme::Tokens;

pub const FONT_FAMILY: &str = "IBM Plex Sans";

/// A theme's colour as GPUI's.
fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// `a` moved `amount` (0–1) of the way to `b`.
fn mix(a: u32, b: u32, amount: f32) -> Hsla {
    let channel = |shift: u32| {
        let (x, y) = (((a >> shift) & 0xFF) as f32, ((b >> shift) & 0xFF) as f32);
        (x + (y - x) * amount).round().clamp(0.0, 255.0) as u32
    };
    c((channel(16) << 16) | (channel(8) << 8) | channel(0))
}

/// WCAG contrast ratio between two colours.
fn contrast(a: u32, b: u32) -> f32 {
    crate::art_colors::contrast(a, b)
}

/// The colour for primary actions (play, sign in). The web themes' button colour is
/// often a quiet step off the background; when it barely shows, the highlight colour
/// stands in so the main action still stands out.
fn primary_of(t: &Tokens) -> (u32, u32) {
    let fill = if contrast(t.button, t.background) >= 1.6 {
        t.button
    } else {
        t.hover
    };
    // White reads best on these mid-tone fills once it clears 3:1 (large text).
    let text = if contrast(0xFFFFFF, fill) >= 3.0 {
        0xFFFFFF
    } else {
        0x111111
    };
    (fill, text)
}

/// The theme's name, kept for the settings page.
pub struct ActiveTheme {
    pub name: SharedString,
    pub tokens: Tokens,
}

impl gpui_kit::Global for ActiveTheme {}

/// `PINEPODS_THEME=<name>` holds the app in that built-in theme, for checking screens.
fn forced() -> Option<&'static Tokens> {
    std::env::var("PINEPODS_THEME")
        .ok()
        .and_then(|name| Tokens::builtin(&name))
}

pub const DEFAULT_LIGHT: &str = "Light";

/// The theme an account shows with the system in its dark or light look.
pub fn chosen(settings: &ThemeSettings, dark: bool) -> &str {
    let (pick, fallback) = if dark {
        (&settings.dark_theme, pinepods_core::theme::DEFAULT_THEME)
    } else {
        (&settings.light_theme, DEFAULT_LIGHT)
    };
    if settings.match_system == Some(true) {
        pick.as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or(fallback)
    } else {
        &settings.theme
    }
}

/// Applies `tokens` (named `name`) to every window.
pub fn apply(name: &str, tokens: &Tokens, cx: &mut App) {
    let (name, tokens) = forced().map_or((name, tokens), |t| (t.name, t));
    let dark = tokens.is_dark();
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    let t = tokens.clone();
    // Hover and selection washes: the text colour faded into the surface it sits on.
    let wash = |base: u32, amount: f32| mix(base, t.text, amount);
    Theme::update(cx, |theme| {
        theme.font_family = FONT_FAMILY.into();
        theme.font_size = px(15.);
        theme.radius = px(8.);
        theme.radius_lg = px(12.);
        theme.shadow = true;

        let k = &mut theme.colors;
        k.background = c(t.background);
        k.foreground = c(t.text);
        k.muted = c(t.container);
        // Some themes give both texts one colour; details still have to step back.
        k.muted_foreground = if contrast(t.text, t.text_secondary) < 1.2 {
            wash(t.background, 0.68)
        } else {
            c(t.text_secondary)
        };
        k.border = mix(t.background, t.border, 0.22);
        // Edges of fields and buttons have to show on the page and on its cards.
        k.input = wash(t.container, 0.2);
        k.ring = c(t.link);
        k.caret = c(t.text);
        k.selection = c(t.link).opacity(0.35);
        let link = c(link_of(&t));
        k.link = link;
        k.link_hover = link.opacity(0.8);
        k.link_active = link;

        let (primary, primary_text) = primary_of(&t);
        k.primary = c(primary);
        k.primary_hover = mix(primary, t.text, 0.12);
        k.primary_active = mix(primary, t.text, 0.2);
        k.primary_foreground = c(primary_text);
        k.button_primary = k.primary;
        k.button_primary_hover = k.primary_hover;
        k.button_primary_active = k.primary_active;
        k.button_primary_foreground = k.primary_foreground;

        k.secondary = c(t.container);
        k.secondary_hover = wash(t.container, 0.08);
        k.secondary_active = wash(t.container, 0.14);
        k.secondary_foreground = c(t.text);
        k.button = k.secondary;
        k.button_hover = k.secondary_hover;
        k.button_active = k.secondary_active;
        k.button_foreground = k.secondary_foreground;
        k.button_secondary = k.secondary;
        k.button_secondary_hover = k.secondary_hover;
        k.button_secondary_active = k.secondary_active;
        k.button_secondary_foreground = k.secondary_foreground;

        k.accent = wash(t.background, 0.08);
        k.accent_foreground = c(t.text);
        k.popover = c(t.container);
        k.popover_foreground = c(t.text);
        k.overlay = gpui_kit::black().opacity(if dark { 0.55 } else { 0.35 });

        k.list = c(t.background);
        k.list_even = c(t.background);
        k.list_hover = wash(t.background, 0.06);
        k.list_active = wash(t.background, 0.1);
        k.list_active_border = c(t.link);
        k.list_head = c(t.container);
        k.table = c(t.background);
        k.table_hover = k.list_hover;
        k.table_head = c(t.container);
        k.table_head_foreground = c(t.text_secondary);

        k.sidebar = c(t.container);
        k.sidebar_foreground = c(t.text);
        k.sidebar_border = mix(t.container, t.border, 0.18);
        k.sidebar_accent = wash(t.container, 0.1);
        k.sidebar_accent_foreground = c(t.text);
        k.sidebar_primary = c(primary);
        k.sidebar_primary_foreground = c(primary_text);

        k.title_bar = c(t.container);
        k.title_bar_border = k.sidebar_border;
        k.status_bar = c(t.container);
        k.status_bar_border = k.sidebar_border;
        k.tab_bar = c(t.container);
        k.tab = c(t.container);
        k.tab_active = c(t.background);
        k.tab_foreground = c(t.text_secondary);
        k.tab_active_foreground = c(t.text);

        k.progress_bar = c(accent_of(&t));
        k.slider_bar = c(accent_of(&t));
        k.slider_thumb = c(accent_of(&t));
        k.switch = mix(t.container, t.text, 0.25);
        k.switch_thumb = gpui_kit::white();
        k.skeleton = wash(t.container, 0.08);
        k.scrollbar = gpui_kit::transparent_black();
        k.scrollbar_thumb = c(t.text).opacity(0.18);
        k.scrollbar_thumb_hover = c(t.text).opacity(0.38);

        k.danger = c(t.error);
        k.danger_hover = mix(t.error, t.text, 0.12);
        k.danger_active = mix(t.error, t.text, 0.2);
        k.danger_foreground = gpui_kit::white();
        k.button_danger = k.danger;
        k.button_danger_hover = k.danger_hover;
        k.button_danger_active = k.danger_active;
        k.button_danger_foreground = k.danger_foreground;
        k.chart_1 = c(t.prog_bar);
        k.chart_2 = c(t.link);
        k.chart_3 = c(t.standout);
        k.chart_4 = c(t.button);
        k.chart_5 = c(t.text_secondary);
    });
    cx.set_global(ActiveTheme {
        name: name.to_string().into(),
        tokens: tokens.clone(),
    });
    cx.refresh_windows();
}

/// Applies the built-in theme called `name`, or the default.
pub fn apply_named(name: &str, cx: &mut App) {
    let tokens = Tokens::named(name);
    apply(tokens.name, tokens, cx);
}

/// The theme's accent: progress bars, the current episode, highlights, links.
pub fn accent(cx: &App) -> Hsla {
    c(accent_of(&cx.global::<ActiveTheme>().tokens))
}

/// The progress-bar colour, or the hover colour where that one barely shows against
/// the background (Nordic's dark blue on slate) and the hover colour does better.
fn accent_of(t: &Tokens) -> u32 {
    if contrast(t.prog_bar, t.background) < 2.5
        && contrast(t.hover, t.background) > contrast(t.prog_bar, t.background)
    {
        t.hover
    } else {
        t.prog_bar
    }
}

/// The theme's link colour, moved toward the text colour until it reads as text.
fn link_of(t: &Tokens) -> u32 {
    (0..=10)
        .map(|step| blend(t.link, t.text, step as f32 / 10.))
        .find(|color| contrast(*color, t.background) >= 4.5)
        .unwrap_or(t.text)
}

/// `from` with `amount` of `to` mixed in, both `0xRRGGBB`.
fn blend(from: u32, to: u32, amount: f32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |color, shift| {
        let (a, b) = ((from >> shift & 0xff) as f32, (to >> shift & 0xff) as f32);
        color | (((a + (b - a) * amount).round() as u32) << shift)
    })
}

#[cfg(test)]
mod tests {
    use super::{accent_of, blend, contrast, link_of, primary_of};
    use pinepods_core::theme::BUILTIN;

    #[test]
    fn follows_the_system_only_when_asked() {
        let mut settings = pinepods_core::api::ThemeSettings {
            theme: "Neon".into(),
            match_system: Some(false),
            light_theme: Some("Paper Cream".into()),
            dark_theme: None,
        };
        assert_eq!(super::chosen(&settings, false), "Neon");
        settings.match_system = Some(true);
        assert_eq!(super::chosen(&settings, false), "Paper Cream");
        assert_eq!(super::chosen(&settings, true), "Nordic");
    }

    #[test]
    fn primary_actions_stand_out_in_every_theme() {
        for t in BUILTIN {
            let (fill, text) = primary_of(t);
            assert!(contrast(text, fill) >= 3.0, "{}: text on primary", t.name);
        }
    }

    #[test]
    fn links_are_readable_in_every_theme() {
        assert_eq!(blend(0x000000, 0xff8000, 0.5), 0x804000);
        for t in BUILTIN {
            let link = link_of(t);
            assert!(
                link == t.text || contrast(link, t.background) >= 4.5,
                "{}",
                t.name
            );
        }
    }

    #[test]
    fn nordic_accent_is_readable() {
        let nordic = BUILTIN.iter().find(|t| t.name == "Nordic").unwrap();
        assert_eq!(accent_of(nordic), nordic.hover);
    }
}
