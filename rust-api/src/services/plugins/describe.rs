//! What a plugin says about its settings, actions and controls, checked and cleaned.
//!
//! The apps draw it, so it's data and nothing else: plain text of limited length, names from
//! fixed lists, numbers that make sense. Whatever is wrong is refused by the name of its field,
//! never repeating what was in it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};

pub const MAX_INTERFACE_BYTES: usize = 32 * 1024;
const MAX_SETTINGS: usize = 30;
const MAX_ACTIONS: usize = 20;
const MAX_OPTIONS: usize = 50;
const MAX_LABEL: usize = 60;
const MAX_TEXT: usize = 300;
const MAX_OPTION_VALUE: usize = 100;
/// The longest text or secret a user can enter.
pub const MAX_VALUE: usize = 2000;
/// The longest message about an action.
pub const MAX_MESSAGE: usize = 200;

/// The icons the apps have. Any other becomes the first.
pub const ICONS: &[&str] = &[
    "plug", "speaker", "tv", "play", "queue", "send", "download", "upload", "link", "refresh", "check", "star", "heart", "bookmark", "bell", "home",
    "lightbulb", "note", "gear", "trash",
];

/// Settings as the user entered them, by key.
pub type Values = BTreeMap<String, Value>;

// ---- text ----

/// Plain text on one line: no control characters, and none that turn text around or hide in it.
pub fn clean(raw: &str) -> String {
    let kept: String = raw
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{61c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
        })
        .collect();
    kept.trim().to_string()
}

/// The same, cut off at `max` characters.
pub fn clean_to(raw: &str, max: usize) -> String {
    clean(raw).chars().take(max).collect::<String>().trim_end().to_string()
}

/// The icon by that name.
fn icon(name: &str) -> &'static str {
    ICONS.iter().copied().find(|i| *i == name).unwrap_or(ICONS[0])
}

fn valid_key(key: &str) -> bool {
    (1..=40).contains(&key.len()) && key.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

// ---- reading fields ----

/// Which field is wrong, and how.
#[derive(Debug, PartialEq)]
pub struct Bad(pub String);

type Checked<T> = Result<T, Bad>;

/// An object and where it is, such as `settings[2]`.
pub(super) struct Fields<'a> {
    at: String,
    map: &'a Map<String, Value>,
}

impl<'a> Fields<'a> {
    pub(super) fn new(at: String, value: &'a Value) -> Checked<Self> {
        match value.as_object() {
            Some(map) => Ok(Self { at, map }),
            None => Err(Bad(format!("{}: must be an object", if at.is_empty() { "body" } else { &at }))),
        }
    }

    pub(super) fn bad(&self, name: &str, problem: impl std::fmt::Display) -> Bad {
        let dot = if self.at.is_empty() { "" } else { "." };
        Bad(format!("{}{dot}{name}: {problem}", self.at))
    }

    /// A field that's there and isn't null.
    pub(super) fn get(&self, name: &str) -> Option<&'a Value> {
        self.map.get(name).filter(|v| !v.is_null())
    }

    /// Text for people. `None` when there's nothing to read in it.
    fn text(&self, name: &str, max: usize) -> Checked<Option<String>> {
        let Some(value) = self.get(name) else { return Ok(None) };
        let text = clean(value.as_str().ok_or_else(|| self.bad(name, "must be text"))?);
        if text.chars().count() > max {
            return Err(self.bad(name, format!("must be at most {max} characters")));
        }
        Ok(Some(text).filter(|t| !t.is_empty()))
    }

    pub(super) fn label(&self) -> Checked<String> {
        self.text("label", MAX_LABEL)?.ok_or_else(|| self.bad("label", "is required"))
    }

    pub(super) fn id(&self, name: &str) -> Checked<String> {
        let id = self.get(name).ok_or_else(|| self.bad(name, "is required"))?.as_str().unwrap_or_default();
        if !valid_key(id) {
            return Err(self.bad(name, "must be 1 to 40 of a-z, 0-9, _ and -"));
        }
        Ok(id.to_string())
    }

    pub(super) fn icon(&self) -> Checked<Option<String>> {
        match self.get("icon") {
            None => Ok(None),
            Some(name) => Ok(Some(icon(name.as_str().ok_or_else(|| self.bad("icon", "must be text"))?).to_string())),
        }
    }

    /// One of a few names.
    pub(super) fn one_of<T: for<'de> Deserialize<'de>>(&self, name: &str, known: &str) -> Checked<T> {
        let value = self.get(name).ok_or_else(|| self.bad(name, "is required"))?;
        T::deserialize(value).map_err(|_| self.bad(name, format!("must be one of {known}")))
    }

    fn flag(&self, name: &str) -> Checked<bool> {
        self.get(name).map_or(Ok(false), |v| v.as_bool().ok_or_else(|| self.bad(name, "must be true or false")))
    }

    pub(super) fn number(&self, name: &str) -> Checked<Option<Number>> {
        self.get(name).map(|v| v.as_number().cloned().ok_or_else(|| self.bad(name, "must be a number"))).transpose()
    }

    /// The parts of a list.
    pub(super) fn list(&self, name: &str, max: usize) -> Checked<Vec<Fields<'a>>> {
        let Some(value) = self.get(name) else { return Ok(Vec::new()) };
        let list = value.as_array().ok_or_else(|| self.bad(name, "must be a list"))?;
        if list.len() > max {
            return Err(self.bad(name, format!("at most {max} are allowed")));
        }
        let dot = if self.at.is_empty() { "" } else { "." };
        list.iter().enumerate().map(|(i, v)| Fields::new(format!("{}{dot}{name}[{i}]", self.at), v)).collect()
    }

    pub(super) fn options(&self) -> Checked<Vec<Choice>> {
        let mut options: Vec<Choice> = Vec::new();
        for f in self.list("options", MAX_OPTIONS)? {
            let value = f.get("value").and_then(Value::as_str).ok_or_else(|| f.bad("value", "must be text"))?;
            // It comes back to the plugin, so it isn't changed.
            if value.is_empty() || value.chars().count() > MAX_OPTION_VALUE || clean(value) != value {
                return Err(f.bad("value", format!("must be 1 to {MAX_OPTION_VALUE} plain characters")));
            }
            if options.iter().any(|o| o.value == value) {
                return Err(f.bad("value", "is used twice"));
            }
            options.push(Choice { value: value.to_string(), label: f.label()? });
        }
        Ok(options)
    }

    /// `min`, `max` and `step`, which have to make sense together.
    pub(super) fn range(&self) -> Checked<(Option<Number>, Option<Number>, Option<Number>)> {
        let (min, max, step) = (self.number("min")?, self.number("max")?, self.number("step")?);
        let span = match (&min, &max) {
            (Some(min), Some(max)) => float(max) - float(min),
            _ => f64::INFINITY,
        };
        if span <= 0.0 {
            return Err(self.bad("max", "must be more than min"));
        }
        if step.as_ref().is_some_and(|s| float(s) <= 0.0 || float(s) > span) {
            return Err(self.bad("step", "must be more than 0 and fit between min and max"));
        }
        Ok((min, max, step))
    }
}

pub(super) fn float(n: &Number) -> f64 {
    n.as_f64().unwrap_or_default()
}

pub(super) fn within(n: &Number, min: Option<&Number>, max: Option<&Number>) -> bool {
    min.is_none_or(|m| float(n) >= float(m)) && max.is_none_or(|m| float(n) <= float(m))
}

fn unique<'a>(ids: impl Iterator<Item = &'a str>, list: &str, field: &str) -> Checked<()> {
    let mut seen = std::collections::HashSet::new();
    for (i, id) in ids.enumerate() {
        if !seen.insert(id) {
            return Err(Bad(format!("{list}[{i}].{field}: is used twice")));
        }
    }
    Ok(())
}

// ---- the description ----

/// One of the things to choose from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = PluginOption)]
pub struct Choice {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = PluginSettingType)]
pub enum SettingType {
    Text,
    /// Encrypted on the server, and never sent to an app again.
    Secret,
    Number,
    Toggle,
    Select,
}

/// A setting the user can change in the apps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = PluginSetting)]
pub struct Setting {
    /// 1 to 40 of `a-z`, `0-9`, `_` and `-`.
    pub key: String,
    #[serde(rename = "type")]
    pub kind: SettingType,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub required: bool,
    /// For `select`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<Choice>,
    /// For `number`, like `max` and `step`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<f64>)]
    pub min: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<f64>)]
    pub max: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<f64>)]
    pub step: Option<Number>,
    /// Used while the user hasn't set anything. A secret has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
}

/// Where an action is offered, and what it can be used on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = PluginPlace)]
pub enum Place {
    Episode,
    Podcast,
    /// The plugin's own page.
    Settings,
}

/// Something the user can have the plugin do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = PluginAction)]
pub struct Action {
    /// 1 to 40 of `a-z`, `0-9`, `_` and `-`.
    pub id: String,
    pub label: String,
    /// One of a fixed list; any other becomes `plug`.
    #[serde(default)]
    pub icon: String,
    pub places: Vec<Place>,
    /// Asked before it's done.
    #[serde(default)]
    pub confirm: Option<String>,
}

/// What a plugin shows in the apps.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = PluginInterface)]
pub struct Interface {
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub settings: Vec<Setting>,
    #[serde(default)]
    pub actions: Vec<Action>,
}

impl Interface {
    pub fn parse(raw: &[u8]) -> Checked<Interface> {
        if raw.len() > MAX_INTERFACE_BYTES {
            return Err(Bad(format!("body: must be at most {} KB", MAX_INTERFACE_BYTES / 1024)));
        }
        let value: Value = serde_json::from_slice(raw).map_err(|e| Bad(format!("body: not JSON (line {}, column {})", e.line(), e.column())))?;
        let body = Fields::new(String::new(), &value)?;
        let settings = body.list("settings", MAX_SETTINGS)?.iter().map(Setting::read).collect::<Checked<Vec<_>>>()?;
        let actions = body.list("actions", MAX_ACTIONS)?.iter().map(Action::read).collect::<Checked<Vec<_>>>()?;
        unique(settings.iter().map(|s| s.key.as_str()), "settings", "key")?;
        unique(actions.iter().map(|a| a.id.as_str()), "actions", "id")?;
        Ok(Interface { description: body.text("description", MAX_TEXT)?, settings, actions })
    }

    pub fn setting(&self, key: &str) -> Option<&Setting> {
        self.settings.iter().find(|s| s.key == key)
    }

    /// The values still kept after `old` was replaced by this: all of the same type, also those that
    /// aren't offered right now.
    pub fn keep(&self, old: &Interface, mut values: Values) -> Values {
        values.retain(|key, _| match (old.setting(key), self.setting(key)) {
            (Some(old), Some(new)) => old.kind == new.kind,
            _ => false,
        });
        values
    }

    /// Change `values` as the user asked: `null` clears one, and what isn't mentioned stays.
    /// Otherwise what's wrong, by setting.
    pub fn apply(&self, values: &Values, changes: &Map<String, Value>) -> Result<Values, BTreeMap<String, Problem>> {
        let mut values = values.clone();
        let mut problems = BTreeMap::new();
        for (key, value) in changes {
            let checked = match self.setting(key) {
                _ if value.is_null() => Ok(None),
                None => Err(Problem::Invalid),
                // An emptied field.
                Some(s) if s.kind == SettingType::Secret && value.as_str() == Some("") => Ok(None),
                Some(s) => s.check(value).map(Some),
            };
            match checked {
                Ok(Some(value)) => drop(values.insert(key.clone(), value)),
                Ok(None) => drop(values.remove(key)),
                Err(problem) => drop(problems.insert(key.clone(), problem)),
            }
        }
        for setting in self.settings.iter().filter(|s| s.required) {
            // One that isn't offered right now was chosen, and doesn't keep the rest from being saved.
            let missing = match values.get(&setting.key).or(setting.default.as_ref()).unwrap_or(&Value::Null) {
                Value::Null => true,
                Value::String(s) => s.trim().is_empty(),
                _ => false,
            };
            if missing {
                problems.entry(setting.key.clone()).or_insert(Problem::Required);
            }
        }
        if problems.is_empty() { Ok(values) } else { Err(problems) }
    }
}

/// What's wrong with a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = PluginSettingProblem)]
pub enum Problem {
    Required,
    Invalid,
    OutOfRange,
    TooLong,
}

impl Setting {
    fn read(f: &Fields) -> Checked<Setting> {
        use SettingType::*;
        let kind: SettingType = f.one_of("type", "text, secret, number, toggle and select")?;
        let (min, max, step) = if kind == Number { f.range()? } else { Default::default() };
        let options = if kind == Select { f.options()? } else { Vec::new() };
        if kind == Select && options.is_empty() {
            return Err(f.bad("options", "at least one is required"));
        }
        let default = match f.get("default").cloned() {
            None if kind == Toggle => Some(Value::Bool(false)),
            // Everyone who can see the form would see it.
            Some(_) if kind == Secret => return Err(f.bad("default", "a secret can't have one")),
            default => default,
        };
        let setting = Setting {
            key: f.id("key")?,
            kind,
            label: f.label()?,
            help: f.text("help", MAX_TEXT)?,
            placeholder: f.text("placeholder", MAX_TEXT)?,
            required: f.flag("required")?,
            options,
            min,
            max,
            step,
            default: None,
        };
        let default = default.map(|d| setting.check(&d)).transpose().map_err(|_| f.bad("default", "isn't a value this setting can have"))?;
        Ok(Setting { default, ..setting })
    }

    /// A value the setting can have.
    fn check(&self, value: &Value) -> Result<Value, Problem> {
        let ok = match (self.kind, value) {
            (SettingType::Text | SettingType::Secret, Value::String(s)) => {
                if s.chars().count() > MAX_VALUE {
                    return Err(Problem::TooLong);
                }
                // A secret can be a key of several lines.
                self.kind == SettingType::Secret || !s.chars().any(char::is_control)
            }
            (SettingType::Number, Value::Number(n)) => {
                if !within(n, self.min.as_ref(), self.max.as_ref()) {
                    return Err(Problem::OutOfRange);
                }
                true
            }
            (SettingType::Toggle, Value::Bool(_)) => true,
            (SettingType::Select, Value::String(s)) => self.options.iter().any(|o| o.value == *s),
            _ => false,
        };
        ok.then(|| value.clone()).ok_or(Problem::Invalid)
    }

    /// The value in use: the user's if the setting can have it now, else the default, else null.
    pub fn effective(&self, values: &Values) -> Value {
        values.get(&self.key).filter(|v| self.check(v).is_ok()).or(self.default.as_ref()).cloned().unwrap_or_default()
    }
}

impl Action {
    fn read(f: &Fields) -> Checked<Action> {
        let mut places = Vec::new();
        for value in f.get("places").and_then(Value::as_array).ok_or_else(|| f.bad("places", "must be a list"))? {
            let place = Place::deserialize(value).map_err(|_| f.bad("places", "must be of episode, podcast and settings"))?;
            if !places.contains(&place) {
                places.push(place);
            }
        }
        if places.is_empty() {
            return Err(f.bad("places", "at least one is required"));
        }
        Ok(Action { id: f.id("id")?, label: f.label()?, icon: f.icon()?.unwrap_or_else(|| ICONS[0].into()), places, confirm: f.text("confirm", MAX_TEXT)? })
    }
}

// ---- the status ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = PluginState)]
pub enum State {
    Ok,
    Warning,
    Error,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Ok => "ok",
            State::Warning => "warning",
            State::Error => "error",
        }
    }

    pub fn parse(name: &str) -> Option<State> {
        [State::Ok, State::Warning, State::Error].into_iter().find(|s| s.as_str() == name)
    }
}

/// How a plugin is doing, in one line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = PluginStatus)]
pub struct Status {
    pub state: State,
    pub text: String,
}

impl Status {
    pub fn parse(raw: &[u8]) -> Checked<Status> {
        let value: Value = serde_json::from_slice(raw).map_err(|_| Bad("body: not JSON".into()))?;
        let body = Fields::new(String::new(), &value)?;
        Ok(Status { state: body.one_of("state", "ok, warning and error")?, text: body.text("text", MAX_TEXT)?.unwrap_or_default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(v: Value) -> Checked<Interface> {
        Interface::parse(v.to_string().as_bytes())
    }

    fn setting(extra: Value) -> Value {
        let mut s = json!({ "key": "k", "type": "text", "label": "L" });
        s.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        json!({ "settings": [s] })
    }

    fn action(extra: Value) -> Value {
        let mut a = json!({ "id": "a", "label": "L", "places": ["settings"] });
        a.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        json!({ "actions": [a] })
    }

    #[test]
    fn a_whole_description_is_read_and_filled_in() {
        let i = parse(json!({
            "description": " Plays\non speakers ",
            "settings": [
                { "key": "url", "type": "text", "label": "Address", "help": "Where", "placeholder": "http://", "required": true, "min": "ignored" },
                { "key": "token", "type": "secret", "label": "Token", "help": null },
                { "key": "volume", "type": "number", "label": "Volume", "min": 0, "max": 100, "step": 5, "default": 30 },
                { "key": "announce", "type": "toggle", "label": "Announce" },
                { "key": "quality", "type": "select", "label": "Quality", "options": [{ "value": "high", "label": "High" }], "default": "high" }
            ],
            "actions": [
                { "id": "test", "label": "Test", "places": ["settings", "settings"] },
                { "id": "send", "label": "Send", "icon": "rocket", "places": ["episode", "podcast"], "confirm": "Sure?" },
                { "id": "x", "label": "X", "icon": "tv", "places": ["episode"] }
            ]
        }))
        .unwrap();
        assert_eq!(i.description.as_deref(), Some("Plays on speakers"));
        assert_eq!(serde_json::to_value(&i.settings[2]).unwrap(), json!({ "key": "volume", "type": "number", "label": "Volume", "required": false, "min": 0, "max": 100, "step": 5, "default": 30 }));
        assert_eq!(i.settings[3].default, Some(json!(false)));
        assert_eq!(i.actions.iter().map(|a| a.icon.as_str()).collect::<Vec<_>>(), ["plug", "plug", "tv"]);
        assert_eq!(i.actions[0].places, [Place::Settings]);
        // What's stored reads back the same.
        assert_eq!(serde_json::from_value::<Interface>(serde_json::to_value(&i).unwrap()).unwrap(), i);
        assert_eq!(parse(json!({})).unwrap(), Interface::default());
    }

    #[test]
    fn every_mistake_names_its_field() {
        let many = |n: usize, make: fn(usize) -> Value| (0..n).map(make).collect::<Vec<_>>();
        let set = |i: usize| json!({ "key": format!("k{i}"), "type": "text", "label": "L" });
        let act = |i: usize| json!({ "id": format!("a{i}"), "label": "L", "places": ["settings"] });
        let opt = |i: usize| json!({ "value": i.to_string(), "label": "L" });
        assert!(parse(json!({ "settings": many(MAX_SETTINGS, set), "actions": many(MAX_ACTIONS, act) })).is_ok());
        assert!(parse(setting(json!({ "type": "select", "options": many(MAX_OPTIONS, opt), "label": "é".repeat(60), "help": "é".repeat(300), "key": "a".repeat(40) }))).is_ok());
        for (body, field) in [
            (json!([]), "body"),
            (json!({ "description": 5 }), "description"),
            (json!({ "description": "x".repeat(301) }), "description"),
            (json!({ "settings": {} }), "settings"),
            (json!({ "settings": ["x"] }), "settings[0]"),
            (json!({ "settings": many(MAX_SETTINGS + 1, set) }), "settings"),
            (json!({ "settings": [set(1), set(2), set(1)] }), "settings[2].key"),
            (json!({ "actions": many(MAX_ACTIONS + 1, act) }), "actions"),
            (json!({ "actions": [act(1), act(1)] }), "actions[1].id"),
            (setting(json!({ "key": "" })), "settings[0].key"),
            (setting(json!({ "key": null })), "settings[0].key"),
            (setting(json!({ "key": "Upper" })), "settings[0].key"),
            (setting(json!({ "key": "a".repeat(41) })), "settings[0].key"),
            (setting(json!({ "type": "html" })), "settings[0].type"),
            (setting(json!({ "type": null })), "settings[0].type"),
            (setting(json!({ "label": "\u{202e}\n" })), "settings[0].label"),
            (setting(json!({ "label": "x".repeat(61) })), "settings[0].label"),
            (setting(json!({ "label": { "en": "x" } })), "settings[0].label"),
            (setting(json!({ "help": "x".repeat(301) })), "settings[0].help"),
            (setting(json!({ "placeholder": "x".repeat(301) })), "settings[0].placeholder"),
            (setting(json!({ "required": "yes" })), "settings[0].required"),
            (setting(json!({ "default": 5 })), "settings[0].default"),
            (setting(json!({ "default": "x".repeat(MAX_VALUE + 1) })), "settings[0].default"),
            (setting(json!({ "type": "secret", "default": "hunter2" })), "settings[0].default"),
            (setting(json!({ "type": "toggle", "default": "on" })), "settings[0].default"),
            (setting(json!({ "type": "number", "min": "0" })), "settings[0].min"),
            (setting(json!({ "type": "number", "min": 5, "max": 5 })), "settings[0].max"),
            (setting(json!({ "type": "number", "step": 0 })), "settings[0].step"),
            (setting(json!({ "type": "number", "min": 0, "max": 1, "step": 5 })), "settings[0].step"),
            (setting(json!({ "type": "number", "max": 10, "default": 11 })), "settings[0].default"),
            (setting(json!({ "type": "select" })), "settings[0].options"),
            (setting(json!({ "type": "select", "options": many(MAX_OPTIONS + 1, opt) })), "settings[0].options"),
            (setting(json!({ "type": "select", "options": [opt(1), opt(1)] })), "settings[0].options[1].value"),
            (setting(json!({ "type": "select", "options": [{ "value": "a\u{202e}b", "label": "L" }] })), "settings[0].options[0].value"),
            (setting(json!({ "type": "select", "options": [{ "value": "x".repeat(101), "label": "L" }] })), "settings[0].options[0].value"),
            (setting(json!({ "type": "select", "options": [{ "value": "a" }] })), "settings[0].options[0].label"),
            (setting(json!({ "type": "select", "options": [opt(1)], "default": "2" })), "settings[0].default"),
            (action(json!({ "id": "two words" })), "actions[0].id"),
            (action(json!({ "label": null })), "actions[0].label"),
            (action(json!({ "icon": 1 })), "actions[0].icon"),
            (action(json!({ "places": null })), "actions[0].places"),
            (action(json!({ "places": [] })), "actions[0].places"),
            (action(json!({ "places": ["sidebar"] })), "actions[0].places"),
            (action(json!({ "confirm": "x".repeat(301) })), "actions[0].confirm"),
        ] {
            let Err(Bad(problem)) = parse(body.clone()) else { panic!("accepted {body}") };
            assert!(problem.starts_with(&format!("{field}: ")), "{field}: {problem}");
            assert!(!problem.contains("hunter2"));
        }
        assert!(Interface::parse(b"{").is_err());
        let padded = |n: usize| format!("{{}}{}", " ".repeat(n - 2));
        assert!(Interface::parse(padded(MAX_INTERFACE_BYTES).as_bytes()).is_ok());
        assert!(Interface::parse(padded(MAX_INTERFACE_BYTES + 1).as_bytes()).is_err());
    }

    #[test]
    fn text_is_only_text() {
        assert_eq!(clean(" a\u{0}\u{1b}[31m\u{202e}b\u{2066}\u{200f}\u{61c}\u{feff}\r\nc\u{2028}d\te "), "a[31mb  c d e");
        assert_eq!(clean("👩\u{200d}🚀 <b>é</b>"), "👩\u{200d}🚀 <b>é</b>", "markup is only text to the apps");
        assert_eq!(clean_to("ab cd", 3), "ab");
    }

    fn form() -> Interface {
        parse(json!({ "settings": [
            { "key": "url", "type": "text", "label": "L", "required": true },
            { "key": "note", "type": "text", "label": "L", "default": "hi" },
            { "key": "token", "type": "secret", "label": "L" },
            { "key": "volume", "type": "number", "label": "L", "min": 0, "max": 100, "default": 30, "required": true },
            { "key": "loud", "type": "toggle", "label": "L", "required": true },
            { "key": "quality", "type": "select", "label": "L", "options": [{ "value": "a", "label": "A" }, { "value": "b", "label": "B" }] }
        ] }))
        .unwrap()
    }

    fn change(values: &Values, changes: Value) -> Result<Values, BTreeMap<String, Problem>> {
        form().apply(values, changes.as_object().unwrap())
    }

    #[test]
    fn values_are_checked_and_only_the_ones_sent_change() {
        let start = change(&Values::new(), json!({ "url": "http://x", "token": "s", "volume": 100, "quality": "b" })).unwrap();
        let next = change(&start, json!({ "volume": 0.5, "quality": null, "note": "" })).unwrap();
        assert_eq!(serde_json::to_value(&next).unwrap(), json!({ "note": "", "token": "s", "url": "http://x", "volume": 0.5 }));
        assert_eq!(change(&next, json!({ "token": null })).unwrap().get("token"), None);
        assert_eq!(change(&next, json!({ "token": "" })).unwrap().get("token"), None);
        let cleared = change(&next, json!({ "volume": null, "note": null })).unwrap();
        assert_eq!((form().settings[3].effective(&cleared), form().settings[1].effective(&cleared)), (json!(30), json!("hi")));

        for (changes, key, problem) in [
            (json!({ "url": null }), "url", Problem::Required),
            (json!({ "url": "  " }), "url", Problem::Required),
            (json!({ "url": 5 }), "url", Problem::Invalid),
            (json!({ "url": "a\nb" }), "url", Problem::Invalid),
            (json!({ "url": "x".repeat(MAX_VALUE + 1) }), "url", Problem::TooLong),
            (json!({ "token": "x".repeat(MAX_VALUE + 1) }), "token", Problem::TooLong),
            (json!({ "volume": 101 }), "volume", Problem::OutOfRange),
            (json!({ "volume": -1 }), "volume", Problem::OutOfRange),
            (json!({ "volume": "50" }), "volume", Problem::Invalid),
            (json!({ "loud": 1 }), "loud", Problem::Invalid),
            (json!({ "quality": "c" }), "quality", Problem::Invalid),
            (json!({ "made-up": 1 }), "made-up", Problem::Invalid),
        ] {
            assert_eq!(change(&next, changes.clone()).unwrap_err(), BTreeMap::from([(key.to_string(), problem)]), "{changes}");
        }
        assert_eq!(change(&next, json!({ "url": "é".repeat(MAX_VALUE) })).unwrap()["url"], "é".repeat(MAX_VALUE));
        // One that was never set counts too, and all of them are told at once.
        let missing = change(&Values::new(), json!({ "volume": 500 })).unwrap_err();
        assert_eq!(missing, BTreeMap::from([("url".into(), Problem::Required), ("volume".into(), Problem::OutOfRange)]));
        assert!(change(&start, json!({ "gone": null })).is_ok(), "clearing nothing is fine");
    }

    #[test]
    fn a_new_description_keeps_what_still_fits() {
        let values = change(&Values::new(), json!({ "url": "u", "note": "n", "token": "s", "volume": 80, "loud": true, "quality": "a" })).unwrap();
        let new = parse(json!({ "settings": [
            { "key": "url", "type": "text", "label": "Renamed" },
            { "key": "note", "type": "secret", "label": "L" },
            { "key": "token", "type": "text", "label": "L" },
            { "key": "volume", "type": "number", "label": "L", "max": 50 },
            { "key": "quality", "type": "select", "label": "L", "options": [{ "value": "a", "label": "Best" }] }
        ] }))
        .unwrap();
        let kept = new.keep(&form(), values.clone());
        assert_eq!(serde_json::to_value(&kept).unwrap(), json!({ "quality": "a", "url": "u", "volume": 80 }), "never a secret as text");
        assert_eq!(new.setting("volume").unwrap().effective(&kept), Value::Null, "out of the new range");
        assert_eq!(form().keep(&form(), values.clone()), values);
    }

    #[test]
    fn a_value_that_is_not_offered_waits_for_its_return() {
        let speakers = |ids: &[&str]| {
            let options: Vec<_> = ids.iter().map(|id| json!({ "value": id, "label": id })).collect();
            parse(json!({ "settings": [
                { "key": "speaker", "type": "select", "label": "L", "required": true, "options": options },
                { "key": "note", "type": "text", "label": "L" }
            ] }))
            .unwrap()
        };
        let (both, one) = (speakers(&["den", "kitchen"]), speakers(&["den"]));
        let chosen = Values::from_iter([("speaker".to_string(), json!("kitchen"))]);
        let kept = one.keep(&both, chosen.clone());
        assert_eq!((&kept, one.settings[0].effective(&kept)), (&chosen, Value::Null));
        // Saving something else neither fails nor loses it; choosing another replaces it.
        let saved = one.apply(&kept, json!({ "note": "x" }).as_object().unwrap()).unwrap();
        assert_eq!(both.settings[0].effective(&both.keep(&one, saved.clone())), "kitchen");
        let other = one.apply(&saved, json!({ "speaker": "den" }).as_object().unwrap()).unwrap();
        assert_eq!(both.settings[0].effective(&both.keep(&one, other)), "den");
        assert!(one.apply(&kept, json!({ "speaker": "kitchen" }).as_object().unwrap()).is_err());
    }

    #[test]
    fn a_status_is_one_line_with_a_known_state() {
        let parse = |v: Value| Status::parse(v.to_string().as_bytes());
        assert_eq!(parse(json!({ "state": "ok", "text": "Connected,\n6 speakers" })).unwrap(), Status { state: State::Ok, text: "Connected, 6 speakers".into() });
        for (body, field) in [(json!({ "state": "fine", "text": "x" }), "state"), (json!({ "text": "x" }), "state"), (json!({ "state": "ok", "text": "x".repeat(301) }), "text"), (json!("ok"), "body")] {
            assert!(parse(body).unwrap_err().0.starts_with(&format!("{field}: ")));
        }
    }
}
