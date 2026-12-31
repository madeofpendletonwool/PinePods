//! Sharing an episode: a public link anyone can open, and the episode in the web app.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use pinepods_core::api::EpisodeKey;

use crate::i18n::t;
use crate::runtime;
use crate::session::Session;

/// The episode's page in the server's web app.
pub fn web_url(episode: EpisodeKey, cx: &App) -> String {
    let mut path = format!("/episode?episode_id={}", episode.episode_id);
    if episode.is_youtube {
        path.push_str("&youtube=true");
    }
    cx.global::<Session>().api().web_url(&path)
}

pub fn open_in_browser(episode: EpisodeKey, cx: &mut App) {
    let url = web_url(episode, cx);
    cx.open_url(&url);
}

/// Makes a public link to the episode and copies it.
pub fn copy_share_link(episode_id: i64, window: &mut Window, cx: &mut App) {
    let api = cx.global::<Session>().api();
    let request = runtime::spawn(async move {
        let key = api.share_episode(episode_id).await?;
        Ok::<_, pinepods_core::api::ApiError>(api.web_url(&format!("/shared_episode/{key}")))
    });
    window
        .spawn(cx, async move |cx| {
            let result = request
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            cx.update(|window, cx| match result {
                Ok(link) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(link));
                    window
                        .push_notification(Notification::success(t(cx, "episode.link_copied")), cx);
                }
                Err(e) => window.push_notification(
                    Notification::error(e).title(t(cx, "common.something_went_wrong")),
                    cx,
                ),
            })
            .ok();
        })
        .detach();
}
