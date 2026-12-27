use crate::components::context::{AppState, NotificationState};
use crate::components::gen_funcs::format_error_message;
use crate::components::i18n::use_translation;
use crate::components::theme::{self, is_dark, Look, DEFAULT_LIGHT_THEME, DEFAULT_THEME};
use crate::components::theme_palettes::{Theme, THEMES};
use crate::requests::setting_reqs::{
    call_delete_custom_theme, call_get_custom_themes, call_get_theme, call_set_theme,
    call_update_theme_settings, CustomTheme, DeleteCustomThemeRequest, SetThemeRequest, ThemeSettings,
    UpdateThemeSettingsRequest,
};
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yewdux::prelude::*;

#[derive(Properties, PartialEq)]
pub struct ThemeOptionsProps {
    #[prop_or_default]
    pub refresh_trigger: u32,
}

/// Which of the three choices a picker sets.
#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Fixed,
    Light,
    Dark,
}

fn report(prefix: &'static str, result: Result<(), anyhow::Error>) {
    if let Err(e) = result {
        let formatted = format_error_message(&e.to_string());
        Dispatch::<NotificationState>::global()
            .reduce_mut(|s| s.error_message = Some(format!("{prefix}: {formatted}")));
    }
}

#[function_component(ThemeOptions)]
pub fn theme(props: &ThemeOptionsProps) -> Html {
    let (i18n, _) = use_translation();
    let account = use_selector(|s: &AppState| {
        let auth = s.auth_details.as_ref()?;
        Some((auth.server_name.clone(), auth.api_key.clone()?, s.user_details.as_ref()?.UserID))
    });
    let settings = use_state(|| theme::cached().map(|c| c.settings).unwrap_or_default());
    let loading = use_state(|| true);
    let custom_themes = use_state(Vec::<CustomTheme>::new);

    // Another device may have changed the choice, so ask the server first.
    {
        let settings = settings.clone();
        let loading = loading.clone();
        // The account arrives after the page when it's opened directly.
        use_effect_with(account.clone(), move |account| {
            if let Some((server_name, api_key, user_id)) = (**account).clone() {
                spawn_local(async move {
                    match call_get_theme(server_name, api_key, &user_id).await {
                        Ok(found) => {
                            let local = theme::cached().map(|c| c.settings);
                            settings.set(found.or_local(local.as_ref()));
                        }
                        Err(e) => web_sys::console::log_1(&format!("Error fetching theme: {e:?}").into()),
                    }
                    loading.set(false);
                });
            }
        });
    }

    // Fetch custom themes on mount and whenever refresh_trigger changes
    {
        let custom_themes = custom_themes.clone();
        use_effect_with((props.refresh_trigger, account.clone()), move |(_, account)| {
            if let Some((server_name, api_key, user_id)) = (**account).clone() {
                spawn_local(async move {
                    match call_get_custom_themes(&server_name, &api_key, user_id).await {
                        Ok(themes) => custom_themes.set(themes),
                        Err(e) => web_sys::console::log_1(&format!("Error fetching custom themes: {e:?}").into()),
                    }
                });
            }
        });
    }

    // Draw a new choice, remember it, and send what changed to the server.
    let save = {
        let settings = settings.clone();
        let account = account.clone();
        let custom_themes = custom_themes.clone();
        Callback::from(move |next: ThemeSettings| {
            let before = (*settings).clone();
            theme::apply(next.clone(), &custom_themes);
            settings.set(next.clone());
            let Some((server_name, api_key, user_id)) = (*account).clone() else { return };
            spawn_local(async move {
                if next.theme != before.theme {
                    let request = SetThemeRequest { user_id, new_theme: next.theme.clone() };
                    let sent = call_set_theme(&Some(server_name.clone()), &Some(api_key.clone()), &request).await;
                    report("Failed to update theme", sent.map(|_| ()));
                }
                let changed = |old: &Option<String>, new: &Option<String>| new.clone().filter(|_| old != new);
                let request = UpdateThemeSettingsRequest {
                    user_id,
                    match_system: next.match_system.filter(|_| next.match_system != before.match_system),
                    light_theme: changed(&before.light_theme, &next.light_theme),
                    dark_theme: changed(&before.dark_theme, &next.dark_theme),
                };
                if request != (UpdateThemeSettingsRequest { user_id, ..Default::default() }) {
                    report(
                        "Failed to update theme",
                        call_update_theme_settings(&server_name, &api_key, &request).await,
                    );
                }
            });
        })
    };

    let look = |name: &str| -> Option<Look> {
        theme::builtin(name)
            .map(Look::from)
            .or_else(|| custom_themes.iter().find(|c| c.name == name).map(Look::from))
    };
    let fixed = look(&settings.theme)
        .unwrap_or_else(|| Look::from(theme::builtin(DEFAULT_THEME).expect("a built-in theme")));

    let on_match_system = {
        let settings = settings.clone();
        let save = save.clone();
        let fixed = fixed.clone();
        Callback::from(move |e: Event| {
            let on = e.target_unchecked_into::<web_sys::HtmlInputElement>().checked();
            let mut next = (*settings).clone();
            next.match_system = Some(on);
            if on {
                // Settle both themes now, so every device shows the same two.
                next.light_theme = Some(next.light_or_default(&fixed));
                next.dark_theme = Some(next.dark_or_default(&fixed));
            }
            save.emit(next);
        })
    };

    let on_select = {
        let settings = settings.clone();
        let save = save.clone();
        Callback::from(move |(slot, name): (Slot, String)| {
            let mut next = (*settings).clone();
            match slot {
                Slot::Fixed => next.theme = name,
                Slot::Light => next.light_theme = Some(name),
                Slot::Dark => next.dark_theme = Some(name),
            }
            save.emit(next);
        })
    };

    let on_delete = {
        let custom_themes = custom_themes.clone();
        let settings = settings.clone();
        let account = account.clone();
        Callback::from(move |(theme_id, name): (i32, String)| {
            custom_themes.set(custom_themes.iter().filter(|t| t.themeid != theme_id).cloned().collect());

            // Wherever the deleted theme was chosen, go back to a built-in one.
            let mut next = (*settings).clone();
            if next.theme == name {
                next.theme = DEFAULT_THEME.to_string();
            }
            if next.light_theme.as_ref() == Some(&name) {
                next.light_theme = Some(DEFAULT_LIGHT_THEME.to_string());
            }
            if next.dark_theme.as_ref() == Some(&name) {
                next.dark_theme = Some(DEFAULT_THEME.to_string());
            }
            if next != *settings {
                save.emit(next);
            }

            if let Some((server_name, api_key, user_id)) = (*account).clone() {
                let request = DeleteCustomThemeRequest { user_id, theme_id };
                spawn_local(async move {
                    let sent = call_delete_custom_theme(&server_name, &api_key, &request).await;
                    report("Failed to delete theme", sent.map(|_| ()));
                });
            }
        })
    };

    if *loading {
        return html! {
            <div class="p-6 flex justify-center">
                <div class="animate-spin rounded-full h-8 w-8 border-b-2 border-gray-500"></div>
            </div>
        };
    }

    let match_system = settings.matches_system();
    let picker = |slot: Slot, current: String| {
        let on_select = on_select.clone();
        html! {
            <ThemePicker
                {slot}
                {current}
                custom_themes={(*custom_themes).clone()}
                on_select={Callback::from(move |name| on_select.emit((slot, name)))}
                on_delete={on_delete.clone()}
            />
        }
    };

    html! {
        <>
            <div class="px-6 pt-2">
            <div class="settings-row">
                <div>
                    <div class="settings-row-label">{ i18n.t("theme_options.match_system") }</div>
                    <div class="settings-row-desc">{ i18n.t("theme_options.match_system_description") }</div>
                </div>
                <div class="settings-row-control">
                    <label class="toggle">
                        <input
                            type="checkbox"
                            checked={match_system}
                            aria-label={i18n.t("theme_options.match_system")}
                            onchange={on_match_system}
                        />
                        <span class="toggle-track"><span class="toggle-thumb"></span></span>
                    </label>
                </div>
            </div>
            </div>
            if match_system {
                <div class="theme-mode-label"><i class="ph ph-sun"></i>{ i18n.t("theme_options.light_theme") }</div>
                { picker(Slot::Light, settings.light_or_default(&fixed)) }
                <div class="theme-mode-label"><i class="ph ph-moon"></i>{ i18n.t("theme_options.dark_theme") }</div>
                { picker(Slot::Dark, settings.dark_or_default(&fixed)) }
            } else {
                { picker(Slot::Fixed, settings.theme.clone()) }
            }
        </>
    }
}

#[derive(Properties, PartialEq)]
struct ThemePickerProps {
    slot: Slot,
    current: String,
    custom_themes: Vec<CustomTheme>,
    on_select: Callback<String>,
    on_delete: Callback<(i32, String)>,
}

/// The theme cards for one choice; the light and dark choices only offer matching themes.
#[function_component(ThemePicker)]
fn theme_picker(props: &ThemePickerProps) -> Html {
    let (i18n, _) = use_translation();
    let expanded = use_state(|| false);
    let slot = props.slot;
    let offered = move |dark: bool| match slot {
        Slot::Fixed => true,
        Slot::Light => !dark,
        Slot::Dark => dark,
    };

    // Shuffled once so the "show more" section doesn't reshuffle on every pick.
    let shuffled = use_memo(slot, move |_| {
        let mut themes: Vec<&'static Theme> = THEMES.iter().filter(|t| offered(t.dark)).collect();
        for i in (1..themes.len()).rev() {
            themes.swap(i, (js_sys::Math::random() * (i + 1) as f64) as usize);
        }
        themes
    });

    // Current theme first, then the rest in shuffled order.
    let mut ordered = (*shuffled).clone();
    ordered.sort_by_key(|t| t.name != props.current);
    let hidden = ordered.split_off(ordered.len().min(3));
    let cards = |themes: &[&Theme]| -> Html {
        themes.iter().map(|t| theme_card(t, &props.current, props.on_select.clone())).collect()
    };
    let custom_cards: Vec<Html> = props
        .custom_themes
        .iter()
        .filter(|c| offered(is_dark(&c.background_color)))
        .map(|c| custom_theme_card(c, &props.current, props.on_select.clone(), props.on_delete.clone()))
        .collect();
    let on_toggle_expand = {
        let expanded = expanded.clone();
        Callback::from(move |_: MouseEvent| expanded.set(!*expanded))
    };

    html! {
        <div class="p-6 space-y-4">
            <div class="theme-card-grid">{ cards(&ordered) }</div>
            <button class="btn btn-secondary" style="width:100%; padding:6px 12px;" onclick={on_toggle_expand}>
                if *expanded {
                    <i class="ph ph-caret-up"></i>
                    { i18n.t("theme_options.show_fewer") }
                } else {
                    <i class="ph ph-caret-down"></i>
                    { i18n.t("theme_options.show_more").replace("{count}", &hidden.len().to_string()) }
                }
            </button>
            if *expanded {
                <div class="theme-expanded-grid">{ cards(&hidden) }</div>
            }
            if !custom_cards.is_empty() {
                <div class="custom-themes-divider">
                    <span>{ i18n.t("theme_options.my_themes") }</span>
                </div>
                <div class="theme-card-grid">{ custom_cards }</div>
            }
        </div>
    }
}

fn theme_card(t: &Theme, current: &str, on_select: Callback<String>) -> Html {
    let is_selected = t.name == current;
    let name = t.name.to_string();

    let shadow = if is_selected {
        format!("0 0 0 2px {}, 0 1px 4px rgba(0,0,0,.25)", t.swatch1)
    } else {
        "0 1px 2px rgba(0,0,0,.2)".to_string()
    };

    let card_style = format!(
        "background-color:{};border-radius:10px;padding:12px;min-height:74px;\
         position:relative;cursor:pointer;box-shadow:{};",
        t.vars[0].1, shadow
    );

    html! {
        <div
            style={card_style}
            class="theme-card-item"
            onclick={Callback::from(move |_: MouseEvent| on_select.emit(name.clone()))}
            role="button"
            tabindex="0"
        >
            if is_selected {
                <i
                    class="ph ph-check-circle"
                    style={format!("position:absolute;top:8px;right:8px;color:{};font-size:16px;", t.swatch1)}
                ></i>
            }
            <div style={format!("color:{};font-size:13px;font-weight:600;line-height:1.2;margin-bottom:6px;", t.text)}>
                {t.name}
            </div>
            <div style="display:flex;gap:4px;">
                <span style={format!("display:inline-block;width:18px;height:18px;border-radius:4px;background-color:{};", t.swatch1)}></span>
                <span style={format!("display:inline-block;width:18px;height:18px;border-radius:4px;background-color:{};opacity:0.6;", t.swatch2)}></span>
            </div>
        </div>
    }
}

fn custom_theme_card(
    ct: &CustomTheme,
    current: &str,
    on_select: Callback<String>,
    on_delete: Callback<(i32, String)>,
) -> Html {
    let is_selected = ct.name == current;
    let name = ct.name.clone();
    let name_for_delete = ct.name.clone();
    let theme_id = ct.themeid;
    let bg = ct.background_color.clone();
    let text = ct.text_color.clone();
    let swatch1 = ct.prog_bar_color.clone();
    let swatch2 = ct.standout_color.clone();

    let shadow = if is_selected {
        format!("0 0 0 2px {}, 0 1px 4px rgba(0,0,0,.25)", swatch1)
    } else {
        "0 1px 2px rgba(0,0,0,.2)".to_string()
    };

    let card_style = format!(
        "background-color:{};border-radius:10px;padding:12px;min-height:74px;\
         position:relative;cursor:pointer;box-shadow:{};",
        bg, shadow
    );

    html! {
        <div
            style={card_style}
            class="theme-card-item"
            onclick={Callback::from(move |_: MouseEvent| on_select.emit(name.clone()))}
            role="button"
            tabindex="0"
        >
            // Delete button in top-left
            <button
                class="custom-theme-delete-btn"
                title="Delete theme"
                onclick={Callback::from(move |e: MouseEvent| {
                    e.stop_propagation();
                    on_delete.emit((theme_id, name_for_delete.clone()));
                })}
            >
                <i class="ph ph-trash"></i>
            </button>

            if is_selected {
                <i
                    class="ph ph-check-circle"
                    style={format!("position:absolute;top:8px;right:8px;color:{};font-size:16px;", swatch1)}
                ></i>
            }
            <div style={format!("color:{};font-size:13px;font-weight:600;line-height:1.2;margin-bottom:6px;padding-left:20px;", text)}>
                {ct.name.clone()}
            </div>
            <div style="display:flex;gap:4px;padding-left:20px;">
                <span style={format!("display:inline-block;width:18px;height:18px;border-radius:4px;background-color:{};", swatch1)}></span>
                <span style={format!("display:inline-block;width:18px;height:18px;border-radius:4px;background-color:{};opacity:0.6;", swatch2)}></span>
            </div>
        </div>
    }
}

/// Per-browser toggle for tinting episode cards with their artwork's colours.
#[function_component(ArtAccentOption)]
pub fn art_accent_option() -> Html {
    use crate::components::art_accent::CardAppearance;
    let (i18n, _) = use_translation();
    let enabled = *yewdux::prelude::use_selector(|s: &CardAppearance| s.art_accents);
    let on_change = Callback::from(move |e: Event| {
        if let Some(input) = e.target_dyn_into::<web_sys::HtmlInputElement>() {
            CardAppearance::set_art_accents(input.checked());
        }
    });
    html! {
        <div class="settings-row">
            <div>
                <div class="settings-row-label">{ i18n.t("theme_options.art_accents") }</div>
                <div class="settings-row-desc">{ i18n.t("theme_options.art_accents_description") }</div>
            </div>
            <div class="settings-row-control">
                <label class="toggle">
                    <input type="checkbox" checked={enabled} onchange={on_change} />
                    <span class="toggle-track"><span class="toggle-thumb"></span></span>
                </label>
            </div>
        </div>
    }
}
