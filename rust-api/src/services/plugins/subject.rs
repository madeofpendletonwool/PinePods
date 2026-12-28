//! What a plugin is told about the episode or podcast its user chose for an action.
//!
//! Addresses are given out as for playback: only those of a public feed that anyone can reach.
//! Never one of this server, a login, a private feed or a file.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{
    error::{AppError, AppResult},
    services::{
        cast::{db::feed_login, driver::clean_text, source::is_public_address},
        episode_aliases::current_ids,
        feed_privacy,
        people::sql::fetch_optional,
        plugin_devices::Target,
    },
    AppState,
};

const MAX_ADDRESS: usize = 2000;
/// Looking up a host can hang.
const LOOKUP: Duration = Duration::from_secs(3);
const YOUTUBE: &str = "https://www.youtube.com/";

/// A target with what the server knows about it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Subject {
    Episode {
        episode_id: i32,
        is_youtube: bool,
        title: Option<String>,
        podcast: Option<String>,
        /// Seconds.
        duration: Option<i64>,
        published: Option<String>,
        /// The audio, or a video's page.
        url: Option<String>,
        artwork: Option<String>,
    },
    Podcast {
        podcast_id: i32,
        title: Option<String>,
        author: Option<String>,
        /// Its website.
        url: Option<String>,
        feed_url: Option<String>,
        artwork: Option<String>,
    },
    Settings,
}

fn text(raw: &str) -> Option<String> {
    Some(clean_text(raw, 300)).filter(|t| !t.is_empty())
}

/// The address, if anyone may have it and could open it.
async fn shared(public: bool, address: &str) -> Option<String> {
    let web = address.starts_with("https://") || address.starts_with("http://");
    if !public || !web || address.len() > MAX_ADDRESS {
        return None;
    }
    tokio::time::timeout(LOOKUP, is_public_address(address)).await.unwrap_or(false).then(|| address.to_string())
}

fn on_youtube(address: &str) -> Option<String> {
    (address.starts_with(YOUTUBE) && address.len() <= MAX_ADDRESS).then(|| address.to_string())
}

/// The target as the plugin gets it. Not found unless it's the user's.
pub async fn describe(state: &AppState, user_id: i32, target: Target) -> AppResult<Subject> {
    match target {
        Target::Episode { episode_id, is_youtube } => episode(state, user_id, episode_id, is_youtube).await,
        Target::Podcast { podcast_id } => podcast(state, user_id, podcast_id).await,
        Target::Settings => Ok(Subject::Settings),
    }
}

async fn episode(state: &AppState, user_id: i32, mut episode_id: i32, is_youtube: bool) -> AppResult<Subject> {
    let db = &state.db_pool;
    if !is_youtube {
        episode_id = current_ids(&state.merged_episodes, db, &[episode_id]).await?.get(&episode_id).copied().unwrap_or(episode_id);
    }
    if !db.episode_belongs_to_user(episode_id, user_id, is_youtube).await? {
        return Err(AppError::not_found("Episode not found"));
    }
    let meta = db.get_episode_metadata(episode_id, user_id, false, is_youtube).await?;
    let field = |name: &str| meta[name].as_str().unwrap_or_default();
    let (feed_url, username, password) = feed_login(db, meta["podcastid"].as_i64().unwrap_or_default() as i32).await?;
    let public = is_youtube || !feed_privacy::is_private_feed(&feed_url, username.as_deref(), password.as_deref());
    let artwork = Some(field("episodeartwork")).filter(|a| !a.is_empty()).unwrap_or_else(|| field("artworkurl"));
    let url = async {
        match is_youtube {
            true => on_youtube(field("episodeurl")),
            false => shared(public, field("episodeurl")).await,
        }
    };
    let (url, artwork) = tokio::join!(url, shared(public, artwork));
    Ok(Subject::Episode {
        episode_id,
        is_youtube,
        title: text(field("episodetitle")),
        podcast: text(field("podcastname")),
        duration: meta["episodeduration"].as_i64().filter(|d| *d > 0),
        // UTC, with an offset from MariaDB and without one from the others.
        published: field("episodepubdate").get(..19).map(|d| format!("{d}Z")),
        url,
        artwork,
    })
}

struct Show {
    title: String,
    author: String,
    website: String,
    feed_url: String,
    artwork: String,
    username: Option<String>,
    password: Option<String>,
    is_channel: bool,
}

async fn podcast(state: &AppState, user_id: i32, podcast_id: i32) -> AppResult<Subject> {
    let show = fetch_optional!(
        &state.db_pool,
        r#"SELECT podcastname AS podcastname, author AS author, websiteurl AS websiteurl, feedurl AS feedurl, artworkurl AS artworkurl,
                  username AS username, password AS password, CASE WHEN isyoutubechannel THEN 1 ELSE 0 END AS channel
           FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#,
        [podcast_id, user_id],
        |r| Show {
            title: r.opt_str("podcastname")?.unwrap_or_default(),
            author: r.opt_str("author")?.unwrap_or_default(),
            website: r.opt_str("websiteurl")?.unwrap_or_default(),
            feed_url: r.opt_str("feedurl")?.unwrap_or_default(),
            artwork: r.opt_str("artworkurl")?.unwrap_or_default(),
            username: r.opt_str("username")?,
            password: r.opt_str("password")?,
            is_channel: r.int("channel")? != 0,
        }
    );
    let show = show.ok_or_else(|| AppError::not_found("Podcast not found"))?;
    let public = show.is_channel || !feed_privacy::is_private_feed(&show.feed_url, show.username.as_deref(), show.password.as_deref());
    let url = async {
        match show.is_channel {
            true => on_youtube(&show.website),
            false => shared(public && feed_privacy::is_plain_link(&show.website), &show.website).await,
        }
    };
    // What's stored for a channel is its page, not a feed.
    let (url, feed_url, artwork) = tokio::join!(url, shared(public && !show.is_channel, &show.feed_url), shared(public, &show.artwork));
    Ok(Subject::Podcast { podcast_id, title: text(&show.title), author: text(&show.author), url, feed_url, artwork })
}
