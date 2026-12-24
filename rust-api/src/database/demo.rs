//! Throwaway accounts for a public demo server (`DEMO_MODE`).
//!
//! A demo account is an ordinary non-admin user with `auth_type = 'demo'`. Its session starts
//! when its API key is created, so `APIKeys.created` says when it expires; no extra column needed.

use super::*;

impl DatabasePool {
    /// Create a demo account and its API key. Returns the user id and the key.
    pub async fn create_demo_user(&self, username: &str, hashed_pw: &str) -> AppResult<(i32, String)> {
        let user_id = self.add_user("Demo Listener", username, "", hashed_pw).await?;
        // Marked as demo, and past the first-login setup so the visitor lands in the app.
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Users" SET auth_type = 'demo', firstlogin = true WHERE userid = $1"#)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Users SET auth_type = 'demo', FirstLogin = 1 WHERE UserID = ?")
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        let api_key = self.create_api_key(user_id).await?;
        Ok((user_id, api_key))
    }

    /// How many demo accounts exist right now.
    pub async fn count_demo_users(&self) -> AppResult<i64> {
        Ok(dialect_match!(self, {
            pg(pool) => {
                q::query_scalar::<i64>(r#"SELECT COUNT(*) FROM "Users" WHERE auth_type = 'demo'"#)
                    .fetch_one(pool)
                    .await?
            },
            mysql(pool) => {
                sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM Users WHERE auth_type = 'demo'")
                    .fetch_one(pool)
                    .await?
            },
        }))
    }

    /// Demo accounts whose session started more than `minutes` ago, or that never got a key.
    pub async fn expired_demo_users(&self, minutes: i64) -> AppResult<Vec<i32>> {
        Ok(dialect_match!(self, {
            pg(pool) => {
                q::query_scalar::<i32>(
                    r#"SELECT u.userid FROM "Users" u
                       WHERE u.auth_type = 'demo'
                         AND NOT EXISTS (
                             SELECT 1 FROM "APIKeys" a
                             WHERE a.userid = u.userid AND a.created > NOW() - make_interval(mins => $1)
                         )"#,
                )
                .bind(minutes as i32)
                .fetch_all(pool)
                .await?
            },
            mysql(pool) => {
                sqlx::query_scalar::<_, i32>(
                    "SELECT u.UserID FROM Users u
                     WHERE u.auth_type = 'demo'
                       AND NOT EXISTS (
                           SELECT 1 FROM APIKeys a
                           WHERE a.UserID = u.UserID AND a.Created > NOW() - INTERVAL ? MINUTE
                       )",
                )
                .bind(minutes)
                .fetch_all(pool)
                .await?
            },
        }))
    }

    /// When this demo account's session started, as seconds since the epoch; `None` for an
    /// account that isn't a demo account.
    pub async fn demo_session_started(&self, user_id: i32) -> AppResult<Option<i64>> {
        Ok(dialect_match!(self, {
            pg(pool) => {
                q::query_scalar::<Option<i64>>(
                    // `created` is a local timestamp; as timestamptz it is read in the session's
                    // zone, the same one CURRENT_TIMESTAMP wrote it in.
                    r#"SELECT EXTRACT(EPOCH FROM MIN(a.created)::timestamptz)::bigint FROM "Users" u
                       JOIN "APIKeys" a ON a.userid = u.userid
                       WHERE u.userid = $1 AND u.auth_type = 'demo'"#,
                )
                .bind(user_id)
                .fetch_one(pool)
                .await?
            },
            mysql(pool) => {
                sqlx::query_scalar::<_, Option<i64>>(
                    "SELECT CAST(UNIX_TIMESTAMP(MIN(a.Created)) AS SIGNED) FROM Users u
                     JOIN APIKeys a ON a.UserID = u.UserID
                     WHERE u.UserID = ? AND u.auth_type = 'demo'",
                )
                .bind(user_id)
                .fetch_one(pool)
                .await?
            },
        }))
    }
}
