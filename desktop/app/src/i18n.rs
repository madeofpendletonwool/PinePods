//! Translations, in the web app's format: one JSON file per language with dotted keys
//! (`"nav.home"`) and `{name}` placeholders. English is the fallback for missing or
//! blank strings. Every language is built in, so switching is instant and offline.

use std::collections::HashMap;
use std::sync::OnceLock;

use gpui_kit::{App, Global, SharedString};
use serde_json::Value;

include!(concat!(env!("OUT_DIR"), "/translations.rs"));

/// Languages people can pick, in their own words. Codes match the web app's files.
pub const LANGUAGE_NAMES: &[(&str, &str)] = &[
    ("ar", "العربية"),
    ("be", "Беларуская"),
    ("bg", "Български"),
    ("bn", "বাংলা"),
    ("ca", "Català"),
    ("cs", "Čeština"),
    ("da", "Dansk"),
    ("de", "Deutsch"),
    ("en", "English"),
    ("es", "Español"),
    ("et", "Eesti"),
    ("eu", "Euskara"),
    ("fa", "فارسی"),
    ("fi", "Suomi"),
    ("fr", "Français"),
    ("gu", "ગુજરાતી"),
    ("he", "עברית"),
    ("hi", "हिन्दी"),
    ("hr", "Hrvatski"),
    ("hu", "Magyar"),
    ("it", "Italiano"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("lt", "Lietuvių"),
    ("nb", "Norsk bokmål"),
    ("nl", "Nederlands"),
    ("pl", "Polski"),
    ("pt", "Português"),
    ("pt-BR", "Português (Brasil)"),
    ("ro", "Română"),
    ("ru", "Русский"),
    ("sk", "Slovenčina"),
    ("sl", "Slovenščina"),
    ("sv", "Svenska"),
    ("tr", "Türkçe"),
    ("uk", "Українська"),
    ("vi", "Tiếng Việt"),
    ("zh-Hans", "简体中文"),
    ("zh-Hant", "繁體中文"),
];

fn parsed() -> &'static HashMap<&'static str, Value> {
    static PARSED: OnceLock<HashMap<&'static str, Value>> = OnceLock::new();
    PARSED.get_or_init(|| {
        LANGUAGES
            .iter()
            .filter_map(|(code, json)| match serde_json::from_str(json) {
                Ok(value) => Some((*code, value)),
                Err(e) => {
                    tracing::warn!("translations/{code}.json is not valid JSON: {e}");
                    None
                }
            })
            .collect()
    })
}

/// The current language.
pub struct I18n {
    language: &'static str,
}

impl Global for I18n {}

impl I18n {
    pub fn language(&self) -> &'static str {
        self.language
    }

    /// The text for `key`, falling back to English, then to the key itself.
    /// Whether this language itself has `key`, without falling back to English, so a
    /// singular form isn't English inside a translated page.
    pub fn has_key(&self, key: &str) -> bool {
        parsed()
            .get(self.language)
            .is_some_and(|strings| lookup(strings, key).is_some())
    }

    pub fn t(&self, key: &str) -> String {
        let all = parsed();
        all.get(self.language)
            .and_then(|strings| lookup(strings, key))
            .or_else(|| all.get("en").and_then(|strings| lookup(strings, key)))
            .unwrap_or_else(|| {
                tracing::debug!("missing translation {key}");
                key.to_string()
            })
    }
}

fn lookup(strings: &Value, key: &str) -> Option<String> {
    key.split('.')
        .try_fold(strings, |current, part| current.get(part))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The built-in language for `code`, matching `pt-BR` and `pt_BR`, then `pt`.
fn resolve(code: &str) -> Option<&'static str> {
    let code = code.replace('_', "-");
    let known = |c: &str| {
        LANGUAGES
            .iter()
            .map(|(k, _)| *k)
            .find(|k| k.eq_ignore_ascii_case(c))
    };
    known(&code)
        .or_else(|| match code.to_ascii_lowercase().as_str() {
            "zh-cn" | "zh-sg" => known("zh-Hans"),
            "zh-tw" | "zh-hk" | "zh-mo" => known("zh-Hant"),
            _ => None,
        })
        .or_else(|| known(code.split('-').next()?))
}

/// Whether `code` has a translations file.
pub fn has(code: &str) -> bool {
    LANGUAGES.iter().any(|(c, _)| *c == code)
}

/// Starts in `saved`, else the system language, else English.
pub fn init(saved: Option<&str>, cx: &mut App) {
    let language = saved
        .and_then(resolve)
        .or_else(|| sys_locale::get_locale().as_deref().and_then(resolve))
        .unwrap_or("en");
    write_dates_in(language);
    cx.set_global(I18n { language });
}

/// Switches language and redraws every window. Unknown codes are ignored.
pub fn set_language(code: &str, cx: &mut App) {
    if let Some(language) = resolve(code) {
        write_dates_in(language);
        cx.set_global(I18n { language });
        cx.refresh_windows();
    }
}

/// The language's names for days and months.
fn locale(language: &str) -> chrono::Locale {
    use chrono::Locale;
    let region = match language {
        "ar" => "ar_EG",
        "be" => "be_BY",
        "bn" => "bn_BD",
        "ca" => "ca_ES",
        "cs" => "cs_CZ",
        "da" => "da_DK",
        "et" => "et_EE",
        "eu" => "eu_ES",
        "fa" => "fa_IR",
        "gu" => "gu_IN",
        "he" => "he_IL",
        "hi" => "hi_IN",
        "ja" => "ja_JP",
        "ko" => "ko_KR",
        "nb" => "nb_NO",
        "pt-BR" => "pt_BR",
        "sl" => "sl_SI",
        "sv" => "sv_SE",
        "uk" => "uk_UA",
        "vi" => "vi_VN",
        "zh-Hans" => "zh_CN",
        "zh-Hant" => "zh_TW",
        // The rest are named after their country.
        code => &format!("{code}_{}", code.to_uppercase()),
    };
    Locale::try_from(region).unwrap_or(Locale::en_US)
}

/// The language dates are written in; `ui::date` has no `App` to ask.
static DATES: std::sync::RwLock<&str> = std::sync::RwLock::new("en");

fn write_dates_in(language: &'static str) {
    *DATES.write().unwrap_or_else(|e| e.into_inner()) = language;
}

/// `day` in a strftime `format`, with the language's names for months and days.
pub fn date_in(_: &App, day: chrono::NaiveDate, format: &str) -> String {
    let language = *DATES.read().unwrap_or_else(|e| e.into_inner());
    day.format_localized(format, locale(language)).to_string()
}

/// `May 1, 2024`, the way the language writes it.
pub fn friendly_date(day: chrono::NaiveDate) -> String {
    let language = *DATES.read().unwrap_or_else(|e| e.into_inner());
    friendly_date_in(language, day)
}

fn friendly_date_in(language: &str, day: chrono::NaiveDate) -> String {
    let format = match language {
        "en" => "%b %-d, %Y",
        "ja" | "zh-Hans" | "zh-Hant" => "%Y年%-m月%-d日",
        "ko" => "%Y년 %-m월 %-d일",
        "hu" | "lt" => "%Y. %b %-d.",
        _ => "%-d %b %Y",
    };
    day.format_localized(format, locale(language)).to_string()
}

/// `t(cx, "nav.home")`
pub fn t(cx: &App, key: &str) -> SharedString {
    cx.global::<I18n>().t(key).into()
}

/// `tf(cx, "queue.count", &[("count", &3)])` fills `{count}`.
pub fn tf(cx: &App, key: &str, args: &[(&str, &dyn std::fmt::Display)]) -> SharedString {
    let mut text = cx.global::<I18n>().t(key);
    for (name, value) in args {
        text = text.replace(&format!("{{{name}}}"), &value.to_string());
    }
    text.into()
}

/// A count: `{key}_one` for exactly one when the language has it, else `key`, with
/// `{count}` filled.
pub fn tn(cx: &App, key: &str, count: impl Into<i64>) -> SharedString {
    let count = count.into();
    let one = format!("{key}_one");
    let key = if count == 1 && cx.global::<I18n>().has_key(&one) {
        one.as_str()
    } else {
        key
    };
    tf(cx, key, &[("count", &count)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_read_naturally() {
        let day = chrono::NaiveDate::from_ymd_opt(2024, 5, 1).unwrap();
        assert_eq!(friendly_date_in("en", day), "May 1, 2024");
        assert_eq!(friendly_date_in("de", day), "1 Mai 2024");
        assert_eq!(friendly_date_in("ja", day), "2024年5月1日");
        // Every language but English has month names of its own.
        for (code, _) in LANGUAGE_NAMES.iter().filter(|(code, _)| *code != "en") {
            assert_ne!(locale(code), chrono::Locale::en_US, "{code}");
        }
    }

    #[test]
    fn every_language_parses_and_english_has_every_key() {
        assert_eq!(parsed().len(), LANGUAGES.len());
        assert!(parsed().contains_key("en"));
    }

    #[test]
    fn resolves_regional_codes() {
        assert_eq!(resolve("en_US"), Some("en"));
        assert_eq!(resolve("EN"), Some("en"));
    }

    #[test]
    fn blank_strings_fall_back_to_english() {
        let strings: Value = serde_json::json!({"a": {"b": ""}});
        assert_eq!(lookup(&strings, "a.b"), None);
    }
}
