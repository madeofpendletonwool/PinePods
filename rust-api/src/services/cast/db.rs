//! CastDevices, CastSessions and the casting settings.

use crate::database::DatabasePool;
use crate::error::AppResult;
use crate::models::SleepTimer;
use crate::services::people::sql::{execute, fetch_all, fetch_optional};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Chromecast and other Google Cast devices.
    Cast,
    /// UPnP/DLNA renderers.
    Upnp,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Cast => "cast",
            Kind::Upnp => "upnp",
        }
    }
}

/// A speaker or TV.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: i32,
    pub kind: Kind,
    /// The device's own id, so it stays the same one at a new address.
    pub key: String,
    /// The admin's name for it, else its own.
    pub name: String,
    pub own_name: String,
    pub model: Option<String>,
    /// `host:port` for Cast, the description's URL for UPnP.
    pub address: String,
    pub video: bool,
    pub manual: bool,
    pub enabled: bool,
}

/// A device as a search found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub kind: Kind,
    pub key: String,
    pub name: String,
    pub model: Option<String>,
    pub address: String,
    pub video: bool,
}

/// What a device is playing for whom.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub device_id: i32,
    pub user_id: i32,
    pub episode_id: i32,
    pub is_youtube: bool,
    pub playlist_id: Option<i32>,
    pub token_hash: String,
    /// Only the sound of a video.
    pub sound_only: bool,
    pub app_session: Option<String>,
    pub position: i32,
    pub duration: i32,
    pub speed: f64,
    pub sleep: Option<SleepTimer>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    /// Where devices reach this server, when the admin set it.
    pub server_url: Option<String>,
}

pub async fn settings(db: &DatabasePool) -> AppResult<Settings> {
    Ok(fetch_optional!(
        db,
        r#"SELECT castenabled AS castenabled, castserverurl AS castserverurl FROM "AppSettings""#,
        [],
        |r| Settings { enabled: r.flag("castenabled")?, server_url: r.opt_str("castserverurl")?.filter(|u| !u.is_empty()) }
    )
    .unwrap_or_default())
}

pub async fn set_enabled(db: &DatabasePool, enabled: bool) -> AppResult<()> {
    execute!(db, r#"UPDATE "AppSettings" SET castenabled = $1"#, [enabled]);
    Ok(())
}

pub async fn set_server_url(db: &DatabasePool, url: Option<&str>) -> AppResult<()> {
    let url = url.map(str::to_string);
    execute!(db, r#"UPDATE "AppSettings" SET castserverurl = $1"#, [&url]);
    Ok(())
}

pub async fn devices(db: &DatabasePool) -> AppResult<Vec<Device>> {
    Ok(fetch_all!(
        db,
        r#"SELECT castdeviceid AS castdeviceid, kind AS kind, uniquekey AS uniquekey, COALESCE(customname, name) AS name, name AS ownname, model AS model,
                  address AS address, hasvideo AS hasvideo, manual AS manual, enabled AS enabled
           FROM "CastDevices" ORDER BY castdeviceid"#,
        [],
        |r| Device {
            id: r.int("castdeviceid")? as i32,
            kind: if r.str("kind")? == "cast" { Kind::Cast } else { Kind::Upnp },
            key: r.str("uniquekey")?,
            name: r.str("name")?,
            own_name: r.str("ownname")?,
            model: r.opt_str("model")?,
            address: r.str("address")?,
            video: r.flag("hasvideo")?,
            manual: r.flag("manual")?,
            enabled: r.flag("enabled")?,
        }
    ))
}

/// Remember a found device, or its new name and address.
pub async fn save_found(db: &DatabasePool, found: &Found, manual: bool) -> AppResult<Device> {
    let known = devices(db).await?;
    let existing = known
        .iter()
        .find(|d| d.key == found.key)
        // Added by address before a search knew its id.
        .or_else(|| {
            let by_address = |d: &&Device| d.kind == found.kind && d.address == found.address && (d.key.contains('@') || found.key.contains('@'));
            known.iter().find(by_address)
        });
    match existing {
        Some(d) => {
            // An id of its own is better than one made from an address.
            let key = if found.key.contains('@') { &d.key } else { &found.key };
            let same = d.key == *key && d.own_name == found.name && d.model == found.model && d.address == found.address && d.video == found.video;
            if same {
                return Ok(d.clone());
            }
            execute!(
                db,
                r#"UPDATE "CastDevices" SET uniquekey = $1, name = $2, model = $3, address = $4, hasvideo = $5 WHERE castdeviceid = $6"#,
                [key, &found.name, &found.model, &found.address, found.video, d.id]
            );
        }
        None => {
            let kind = found.kind.as_str().to_string();
            execute!(
                db,
                r#"INSERT INTO "CastDevices" (kind, uniquekey, name, model, address, hasvideo, manual) VALUES ($1, $2, $3, $4, $5, $6, $7)"#,
                [&kind, &found.key, &found.name, &found.model, &found.address, found.video, manual]
            );
        }
    }
    let id = existing.map(|d| d.id);
    devices(db)
        .await?
        .into_iter()
        .find(|d| id.map_or(d.key == found.key, |id| d.id == id))
        .ok_or_else(|| crate::error::AppError::internal("The device was removed meanwhile"))
}

/// Name a device; `None` goes back to its own name.
pub async fn rename_device(db: &DatabasePool, id: i32, name: Option<&str>) -> AppResult<()> {
    let name = name.map(str::to_string);
    execute!(db, r#"UPDATE "CastDevices" SET customname = $1 WHERE castdeviceid = $2"#, [&name, id]);
    Ok(())
}

pub async fn set_device_enabled(db: &DatabasePool, id: i32, enabled: bool) -> AppResult<()> {
    execute!(db, r#"UPDATE "CastDevices" SET enabled = $1 WHERE castdeviceid = $2"#, [enabled, id]);
    Ok(())
}

pub async fn delete_device(db: &DatabasePool, id: i32) -> AppResult<bool> {
    Ok(execute!(db, r#"DELETE FROM "CastDevices" WHERE castdeviceid = $1"#, [id]) > 0)
}

/// A user on the settings page.
#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct CastUser {
    pub user_id: i32,
    pub username: String,
    /// Admins may always play on devices.
    pub is_admin: bool,
    pub allowed: bool,
}

pub async fn users(db: &DatabasePool) -> AppResult<Vec<CastUser>> {
    // User 1 is the background tasks account.
    Ok(fetch_all!(
        db,
        r#"SELECT userid AS userid, username AS username, isadmin AS isadmin, castallowed AS castallowed FROM "Users" WHERE userid > 1 ORDER BY userid"#,
        [],
        |r| {
            let is_admin = r.flag("isadmin")?;
            CastUser { user_id: r.int("userid")? as i32, username: r.str("username")?, is_admin, allowed: is_admin || r.flag("castallowed")? }
        }
    ))
}

pub async fn set_user_allowed(db: &DatabasePool, user_id: i32, allowed: bool) -> AppResult<()> {
    execute!(db, r#"UPDATE "Users" SET castallowed = $1 WHERE userid = $2"#, [allowed, user_id]);
    Ok(())
}

const SESSION: &str = r#"SELECT castdeviceid AS castdeviceid, userid AS userid, episodeid AS episodeid, isyoutube AS isyoutube,
    playlistid AS playlistid, tokenhash AS tokenhash, soundonly AS soundonly, appsession AS appsession, positionsec AS positionsec,
    durationsec AS durationsec, speedpercent AS speedpercent, sleeptimer AS sleeptimer, updatedat AS updatedat FROM "CastSessions""#;

macro_rules! read_session {
    ($db:expr, $filter:literal, $bind:expr) => {
        fetch_optional!($db, format!("{SESSION} {}", $filter), [$bind], |r| Session {
            device_id: r.int("castdeviceid")? as i32,
            user_id: r.int("userid")? as i32,
            episode_id: r.int("episodeid")? as i32,
            is_youtube: r.flag("isyoutube")?,
            playlist_id: r.opt_int("playlistid")?.map(|v| v as i32),
            token_hash: r.str("tokenhash")?,
            sound_only: r.flag("soundonly")?,
            app_session: r.opt_str("appsession")?,
            position: r.int("positionsec")? as i32,
            duration: r.int("durationsec")? as i32,
            speed: r.int("speedpercent")? as f64 / 100.0,
            sleep: r.opt_str("sleeptimer")?.and_then(|s| serde_json::from_str(&s).ok()),
            updated_at: r.int("updatedat")?,
        })
    };
}

pub async fn session(db: &DatabasePool, device_id: i32) -> AppResult<Option<Session>> {
    Ok(read_session!(db, "WHERE castdeviceid = $1", device_id))
}

/// The session whose link carries the key with this hash.
pub async fn session_by_token(db: &DatabasePool, token_hash: &str) -> AppResult<Option<Session>> {
    let hash = token_hash.to_string();
    Ok(read_session!(db, "WHERE tokenhash = $1", &hash))
}

/// Replace what the device is playing.
pub async fn save_session(db: &DatabasePool, s: &Session) -> AppResult<()> {
    delete_session(db, s.device_id).await?;
    let sleep = s.sleep.and_then(|t| serde_json::to_string(&t).ok());
    let speed = (s.speed * 100.0).round() as i32;
    execute!(
        db,
        r#"INSERT INTO "CastSessions" (castdeviceid, userid, episodeid, isyoutube, playlistid, tokenhash, soundonly, appsession,
                                       positionsec, durationsec, speedpercent, sleeptimer, updatedat)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)"#,
        [
            s.device_id, s.user_id, s.episode_id, s.is_youtube, s.playlist_id, &s.token_hash, s.sound_only, &s.app_session,
            s.position, s.duration, speed, &sleep, s.updated_at
        ]
    );
    Ok(())
}

/// Update where a running session is.
pub async fn update_session(db: &DatabasePool, s: &Session) -> AppResult<()> {
    let sleep = s.sleep.and_then(|t| serde_json::to_string(&t).ok());
    let speed = (s.speed * 100.0).round() as i32;
    execute!(
        db,
        r#"UPDATE "CastSessions" SET appsession = $1, positionsec = $2, durationsec = $3, speedpercent = $4, sleeptimer = $5, updatedat = $6
           WHERE castdeviceid = $7"#,
        [&s.app_session, s.position, s.duration, speed, &sleep, s.updated_at, s.device_id]
    );
    Ok(())
}

pub async fn delete_session(db: &DatabasePool, device_id: i32) -> AppResult<()> {
    execute!(db, r#"DELETE FROM "CastSessions" WHERE castdeviceid = $1"#, [device_id]);
    Ok(())
}

/// The login stored for a podcast's feed, and its address.
pub async fn feed_login(db: &DatabasePool, podcast_id: i32) -> AppResult<(String, Option<String>, Option<String>)> {
    Ok(fetch_optional!(
        db,
        r#"SELECT feedurl AS feedurl, username AS username, password AS password FROM "Podcasts" WHERE podcastid = $1"#,
        [podcast_id],
        |r| (r.str("feedurl")?, r.opt_str("username")?, r.opt_str("password")?)
    )
    .unwrap_or_default())
}
