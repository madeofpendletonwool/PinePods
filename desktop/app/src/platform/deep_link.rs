//! Links the app is registered for: from the system (macOS hands them to the running app), from
//! the command line, or from a second launch through the single-instance socket.
//!
//! - `pinepods://podcast/<id>` opens a podcast in the signed-in library.
//! - `pinepods://episode/<id>` opens an episode; `?youtube=1` for a video.
//! - `pinepods-subscribe://?url=<feed>`, `podcast://…` and `itpc://…` offer a podcast to
//!   follow.
//! - `pinepods://auth/callback?…` finishes an OIDC sign-in on the sign-in screen.

use gpui_kit::{App, Global, Window};
use pinepods_core::api::EpisodeKey;
use pinepods_core::auth::oidc;

use crate::runtime;
use crate::session::Session;
use crate::ui::shell::{self, Route};

#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    /// The browser coming back from an OIDC sign-in; the whole link.
    SignIn(String),
    Podcast(i64),
    Episode(EpisodeKey),
    /// A feed to follow.
    Feed(String),
}

/// What the system may start the app for.
const SCHEMES: [&str; 4] = ["pinepods:", "pinepods-subscribe:", "podcast:", "itpc:"];

/// The feed a subscribe link points at. Sites write `podcast:` links with and without
/// the feed's own scheme, sometimes with its colon lost.
fn feed(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once(':')?;
    let feed = match scheme {
        "pinepods-subscribe" => {
            oidc::query_param(url, "url").or_else(|| oidc::query_param(url, "uri"))?
        }
        "podcast" | "itpc" => {
            let rest = rest.trim_start_matches('/');
            let web = ["https", "http"].into_iter().find_map(|web| {
                let address = rest.strip_prefix(web)?;
                let address = address
                    .strip_prefix("://")
                    .or_else(|| address.strip_prefix("//"))?;
                Some(format!("{web}://{address}"))
            });
            let plain = if scheme == "itpc" { "http" } else { "https" };
            web.unwrap_or_else(|| format!("{plain}://{rest}"))
        }
        _ => return None,
    };
    let host = feed
        .strip_prefix("https://")
        .or_else(|| feed.strip_prefix("http://"))?;
    let named = host.starts_with(|c: char| c.is_alphanumeric() || c == '[');
    (named && !feed.contains(char::is_whitespace)).then_some(feed)
}

pub fn parse(url: &str) -> Option<Link> {
    let url = url.trim();
    if oidc::is_callback(url) {
        return Some(Link::SignIn(url.to_string()));
    }
    if let Some(feed) = feed(url) {
        return Some(Link::Feed(feed));
    }
    let rest = url.strip_prefix("pinepods://")?;
    let (path, _) = rest.split_once('?').unwrap_or((rest, ""));
    let mut parts = path.trim_end_matches('/').split('/');
    let kind = parts.next()?;
    let id: i64 = parts.next()?.parse().ok().filter(|id| *id > 0)?;
    if parts.next().is_some() {
        return None;
    }
    match kind {
        "podcast" => Some(Link::Podcast(id)),
        "episode" => Some(Link::Episode(EpisodeKey {
            episode_id: id,
            is_youtube: matches!(
                oidc::query_param(url, "youtube").as_deref(),
                Some("1" | "true")
            ),
        })),
        _ => None,
    }
}

/// The first link on the command line: how Linux and Windows start
/// the app for a link.
pub fn from_args() -> Option<String> {
    std::env::args()
        .skip(1)
        .find(|arg| SCHEMES.iter().any(|s| arg.starts_with(s)))
}

/// The OIDC link the browser came back with, for the sign-in screen to pick up.
#[derive(Default)]
pub struct SignInLink(pub Option<String>);

impl Global for SignInLink {}

/// A podcast or episode link that came before there was a signed-in window.
#[derive(Default)]
struct PendingLink(Option<Link>);

impl Global for PendingLink {}

/// Follows a link and brings the window forward.
pub fn open(url: &str, cx: &mut App) {
    super::show_window(cx);
    let Some(link) = parse(url) else {
        tracing::warn!("ignored a link PinePods doesn't know");
        return;
    };
    match link {
        Link::SignIn(link) => {
            tracing::info!("received the sign-in link");
            cx.set_global(SignInLink(Some(link)));
        }
        link if cx.has_global::<Session>() && shell::current(cx).is_some() => {
            super::with_main_window(cx, move |window, cx| go(link, window, cx));
        }
        link => cx.set_global(PendingLink(Some(link))),
    }
}

/// Opens a link that came in before sign-in, now that the app is showing.
pub fn open_pending(window: &mut Window, cx: &mut App) {
    let Some(link) = cx.try_global::<PendingLink>().and_then(|p| p.0.clone()) else {
        return;
    };
    cx.set_global(PendingLink(None));
    go(link, window, cx);
}

fn go(link: Link, window: &mut Window, cx: &mut App) {
    match link {
        Link::Podcast(id) => shell::go_to_podcast(id, window, cx),
        Link::Episode(key) => {
            let api = cx.global::<Session>().api();
            let request = runtime::spawn(async move { api.get_episode_metadata(key).await });
            window
                .spawn(cx, async move |cx| match request.await {
                    Ok(Ok(episode)) => {
                        cx.update(|window, cx| {
                            shell::go(Route::Episode(Box::new(episode)), window, cx)
                        })
                        .ok();
                    }
                    _ => tracing::warn!("the linked episode isn't in this library"),
                })
                .detach();
        }
        Link::Feed(feed) => crate::ui::add_link::open(Some(feed), window, cx),
        Link::SignIn(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_links() {
        assert_eq!(parse("pinepods://podcast/12"), Some(Link::Podcast(12)));
        assert_eq!(parse("pinepods://podcast/12/"), Some(Link::Podcast(12)));
        assert_eq!(
            parse("pinepods://episode/4?youtube=1"),
            Some(Link::Episode(EpisodeKey {
                episode_id: 4,
                is_youtube: true
            }))
        );
        assert_eq!(
            parse("pinepods://episode/4"),
            Some(Link::Episode(EpisodeKey {
                episode_id: 4,
                is_youtube: false
            }))
        );
        assert_eq!(
            parse("pinepods://auth/callback?api_key=k&state=s"),
            Some(Link::SignIn(
                "pinepods://auth/callback?api_key=k&state=s".into()
            ))
        );
        let want = Some(Link::Feed("https://example.com/feed.xml".into()));
        for good in [
            "pinepods-subscribe://?url=https://example.com/feed.xml",
            "pinepods-subscribe://?url=https%3A%2F%2Fexample.com%2Ffeed.xml",
            "podcast://example.com/feed.xml",
            "podcast://https://example.com/feed.xml",
            "podcast:https://example.com/feed.xml",
            "podcast://https//example.com/feed.xml",
        ] {
            assert_eq!(parse(good), want, "{good}");
        }
        assert_eq!(
            parse("itpc://example.com/feed.xml"),
            Some(Link::Feed("http://example.com/feed.xml".into()))
        );
        for bad in [
            "pinepods-subscribe://?url=file:///etc/passwd",
            "pinepods-subscribe://",
            "podcast://",
            "podcast:javascript:alert(1) x",
            "pinepods://podcast/",
            "pinepods://podcast/abc",
            "pinepods://podcast/-1",
            "pinepods://podcast/1/2",
            "pinepods://playlist/1",
            "pinepods://auth/callbackevil",
            "https://podcast/1",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
