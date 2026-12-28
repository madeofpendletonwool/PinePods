//! Settings: scheduled and manual server backups, and the ones already made.

use super::ui::{
    empty, field, heading, icon_button, item, lead_icon, loading, options, row, say, say_failed, switch_row, use_account,
    NumberInput,
};
use crate::components::i18n::use_translation;
use crate::components::modal::{ConfirmModal, Modal, ModalSize};
use crate::requests::setting_reqs::{
    call_backup_server, call_delete_backup_file, call_get_scheduled_backup, call_list_backup_files,
    call_manual_backup_to_directory, call_schedule_backup,
};
use anyhow::Error;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::spawn_local;
use web_sys::{Blob, BlobPropertyBag, HtmlAnchorElement, HtmlInputElement, HtmlSelectElement, Url};
use yew::prelude::*;

const SCHEDULES: &[(&str, &str)] = &[
    ("0 0 */6 * * *", "every_6_hours"),
    ("0 0 */12 * * *", "every_12_hours"),
    ("0 0 2 * * *", "daily_2am"),
    ("0 0 3 * * 0", "weekly_sunday_3am"),
    ("0 0 1 1 * *", "monthly_1st_1am"),
];

/// A backup in the server's backup directory.
#[derive(Clone, PartialEq)]
pub struct BackupFile {
    pub name: String,
    size: u64,
    /// Unix seconds.
    modified: u64,
}

impl BackupFile {
    pub fn about(&self) -> String {
        let size = format!("{:.1} MB", self.size as f64 / 1024.0 / 1024.0);
        if self.modified == 0 {
            return size;
        }
        let date = js_sys::Date::new(&JsValue::from(self.modified as f64 * 1000.0));
        let when = date.to_locale_string("default", &JsValue::UNDEFINED).as_string().unwrap_or_default();
        format!("{when} · {size}")
    }
}

/// The backups on the server, and whether it runs on SQLite, which has no password to ask for.
pub async fn list_backups(server: &str, key: &str, user_id: i32) -> Result<(Vec<BackupFile>, bool), Error> {
    let found = call_list_backup_files(server, key, user_id).await?;
    let files = found.get("backup_files").and_then(|f| f.as_array()).cloned().unwrap_or_default();
    let number = |file: &serde_json::Value, field: &str| file.get(field).and_then(|n| n.as_u64()).unwrap_or(0);
    let files = files
        .iter()
        .filter_map(|file| {
            Some(BackupFile {
                name: file.get("filename")?.as_str()?.to_string(),
                size: number(file, "size"),
                modified: number(file, "modified"),
            })
        })
        .collect();
    Ok((files, found.get("database_type").and_then(|t| t.as_str()) == Some("sqlite")))
}

/// Has the browser save `content` as a file.
fn download(content: &str, name: &str) -> Result<(), JsValue> {
    let options = BlobPropertyBag::new();
    options.set_type("application/sql");
    let blob = Blob::new_with_str_sequence_and_options(&js_sys::Array::of1(&content.into()), &options)?;
    let url = Url::create_object_url_with_blob(&blob)?;
    let document = web_sys::window().and_then(|w| w.document()).ok_or(JsValue::NULL)?;
    let link: HtmlAnchorElement = document.create_element("a")?.unchecked_into();
    link.set_href(&url);
    link.set_download(name);
    link.click();
    Url::revoke_object_url(&url)
}

#[derive(Clone, PartialEq)]
struct Schedule {
    cron: String,
    enabled: bool,
    /// How many scheduled backups to keep; 0 for all.
    keep: i32,
}

#[derive(Clone, PartialEq)]
enum Open {
    Download,
    Delete(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Busy {
    Downloading,
    Creating,
    Deleting,
}

#[function_component(BackupServer)]
pub fn backup_server() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let schedule = use_state(|| None::<Schedule>);
    let files = use_state(|| None::<Vec<BackupFile>>);
    let is_sqlite = use_state(|| false);
    let password = use_state(String::new);
    let open = use_state(|| None::<Open>);
    let busy = use_state(|| None::<Busy>);
    let reload = use_state(|| 0u32);

    {
        let (schedule, failed) = (schedule.clone(), i18n.t("backup_server.failed_to_load_backup_schedule"));
        use_effect_with(account.clone(), move |account| {
            if let Some((server, key, user_id)) = account.clone() {
                spawn_local(async move {
                    match call_get_scheduled_backup(&server, &key, user_id).await {
                        Ok(found) => schedule.set(Some(Schedule {
                            cron: found.get("schedule").and_then(|v| v.as_str()).unwrap_or("0 0 2 * * *").to_string(),
                            enabled: found.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
                            keep: found.get("retention_count").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                        })),
                        Err(e) => say_failed(&failed, e),
                    }
                });
            }
        });
    }
    {
        let (files, is_sqlite) = (files.clone(), is_sqlite.clone());
        let failed = i18n.t("backup_server.failed_to_load_backups");
        use_effect_with((account.clone(), *reload), move |(account, _)| {
            if let Some((server, key, user_id)) = account.clone() {
                spawn_local(async move {
                    match list_backups(&server, &key, user_id).await {
                        Ok((found, sqlite)) => {
                            files.set(Some(found));
                            is_sqlite.set(sqlite);
                        }
                        Err(e) => {
                            say_failed(&failed, e);
                            files.set(Some(Vec::new()));
                        }
                    }
                });
            }
        });
    }

    let save_schedule = {
        let (account, schedule) = (account.clone(), schedule.clone());
        let failed = i18n.t("backup_server.failed_to_update_backup_schedule");
        Callback::from(move |wanted: Schedule| {
            let Some((server, key, user_id)) = account.clone() else { return };
            let (before, schedule, failed) = ((*schedule).clone(), schedule.clone(), failed.clone());
            schedule.set(Some(wanted.clone()));
            spawn_local(async move {
                let keep = Some(wanted.keep).filter(|keep| *keep > 0);
                if let Err(e) = call_schedule_backup(&server, &key, user_id, &wanted.cron, wanted.enabled, keep).await {
                    schedule.set(before);
                    say_failed(&failed, e);
                }
            });
        })
    };
    let on_download = {
        let (account, open, busy, password) = (account.clone(), open.clone(), busy.clone(), password.clone());
        let failed = i18n.t("backup_server.backup_error");
        Callback::from(move |_: ()| {
            let Some((server, key, _)) = account.clone().filter(|_| busy.is_none()) else { return };
            let (open, busy, password, failed) = (open.clone(), busy.clone(), password.clone(), failed.clone());
            busy.set(Some(Busy::Downloading));
            spawn_local(async move {
                match call_backup_server(&server, password.trim(), &key).await {
                    Ok(content) => {
                        if let Err(e) = download(&content, "server_backup.sql") {
                            say_failed(&failed, format!("{e:?}"));
                        }
                        password.set(String::new());
                        open.set(None);
                    }
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(None);
            });
        })
    };
    let on_create = {
        let (account, busy, files) = (account.clone(), busy.clone(), files.clone());
        let started = i18n.t("backup_server.manual_backup_started");
        let failed = i18n.t("backup_server.failed_to_start_manual_backup");
        Callback::from(move |_: MouseEvent| {
            let Some((server, key, user_id)) = account.clone().filter(|_| busy.is_none()) else { return };
            let (busy, files, started, failed) = (busy.clone(), files.clone(), started.clone(), failed.clone());
            busy.set(Some(Busy::Creating));
            spawn_local(async move {
                match call_manual_backup_to_directory(&server, &key, user_id).await {
                    Ok(answer) => {
                        let name = answer.get("filename").and_then(|f| f.as_str()).unwrap_or_default().to_string();
                        say(started.replace("{}", &name));
                        // It's made in the background: watch for the file, then read its final size.
                        let mut appeared = false;
                        for _ in 0..60 {
                            gloo_timers::future::TimeoutFuture::new(3_000).await;
                            let Ok((found, _)) = list_backups(&server, &key, user_id).await else { continue };
                            let done = appeared;
                            appeared = found.iter().any(|file| file.name == name);
                            files.set(Some(found));
                            if done {
                                break;
                            }
                        }
                    }
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(None);
            });
        })
    };
    let on_delete = {
        let (account, open, busy, reload) = (account.clone(), open.clone(), busy.clone(), reload.clone());
        let (done, failed) = (i18n.t("backup_server.backup_deleted"), i18n.t("backup_server.failed_to_delete_backup"));
        Callback::from(move |name: String| {
            let Some((server, key, user_id)) = account.clone().filter(|_| busy.is_none()) else { return };
            let (open, busy, reload, done, failed) = (open.clone(), busy.clone(), reload.clone(), done.clone(), failed.clone());
            busy.set(Some(Busy::Deleting));
            spawn_local(async move {
                match call_delete_backup_file(&server, &key, user_id, &name).await {
                    Ok(_) => say(done),
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(None);
                open.set(None);
                reload.set(*reload + 1);
            });
        })
    };

    let show = |which: Option<Open>| {
        let open = open.clone();
        Callback::from(move |_: ()| open.set(which.clone()))
    };
    let close = show(None);
    let dialog = match (*open).clone() {
        None => html! {},
        Some(Open::Delete(name)) => html! {
            <ConfirmModal title={i18n.t("backup_server.delete_backup")}
                message={Some(AttrValue::from(format!("{} {name}", i18n.t("backup_server.confirm_delete_backup"))))}
                confirm_label={i18n.t("common.delete")} cancel_label={Some(AttrValue::from(i18n.t("common.cancel")))}
                icon={Some(AttrValue::Static("ph-trash"))} danger=true busy={busy.is_some()}
                on_confirm={on_delete.reform(move |_| name.clone())} on_close={close} />
        },
        Some(Open::Download) => {
            let oninput = {
                let password = password.clone();
                Callback::from(move |e: InputEvent| password.set(e.target_unchecked_into::<HtmlInputElement>().value()))
            };
            let waiting = *busy == Some(Busy::Downloading);
            html! {
                <Modal title={i18n.t("backup_server.download_backup_file")} icon={Some(AttrValue::Static("ph-download-simple"))}
                    size={ModalSize::Sm} on_close={close.clone()} dismissible={!waiting}
                    footer={html! {
                        <>
                            <button type="button" class="pm-btn pm-btn--ghost" onclick={close.reform(|_: MouseEvent| ())}>{ i18n.t("common.cancel") }</button>
                            <button type="submit" form="backup-password" class="pm-btn pm-btn--primary" disabled={waiting || password.trim().is_empty()}>
                                if waiting { <span class="pm-spinner"></span> }
                                { i18n.t(if waiting { "backup_server.exporting" } else { "backup_server.download" }) }
                            </button>
                        </>
                    }}>
                    <form id="backup-password" class="pm-body-form" onsubmit={on_download.reform(|e: SubmitEvent| e.prevent_default())}>
                        { field(i18n.t("restore_server.database_password"), Some(i18n.t("backup_server.password_about")), None, html! {
                            <input type="password" class="input" autocomplete="off" value={(*password).clone()} {oninput} />
                        }) }
                        if waiting { <p class="pm-text">{ i18n.t("backup_server.backup_loading_message") }</p> }
                    </form>
                </Modal>
            }
        }
    };

    let scheduled = match (*schedule).clone() {
        None => loading(),
        Some(now) => {
            let on_enabled = {
                let now = now.clone();
                save_schedule.reform(move |enabled: bool| Schedule { enabled, ..now.clone() })
            };
            let on_cron = {
                let now = now.clone();
                save_schedule.reform(move |e: Event| Schedule {
                    cron: e.target_unchecked_into::<HtmlSelectElement>().value(),
                    ..now.clone()
                })
            };
            let on_keep = {
                let now = now.clone();
                save_schedule.reform(move |keep: f64| Schedule { keep: keep as i32, ..now.clone() })
            };
            let mut times: Vec<(&str, String)> =
                SCHEDULES.iter().map(|(cron, name)| (*cron, i18n.t(&format!("backup_server.{name}")))).collect();
            // One set through the API.
            if !SCHEDULES.iter().any(|(cron, _)| *cron == now.cron) {
                times.push((now.cron.as_str(), now.cron.clone()));
            }
            html! {
                <>
                    { switch_row(i18n.t("backup_server.scheduled_backups"), Some(i18n.t("backup_server.scheduled_about")), now.enabled, false, on_enabled) }
                    if now.enabled {
                        { row(i18n.t("backup_server.schedule_time"), None, html! {
                            <select class="select" aria-label={i18n.t("backup_server.schedule_time")} onchange={on_cron}>{ options(times, &now.cron) }</select>
                        }) }
                        { row(i18n.t("backup_server.retention_label"), Some(i18n.t("backup_server.retention_hint")), html! {
                            <NumberInput label={i18n.t("backup_server.retention_label")} value={now.keep as f64} min=0.0 max=1000.0 on_save={on_keep} />
                        }) }
                    }
                </>
            }
        }
    };
    // Without a password there's nothing to ask first.
    let on_download_button = if *is_sqlite { on_download } else { show(Some(Open::Download)) };
    let creating = *busy == Some(Busy::Creating);
    let actions = html! {
        <>
            <button type="button" class="pm-btn pm-btn--sm pm-btn--ghost" disabled={busy.is_some()}
                onclick={on_download_button.reform(|_: MouseEvent| ())}>
                if *busy == Some(Busy::Downloading) { <span class="pm-spinner"></span> } else { <i class="ph ph-download-simple"></i> }
                { i18n.t("backup_server.download") }
            </button>
            <button type="button" class="pm-btn pm-btn--sm" onclick={on_create} disabled={busy.is_some()}>
                if creating { <span class="pm-spinner"></span> } else { <i class="ph ph-plus"></i> }
                { i18n.t(if creating { "backup_server.creating" } else { "backup_server.create_backup" }) }
            </button>
        </>
    };
    let entry = |file: &BackupFile| {
        let onclick = show(Some(Open::Delete(file.name.clone()))).reform(|_: MouseEvent| ());
        item(lead_icon("ph-database"), html! { { &file.name } }, html! { { file.about() } },
            icon_button("ph-trash", i18n.t("backup_server.delete_backup"), false, onclick))
    };
    html! {
        <>
            { dialog }
            { scheduled }
            { heading(i18n.t("backup_server.existing_backups"), Some(i18n.t("backup_server.manual_about")), actions) }
            { match &*files {
                None => loading(),
                Some(files) if files.is_empty() => empty("ph-folder-open", i18n.t("backup_server.no_backups")),
                Some(files) => html! { <div class="st-list st-list--scroll">{ for files.iter().map(entry) }</div> },
            } }
        </>
    }
}
