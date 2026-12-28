//! Settings: add a podcast by the address of its feed, or a YouTube channel.

use super::ui::{field, say, say_failed, segments, use_account, use_form, Form};
use crate::components::i18n::use_translation;
use crate::requests::setting_reqs::call_add_custom_feed;
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;

#[derive(Clone, PartialEq, Default)]
struct Feed {
    youtube: bool,
    address: String,
    username: String,
    password: String,
}

#[function_component(CustomFeed)]
pub fn custom_feed() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let form: Form<Feed> = use_form();
    let busy = use_state(|| false);

    let onsubmit = {
        let (form, busy) = (form.clone(), busy.clone());
        let (added, failed) = (i18n.t("custom_feed.podcast_successfully_added"), i18n.t("custom_feed.failed_to_add_podcast"));
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            let feed = (*form).clone();
            let address = feed.address.trim().to_string();
            let Some((server, key, user_id)) = account.clone().filter(|_| !address.is_empty() && !*busy) else { return };
            let (form, busy, added, failed) = (form.clone(), busy.clone(), added.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                let youtube = feed.youtube;
                let sign_in = |value: String| (!youtube).then_some(value);
                match call_add_custom_feed(&server, &address, &user_id, &key, sign_in(feed.username),
                    sign_in(feed.password), Some(youtube), Some(30)).await
                {
                    Ok(_) => {
                        form.load(Feed { youtube, ..Default::default() });
                        say(added);
                    }
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(false);
            });
        })
    };

    let youtube = form.youtube;
    let kinds = [("feed", i18n.t("custom_feed.kind_feed")), ("youtube", i18n.t("custom_feed.kind_youtube"))];
    let onpick = form.set::<String>(|f, kind| f.youtube = kind == "youtube");
    let (label, placeholder, hint) = if youtube {
        (i18n.t("custom_feed.channel_label"), i18n.t("podcasts.youtube_channel_url_placeholder"), i18n.t("podcasts.youtube_channel_instructions"))
    } else {
        (i18n.t("custom_feed.address_label"), i18n.t("custom_feed.feed_url_placeholder"), i18n.t("custom_feed.address_hint"))
    };

    html! {
        <form class="st-form" {onsubmit}>
            { segments(&i18n.t("custom_feed.kind"), &kinds, if youtube { "youtube" } else { "feed" }, onpick) }
            { field(label, Some(hint), None, html! {
                <span class="st-input-row">
                    // Channels can be given as a handle, so this isn't a url input.
                    <input type="text" id="feed_url" class="input" inputmode="url" autocomplete="off" autocapitalize="none"
                        {placeholder} value={form.address.clone()} oninput={form.typed(|f, v| f.address = v)} />
                    <button type="submit" class="pm-btn pm-btn--primary" disabled={*busy || form.address.trim().is_empty()}>
                        if *busy { <span class="pm-spinner"></span> } else { <i class="ph ph-plus"></i> }
                        { i18n.t("common.add") }
                    </button>
                </span>
            }) }
            if !youtube {
                <details class="pm-disclosure">
                    <summary>{ i18n.t("custom_feed.needs_sign_in") }</summary>
                    <div class="pm-form-grid">
                        { field(i18n.t("common.username"), None, None, html! {
                            <input type="text" class="input" autocomplete="off" value={form.username.clone()}
                                oninput={form.typed(|f, v| f.username = v)} />
                        }) }
                        { field(i18n.t("common.password"), None, None, html! {
                            <input type="password" class="input" autocomplete="new-password" value={form.password.clone()}
                                oninput={form.typed(|f, v| f.password = v)} />
                        }) }
                    </div>
                </details>
            }
        </form>
    }
}
