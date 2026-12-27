//! Per-podcast user settings: speed, auto-download, categories, favorites.

use super::*;
use crate::services::auto_queue_filter::AutoQueueFilter;

impl DatabasePool {
    // Get auto download status for user
    pub async fn get_auto_download_status(&self, user_id: i32) -> AppResult<bool> {
        dialect_match!(self, {
            pg(pool) => {
                let row = q::query(r#"SELECT auto_download_episodes FROM "Users" WHERE userid = $1"#)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                    
                if let Some(row) = row {
                    Ok(row.try_get::<bool, _>("auto_download_episodes")?)
                } else {
                    Ok(false)
                }
            },
            mysql(pool) => {
                let row = sqlx::query("SELECT AutoDownloadEpisodes FROM Users WHERE UserID = ?")
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                    
                if let Some(row) = row {
                    Ok(row.try_get::<bool, _>("AutoDownloadEpisodes")?)
                } else {
                    Ok(false)
                }
            },
        })
    }

    // Set podcast playback speed - matches Python set_podcast_playback_speed function
    pub async fn set_podcast_playback_speed(&self, user_id: i32, podcast_id: i32, playback_speed: f64) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET playbackspeed = $1, playbackspeedcustomized = TRUE WHERE podcastid = $2 AND userid = $3"#)
                    .bind(playback_speed)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Podcasts SET PlaybackSpeed = ?, PlaybackSpeedCustomized = TRUE WHERE PodcastID = ? AND UserID = ?")
                    .bind(playback_speed)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    // Clear podcast playback speed - resets the podcast back to the global default
    pub async fn clear_podcast_playback_speed(&self, user_id: i32, podcast_id: i32) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET playbackspeed = 1.0, playbackspeedcustomized = FALSE WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Podcasts SET PlaybackSpeed = 1.0, PlaybackSpeedCustomized = FALSE WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    // Set per-podcast auto-delete-downloads days override (#655) - mirrors set_podcast_playback_speed
    pub async fn set_podcast_auto_download_delete_days(&self, user_id: i32, podcast_id: i32, days: i32) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET autodownloaddeletedays = $1, autodownloaddeletecustomized = TRUE WHERE podcastid = $2 AND userid = $3"#)
                    .bind(days)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Podcasts SET AutoDownloadDeleteDays = ?, AutoDownloadDeleteCustomized = TRUE WHERE PodcastID = ? AND UserID = ?")
                    .bind(days)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    // Clear per-podcast auto-delete override - resets the podcast back to the global default (#655)
    pub async fn clear_podcast_auto_download_delete_days(&self, user_id: i32, podcast_id: i32) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET autodownloaddeletedays = 0, autodownloaddeletecustomized = FALSE WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Podcasts SET AutoDownloadDeleteDays = 0, AutoDownloadDeleteCustomized = FALSE WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    // Enable/disable auto download for podcast - matches Python enable_auto_download function
    pub async fn enable_auto_download(&self, podcast_id: i32, auto_download: bool, user_id: i32) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET autodownload = $1 WHERE podcastid = $2 AND userid = $3"#)
                    .bind(auto_download)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Podcasts SET AutoDownload = ? WHERE PodcastID = ? AND UserID = ?")
                    .bind(auto_download)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    // Enable/disable auto play next for podcast
    pub async fn enable_auto_play_next(&self, podcast_id: i32, auto_play_next: bool, user_id: i32) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET autoplaynext = $1 WHERE podcastid = $2 AND userid = $3"#)
                    .bind(auto_play_next)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Podcasts SET AutoPlayNext = ? WHERE PodcastID = ? AND UserID = ?")
                    .bind(auto_play_next)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    // Enable/disable auto-queue new episodes for podcast (#648)
    pub async fn enable_auto_queue(&self, podcast_id: i32, auto_queue: bool, user_id: i32) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET autoqueue = $1 WHERE podcastid = $2 AND userid = $3"#)
                    .bind(auto_queue)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Podcasts SET AutoQueue = ? WHERE PodcastID = ? AND UserID = ?")
                    .bind(auto_queue)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    /// A podcast's priority, from -2 to 2. `None` when the user has no such podcast.
    pub async fn get_podcast_priority(&self, podcast_id: i32, user_id: i32) -> AppResult<Option<i32>> {
        Ok(dialect_match!(self, {
            pg(pool) => {
                q::query_scalar::<i32>(r#"SELECT podcastpriority FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?
            },
            mysql(pool) => {
                sqlx::query_scalar::<_, i32>("SELECT PodcastPriority FROM Podcasts WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?
            },
        }))
    }

    pub async fn set_podcast_priority(&self, podcast_id: i32, user_id: i32, priority: i32) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET podcastpriority = $1 WHERE podcastid = $2 AND userid = $3"#)
                    .bind(priority)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Podcasts SET PodcastPriority = ? WHERE PodcastID = ? AND UserID = ?")
                    .bind(priority)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    /// The user's podcasts with a priority other than normal.
    pub async fn podcast_priorities(&self, user_id: i32) -> AppResult<HashMap<i32, i32>> {
        let mut priorities = HashMap::new();
        dialect_match!(self, {
            pg(pool) => {
                let rows = q::query(r#"SELECT podcastid, podcastpriority FROM "Podcasts" WHERE userid = $1 AND podcastpriority <> 0"#)
                    .bind(user_id)
                    .fetch_all(pool)
                    .await?;
                for row in &rows {
                    priorities.insert(row.try_get("podcastid")?, row.try_get("podcastpriority")?);
                }
            },
            mysql(pool) => {
                let rows = sqlx::query("SELECT PodcastID, PodcastPriority FROM Podcasts WHERE UserID = ? AND PodcastPriority <> 0")
                    .bind(user_id)
                    .fetch_all(pool)
                    .await?;
                for row in &rows {
                    priorities.insert(row.try_get("PodcastID")?, row.try_get("PodcastPriority")?);
                }
            },
        });
        Ok(priorities)
    }

    /// Which new episodes auto-queue leaves out. `None` when the user has no such podcast.
    pub async fn auto_queue_filter(&self, podcast_id: i32, user_id: i32) -> AppResult<Option<AutoQueueFilter>> {
        let row: Option<(Option<String>, Option<i32>, Option<i32>)> = dialect_match!(self, {
            pg(pool) => {
                q::query_as(
                    r#"SELECT autoqueueskipphrases, autoqueueminminutes, autoqueuemaxminutes
                       FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#,
                )
                .bind(podcast_id)
                .bind(user_id)
                .fetch_optional(pool)
                .await?
            },
            mysql(pool) => {
                sqlx::query_as(
                    "SELECT AutoQueueSkipPhrases, AutoQueueMinMinutes, AutoQueueMaxMinutes
                     FROM Podcasts WHERE PodcastID = ? AND UserID = ?",
                )
                .bind(podcast_id)
                .bind(user_id)
                .fetch_optional(pool)
                .await?
            },
        });
        Ok(row.map(|(phrases, min_minutes, max_minutes)| AutoQueueFilter {
            skip_phrases: phrases.and_then(|p| serde_json::from_str(&p).ok()).unwrap_or_default(),
            min_minutes,
            max_minutes,
        }))
    }

    pub async fn set_auto_queue_filter(&self, podcast_id: i32, user_id: i32, filter: &AutoQueueFilter) -> AppResult<()> {
        let phrases = match filter.skip_phrases.as_slice() {
            [] => None,
            phrases => Some(serde_json::to_string(phrases)?),
        };
        dialect_match!(self, {
            pg(pool) => {
                q::query(
                    r#"UPDATE "Podcasts" SET autoqueueskipphrases = $1, autoqueueminminutes = $2, autoqueuemaxminutes = $3
                       WHERE podcastid = $4 AND userid = $5"#,
                )
                .bind(&phrases)
                .bind(filter.min_minutes)
                .bind(filter.max_minutes)
                .bind(podcast_id)
                .bind(user_id)
                .execute(pool)
                .await?;
            },
            mysql(pool) => {
                sqlx::query(
                    "UPDATE Podcasts SET AutoQueueSkipPhrases = ?, AutoQueueMinMinutes = ?, AutoQueueMaxMinutes = ?
                     WHERE PodcastID = ? AND UserID = ?",
                )
                .bind(&phrases)
                .bind(filter.min_minutes)
                .bind(filter.max_minutes)
                .bind(podcast_id)
                .bind(user_id)
                .execute(pool)
                .await?;
            },
        });
        Ok(())
    }

    /// Whether the scheduled refresh and Refresh all check this podcast. `None` when the user has
    /// no such podcast.
    pub async fn get_auto_refresh(&self, podcast_id: i32, user_id: i32) -> AppResult<Option<bool>> {
        let enabled = dialect_match!(self, {
            pg(pool) => {
                q::query_scalar::<Option<bool>>(r#"SELECT refreshpodcast FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?
            },
            mysql(pool) => {
                sqlx::query_scalar::<_, Option<bool>>("SELECT RefreshPodcast FROM Podcasts WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?
            },
        });
        Ok(enabled.map(|e| e.unwrap_or(true)))
    }

    /// Turn a podcast's automatic refreshes on or off. `false` when the user has no such podcast.
    pub async fn set_auto_refresh(&self, podcast_id: i32, user_id: i32, enabled: bool) -> AppResult<bool> {
        let updated = dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET refreshpodcast = $1 WHERE podcastid = $2 AND userid = $3"#)
                    .bind(enabled)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?
                    .rows_affected()
            },
            mysql(pool) => {
                // MySQL counts only changed rows: check the row exists instead.
                sqlx::query("UPDATE Podcasts SET RefreshPodcast = ? WHERE PodcastID = ? AND UserID = ?")
                    .bind(enabled)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
                u64::from(self.get_auto_refresh(podcast_id, user_id).await?.is_some())
            },
        });
        Ok(updated > 0)
    }

    // Toggle podcast notifications - matches Python toggle_podcast_notifications function
    pub async fn toggle_podcast_notifications(&self, user_id: i32, podcast_id: i32, enabled: bool) -> AppResult<bool> {
        dialect_match!(self, {
            pg(pool) => {
                // First verify user owns the podcast
                let row = q::query(r#"SELECT 1 FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                
                if row.is_none() {
                    return Ok(false);
                }
                
                // Update notifications setting
                let result = q::query(r#"UPDATE "Podcasts" SET notificationsenabled = $1 WHERE podcastid = $2 AND userid = $3"#)
                    .bind(enabled)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
                
                Ok(result.rows_affected() > 0)
            },
            mysql(pool) => {
                // First verify user owns the podcast
                let row = sqlx::query("SELECT 1 FROM Podcasts WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                
                if row.is_none() {
                    return Ok(false);
                }
                
                // Update notifications setting
                let result = sqlx::query("UPDATE Podcasts SET NotificationsEnabled = ? WHERE PodcastID = ? AND UserID = ?")
                    .bind(enabled)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
                
                Ok(result.rows_affected() > 0)
            },
        })
    }

    // Toggle podcast favorite status
    pub async fn toggle_podcast_favorite(&self, user_id: i32, podcast_id: i32, is_favorite: bool) -> AppResult<bool> {
        dialect_match!(self, {
            pg(pool) => {
                let row = q::query(r#"SELECT 1 FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                if row.is_none() {
                    return Ok(false);
                }
                let result = q::query(r#"UPDATE "Podcasts" SET isfavorite = $1 WHERE podcastid = $2 AND userid = $3"#)
                    .bind(is_favorite)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
                Ok(result.rows_affected() > 0)
            },
            mysql(pool) => {
                let row = sqlx::query("SELECT 1 FROM Podcasts WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                if row.is_none() {
                    return Ok(false);
                }
                let result = sqlx::query("UPDATE Podcasts SET IsFavorite = ? WHERE PodcastID = ? AND UserID = ?")
                    .bind(is_favorite)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
                Ok(result.rows_affected() > 0)
            },
        })
    }

    // Get podcast favorite status
    pub async fn get_podcast_favorite_status(&self, user_id: i32, podcast_id: i32) -> AppResult<bool> {
        dialect_match!(self, {
            pg(pool) => {
                let row = q::query(r#"SELECT COALESCE(isfavorite, false) as isfavorite FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                Ok(row.map(|r| r.try_get::<bool, _>("isfavorite").unwrap_or(false)).unwrap_or(false))
            },
            mysql(pool) => {
                let row = sqlx::query("SELECT COALESCE(IsFavorite, false) as isfavorite FROM Podcasts WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                Ok(row.map(|r| r.try_get::<bool, _>("isfavorite").unwrap_or(false)).unwrap_or(false))
            },
        })
    }

    // Adjust skip times for podcast - matches Python adjust_skip_times function
    pub async fn adjust_skip_times(&self, podcast_id: i32, start_skip: i32, end_skip: i32, user_id: i32) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET startskip = $1, endskip = $2 WHERE podcastid = $3 AND userid = $4"#)
                    .bind(start_skip)
                    .bind(end_skip)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Podcasts SET StartSkip = ?, EndSkip = ? WHERE PodcastID = ? AND UserID = ?")
                    .bind(start_skip)
                    .bind(end_skip)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    // Remove category from podcast - matches Python remove_category function
    pub async fn remove_category(&self, podcast_id: i32, user_id: i32, category: &str) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                // Fetch current categories
                let row = q::query(r#"SELECT categories FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                
                if let Some(row) = row {
                    let current_categories_str: String = row.try_get("categories").unwrap_or_default();
                    let mut categories = self.parse_categories_json(&current_categories_str).unwrap_or_default();
                    
                    // Remove the category by value (find and remove the key with this value)
                    categories.retain(|_key, value| value != category);
                    
                    // Convert back to JSON string
                    let new_categories_json = serde_json::to_string(&categories)
                        .unwrap_or_else(|_| "{}".to_string());
                    
                    // Update with new categories
                    q::query(r#"UPDATE "Podcasts" SET categories = $1 WHERE podcastid = $2 AND userid = $3"#)
                        .bind(&new_categories_json)
                        .bind(podcast_id)
                        .bind(user_id)
                        .execute(pool)
                        .await?;
                }
            },
            mysql(pool) => {
                // Fetch current categories
                let row = sqlx::query("SELECT Categories FROM Podcasts WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                
                if let Some(row) = row {
                    let current_categories_str: String = row.try_get("Categories").unwrap_or_default();
                    let mut categories = self.parse_categories_json(&current_categories_str).unwrap_or_default();
                    
                    // Remove the category by value (find and remove the key with this value)
                    categories.retain(|_key, value| value != category);
                    
                    // Convert back to JSON string
                    let new_categories_json = serde_json::to_string(&categories)
                        .unwrap_or_else(|_| "{}".to_string());
                    
                    // Update with new categories
                    sqlx::query("UPDATE Podcasts SET Categories = ? WHERE PodcastID = ? AND UserID = ?")
                        .bind(&new_categories_json)
                        .bind(podcast_id)
                        .bind(user_id)
                        .execute(pool)
                        .await?;
                }
            },
        });
        Ok(())
    }

    // One-time cleanup: strip blank/whitespace category values that older adds
    // could have stored (e.g. {"0": ""}). Idempotent - only rewrites rows that
    // actually changed. Safe to run on every startup.
    pub async fn cleanup_blank_categories(&self) -> AppResult<()> {
        let mut cleaned = 0u32;
        dialect_match!(self, {
            pg(pool) => {
                let rows = q::query(r#"SELECT podcastid, categories FROM "Podcasts""#)
                    .fetch_all(pool)
                    .await?;

                for row in rows {
                    let podcast_id: i32 = row.try_get("podcastid")?;
                    let current_categories_str: String = row.try_get("categories").unwrap_or_default();
                    let mut categories = self.parse_categories_json(&current_categories_str).unwrap_or_default();

                    let before = categories.len();
                    categories.retain(|_key, value| !value.trim().is_empty());
                    if categories.len() == before {
                        continue;
                    }

                    let new_categories_json = serde_json::to_string(&categories)
                        .unwrap_or_else(|_| "{}".to_string());
                    q::query(r#"UPDATE "Podcasts" SET categories = $1 WHERE podcastid = $2"#)
                        .bind(&new_categories_json)
                        .bind(podcast_id)
                        .execute(pool)
                        .await?;
                    cleaned += 1;
                }
            },
            mysql(pool) => {
                let rows = sqlx::query(r#"SELECT PodcastID, Categories FROM Podcasts"#)
                    .fetch_all(pool)
                    .await?;

                for row in rows {
                    let podcast_id: i32 = row.try_get("PodcastID")?;
                    let current_categories_str: String = row.try_get("Categories").unwrap_or_default();
                    let mut categories = self.parse_categories_json(&current_categories_str).unwrap_or_default();

                    let before = categories.len();
                    categories.retain(|_key, value| !value.trim().is_empty());
                    if categories.len() == before {
                        continue;
                    }

                    let new_categories_json = serde_json::to_string(&categories)
                        .unwrap_or_else(|_| "{}".to_string());
                    sqlx::query("UPDATE Podcasts SET Categories = ? WHERE PodcastID = ?")
                        .bind(&new_categories_json)
                        .bind(podcast_id)
                        .execute(pool)
                        .await?;
                    cleaned += 1;
                }
            },
        });
        if cleaned > 0 {
            info!("Cleaned blank categories from {} podcast(s)", cleaned);
        }
        Ok(())
    }

    // Add category to podcast - matches Python add_category function
    pub async fn add_category(&self, podcast_id: i32, user_id: i32, category: &str) -> AppResult<String> {
        dialect_match!(self, {
            pg(pool) => {
                // Fetch current categories
                let row = q::query(r#"SELECT categories FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                
                if let Some(row) = row {
                    let current_categories_str: String = row.try_get("categories").unwrap_or_default();
                    let mut categories = self.parse_categories_json(&current_categories_str).unwrap_or_default();
                    
                    // Check if category already exists
                    if categories.values().any(|v| v == category) {
                        return Ok("Category already exists.".to_string());
                    }
                    
                    // Add new category with a generated key (use the next available number)
                    let next_key = if categories.is_empty() {
                        "1".to_string()
                    } else {
                        let max_key = categories.keys()
                            .filter_map(|k| k.parse::<i32>().ok())
                            .max()
                            .unwrap_or(0);
                        (max_key + 1).to_string()
                    };
                    
                    categories.insert(next_key, category.to_string());
                    
                    // Convert back to JSON string
                    let new_categories_json = serde_json::to_string(&categories)
                        .unwrap_or_else(|_| "{}".to_string());
                    
                    // Update with new categories
                    q::query(r#"UPDATE "Podcasts" SET categories = $1 WHERE podcastid = $2 AND userid = $3"#)
                        .bind(&new_categories_json)
                        .bind(podcast_id)
                        .bind(user_id)
                        .execute(pool)
                        .await?;
                    
                    Ok("Category added!".to_string())
                } else {
                    Err(AppError::not_found("Podcast not found"))
                }
            },
            mysql(pool) => {
                // Fetch current categories
                let row = sqlx::query("SELECT Categories FROM Podcasts WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                
                if let Some(row) = row {
                    let current_categories_str: String = row.try_get("Categories").unwrap_or_default();
                    let mut categories = self.parse_categories_json(&current_categories_str).unwrap_or_default();
                    
                    // Check if category already exists
                    if categories.values().any(|v| v == category) {
                        return Ok("Category already exists.".to_string());
                    }
                    
                    // Add new category with a generated key (use the next available number)
                    let next_key = if categories.is_empty() {
                        "1".to_string()
                    } else {
                        let max_key = categories.keys()
                            .filter_map(|k| k.parse::<i32>().ok())
                            .max()
                            .unwrap_or(0);
                        (max_key + 1).to_string()
                    };
                    
                    categories.insert(next_key, category.to_string());
                    
                    // Convert back to JSON string
                    let new_categories_json = serde_json::to_string(&categories)
                        .unwrap_or_else(|_| "{}".to_string());
                    
                    // Update with new categories
                    sqlx::query("UPDATE Podcasts SET Categories = ? WHERE PodcastID = ? AND UserID = ?")
                        .bind(&new_categories_json)
                        .bind(podcast_id)
                        .bind(user_id)
                        .execute(pool)
                        .await?;
                    
                    Ok("Category added!".to_string())
                } else {
                    Err(AppError::not_found("Podcast not found"))
                }
            },
        })
    }

    // Call get auto download status - matches Python call_get_auto_download_status function exactly
    pub async fn call_get_auto_download_status(&self, podcast_id: i32, user_id: i32) -> AppResult<Option<bool>> {
        dialect_match!(self, {
            pg(pool) => {
                let row = q::query(r#"SELECT autodownload FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                    
                if let Some(row) = row {
                    let result: Option<bool> = row.try_get("autodownload")?;
                    Ok(result)
                } else {
                    Ok(None)
                }
            },
            mysql(pool) => {
                let row = sqlx::query("SELECT AutoDownload FROM Podcasts WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                    
                if let Some(row) = row {
                    let result: Option<bool> = row.try_get("AutoDownload")?;
                    Ok(result)
                } else {
                    Ok(None)
                }
            },
        })
    }

    // Get auto-queue status for a podcast (#648)
    pub async fn call_get_auto_queue_status(&self, podcast_id: i32, user_id: i32) -> AppResult<Option<bool>> {
        dialect_match!(self, {
            pg(pool) => {
                let row = q::query(r#"SELECT autoqueue FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;

                if let Some(row) = row {
                    let result: Option<bool> = row.try_get("autoqueue")?;
                    Ok(result)
                } else {
                    Ok(None)
                }
            },
            mysql(pool) => {
                let row = sqlx::query("SELECT AutoQueue FROM Podcasts WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;

                if let Some(row) = row {
                    let result: Option<bool> = row.try_get("AutoQueue")?;
                    Ok(result)
                } else {
                    Ok(None)
                }
            },
        })
    }

    // Get auto play next status for a podcast
    pub async fn get_auto_play_next_status(&self, podcast_id: i32, user_id: i32) -> AppResult<Option<bool>> {
        dialect_match!(self, {
            pg(pool) => {
                let row = q::query(r#"SELECT autoplaynext FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;

                if let Some(row) = row {
                    let result: Option<bool> = row.try_get("autoplaynext")?;
                    Ok(result)
                } else {
                    Ok(None)
                }
            },
            mysql(pool) => {
                let row = sqlx::query("SELECT AutoPlayNext FROM Podcasts WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;

                if let Some(row) = row {
                    let result: Option<bool> = row.try_get("AutoPlayNext")?;
                    Ok(result)
                } else {
                    Ok(None)
                }
            },
        })
    }

    // Get feed cutoff days - matches Python get_feed_cutoff_days function exactly
    pub async fn get_feed_cutoff_days(&self, podcast_id: i32, user_id: i32) -> AppResult<Option<i32>> {
        dialect_match!(self, {
            pg(pool) => {
                let row = q::query(r#"SELECT feedcutoffdays FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                    
                if let Some(row) = row {
                    let result: Option<i32> = row.try_get("feedcutoffdays")?;
                    Ok(result.or(Some(365))) // Default to 365 if null
                } else {
                    Ok(None)
                }
            },
            mysql(pool) => {
                let row = sqlx::query("SELECT FeedCutoffDays FROM Podcasts WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                    
                if let Some(row) = row {
                    let result: Option<i32> = row.try_get("FeedCutoffDays")?;
                    Ok(result.or(Some(365))) // Default to 365 if null
                } else {
                    Ok(None)
                }
            },
        })
    }

    // Per-podcast override; None goes back to the user's default.
    pub async fn set_podcast_auto_delete_on_complete(&self, user_id: i32, podcast_id: i32, enabled: Option<bool>) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET autodeleteoncomplete = $1 WHERE podcastid = $2 AND userid = $3"#)
                    .bind(enabled)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Podcasts SET AutoDeleteOnComplete = ? WHERE PodcastID = ? AND UserID = ?")
                    .bind(enabled)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    // Per-podcast number of automatic downloads to keep (0 = all); None goes back to the default.
    pub async fn set_podcast_keep_latest_downloads(&self, user_id: i32, podcast_id: i32, count: Option<i32>) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET keeplatestdownloads = $1 WHERE podcastid = $2 AND userid = $3"#)
                    .bind(count)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Podcasts SET KeepLatestDownloads = ? WHERE PodcastID = ? AND UserID = ?")
                    .bind(count)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    // Set podcast cover preference - per-podcast setting
    pub async fn set_podcast_cover_preference(&self, user_id: i32, podcast_id: i32, use_podcast_covers: bool) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET usepodcastcovers = $1, usepodcastcoverscustomized = TRUE WHERE podcastid = $2 AND userid = $3"#)
                    .bind(use_podcast_covers)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Podcasts SET UsePodcastCovers = ?, UsePodcastCoversCustomized = 1 WHERE PodcastID = ? AND UserID = ?")
                    .bind(use_podcast_covers as i32)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    // Clear podcast cover preference - reset to use global setting
    pub async fn clear_podcast_cover_preference(&self, user_id: i32, podcast_id: i32) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET usepodcastcovers = FALSE, usepodcastcoverscustomized = FALSE WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Podcasts SET UsePodcastCovers = 0, UsePodcastCoversCustomized = 0 WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    // Get per-podcast cover preference - for episode layout page
    pub async fn get_podcast_cover_preference(&self, user_id: i32, podcast_id: i32) -> AppResult<Option<bool>> {
        dialect_match!(self, {
            pg(pool) => {
                let result = q::query_scalar::<Option<bool>>(r#"SELECT usepodcastcovers FROM "Podcasts" WHERE podcastid = $1 AND userid = $2 AND usepodcastcoverscustomized = TRUE"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                Ok(result.flatten())
            },
            mysql(pool) => {
                let result = sqlx::query_scalar::<_, Option<i32>>("SELECT UsePodcastCovers FROM Podcasts WHERE PodcastID = ? AND UserID = ? AND UsePodcastCoversCustomized = 1")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                Ok(result.flatten().map(|val| val != 0))
            },
        })
    }

    // Get podcast notification status - matches Python get_podcast_notification_status function
    pub async fn get_podcast_notification_status(&self, podcast_id: i32, user_id: i32) -> AppResult<bool> {
        dialect_match!(self, {
            pg(pool) => {
                let row = q::query(r#"
                    SELECT notificationsenabled
                    FROM "Podcasts"
                    WHERE podcastid = $1 AND userid = $2
                "#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                
                if let Some(row) = row {
                    Ok(row.try_get("notificationsenabled").unwrap_or(false))
                } else {
                    Ok(false)
                }
            },
            mysql(pool) => {
                let row = sqlx::query("
                    SELECT NotificationsEnabled
                    FROM Podcasts
                    WHERE PodcastID = ? AND UserID = ?
                ")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                
                if let Some(row) = row {
                    let enabled: i8 = row.try_get("NotificationsEnabled").unwrap_or(0);
                    Ok(enabled != 0)
                } else {
                    Ok(false)
                }
            },
        })
    }

    // Update feed cutoff days - for update_feed_cutoff_days endpoint
    pub async fn update_feed_cutoff_days(&self, podcast_id: i32, user_id: i32, feed_cutoff_days: i32) -> AppResult<bool> {
        dialect_match!(self, {
            pg(pool) => {
                // First verify podcast exists and belongs to user
                let existing = q::query(r#"SELECT podcastid FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;

                if existing.is_none() {
                    return Ok(false);
                }

                // Update the feed cutoff days
                let result = q::query(r#"UPDATE "Podcasts" SET feedcutoffdays = $1 WHERE podcastid = $2 AND userid = $3"#)
                    .bind(feed_cutoff_days)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;

                Ok(result.rows_affected() > 0)
            },
            mysql(pool) => {
                // First verify podcast exists and belongs to user
                let existing = sqlx::query("SELECT PodcastID FROM Podcasts WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;

                if existing.is_none() {
                    return Ok(false);
                }

                // Update the feed cutoff days
                let result = sqlx::query("UPDATE Podcasts SET FeedCutoffDays = ? WHERE PodcastID = ? AND UserID = ?")
                    .bind(feed_cutoff_days)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;

                Ok(result.rows_affected() > 0)
            },
        })
    }

    /// Whether to play this podcast's video episodes without their picture. `None` when the user has no
    /// such podcast.
    pub async fn get_podcast_audio_only(&self, podcast_id: i32, user_id: i32) -> AppResult<Option<bool>> {
        Ok(dialect_match!(self, {
            pg(pool) => {
                q::query_scalar::<bool>(r#"SELECT audioonly FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?
            },
            mysql(pool) => {
                sqlx::query_scalar::<_, i64>("SELECT CAST(AudioOnly AS SIGNED) FROM Podcasts WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?
                    .map(|v| v != 0)
            },
        }))
    }

    /// False when the podcast isn't the user's.
    pub async fn set_podcast_audio_only(&self, podcast_id: i32, user_id: i32, enabled: bool) -> AppResult<bool> {
        let changed = dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET audioonly = $1 WHERE podcastid = $2 AND userid = $3"#)
                    .bind(enabled)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?
                    .rows_affected()
            },
            mysql(pool) => {
                // MySQL counts only changed rows, so an unchanged value is checked for separately.
                let n = sqlx::query("UPDATE Podcasts SET AudioOnly = ? WHERE PodcastID = ? AND UserID = ?")
                    .bind(enabled)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?
                    .rows_affected();
                if n == 0 && self.get_podcast_audio_only(podcast_id, user_id).await?.is_some() { 1 } else { n }
            },
        });
        Ok(changed > 0)
    }

    /// Whether an episode's file is a video.
    pub async fn episode_is_video(&self, episode_id: i32) -> AppResult<bool> {
        let video = dialect_match!(self, {
            pg(pool) => {
                q::query_scalar::<Option<bool>>(r#"SELECT is_video FROM "Episodes" WHERE episodeid = $1"#)
                    .bind(episode_id)
                    .fetch_optional(pool)
                    .await?
            },
            mysql(pool) => {
                sqlx::query_scalar::<_, Option<bool>>("SELECT IsVideo FROM Episodes WHERE EpisodeID = ?")
                    .bind(episode_id)
                    .fetch_optional(pool)
                    .await?
            },
        });
        Ok(video.flatten().unwrap_or(false))
    }
}
