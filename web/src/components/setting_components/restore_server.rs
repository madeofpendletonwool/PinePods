//! Settings: put the server back to an earlier backup.

use super::backup_server::{list_backups, BackupFile};
use super::ui::{empty, field, loading, say, say_failed, segments, use_account};
use crate::components::i18n::use_translation;
use crate::components::modal::ConfirmModal;
use crate::requests::setting_reqs::{call_restore_backup_file, call_restore_server};
use anyhow::Error;
use wasm_bindgen_futures::spawn_local;
use web_sys::{File, FormData, HtmlInputElement};
use yew::prelude::*;
use yew_router::history::{BrowserHistory, History};

#[function_component(RestoreServer)]
pub fn restore_server() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let from_server = use_state(|| true);
    let files = use_state(|| None::<Vec<BackupFile>>);
    // SQLite servers have no database password to ask for.
    let is_sqlite = use_state(|| false);
    let chosen = use_state(|| None::<String>);
    let upload = use_state(|| None::<File>);
    let password = use_state(String::new);
    let asking = use_state(|| false);
    let busy = use_state(|| false);

    {
        let (files, is_sqlite) = (files.clone(), is_sqlite.clone());
        let failed = i18n.t("restore_server.failed_to_load_backup_files");
        use_effect_with(account.clone(), move |account| {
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

    let ready = if *from_server {
        chosen.is_some()
    } else {
        upload.is_some() && (*is_sqlite || !password.trim().is_empty())
    };
    let on_restore = {
        let (asking, busy) = (asking.clone(), busy.clone());
        let (chosen, upload, password) = ((*chosen).clone().filter(|_| *from_server), (*upload).clone(), (*password).clone());
        let (started, failed) = (i18n.t("restore_server.started"), i18n.t("restore_server.failed_to_restore_server"));
        Callback::from(move |_: ()| {
            let Some((server, key, user_id)) = account.clone().filter(|_| !*busy) else { return };
            let (chosen, upload, password) = (chosen.clone(), upload.clone(), password.clone());
            let (asking, busy, started, failed) = (asking.clone(), busy.clone(), started.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                let sent = async {
                    if let Some(name) = chosen {
                        return call_restore_backup_file(&server, &key, user_id, &name).await.map(|_| ());
                    }
                    let failed = |_| Error::msg("The file can't be read");
                    let form = FormData::new().map_err(failed)?;
                    form.append_with_str("database_pass", &password).map_err(failed)?;
                    if let Some(file) = upload {
                        form.append_with_blob("backup_file", &file).map_err(failed)?;
                    }
                    call_restore_server(&server, form, &key).await.map(|_| ())
                };
                match sent.await {
                    Ok(()) => {
                        say(started);
                        // Restoring ends every session, so RestoreOverlay finds out from here that it
                        // has to wait for the server.
                        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
                            let _ = storage.set_item("pinepods_restore_active", "1");
                            let _ = storage.set_item("pinepods_restore_server", &server);
                        }
                        BrowserHistory::new().push("/sign_out");
                    }
                    Err(e) => {
                        say_failed(&failed, e);
                        busy.set(false);
                        asking.set(false);
                    }
                }
            });
        })
    };

    let on_source = {
        let from_server = from_server.clone();
        Callback::from(move |source: String| from_server.set(source == "server"))
    };
    let source = if *from_server {
        match &*files {
            None => loading(),
            Some(files) if files.is_empty() => empty("ph-folder-open", i18n.t("restore_server.no_backup_files")),
            Some(files) => html! {
                <div class="pm-list pm-list--scroll" role="radiogroup" aria-label={i18n.t("restore_server.server_backup_files")}>
                    { for files.iter().map(|file| {
                        let on = chosen.as_ref() == Some(&file.name);
                        let onclick = {
                            let (chosen, name) = (chosen.clone(), file.name.clone());
                            Callback::from(move |_: MouseEvent| chosen.set(Some(name.clone())))
                        };
                        html! {
                            <button type="button" role="radio" aria-checked={on.to_string()} {onclick}
                                class={classes!("pm-list-item", on.then_some("is-selected"))}>
                                <i class={classes!("ph", if on { "ph-check-circle" } else { "ph-circle" })}></i>
                                <span class="pm-list-text">{ &file.name }<span class="st-item-about">{ file.about() }</span></span>
                            </button>
                        }
                    }) }
                </div>
            },
        }
    } else {
        let on_file = {
            let upload = upload.clone();
            Callback::from(move |e: Event| {
                upload.set(e.target_unchecked_into::<HtmlInputElement>().files().and_then(|files| files.get(0)))
            })
        };
        let on_password = {
            let password = password.clone();
            Callback::from(move |e: InputEvent| password.set(e.target_unchecked_into::<HtmlInputElement>().value()))
        };
        html! {
            <div class="pm-form-grid">
                <div class="pm-field">
                    <span class="pm-label">{ i18n.t("restore_server.backup_file_sql") }</span>
                    <label class="st-file">
                        <i class="ph ph-upload-simple"></i>
                        <span>{ upload.as_ref().map(|file| file.name()).unwrap_or_else(|| i18n.t("restore_server.choose_file")) }</span>
                        <input type="file" id="backup_file" accept=".sql" onchange={on_file} />
                    </label>
                </div>
                if !*is_sqlite {
                    { field(i18n.t("restore_server.database_password"), None, None, html! {
                        <input type="password" class="input" autocomplete="off" value={(*password).clone()} oninput={on_password} />
                    }) }
                }
            </div>
        }
    };
    let ask = |on: bool| {
        let asking = asking.clone();
        Callback::from(move |_: ()| asking.set(on))
    };
    html! {
        <div class="st-form">
            if *asking {
                <ConfirmModal title={i18n.t("restore_server.confirm_title")} message={Some(AttrValue::from(i18n.t("restore_server.warning")))}
                    confirm_label={i18n.t("restore_server.restore_server")} cancel_label={Some(AttrValue::from(i18n.t("common.cancel")))}
                    icon={Some(AttrValue::Static("ph-warning"))} danger=true busy={*busy} on_confirm={on_restore} on_close={ask(false)} />
            }
            <div class="pm-callout pm-callout--danger">
                <i class="ph ph-warning-circle"></i>
                <span>{ i18n.t("restore_server.warning") }</span>
            </div>
            { segments(&i18n.t("restore_server.restore_method"),
                &[("server", i18n.t("restore_server.from_server")), ("upload", i18n.t("restore_server.from_upload"))],
                if *from_server { "server" } else { "upload" }, on_source) }
            { source }
            <div>
                <button type="button" class="pm-btn pm-btn--danger" disabled={!ready || *busy} onclick={ask(true).reform(|_: MouseEvent| ())}>
                    <i class="ph ph-arrow-counter-clockwise"></i>{ i18n.t("restore_server.restore_server") }
                </button>
            </div>
        </div>
    }
}
