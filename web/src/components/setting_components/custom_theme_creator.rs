//! Settings: make a theme from your own colors.

use super::ui::{field, say_failed, use_account};
use crate::requests::setting_reqs::{call_create_custom_theme, CreateCustomThemeRequest};
use crate::components::i18n::use_translation;
use wasm_bindgen_futures::spawn_local;
use web_sys::HtmlInputElement;
use yew::prelude::*;

struct ColorField {
    label: &'static str,
    key: &'static str,
}

const COLOR_FIELDS: &[ColorField] = &[
    ColorField { label: "Background",           key: "background_color" },
    ColorField { label: "Secondary Background", key: "secondary_background" },
    ColorField { label: "Container Background", key: "container_background" },
    ColorField { label: "Button",               key: "button_color" },
    ColorField { label: "Container Button",     key: "container_button_color" },
    ColorField { label: "Button Text",          key: "button_text_color" },
    ColorField { label: "Text",                 key: "text_color" },
    ColorField { label: "Secondary Text",       key: "text_secondary_color" },
    ColorField { label: "Border",               key: "border_color" },
    ColorField { label: "Accent",               key: "accent_color" },
    ColorField { label: "Progress Bar",         key: "prog_bar_color" },
    ColorField { label: "Standout",             key: "standout_color" },
    ColorField { label: "Hover",                key: "hover_color" },
    ColorField { label: "Link",                 key: "link_color" },
    ColorField { label: "Thumb / Scrollbar",    key: "thumb_color" },
    ColorField { label: "Unfilled",             key: "unfilled_color" },
    ColorField { label: "Checkbox",             key: "check_box_color" },
    ColorField { label: "Bonus",                key: "bonus_color" },
    ColorField { label: "Error",                key: "error_color" },
];

// Nordic defaults
const DEFAULTS: &[(&str, &str)] = &[
    ("background_color",      "#3C4252"),
    ("secondary_background",  "#2e3440"),
    ("container_background",  "#2b2f3a"),
    ("button_color",          "#3e4555"),
    ("container_button_color","#3C4252"),
    ("button_text_color",     "#f6f5f4"),
    ("text_color",            "#f6f5f4"),
    ("text_secondary_color",  "#f6f5f4"),
    ("border_color",          "#000000"),
    ("accent_color",          "#6d747f"),
    ("prog_bar_color",        "#3550af"),
    ("standout_color",        "#6e8e92"),
    ("hover_color",           "#5d80aa"),
    ("link_color",            "#5d80aa"),
    ("thumb_color",           "#3550af"),
    ("unfilled_color",        "#d4d6d7"),
    ("check_box_color",       "#ffffff"),
    ("bonus_color",           "#000000"),
    ("error_color",           "#ff0000"),
];

fn default_for(key: &str) -> &'static str {
    DEFAULTS.iter().find(|(k, _)| *k == key).map(|(_, v)| *v).unwrap_or("#000000")
}

#[derive(Properties, PartialEq)]
pub struct CustomThemeCreatorProps {
    pub on_created: Callback<()>,
}

#[function_component(CustomThemeCreator)]
pub fn custom_theme_creator(props: &CustomThemeCreatorProps) -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let name = use_state(String::new);
    // One for each of COLOR_FIELDS, in its order.
    let colors = use_state(default_colors);
    let saving = use_state(|| false);

    let onsubmit = {
        let (name, colors, saving, on_created) = (name.clone(), colors.clone(), saving.clone(), props.on_created.clone());
        let failed = i18n.t("custom_theme_creator.create_failed");
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            let theme_name = name.trim().to_string();
            let Some((server, key, user_id)) = account.clone().filter(|_| !theme_name.is_empty() && !*saving) else { return };
            let color = |field: &str| color_of(&colors, field);
            let request = CreateCustomThemeRequest {
                user_id,
                name: theme_name,
                background_color: color("background_color"),
                secondary_background: color("secondary_background"),
                container_background: color("container_background"),
                button_color: color("button_color"),
                container_button_color: color("container_button_color"),
                button_text_color: color("button_text_color"),
                text_color: color("text_color"),
                text_secondary_color: color("text_secondary_color"),
                border_color: color("border_color"),
                accent_color: color("accent_color"),
                prog_bar_color: color("prog_bar_color"),
                standout_color: color("standout_color"),
                hover_color: color("hover_color"),
                link_color: color("link_color"),
                thumb_color: color("thumb_color"),
                unfilled_color: color("unfilled_color"),
                check_box_color: color("check_box_color"),
                bonus_color: color("bonus_color"),
                error_color: color("error_color"),
            };
            let (name, colors, saving) = (name.clone(), colors.clone(), saving.clone());
            let (on_created, failed) = (on_created.clone(), failed.clone());
            saving.set(true);
            spawn_local(async move {
                match call_create_custom_theme(&server, &key, &request).await {
                    Ok(_) => {
                        name.set(String::new());
                        colors.set(default_colors());
                        on_created.emit(());
                    }
                    Err(e) => say_failed(&failed, e),
                }
                saving.set(false);
            });
        })
    };
    let on_name = {
        let name = name.clone();
        Callback::from(move |e: InputEvent| name.set(e.target_unchecked_into::<HtmlInputElement>().value()))
    };
    let swatch = |field: &str| html! { <span style={format!("background-color:{};", color_of(&colors, field))}></span> };
    html! {
        <form class="st-form" {onsubmit}>
            <div class="st-theme-name">
                { field(i18n.t("custom_theme_creator.theme_name"), None, None, html! {
                    <input type="text" class="input" maxlength="255" value={(*name).clone()} oninput={on_name} />
                }) }
                <div class="st-theme-preview" style={format!("background-color:{};color:{};",
                    color_of(&colors, "background_color"), color_of(&colors, "text_color"))}>
                    <strong>{ if name.trim().is_empty() { i18n.t("custom_theme_creator.my_theme") } else { (*name).clone() } }</strong>
                    <div>{ swatch("prog_bar_color") }{ swatch("standout_color") }</div>
                </div>
            </div>
            <div class="st-colors">
                { for COLOR_FIELDS.iter().zip(colors.iter()).enumerate().map(|(index, (color, value))| {
                    let onchange = {
                        let colors = colors.clone();
                        Callback::from(move |e: Event| {
                            let mut next = (*colors).clone();
                            next[index] = e.target_unchecked_into::<HtmlInputElement>().value();
                            colors.set(next);
                        })
                    };
                    html! {
                        <label>
                            <input type="color" value={value.clone()} {onchange} />
                            <span>{ color.label }</span>
                            <span class="st-mono">{ value }</span>
                        </label>
                    }
                }) }
            </div>
            <button type="submit" class="pm-btn pm-btn--primary st-submit" disabled={*saving || name.trim().is_empty()}>
                if *saving { <span class="pm-spinner"></span> } else { <i class="ph ph-plus"></i> }
                { i18n.t("custom_theme_creator.create_theme") }
            </button>
        </form>
    }
}

fn default_colors() -> Vec<String> {
    COLOR_FIELDS.iter().map(|field| default_for(field.key).to_string()).collect()
}

fn color_of(colors: &[String], key: &str) -> String {
    COLOR_FIELDS.iter().position(|field| field.key == key).map(|i| colors[i].clone()).unwrap_or_default()
}
