//! Extra controls of a plugin's device, such as its source, night mode or bass.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Number, Value};

use super::describe::{within, Bad, Choice, Fields};

pub const MAX_CONTROLS: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = DeviceControlType)]
pub enum ControlType {
    Select,
    Toggle,
    Slider,
    /// Any number of its options.
    MultiSelect,
    /// Has no value.
    Button,
}

/// A control the apps show for a device. Change it with the command `control`, whose args are
/// `{"id", "value"}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = DeviceControl)]
pub struct Control {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: ControlType,
    pub label: String,
    /// One of a fixed list of names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// For `select` and `multi_select`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<Choice>,
    /// For `slider`, like `max` and `step`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<f64>)]
    pub min: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<f64>)]
    pub max: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<f64>)]
    pub step: Option<Number>,
    /// Absent while it isn't known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

/// The controls a device registers with.
pub fn parse(list: Option<&Value>) -> Result<Vec<Control>, Bad> {
    let message = json!({ "controls": list });
    let mut controls: Vec<Control> = Vec::new();
    for f in Fields::new(String::new(), &message)?.list("controls", MAX_CONTROLS)? {
        let control = Control::read(&f)?;
        if controls.iter().any(|c| c.id == control.id) {
            return Err(f.bad("id", "is used twice"));
        }
        controls.push(control);
    }
    Ok(controls)
}

/// The controls with the values the plugin last reported.
pub fn with_values(controls: &[Control], values: &HashMap<String, Value>) -> Vec<Control> {
    controls.iter().map(|c| Control { value: values.get(&c.id).and_then(|v| c.reported(v)), ..c.clone() }).collect()
}

/// The args of a `control` command as the plugin gets them, or why it doesn't.
pub fn command(controls: &[Control], args: &Value) -> Result<Value, &'static str> {
    let id = args["id"].as_str().unwrap_or_default();
    let control = controls.iter().find(|c| c.id == id).ok_or("unsupported")?;
    match (control.kind, &args["value"]) {
        (ControlType::Button, Value::Null) => Ok(json!({ "id": id })),
        (ControlType::Button, _) => Err("invalid"),
        (_, value) => control.check(value).map(|value| json!({ "id": id, "value": value })).ok_or("invalid"),
    }
}

impl Control {
    fn read(f: &Fields) -> Result<Control, Bad> {
        use ControlType::*;
        let kind = f.one_of("type", "select, toggle, slider, multi_select and button")?;
        let options = if matches!(kind, Select | MultiSelect) { f.options()? } else { Vec::new() };
        // A group can have nobody to join yet.
        if kind == Select && options.is_empty() {
            return Err(f.bad("options", "at least one is required"));
        }
        let (mut min, mut max, mut step) = Default::default();
        if kind == Slider {
            (min, max, step) = f.range()?;
            for (name, value) in [("min", &min), ("max", &max)] {
                if value.is_none() {
                    return Err(f.bad(name, "is required"));
                }
            }
            step = step.or_else(|| Some(1.into()));
            if !within(&step.clone().unwrap(), None, max.as_ref().zip(min.as_ref()).and_then(|(a, b)| Number::from_f64(a.as_f64()? - b.as_f64()?)).as_ref()) {
                return Err(f.bad("step", "is required when min and max are less than 1 apart"));
            }
        }
        Ok(Control { id: f.id("id")?, kind, label: f.label()?, icon: f.icon()?, options, min, max, step, value: None })
    }

    fn has(&self, option: &Value) -> bool {
        self.options.iter().any(|o| *option == *o.value)
    }

    /// A value it can have. A list has each option once.
    fn check(&self, value: &Value) -> Option<Value> {
        let ok = match (self.kind, value) {
            (ControlType::Toggle, Value::Bool(_)) => true,
            (ControlType::Slider, Value::Number(n)) => within(n, self.min.as_ref(), self.max.as_ref()),
            (ControlType::Select, option) => self.has(option),
            (ControlType::MultiSelect, Value::Array(list)) => return list.iter().all(|o| self.has(o)).then(|| self.picked(list)),
            _ => false,
        };
        ok.then(|| value.clone())
    }

    fn picked(&self, list: &[Value]) -> Value {
        self.options.iter().filter(|o| list.iter().any(|v| *v == *o.value)).map(|o| Value::from(o.value.as_str())).collect()
    }

    /// What the plugin says it is, if that makes sense.
    fn reported(&self, value: &Value) -> Option<Value> {
        match (self.kind, value) {
            // Without a player that just went away.
            (ControlType::MultiSelect, Value::Array(list)) => Some(self.picked(list)),
            _ => self.check(value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<Control> {
        let ab = json!([{ "value": "a", "label": "A" }, { "value": "b", "label": "B" }]);
        parse(Some(&json!([
            { "id": "source", "type": "select", "label": "So\u{202e}urce", "icon": "tv", "options": ab, "value": "a" },
            { "id": "night", "type": "toggle", "label": "Night", "icon": "moon" },
            { "id": "bass", "type": "slider", "label": "Bass", "min": -10, "max": 10 },
            { "id": "group", "type": "multi_select", "label": "Group", "options": ab },
            { "id": "chime", "type": "button", "label": "Find" }
        ])))
        .unwrap()
    }

    #[test]
    fn controls_are_cleaned_and_filled_in() {
        let c = all();
        assert_eq!(serde_json::to_value(&c[1]).unwrap(), json!({ "id": "night", "type": "toggle", "label": "Night", "icon": "plug" }));
        assert_eq!(serde_json::to_value(&c[2]).unwrap(), json!({ "id": "bass", "type": "slider", "label": "Bass", "min": -10, "max": 10, "step": 1 }));
        assert_eq!((c[0].label.as_str(), &c[0].value), ("Source", &None), "a value is only reported");
        assert!(parse(None).unwrap().is_empty());
    }

    #[test]
    fn mistakes_name_their_field() {
        let one = |extra: Value| {
            let mut c = json!({ "id": "c", "type": "toggle", "label": "L" });
            c.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            json!([c])
        };
        let many: Vec<_> = (0..=MAX_CONTROLS).map(|i| json!({ "id": i.to_string(), "type": "button", "label": "L" })).collect();
        assert!(parse(Some(&json!(many[1..]))).is_ok());
        for (list, field) in [
            (json!("x"), "controls"),
            (json!(many), "controls"),
            (json!([5]), "controls[0]"),
            (json!([many[1], many[1]]), "controls[1].id"),
            (one(json!({ "id": "A B" })), "controls[0].id"),
            (one(json!({ "type": "knob" })), "controls[0].type"),
            (one(json!({ "label": "x".repeat(61) })), "controls[0].label"),
            (one(json!({ "type": "slider", "max": 1 })), "controls[0].min"),
            (one(json!({ "type": "slider", "min": 1 })), "controls[0].max"),
            (one(json!({ "type": "slider", "min": 2, "max": 1 })), "controls[0].max"),
            (one(json!({ "type": "slider", "min": 0, "max": 0.5 })), "controls[0].step"),
            (one(json!({ "type": "slider", "min": 0, "max": 5, "step": -1 })), "controls[0].step"),
            (one(json!({ "type": "select" })), "controls[0].options"),
            (one(json!({ "type": "multi_select", "options": [{ "value": 1, "label": "x" }] })), "controls[0].options[0].value"),
        ] {
            let Err(Bad(problem)) = parse(Some(&list)) else { panic!("accepted {list}") };
            assert!(problem.starts_with(&format!("{field}: ")), "{field}: {problem}");
        }
    }

    #[test]
    fn only_what_a_control_can_do_is_passed_on() {
        let c = all();
        let ask = |id: &str, value: Value| command(&c, &json!({ "id": id, "value": value, "extra": 1 }));
        assert_eq!(ask("bass", json!(-10)), Ok(json!({ "id": "bass", "value": -10 })));
        assert_eq!(ask("night", json!(true)), Ok(json!({ "id": "night", "value": true })));
        assert_eq!(ask("source", json!("b")), Ok(json!({ "id": "source", "value": "b" })));
        assert_eq!(ask("group", json!(["b", "a", "b"])), Ok(json!({ "id": "group", "value": ["a", "b"] })));
        assert_eq!(ask("group", json!([])), Ok(json!({ "id": "group", "value": [] })));
        assert_eq!(command(&c, &json!({ "id": "chime" })), Ok(json!({ "id": "chime" })));
        for (id, value) in [
            ("bass", json!(10.01)),
            ("bass", json!("4")),
            ("bass", Value::Null),
            ("night", json!(1)),
            ("source", json!("c")),
            ("source", json!(["a"])),
            ("group", json!(["a", "c"])),
            ("group", json!("a")),
            ("chime", json!(true)),
        ] {
            assert_eq!(ask(id, value.clone()), Err("invalid"), "{id} {value}");
        }
        assert_eq!(ask("treble", json!(1)), Err("unsupported"));
        assert_eq!(command(&c, &Value::Null), Err("unsupported"));
    }

    #[test]
    fn a_reported_value_shows_only_if_it_fits() {
        let values = HashMap::from([("bass", json!(99)), ("night", json!(true)), ("group", json!(["b", "gone"])), ("chime", json!(1)), ("other", json!(1))].map(|(k, v)| (k.to_string(), v)));
        let shown: Vec<_> = with_values(&all(), &values).into_iter().map(|c| c.value).collect();
        assert_eq!(shown, [None, Some(json!(true)), None, Some(json!(["b"])), None]);
    }
}
