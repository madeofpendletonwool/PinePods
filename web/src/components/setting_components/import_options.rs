use super::ui::{heading, row};
use crate::components::context::{AppState, NotificationState, PageLoadState};
use crate::components::gen_funcs::parse_opml;
use gloo::timers::callback::Interval;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{FileReader, HtmlInputElement};
use yew::prelude::*;
use yewdux::prelude::*;
use crate::components::i18n::use_translation;
// use wasm_bindgen::JsValue;
use crate::requests::setting_reqs::{call_podcast_opml_import, fetch_import_progress};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::JsValue;

#[derive(Clone, Debug)]
struct PodcastToImport {
    title: String,
    xml_url: String,
    selected: bool,
}

#[function_component(ImportOptions)]
pub fn import_options() -> Html {
    let (i18n, _) = use_translation();
    let (state, _dispatch) = use_store::<AppState>();
    let user_id = state.user_details.as_ref().map(|ud| ud.UserID.clone());
    let server_name = state.auth_details.as_ref().map(|ud| ud.server_name.clone());
    let api_key = state.auth_details.as_ref().map(|ud| ud.api_key.clone());
    let import_pods = use_state(|| Vec::new());
    let show_verification = use_state(|| false);
    let import_progress = use_state(|| 0);
    let total_podcasts = use_state(|| 0);
    let current_podcast = use_state(String::default);

    // An OPML file dropped on the desktop app's window.
    let dropped_opml = use_selector(|s: &crate::desktop::DesktopState| s.opml.clone());
    {
        let import_pods = import_pods.clone();
        let show_verification = show_verification.clone();
        use_effect_with((*dropped_opml).clone(), move |opml| {
            if let Some(text) = opml {
                Dispatch::<crate::desktop::DesktopState>::global().reduce_mut(|s| s.opml = None);
                import_pods.set(
                    parse_opml(text)
                        .into_iter()
                        .map(|(title, xml_url)| PodcastToImport { title, xml_url, selected: true })
                        .collect(),
                );
                show_verification.set(true);
            }
            || ()
        });
    }

    // Capture all i18n strings at function start to avoid borrow checker issues
    let i18n_import_tip = i18n.t("import_options.import_tip").to_string();
    let i18n_choose_file = i18n.t("import_options.choose_file").to_string();
    let i18n_import_verification_text = i18n.t("import_options.import_verification_text").to_string();
    let i18n_opml_file = i18n.t("import_options.opml_file");
    let i18n_import_found = i18n.t("import_options.found");
    let i18n_import_count = i18n.t("import_options.import_count");
    let i18n_import_progress = i18n.t("import_options.import_progress").to_string();
    let i18n_currently_importing = i18n.t("import_options.currently_importing").to_string();

    let onchange = {
        let import_pods = import_pods.clone();
        let show_verification = show_verification.clone();
        Callback::from(move |e: Event| {
            // let server_name = server_name.clone();
            let show_verification = show_verification.clone();
            let import_pods = import_pods.clone();
            let file_list = e.target_unchecked_into::<HtmlInputElement>().files();
            if let Some(files) = file_list {
                if let Some(file) = files.get(0) {
                    let reader = FileReader::new().unwrap();
                    let onload = Closure::wrap(Box::new(move |e: ProgressEvent| {
                        let reader: FileReader = e.target().unwrap().dyn_into().unwrap();
                        if let Ok(text) = reader.result() {
                            let text = text.as_string().unwrap();
                            let import_data: Vec<PodcastToImport> = parse_opml(&text)
                                .into_iter()
                                .map(|(title, xml_url)| PodcastToImport {
                                    title,
                                    xml_url,
                                    selected: true,
                                })
                                .collect();
                            import_pods.set(import_data);
                            show_verification.set(true);
                        }
                    }) as Box<dyn FnMut(_)>);
                    reader.set_onload(Some(onload.as_ref().unchecked_ref()));
                    reader.read_as_text(&file).unwrap();
                    onload.forget(); // This is necessary to avoid the closure being cleaned up
                }
            }
        })
    };

    let dispatch_wasm = _dispatch.clone();

    let on_confirm = {
        let import_pods = import_pods.clone();
        let server_name = server_name.clone();
        let api_key = api_key.clone();
        let user_id = user_id.clone();
        let import_progress = import_progress.clone();
        let total_podcasts = total_podcasts.clone();
        let current_podcast = current_podcast.clone();
        let dispatch_wasm_conf = dispatch_wasm.clone();

        Callback::from(move |_| {
            let dispatch_wasm_call = dispatch_wasm_conf.clone();
            Dispatch::<PageLoadState>::global().reduce_mut(|state| state.is_loading = Some(true));
            let selected_podcasts: Vec<String> = (*import_pods)
                .iter()
                .filter(|podcast| podcast.selected)
                .map(|podcast| podcast.xml_url.clone())
                .collect();

            total_podcasts.set(selected_podcasts.len());

            // Use pre-captured translated messages
            let success_msg = i18n.t("import_options.opml_import_completed").to_string();
            let error_msg = i18n.t("import_options.failed_to_import_opml").to_string();
            wasm_bindgen_futures::spawn_local({
                let server_name = server_name.clone();
                let api_key = api_key.clone();
                let user_id = user_id.clone();
                let import_progress = import_progress.clone();
                let current_podcast = current_podcast.clone();
                let total_podcasts = total_podcasts.clone();

                async move {
                    if let (Some(server_name), Some(api_key), Some(user_id)) =
                        (server_name.clone(), api_key.clone(), user_id)
                    {
                        match call_podcast_opml_import(
                            &server_name,
                            &Some(api_key.clone().unwrap()),
                            user_id,
                            selected_podcasts.clone(),
                        )
                        .await
                        {
                            Ok(_) => {
                                let interval: Rc<RefCell<Option<Interval>>> =
                                    Rc::new(RefCell::new(None));
                                let interval_clone = interval.clone();

                                let success_msg_clone = success_msg.clone();
                                let callback = Closure::wrap(Box::new(move || {
                                    let _dispatch_wasm = dispatch_wasm_call.clone();
                                    let server_name = server_name.clone();
                                    let api_key = api_key.clone();
                                    let user_id = user_id;
                                    let import_progress = import_progress.clone();
                                    let current_podcast = current_podcast.clone();
                                    let total_podcasts = total_podcasts.clone();
                                    let interval = interval_clone.clone();
                                    let success_msg_callback = success_msg_clone.clone();
                                    wasm_bindgen_futures::spawn_local(async move {
                                        match fetch_import_progress(&server_name, &api_key, user_id)
                                            .await
                                        {
                                            Ok((current, total, podcast)) => {
                                                import_progress.set(current);
                                                total_podcasts.set(total as usize);
                                                current_podcast.set(podcast);
                                                if current >= total {
                                                    // Import is complete, stop polling
                                                    if let Some(interval) =
                                                        interval.borrow_mut().take()
                                                    {
                                                        interval.cancel();
                                                    }
                                                    Dispatch::<PageLoadState>::global().reduce_mut(|state| {
                                                        state.is_loading = Some(false)
                                                    });
                                                    Dispatch::<NotificationState>::global().reduce_mut(|audio_state| {
                                                        audio_state.info_message = Option::from(success_msg_callback)
                                                    });
                                                }
                                            }
                                            Err(e) => {
                                                web_sys::console::log_1(&JsValue::from_str(
                                                    "progress failed",
                                                ));
                                                log::error!(
                                                    "Failed to fetch import progress: {:?}",
                                                    e
                                                );
                                            }
                                        }
                                    });
                                })
                                    as Box<dyn Fn()>);

                                interval.borrow_mut().replace(Interval::new(5000, move || {
                                    callback
                                        .as_ref()
                                        .unchecked_ref::<js_sys::Function>()
                                        .call0(&JsValue::NULL)
                                        .unwrap();
                                    // Return () explicitly
                                    ()
                                }));
                            }
                            Err(e) => {
                                log::error!("Failed to import OPML: {:?}", e);
                                Dispatch::<PageLoadState>::global().reduce_mut(|state| {
                                    state.is_loading = Some(false);
                                });
                                Dispatch::<NotificationState>::global().reduce_mut(|state| {
                                    state.info_message = Option::from(error_msg);
                                });
                            }
                        }
                    }
                }
            });
        })
    };

    let toggle = |index: usize| {
        let import_pods = import_pods.clone();
        Callback::from(move |_: Event| {
            let mut pods = (*import_pods).clone();
            pods[index].selected = !pods[index].selected;
            import_pods.set(pods);
        })
    };
    let chosen = import_pods.iter().filter(|p| p.selected).count();
    let importing = *total_podcasts > 0 && *import_progress < *total_podcasts as i32;
    let percent = *import_progress * 100 / (*total_podcasts).max(1) as i32;
    html! {
        <>
            { row(i18n_opml_file, Some(i18n_import_tip), html! {
                <label class="st-file">
                    <i class="ph ph-upload-simple"></i>
                    <span>{ i18n_choose_file }</span>
                    <input id="fileInput" type="file" accept=".opml,.xml" {onchange} />
                </label>
            }) }
            if *show_verification {
                { heading(i18n_import_found.replace("{count}", &import_pods.len().to_string()), Some(i18n_import_verification_text), html! {
                    <button type="button" class="pm-btn pm-btn--sm pm-btn--primary" onclick={on_confirm} disabled={importing || chosen == 0}>
                        <i class="ph ph-plus"></i>{ i18n_import_count.replace("{count}", &chosen.to_string()) }
                    </button>
                }) }
                if importing {
                    <div class="st-form">
                        <div>
                            <div class="st-item-title">{ format!("{i18n_import_progress} · {}/{}", *import_progress, *total_podcasts) }</div>
                            <span class="st-item-about">{ format!("{i18n_currently_importing}{}", *current_podcast) }</span>
                            <div class="st-progress"><div style={format!("width:{percent}%")}></div></div>
                        </div>
                    </div>
                }
                <div class="st-list st-list--scroll import-list">
                    { for import_pods.iter().enumerate().map(|(index, podcast)| html! {
                        <label class="st-item st-item--pick">
                            <input type="checkbox" checked={podcast.selected} disabled={importing} onchange={toggle(index)} />
                            <span class="st-item-text">
                                <span class="st-item-title">{ &podcast.title }</span>
                                <span class="st-item-about st-one-line">{ &podcast.xml_url }</span>
                            </span>
                        </label>
                    }) }
                </div>
            }
        </>
    }
}
