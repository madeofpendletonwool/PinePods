//! Theme classification, contrast, and which theme is shown when.

use wasm_bindgen_test::*;

use crate::components::theme::*;
use crate::components::theme_palettes::{Theme, THEMES, VAR_NAMES};
use crate::requests::setting_reqs::{CustomTheme, ThemeSettings};

fn color(theme: &Theme, var: &str) -> &'static str {
    theme.vars.iter().find(|(name, _)| *name == var).unwrap_or_else(|| panic!("{} has no {var}", theme.name)).1
}

fn following(light: Option<&str>, dark: Option<&str>, fixed: &str) -> ThemeSettings {
    ThemeSettings {
        theme: fixed.into(),
        match_system: Some(true),
        light_theme: light.map(Into::into),
        dark_theme: dark.map(Into::into),
    }
}

fn custom(name: &str, background: &str) -> CustomTheme {
    let json = serde_json::json!({
        "themeid": 1, "name": name, "background_color": background, "button_color": "#111111",
        "container_button_color": "transparent", "button_text_color": "#222222", "text_color": "#333333",
        "text_secondary_color": "#444444", "border_color": "#555555", "accent_color": "#666666",
        "prog_bar_color": "#777777", "error_color": "#888888", "bonus_color": "#999999",
        "secondary_background": background, "container_background": background, "standout_color": "#aaaaaa",
        "hover_color": "#bbbbbb", "link_color": "#cccccc", "thumb_color": "#dddddd",
        "unfilled_color": "#eeeeee", "check_box_color": "#ffffff"
    });
    serde_json::from_value(json).unwrap()
}

/// A new theme marked for the wrong mode would turn up in the wrong picker.
#[wasm_bindgen_test]
fn every_theme_is_classified_by_its_background() {
    for theme in THEMES {
        let background = color(theme, "--background-color");
        assert!(luminance(background).is_some(), "{}: {background}", theme.name);
        assert_eq!(theme.dark, is_dark(background), "{} is marked wrong ({background})", theme.name);
    }
    assert!(THEMES.iter().any(|t| t.dark) && THEMES.iter().any(|t| !t.dark));
}

/// A colour a theme leaves out would stay from the theme before it.
#[wasm_bindgen_test]
fn every_theme_sets_every_colour_once() {
    for theme in THEMES {
        let names: Vec<_> = theme.vars.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, VAR_NAMES, "{}", theme.name);
        assert_eq!(THEMES.iter().filter(|t| t.name == theme.name).count(), 1, "{}", theme.name);
    }
}

#[wasm_bindgen_test]
fn completed_is_readable_on_every_theme() {
    for theme in THEMES {
        let green = &Look::from(theme).vars["--success-color"];
        let mut surfaces = vec!["--container-background", "--background-color"];
        // No colour reads on both of its orange cards and dark red page; the cards win.
        if theme.name.starts_with("Hot Dog Stand") {
            surfaces.pop();
        }
        for surface in surfaces {
            let surface_color = color(theme, surface);
            let wanted = contrast(color(theme, "--text-color"), surface_color).unwrap().min(4.5);
            let got = contrast(green, surface_color).unwrap();
            assert!(got >= wanted, "{}: {green} on {surface} {surface_color} is {got:.2}, needs {wanted:.2}", theme.name);
        }
    }
}

#[wasm_bindgen_test]
fn a_fixed_theme_ignores_the_system() {
    let settings = ThemeSettings {
        theme: "Dracula".into(),
        light_theme: Some("Paper Cream".into()),
        dark_theme: Some("Abyss".into()),
        match_system: Some(false),
    };
    let cache = ThemeCache::new(settings, &[], None);
    assert_eq!(cache.active(true).name, "Dracula");
    assert_eq!(cache.active(false).name, "Dracula");
}

#[wasm_bindgen_test]
fn matching_the_system_shows_the_theme_for_each_mode() {
    let cache = ThemeCache::new(following(Some("Paper Cream"), Some("Abyss"), "Dracula"), &[], None);
    assert_eq!(cache.active(true).name, "Abyss");
    assert_eq!(cache.active(false).name, "Paper Cream");
    assert_eq!(cache.settings.theme, "Dracula", "the fixed theme is untouched");
}

#[wasm_bindgen_test]
fn unchosen_themes_start_from_the_fixed_one() {
    let names = |fixed: &str| {
        let cache = ThemeCache::new(following(None, None, fixed), &[], None);
        (cache.light.name.clone(), cache.dark.name.clone())
    };
    assert_eq!(names("Dracula"), (DEFAULT_LIGHT_THEME.to_string(), "Dracula".to_string()));
    assert_eq!(names("Minty Fresh"), ("Minty Fresh".to_string(), DEFAULT_THEME.to_string()));
}

#[wasm_bindgen_test]
fn custom_themes_can_be_followed_and_are_remembered() {
    let mine = [custom("Mine", "#fafafa")];
    let cache = ThemeCache::new(following(Some("Mine"), Some("Neon"), "Nordic"), &mine, None);
    assert_eq!(cache.active(false).vars["--button-color"], "#111111");
    assert!(!cache.active(false).dark);

    // Not fetched this time: the remembered colours are used.
    let again = ThemeCache::new(cache.settings.clone(), &[], Some(&cache));
    assert_eq!(again.active(false), cache.active(false));

    // Unknown everywhere: a built-in theme of the right kind.
    let lost = ThemeCache::new(cache.settings.clone(), &[], None);
    assert_eq!(lost.active(false).name, DEFAULT_LIGHT_THEME);
}

#[wasm_bindgen_test]
fn an_older_servers_answer_keeps_this_browsers_choice() {
    let answer: ThemeSettings = serde_json::from_str(r#"{"theme":"Neon"}"#).unwrap();
    let local = following(Some("Light"), Some("Dark"), "Nordic");
    let merged = answer.or_local(Some(&local));
    assert_eq!(merged, following(Some("Light"), Some("Dark"), "Neon"));

    let newer: ThemeSettings =
        serde_json::from_str(r#"{"theme":"Neon","match_system":false,"light_theme":null,"dark_theme":null}"#).unwrap();
    assert!(!newer.or_local(Some(&local)).matches_system());
}
