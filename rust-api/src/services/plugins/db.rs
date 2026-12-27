//! The Plugins table and the admin's switch.

use chrono::{DateTime, NaiveDateTime, Utc};

use super::Scope;
use crate::database::DatabasePool;
use crate::error::AppResult;
use crate::services::people::sql::{execute, fetch_all, fetch_optional};

/// A plugin as its owner and admins see it. The token isn't here because it isn't known.
#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct Plugin {
    pub id: i32,
    pub name: String,
    pub scopes: Vec<Scope>,
    pub created: DateTime<Utc>,
    /// When it last used the API, to about a minute.
    pub last_seen: Option<DateTime<Utc>>,
    pub user_id: i32,
    pub username: String,
    /// It described settings or actions for its user's apps.
    pub has_interface: bool,
}

/// The plugin a token belongs to.
pub(super) struct TokenOwner {
    pub id: i32,
    pub user_id: i32,
    pub name: String,
    pub scopes: Vec<Scope>,
    pub last_seen: Option<NaiveDateTime>,
}

pub(super) fn parse_scopes(stored: &str) -> Vec<Scope> {
    stored.split(',').filter_map(Scope::parse).collect()
}

pub async fn enabled(db: &DatabasePool) -> AppResult<bool> {
    Ok(fetch_optional!(db, r#"SELECT pluginsenabled AS pluginsenabled FROM "AppSettings""#, [], |r| r.flag("pluginsenabled")?).unwrap_or(false))
}

pub(super) async fn set_enabled(db: &DatabasePool, enabled: bool) -> AppResult<()> {
    execute!(db, r#"UPDATE "AppSettings" SET pluginsenabled = $1"#, [enabled]);
    Ok(())
}

pub(super) async fn by_token_hash(db: &DatabasePool, hash: &str) -> AppResult<Option<TokenOwner>> {
    // User 1 is the server itself: it never has plugins.
    Ok(fetch_optional!(
        db,
        r#"SELECT pluginid AS pluginid, userid AS userid, name AS name, scopes AS scopes, lastseen AS lastseen
           FROM "Plugins" WHERE tokenhash = $1 AND userid > 1"#,
        [hash],
        |r| TokenOwner {
            id: r.int("pluginid")? as i32,
            user_id: r.int("userid")? as i32,
            name: r.str("name")?,
            scopes: parse_scopes(&r.str("scopes")?),
            last_seen: r.ts("lastseen")?,
        }
    ))
}

pub(super) async fn owner(db: &DatabasePool, plugin_id: i32) -> AppResult<Option<i32>> {
    Ok(fetch_optional!(db, r#"SELECT userid AS userid FROM "Plugins" WHERE pluginid = $1 AND userid > 1"#, [plugin_id], |r| r.int("userid")? as i32))
}

/// Remember that the plugin was here, unless another request did since `stale`.
pub(super) async fn seen(db: &DatabasePool, plugin_id: i32, now: NaiveDateTime, stale: NaiveDateTime) -> AppResult<()> {
    execute!(
        db,
        r#"UPDATE "Plugins" SET lastseen = $1 WHERE pluginid = $2 AND (lastseen IS NULL OR lastseen < $3)"#,
        [now, plugin_id, stale]
    );
    Ok(())
}

pub(super) async fn count(db: &DatabasePool, user_id: i32) -> AppResult<i64> {
    Ok(fetch_optional!(db, r#"SELECT COUNT(*) AS n FROM "Plugins" WHERE userid = $1"#, [user_id], |r| r.int("n")?).unwrap_or(0))
}

pub(super) async fn insert(db: &DatabasePool, user_id: i32, name: &str, hash: &str, scopes: &[Scope], now: NaiveDateTime) -> AppResult<()> {
    let scopes = scopes.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(",");
    execute!(
        db,
        r#"INSERT INTO "Plugins" (userid, name, tokenhash, scopes, createdat) VALUES ($1, $2, $3, $4, $5)"#,
        [user_id, name, hash, &scopes, now]
    );
    Ok(())
}

pub(super) async fn delete(db: &DatabasePool, plugin_id: i32) -> AppResult<bool> {
    Ok(execute!(db, r#"DELETE FROM "Plugins" WHERE pluginid = $1"#, [plugin_id]) > 0)
}

/// One user's plugins, or everyone's.
pub async fn list(db: &DatabasePool, user_id: Option<i32>) -> AppResult<Vec<Plugin>> {
    Ok(fetch_all!(
        db,
        r#"SELECT p.pluginid AS pluginid, p.name AS name, p.scopes AS scopes, p.createdat AS createdat, p.lastseen AS lastseen,
                  p.userid AS userid, u.username AS username, CASE WHEN p.interface IS NULL THEN 0 ELSE 1 END AS described
           FROM "Plugins" p JOIN "Users" u ON u.userid = p.userid
           WHERE p.userid = $1 OR $2 = 0 ORDER BY p.pluginid"#,
        [user_id.unwrap_or(0), user_id.unwrap_or(0)],
        |r| Plugin {
            id: r.int("pluginid")? as i32,
            name: r.str("name")?,
            scopes: parse_scopes(&r.str("scopes")?),
            created: r.ts("createdat")?.unwrap_or_default().and_utc(),
            last_seen: r.ts("lastseen")?.map(|t| t.and_utc()),
            user_id: r.int("userid")? as i32,
            username: r.str("username")?,
            has_interface: r.int("described")? != 0,
        }
    ))
}

/// What a plugin shows in the apps, as stored.
pub(super) struct Shown {
    pub id: i32,
    pub name: String,
    /// JSON.
    pub interface: Option<String>,
    /// JSON, encrypted.
    pub setting_values: Option<String>,
    pub state: Option<String>,
    pub status: Option<String>,
    /// Goes up with every change of the interface or the values, so none gets lost.
    pub revision: i32,
}

/// Of one user's plugins, or only of `plugin_id`.
pub(super) async fn shown(db: &DatabasePool, user_id: i32, plugin_id: Option<i32>) -> AppResult<Vec<Shown>> {
    Ok(fetch_all!(
        db,
        r#"SELECT pluginid AS pluginid, name AS name, interface AS interface, settingvalues AS settingvalues,
                  statusstate AS statusstate, statustext AS statustext, uirevision AS uirevision
           FROM "Plugins" WHERE userid = $1 AND userid > 1 AND (pluginid = $2 OR $3 = 0) ORDER BY pluginid"#,
        [user_id, plugin_id.unwrap_or(0), i32::from(plugin_id.is_some())],
        |r| Shown {
            id: r.int("pluginid")? as i32,
            name: r.str("name")?,
            interface: r.opt_str("interface")?,
            setting_values: r.opt_str("settingvalues")?,
            state: r.opt_str("statusstate")?,
            status: r.opt_str("statustext")?,
            revision: r.int("uirevision")? as i32,
        }
    ))
}

/// Replace the interface and the values, unless they changed since `revision`.
pub(super) async fn set_shown(db: &DatabasePool, plugin_id: i32, interface: &str, values: Option<&str>, revision: i32) -> AppResult<bool> {
    Ok(execute!(
        db,
        r#"UPDATE "Plugins" SET interface = $1, settingvalues = $2, uirevision = uirevision + 1 WHERE pluginid = $3 AND uirevision = $4"#,
        [interface, values, plugin_id, revision]
    ) > 0)
}

pub(super) async fn set_status(db: &DatabasePool, plugin_id: i32, state: &str, text: &str) -> AppResult<()> {
    execute!(db, r#"UPDATE "Plugins" SET statusstate = $1, statustext = $2 WHERE pluginid = $3"#, [state, text, plugin_id]);
    Ok(())
}
