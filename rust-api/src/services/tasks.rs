use crate::{
    error::AppResult,
    services::task_manager::TaskManager,
    database::DatabasePool,
};
use futures::Future;
use serde_json::Value;
use std::sync::Arc;
use sqlx::Row;
use tracing::{debug, warn};
use crate::database::dialect::dialect_match;
use crate::services::media::MediaRef;

// New function that actually downloads an episode and waits for completion
async fn download_episode_and_wait(
    db_pool: &crate::database::DatabasePool,
    episode_id: i32,
    user_id: i32,
) -> Result<String, crate::error::AppError> {
    tracing::info!("Starting actual download for episode {} for user {}", episode_id, user_id);
    
    // Get episode metadata from database
    let episode_info = dialect_match!(db_pool, {
        pg(pool) => {
            let row = q::query(r#"
                SELECT e.episodeurl, e.episodetitle, p.podcastname, 
                       e.episodepubdate
                FROM "Episodes" e
                JOIN "Podcasts" p ON e.feedid = p.feedid AND p.userid = $2
                WHERE e.episodeid = $1
            "#)
            .bind(episode_id)
            .bind(user_id)
            .fetch_one(pool)
            .await?;
            
            (
                row.try_get::<String, _>("episodeurl")?,
                row.try_get::<String, _>("episodetitle")?,
                row.try_get::<String, _>("podcastname")?,
                row.try_get::<Option<chrono::NaiveDateTime>, _>("episodepubdate")?,
            )
        },
        mysql(pool) => {
            let row = sqlx::query("
                SELECT e.EpisodeURL, e.EpisodeTitle, p.PodcastName, e.EpisodePubDate
                FROM Episodes e
                JOIN Podcasts p ON e.FeedID = p.FeedID AND p.UserID = ?
                WHERE e.EpisodeID = ?
            ")
            .bind(user_id)
            .bind(episode_id)
            .fetch_one(pool)
            .await?;
            
            (
                row.try_get::<String, _>("EpisodeURL")?,
                row.try_get::<String, _>("EpisodeTitle")?,
                row.try_get::<String, _>("PodcastName")?,
                row.try_get::<Option<chrono::NaiveDateTime>, _>("EpisodePubDate")?,
            )
        },
    });
    
    let (episode_url, episode_title, podcast_name, pub_date) = episode_info;
    
    // Create download directory structure
    let safe_podcast_name = podcast_name.chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' })
        .collect::<String>()
        .trim()
        .to_string();
    
    let safe_episode_title = episode_title.chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' })
        .collect::<String>()
        .trim()
        .to_string();
    
    let download_dir = std::path::Path::new(&crate::paths::downloads_dir()).join(&safe_podcast_name);
    if !download_dir.exists() {
        std::fs::create_dir_all(&download_dir)
            .map_err(|e| crate::error::AppError::Internal(format!("Failed to create download directory: {}", e)))?;
        // Ownership is handled by running the process as PUID:PGID (see startup.sh); no chown needed.
    }
    
    let pub_date_str = if let Some(date) = pub_date {
        date.format("%Y-%m-%d").to_string()
    } else {
        chrono::Utc::now().format("%Y-%m-%d").to_string()
    };
    
    let filename = format!("{}_{}_{}_{}.mp3", pub_date_str, safe_episode_title, user_id, episode_id);
    let file_path = download_dir.join(&filename);
    
    let _lock = crate::services::audio_processing::EpisodeDownloadLock::acquire(episode_id).await;
    if db_pool.check_downloaded(user_id, episode_id, false).await? {
        return Ok(episode_title);
    }

    // Link another user's download of this episode instead of fetching it again (see
    // spawn_download_podcast_episode).
    let reused = crate::services::audio_processing::reuse_download(db_pool, episode_id, user_id, &file_path).await;
    if reused.is_none() {
        // SSRF guard: episode_url originates from the podcast RSS <enclosure url>,
        // which is fully attacker-controlled. Reject loopback/private/link-local/
        // reserved destinations before issuing any server-side request.
        crate::services::url_guard::ensure_safe_public_url_async(&episode_url)
            .await
            .map_err(|reason| crate::error::AppError::Internal(format!("Refusing to download episode URL: {}", reason)))?;

        // Download the file. Redirects are re-validated by the same guard so a
        // public URL cannot 30x-redirect into the internal network.
        let client = crate::services::url_guard::guarded_client()
            .build()
            .map_err(|e| crate::error::AppError::Internal(format!("Failed to build HTTP client: {}", e)))?;
        let mut response = client.get(&episode_url)
            .header("Accept", "*/*")
            .header("User-Agent", "PinePods/1.0")
            .send()
            .await
            .map_err(|e| crate::error::AppError::Internal(format!("Failed to start download: {}", e)))?;
    
        if !response.status().is_success() {
            return Err(crate::error::AppError::Internal(format!("Server returned error: {}", response.status())));
        }
        ensure_episode_file(&response)?;
    
        // A leftover here may be a link other users play from: replace it, don't write into it.
        let _ = std::fs::remove_file(&file_path);
        let mut file = std::fs::File::create(&file_path)
            .map_err(|e| crate::error::AppError::Internal(format!("Failed to create file: {}", e)))?;
    
        // Download the content
        while let Some(chunk) = response.chunk().await.map_err(|e| crate::error::AppError::Internal(format!("Download failed: {}", e)))? {
            std::io::Write::write_all(&mut file, &chunk)
                .map_err(|e| crate::error::AppError::Internal(format!("Failed to write file: {}", e)))?;
        }
    
        // Close the file
        drop(file);
        // Ownership is handled by running the process as PUID:PGID (see startup.sh); no chown needed.
    }

    // Record download in database
    let file_size = tokio::fs::metadata(&file_path).await
        .map(|m| m.len() as i64)
        .unwrap_or(0);
        
    dialect_match!(db_pool, {
        pg(pool) => {
            q::query(r#"INSERT INTO "DownloadedEpisodes" (userid, episodeid, downloadedsize, downloadedlocation) VALUES ($1, $2, $3, $4)"#)
                .bind(user_id)
                .bind(episode_id)
                .bind(file_size)
                .bind(file_path.to_string_lossy().to_string())
                .execute(pool)
                .await?;
        },
        mysql(pool) => {
            sqlx::query("INSERT INTO DownloadedEpisodes (UserID, EpisodeID, DownloadedSize, DownloadedLocation) VALUES (?, ?, ?, ?)")
                .bind(user_id)
                .bind(episode_id)
                .bind(file_size)
                .bind(file_path.to_string_lossy().to_string())
                .execute(pool)
                .await?;
        },
    });
    
    let fingerprint = match reused {
        Some((_, fp)) => fp,
        None => crate::services::audio_processing::audio_fingerprint(&file_path.to_string_lossy()).await.ok(),
    };
    if let Some(fp) = &fingerprint {
        if let Err(e) = crate::services::audio_processing::set_download_fingerprint(db_pool, episode_id, user_id, fp).await {
            tracing::warn!("Could not store fingerprint for episode {}: {}", episode_id, e);
        }
    }
    crate::services::chapters::read_from_file(db_pool, episode_id, &file_path.to_string_lossy()).await;
    crate::services::audio_processing::maybe_detect_silence_after_download(db_pool.clone(), episode_id);
    crate::services::transcription::after_download(db_pool.clone(), MediaRef::Episode(episode_id), user_id);

    tracing::info!("Successfully downloaded episode {} - {}", episode_id, episode_title);
    Ok(episode_title)
}

/// Record a completed YouTube download in `DownloadedVideos` so it appears on the
/// Downloads page and in the per-video "downloaded" badge. This mirrors the podcast
/// episode path (which inserts into `DownloadedEpisodes`); the YouTube download workers
/// previously wrote the audio file to disk but never registered it, leaving the download
/// orphaned. Idempotent: no-op when the row already exists.
async fn record_youtube_download(
    db_pool: &crate::database::DatabasePool,
    user_id: i32,
    video_id: i32,
    output_path: &str,
) -> AppResult<()> {
    let file_size = tokio::fs::metadata(output_path)
        .await
        .map(|m| m.len() as i64)
        .unwrap_or(0);
    dialect_match!(db_pool, {
        pg(pool) => {
            let existing = q::query(r#"SELECT 1 FROM "DownloadedVideos" WHERE userid = $1 AND videoid = $2"#)
                .bind(user_id)
                .bind(video_id)
                .fetch_optional(pool)
                .await?;
            if existing.is_none() {
                // One transaction, so the download and its count appear together.
                let mut tx = q::begin(pool).await?;
                q::query(r#"INSERT INTO "DownloadedVideos" (userid, videoid, downloadedsize, downloadedlocation) VALUES ($1, $2, $3, $4)"#)
                    .bind(user_id)
                    .bind(video_id)
                    .bind(file_size)
                    .bind(output_path)
                    .execute(&mut *tx)
                    .await?;
                q::query(r#"UPDATE "UserStats" SET episodesdownloaded = episodesdownloaded + 1 WHERE userid = $1"#)
                    .bind(user_id)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
            }
        },
        mysql(pool) => {
            let existing = sqlx::query("SELECT 1 FROM DownloadedVideos WHERE UserID = ? AND VideoID = ?")
                .bind(user_id)
                .bind(video_id)
                .fetch_optional(pool)
                .await?;
            if existing.is_none() {
                let mut tx = pool.begin().await?;
                sqlx::query("INSERT INTO DownloadedVideos (UserID, VideoID, DownloadedSize, DownloadedLocation) VALUES (?, ?, ?, ?)")
                    .bind(user_id)
                    .bind(video_id)
                    .bind(file_size)
                    .bind(output_path)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("UPDATE UserStats SET EpisodesDownloaded = EpisodesDownloaded + 1 WHERE UserID = ?")
                    .bind(user_id)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
            }
        },
    });
    Ok(())
}

/// What an AI job's card says while another job holds the sidecar's model.
const WAITING_FOR_AI: &str = "Waiting for another AI job…";

/// Run one transcription under an existing task, publishing live progress from the AI sidecar.
async fn run_transcribe_task(
    db_pool: &DatabasePool,
    task_manager: Arc<TaskManager>,
    task_id: String,
    media: MediaRef,
    user_id: i32,
    force: bool,
) {
    use crate::services::ai_client::JobProgress;
    use std::sync::atomic::{AtomicU32, Ordering};
    let episode_id = media.id();
    use std::time::Duration;

    // A ticker publishes the latest progress (0–100) at once and every 2 s, and each new text at
    // once; it stops when the transcription is done.
    let progress = Arc::new(AtomicU32::new(1));
    let (text_tx, mut text_rx) = tokio::sync::mpsc::unbounded_channel::<&'static str>();
    let ticker = {
        let tm = task_manager.clone();
        let tid = task_id.clone();
        let prog = progress.clone();
        tokio::spawn(async move {
            let mut text = "Transcribing…";
            loop {
                let p = prog.load(Ordering::Relaxed).max(1) as f64;
                let _ = tm
                    .update_task_progress_with_item_id(&tid, p, Some(text.to_string()), Some(episode_id), Some("transcribe_episode".to_string()))
                    .await;
                tokio::select! {
                    biased;
                    next = text_rx.recv() => match next {
                        Some(t) => text = t,
                        None => break,
                    },
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
            }
        })
    };

    let cb_progress = progress.clone();
    let mut waiting = None;
    let on_progress = move |p: JobProgress| {
        cb_progress.store((p.fraction * 100.0).round() as u32, Ordering::Relaxed);
        if waiting.replace(p.waiting) != Some(p.waiting) {
            let _ = text_tx.send(if p.waiting { WAITING_FOR_AI } else { "Transcribing…" });
        }
    };

    let result =
        crate::services::transcription::transcribe_episode(db_pool, media, force, Some(user_id), on_progress).await;
    let _ = ticker.await;

    match result {
        Ok(_) => {
            if let Err(e) = task_manager
                .complete_task(
                    &task_id,
                    Some(serde_json::json!({ "episode_id": episode_id, "is_youtube": media.is_video() })),
                    None,
                )
                .await
            {
                tracing::error!("Failed to mark transcribe task {} completed: {}", task_id, e);
            }
        }
        Err(e) => {
            tracing::error!("Transcribe task {} failed: {}", task_id, e);
            let _ = task_manager.fail_task(&task_id, e).await;
        }
    }
}

#[derive(Clone)]
pub struct TaskSpawner {
    task_manager: Arc<TaskManager>,
    db_pool: DatabasePool,
    /// A public demo: refuse downloads and AI work, however they are started.
    demo: bool,
}

impl TaskSpawner {
    pub fn new(task_manager: Arc<TaskManager>, db_pool: DatabasePool) -> Self {
        Self { task_manager, db_pool, demo: false }
    }

    /// Refuse downloads and AI work (`DEMO_MODE`).
    pub fn with_demo(mut self, demo: bool) -> Self {
        self.demo = demo;
        self
    }

    fn refuse_on_demo(&self) -> AppResult<()> {
        if self.demo {
            Err(crate::error::AppError::forbidden(crate::services::demo::DISABLED_MESSAGE))
        } else {
            Ok(())
        }
    }

    pub fn is_demo(&self) -> bool {
        self.demo
    }

    pub fn db_pool(&self) -> &DatabasePool {
        &self.db_pool
    }

    pub async fn spawn_task<F, Fut>(
        &self,
        task_type: String,
        user_id: i32,
        task_fn: F,
    ) -> AppResult<String>
    where
        F: FnOnce(String, Arc<TaskManager>, DatabasePool) -> Fut + Send + 'static,
        Fut: Future<Output = AppResult<Value>> + Send + 'static,
    {
        let task_type_for_log = task_type.clone();
        let task_id = self.task_manager.create_task(task_type, user_id).await?;
        let task_manager = self.task_manager.clone();
        let db_pool = self.db_pool.clone();
        let task_id_clone = task_id.clone();

        tokio::spawn(async move {
            match task_fn(task_id_clone.clone(), task_manager.clone(), db_pool).await {
                Ok(result) => {
                    if let Err(e) = task_manager
                        .complete_task(&task_id_clone, Some(result), None)
                        .await
                    {
                        tracing::error!("Failed to mark task {} as completed: {}", task_id_clone, e);
                    }
                }
                Err(e) => {
                    // Surface the failure in the server logs too -- otherwise it only reaches the
                    // task/websocket layer, which makes background failures (e.g. a restore that
                    // errors out) invisible in the container logs.
                    tracing::error!("Task {} ({}) failed: {}", task_id_clone, task_type_for_log, e);
                    if let Err(err) = task_manager
                        .fail_task(&task_id_clone, e.to_string())
                        .await
                    {
                        tracing::error!("Failed to mark task {} as failed: {}", task_id_clone, err);
                    }
                }
            }
        });

        Ok(task_id)
    }

    pub async fn spawn_simple_task<F, Fut>(
        &self,
        task_type: String,
        user_id: i32,
        task_fn: F,
    ) -> AppResult<String>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = AppResult<Value>> + Send + 'static,
    {
        self.spawn_task(task_type, user_id, move |_task_id, _task_manager, _db_pool| {
            task_fn()
        })
        .await
    }

    pub async fn spawn_progress_task<F, Fut>(
        &self,
        task_type: String,
        user_id: i32,
        task_fn: F,
    ) -> AppResult<String>
    where
        F: FnOnce(Arc<dyn ProgressReporter>) -> Fut + Send + 'static,
        Fut: Future<Output = AppResult<Value>> + Send + 'static,
    {
        self.spawn_task(task_type, user_id, move |task_id, task_manager, _db_pool| {
            let reporter = Arc::new(TaskProgressReporter {
                task_id,
                task_manager,
            });
            task_fn(reporter)
        })
        .await
    }
}

#[async_trait::async_trait]
pub trait ProgressReporter: Send + Sync {
    async fn update_progress(&self, progress: f64, message: Option<String>) -> AppResult<()>;
}

pub struct TaskProgressReporter {
    task_id: String,
    task_manager: Arc<TaskManager>,
}

#[async_trait::async_trait]
impl ProgressReporter for TaskProgressReporter {
    async fn update_progress(&self, progress: f64, message: Option<String>) -> AppResult<()> {
        self.task_manager
            .update_task_progress(&self.task_id, progress, message)
            .await
    }
}

impl TaskSpawner {
    // Download task spawners for podcast episodes and YouTube videos
    pub async fn spawn_download_podcast_episode(&self, episode_id: i32, user_id: i32) -> AppResult<String> {
        self.spawn_episode_download(episode_id, user_id, false).await
    }

    /// A download auto-download starts, marked so "keep the latest N" may remove it later.
    pub async fn spawn_auto_download_podcast_episode(&self, episode_id: i32, user_id: i32) -> AppResult<String> {
        self.spawn_episode_download(episode_id, user_id, true).await
    }

    async fn spawn_episode_download(&self, episode_id: i32, user_id: i32, auto: bool) -> AppResult<String> {
        self.refuse_on_demo()?;
        let db_pool = self.db_pool.clone();
        
        // Create task with episode_id as item_id for frontend compatibility
        let task_id = self.task_manager.create_task_with_item_id(
            "download_episode".to_string(),
            user_id,
            Some(episode_id),
        ).await?;
        
        let task_manager = self.task_manager.clone();
        let task_id_clone = task_id.clone();
        let task_manager_for_completion = task_manager.clone();
        let task_id_for_completion = task_id_clone.clone();

        tokio::spawn(async move {
            let result = async move {
                tracing::info!("Downloading podcast episode {} for user {}", episode_id, user_id);
                
                // Update progress to starting with item_id
                task_manager.update_task_progress_with_details(&task_id_clone, 0.0, Some("Starting download...".to_string()), Some(episode_id), Some("podcast_download".to_string()), None).await?;
                
                // Get complete episode metadata from database
                let episode_info = dialect_match!(&db_pool, {
                    pg(pool) => {
                        let row = q::query(r#"
                            SELECT e."episodeurl", e."episodetitle", p."podcastname",
                                   e."episodepubdate", p."author", e."episodeartwork", p."artworkurl",
                                   e."episodedescription", p."username", p."password",
                                   p."feedurl", e."episodeguid", e."episodeduration"
                            FROM "Episodes" e
                            JOIN "Podcasts" p ON e."feedid" = p."feedid" AND p."userid" = $2
                            WHERE e."episodeid" = $1
                        "#)
                        .bind(episode_id)
                        .bind(user_id)
                        .fetch_one(pool)
                        .await?;

                        (
                            row.try_get::<String, _>("episodeurl")?,
                            row.try_get::<String, _>("episodetitle")?,
                            row.try_get::<String, _>("podcastname")?,
                            row.try_get::<Option<chrono::NaiveDateTime>, _>("episodepubdate")?,
                            row.try_get::<Option<String>, _>("author")?,
                            row.try_get::<Option<String>, _>("episodeartwork")?,
                            row.try_get::<Option<String>, _>("artworkurl")?,
                            row.try_get::<Option<String>, _>("episodedescription")?,
                            row.try_get::<Option<String>, _>("username")?,
                            row.try_get::<Option<String>, _>("password")?,
                            row.try_get::<Option<String>, _>("feedurl")?,
                            row.try_get::<Option<String>, _>("episodeguid")?,
                            row.try_get::<Option<i32>, _>("episodeduration")?
                        )
                    },
                    mysql(pool) => {
                        let row = sqlx::query("
                            SELECT e.EpisodeURL, e.EpisodeTitle, p.PodcastName,
                                   e.EpisodePubDate, p.Author, e.EpisodeArtwork, p.ArtworkURL,
                                   e.EpisodeDescription, p.Username, p.Password,
                                   p.FeedURL, e.EpisodeGUID, e.EpisodeDuration
                            FROM Episodes e
                            JOIN Podcasts p ON e.FeedID = p.FeedID AND p.UserID = ?
                            WHERE e.EpisodeID = ?
                        ")
                        .bind(user_id)
                        .bind(episode_id)
                        .fetch_one(pool)
                        .await?;

                        (
                            row.try_get::<String, _>("EpisodeURL")?,
                            row.try_get::<String, _>("EpisodeTitle")?,
                            row.try_get::<String, _>("PodcastName")?,
                            row.try_get::<Option<chrono::NaiveDateTime>, _>("EpisodePubDate")?,
                            row.try_get::<Option<String>, _>("Author")?,
                            row.try_get::<Option<String>, _>("EpisodeArtwork")?,
                            row.try_get::<Option<String>, _>("ArtworkURL")?,
                            row.try_get::<Option<String>, _>("EpisodeDescription")?,
                            row.try_get::<Option<String>, _>("Username")?,
                            row.try_get::<Option<String>, _>("Password")?,
                            row.try_get::<Option<String>, _>("FeedURL")?,
                            row.try_get::<Option<String>, _>("EpisodeGUID")?,
                            row.try_get::<Option<i32>, _>("EpisodeDuration")?
                        )
                    },
                });

                let (episode_url, episode_title, podcast_name, pub_date, author, episode_artwork, artwork_url, description, feed_username, feed_password, feed_url, episode_guid, episode_duration) = episode_info;

                task_manager.set_task_metadata(&task_id_clone, Some(episode_title.clone()), Some(podcast_name.clone())).await?;

                let status_message = format!("Preparing {}", episode_title);
                task_manager.update_task_progress_with_details(&task_id_clone, 10.0, Some(status_message.clone()), Some(episode_id), Some("podcast_download".to_string()), Some(episode_title.clone())).await?;
                
                // The enclosure URL comes from the feed, so it can point anywhere.
                crate::services::url_guard::ensure_safe_public_url_async(&episode_url)
                    .await
                    .map_err(|reason| crate::error::AppError::internal(&format!("Refusing to download episode URL: {}", reason)))?;

                // Create download directory structure like Python version
                let safe_podcast_name = podcast_name.chars()
                    .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' })
                    .collect::<String>()
                    .trim()
                    .to_string();
                
                let safe_episode_title = episode_title.chars()
                    .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' })
                    .collect::<String>()
                    .trim()
                    .to_string();
                
                // Create podcast-specific directory (like Python version)
                let download_dir = std::path::Path::new(&crate::paths::downloads_dir()).join(&safe_podcast_name);
                if !download_dir.exists() {
                    std::fs::create_dir_all(&download_dir)
                        .map_err(|e| crate::error::AppError::internal(&format!("Failed to create download directory: {}", e)))?;
                    // Ownership is handled by running the process as PUID:PGID (see startup.sh); no chown needed.
                }
                
                // Format date for filename (like Python version)
                let pub_date_str = if let Some(date) = pub_date {
                    date.format("%Y-%m-%d").to_string()
                } else {
                    chrono::Utc::now().format("%Y-%m-%d").to_string()
                };
                
                // Create filename with date, title, and IDs (like Python version)
                let filename = format!("{}_{}_{}_{}.mp3", pub_date_str, safe_episode_title, user_id, episode_id);
                let file_path = download_dir.join(&filename);
                
                let status_message = format!("Connecting to {}", episode_title);
                task_manager.update_task_progress_with_details(&task_id_clone, 20.0, Some(status_message), Some(episode_id), Some("podcast_download".to_string()), Some(episode_title.clone())).await?;
                
                let lock = crate::services::audio_processing::EpisodeDownloadLock::acquire(episode_id).await;
                // Asked for twice at once: the first one made the download.
                if db_pool.check_downloaded(user_id, episode_id, false).await? {
                    if !auto {
                        db_pool.mark_download_manual(user_id, episode_id).await?;
                    }
                    return Ok(serde_json::json!({
                        "episode_id": episode_id,
                        "user_id": user_id,
                        "status": "already_downloaded"
                    }));
                }

                // Another user's server download of this episode is linked instead of fetched
                // again, so everyone plays the copy ads were detected on.
                let reused = crate::services::audio_processing::reuse_download(&db_pool, episode_id, user_id, &file_path).await;
                let (downloaded, mut fingerprint) = if let Some((size, fp)) = reused.clone() {
                    (size, fp)
                } else {
                    // Download the file. Send a podcast-client User-Agent first; some hosts
                    // (e.g. Buzzsprout) reject requests without one with 403 Forbidden.
                    let client = crate::services::url_guard::guarded_client()
                        .build()
                        .map_err(|e| crate::error::AppError::internal(&format!("Failed to build HTTP client: {}", e)))?;
                    let build_request = |client: &reqwest::Client, user_agent: &str| {
                        let mut request = client
                            .get(&episode_url)
                            .header("User-Agent", user_agent)
                            .header("Accept", "*/*");
                        if let Some((username, password)) = crate::services::http::feed_credentials_for(&episode_url, feed_url.as_deref().unwrap_or_default(), feed_username.as_deref(), feed_password.as_deref()) {
                            request = request.basic_auth(username, Some(password));
                        }
                        request
                    };

                    let mut response = build_request(&client, "PinePods/1.0")
                        .send()
                        .await
                        .map_err(|e| crate::error::AppError::internal(&format!("Failed to start download: {}", e)))?;

                    // If we get a 403, the host may be blocking podcast-client User-Agents.
                    // Retry with a browser User-Agent as a fallback (mirrors feed-refresh fetch).
                    if response.status() == reqwest::StatusCode::FORBIDDEN {
                        tracing::debug!("Download got 403 for episode {}, retrying with browser User-Agent", episode_id);
                        let browser_response = build_request(&client, "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36")
                            .send()
                            .await
                            .map_err(|e| crate::error::AppError::internal(&format!("Failed to start download: {}", e)))?;
                        if browser_response.status().is_success() {
                            response = browser_response;
                        }
                    }

                    if !response.status().is_success() {
                        return Err(crate::error::AppError::internal(&format!("Server returned error: {}", response.status())));
                    }
                    ensure_episode_file(&response)?;

                    let total_size = response.content_length().unwrap_or(0);
                    let mut downloaded = 0;
                    // A leftover here may be a link other users play from: replace it, don't
                    // write into it.
                    let _ = std::fs::remove_file(&file_path);
                    let mut file = std::fs::File::create(&file_path)
                        .map_err(|e| crate::error::AppError::internal(&format!("Failed to create file: {}", e)))?;
                
                    let status_message = format!("Starting download {}", episode_title);
                    task_manager.update_task_progress_with_details(&task_id_clone, 25.0, Some(status_message), Some(episode_id), Some("podcast_download".to_string()), Some(episode_title.clone())).await?;
                
                    // Download in chunks with progress updates (throttled)
                    use std::io::Write;
                    let mut last_reported_progress = 0.0;
                
                    while let Some(chunk) = response.chunk().await
                        .map_err(|e| crate::error::AppError::internal(&format!("Download failed: {}", e)))?
                    {
                        file.write_all(&chunk)
                            .map_err(|e| crate::error::AppError::internal(&format!("Failed to write file: {}", e)))?;
                    
                        downloaded += chunk.len() as u64;
                    
                        if total_size > 0 {
                            let progress = 25.0 + (downloaded as f64 / total_size as f64) * 65.0; // 25% to 90%
                        
                            // Only send WebSocket updates every 10% to avoid overwhelming the browser
                            if progress - last_reported_progress >= 10.0 || downloaded == total_size {
                                let status_message = format!("Downloading {}", episode_title);
                                task_manager.update_task_progress_with_details(
                                    &task_id_clone, 
                                    progress, 
                                    Some(status_message), 
                                    Some(episode_id), 
                                    Some("podcast_download".to_string()),
                                    Some(episode_title.clone())
                                ).await?;
                                last_reported_progress = progress;
                            }
                        }
                    }
                
                    file.flush()
                        .map_err(|e| crate::error::AppError::internal(&format!("Failed to flush file: {}", e)))?;
                
                    drop(file); // Close the file handle before metadata operations
                    // Ownership is handled by running the process as PUID:PGID (see startup.sh); no chown needed.
                    (downloaded, None)
                };

                let status_message = format!("Processing {}", episode_title);
                task_manager.update_task_progress_with_details(&task_id_clone, 85.0, Some(status_message), Some(episode_id), Some("podcast_download".to_string()), Some(episode_title.clone())).await?;
                
                // Build the shared metadata used for both ID3 tagging and sidecars.
                let episode_meta = crate::services::download_metadata::EpisodeMetadata {
                    title: episode_title.clone(),
                    artist: author.clone().unwrap_or_else(|| "Unknown".to_string()),
                    album: podcast_name.clone(),
                    date: pub_date,
                    description: description.clone(),
                    feed_url: feed_url.clone(),
                    episode_url: Some(episode_url.clone()),
                    guid: episode_guid.clone(),
                    duration: episode_duration,
                    episode_artwork: episode_artwork.clone(),
                    podcast_artwork: artwork_url.clone(),
                };

                // Add metadata to the downloaded file (a reused copy is already tagged)
                if reused.is_none() {
                    if let Err(e) = crate::services::download_metadata::add_podcast_metadata(
                        &file_path,
                        &episode_meta,
                    ).await {
                        tracing::warn!("Failed to add metadata to {}: {}", file_path.display(), e);
                    }
                    fingerprint = crate::services::audio_processing::audio_fingerprint(&file_path.to_string_lossy()).await.ok();
                }

                // Optional sidecar artifacts (folder.jpg, episode cover, metadata files).
                // Controlled by admin AppSettings; defaults keep the download tree unchanged.
                let download_settings = db_pool
                    .get_download_settings()
                    .await
                    .unwrap_or_else(|e| {
                        tracing::warn!("Failed to read download settings, skipping sidecars: {}", e);
                        crate::services::download_metadata::DownloadSettings::disabled()
                    });
                if download_settings.any_enabled() {
                    crate::services::download_metadata::write_sidecars(
                        &download_dir,
                        &file_path,
                        &episode_meta,
                        &download_settings,
                    ).await;
                }
                
                let status_message = format!("Finalizing {}", episode_title);
                task_manager.update_task_progress_with_details(&task_id_clone, 90.0, Some(status_message), Some(episode_id), Some("podcast_download".to_string()), Some(episode_title.clone())).await?;
                
                // Update database with download info
                dialect_match!(&db_pool, {
                    pg(pool) => {
                        // One transaction, so the download and its count appear together.
                        let mut tx = q::begin(pool).await?;
                        q::query(r#"
                            INSERT INTO "DownloadedEpisodes" (userid, episodeid, downloadedsize, downloadedlocation, autodownloaded)
                            VALUES ($1, $2, $3, $4, $5)
                        "#)
                        .bind(user_id)
                        .bind(episode_id)
                        .bind(downloaded as i64)
                        .bind(file_path.to_string_lossy().as_ref())
                        .bind(auto)
                        .execute(&mut *tx)
                        .await?;

                        // Update UserStats table to increment EpisodesDownloaded count
                        q::query(r#"
                            UPDATE "UserStats" SET episodesdownloaded = episodesdownloaded + 1 WHERE userid = $1
                        "#)
                        .bind(user_id)
                        .execute(&mut *tx)
                        .await?;
                        tx.commit().await?;
                    },
                    mysql(pool) => {
                        let mut tx = pool.begin().await?;
                        sqlx::query("
                            INSERT INTO DownloadedEpisodes (UserID, EpisodeID, DownloadedSize, DownloadedLocation, AutoDownloaded)
                            VALUES (?, ?, ?, ?, ?)
                        ")
                        .bind(user_id)
                        .bind(episode_id)
                        .bind(downloaded as i64)
                        .bind(file_path.to_string_lossy().as_ref())
                        .bind(auto)
                        .execute(&mut *tx)
                        .await?;

                        // Update UserStats table to increment EpisodesDownloaded count
                        sqlx::query("
                            UPDATE UserStats SET EpisodesDownloaded = EpisodesDownloaded + 1 WHERE UserID = ?
                        ")
                        .bind(user_id)
                        .execute(&mut *tx)
                        .await?;
                        tx.commit().await?;
                    },
                });
                
                drop(lock);

                // The new episode is safely here; older automatic downloads may make room.
                if auto {
                    if let Err(e) = db_pool.prune_auto_downloads(Some((user_id, episode_id))).await {
                        tracing::warn!("Could not remove older automatic downloads: {}", e);
                    }
                }

                let status_message = format!("Downloaded {}", episode_title);
                task_manager.update_task_progress_with_details(&task_id_clone, 100.0, Some(status_message), Some(episode_id), Some("podcast_download".to_string()), Some(episode_title.clone())).await?;

                // Kick off silence detection in the background if the podcast opted in. Runs
                // detached so it never delays the download's completion.
                crate::services::audio_processing::maybe_detect_silence_after_download(db_pool.clone(), episode_id);

                // Before transcribing: an episode with chapters in its file needs none made.
                crate::services::chapters::read_from_file(&db_pool, episode_id, &file_path.to_string_lossy()).await;

                if let Some(fp) = &fingerprint {
                    if let Err(e) = crate::services::audio_processing::set_download_fingerprint(&db_pool, episode_id, user_id, fp).await {
                        tracing::warn!("Could not store fingerprint for episode {}: {}", episode_id, e);
                    }
                }

                // Ads the user asked to find once this download finished, else the usual
                // auto-transcription (which also moves ad times onto this copy when needed).
                let queued = crate::services::auto_processing::take_queued_download(episode_id, user_id);
                if crate::services::ad_detection::take_detect_after_download(episode_id, user_id) {
                    let spawner = TaskSpawner::new(task_manager.clone(), db_pool.clone());
                    if let Err(e) = spawner.spawn_detect_ads(MediaRef::Episode(episode_id), user_id, true).await {
                        tracing::warn!("Could not start ad detection for episode {}: {}", episode_id, e);
                    }
                } else if queued {
                    let spawner = TaskSpawner::new(task_manager.clone(), db_pool.clone());
                    crate::services::auto_processing::after_queued_download(&spawner, episode_id, user_id).await;
                } else {
                    crate::services::transcription::after_download(db_pool.clone(), MediaRef::Episode(episode_id), user_id);
                }

                Ok(serde_json::json!({
                    "episode_id": episode_id,
                    "user_id": user_id,
                    "status": "downloaded",
                    "file_path": file_path.to_string_lossy(),
                    "file_size": downloaded
                }))
            };

            match result.await {
                Ok(result) => {
                    if let Err(e) = task_manager_for_completion
                        .complete_task(&task_id_for_completion, Some(result), None)
                        .await
                    {
                        tracing::error!("Failed to mark task {} as completed: {}", task_id_for_completion, e);
                    }
                }
                Err(e) => {
                    crate::services::auto_processing::take_queued_download(episode_id, user_id);
                    if let Err(err) = task_manager_for_completion
                        .fail_task(&task_id_for_completion, e.to_string())
                        .await
                    {
                        tracing::error!("Failed to mark task {} as failed: {}", task_id_for_completion, err);
                    }
                }
            }
        });

        Ok(task_id)
    }

    /// Manually (re-)run silence detection for a single episode as a tracked background task.
    /// `force` re-analyzes even if the episode was already processed.
    pub async fn spawn_detect_silence(&self, episode_id: i32, user_id: i32, force: bool) -> AppResult<String> {
        self.refuse_on_demo()?;
        let db_pool = self.db_pool.clone();
        self.spawn_simple_task(
            "detect_silence".to_string(),
            user_id,
            move || async move {
                let count = crate::services::audio_processing::analyze_episode_silence(
                    &db_pool, episode_id, force, None,
                )
                .await
                .map_err(|e| crate::error::AppError::internal(&e))?;
                Ok(serde_json::json!({ "episode_id": episode_id, "segments": count }))
            },
        )
        .await
    }

    /// Manually (re-)transcribe a single episode or video as a tracked background task. Reports live
    /// progress (streamed from the AI sidecar) so the queue shows a moving percentage rather than
    /// sitting on "pending" for a long episode.
    pub async fn spawn_transcribe_episode(&self, media: MediaRef, user_id: i32, force: bool) -> AppResult<String> {
        self.refuse_on_demo()?;
        let task_id = self
            .task_manager
            .create_media_task("transcribe_episode", user_id, media)
            .await?;
        let (db_pool, task_manager, id) = (self.db_pool.clone(), self.task_manager.clone(), task_id.clone());
        tokio::spawn(async move {
            run_transcribe_task(&db_pool, task_manager, id, media, user_id, force).await;
        });
        Ok(task_id)
    }

    /// Queue transcriptions for several episodes or videos. Each gets its own task (shown as queued), and
    /// they start in order, as many at once as the AI settings allow. Batches wait behind each other.
    pub async fn spawn_bulk_transcribe(&self, items: Vec<MediaRef>, user_id: i32, force: bool) -> AppResult<Vec<String>> {
        self.refuse_on_demo()?;
        /// What's running, from any batch. The batch whose turn it is holds the lock.
        static RUNNING: std::sync::LazyLock<tokio::sync::Mutex<tokio::task::JoinSet<()>>> =
            std::sync::LazyLock::new(Default::default);

        let mut jobs = Vec::with_capacity(items.len());
        for media in items {
            let task_id = self
                .task_manager
                .create_media_task("transcribe_episode", user_id, media)
                .await?;
            let _ = self
                .task_manager
                .update_task_progress_with_item_id(&task_id, 0.0, Some("Queued".to_string()), Some(media.id()), Some("transcribe_episode".to_string()))
                .await;
            jobs.push((task_id, media));
        }
        let task_ids = jobs.iter().map(|(id, _)| id.clone()).collect();
        let (db_pool, task_manager) = (self.db_pool.clone(), self.task_manager.clone());
        tokio::spawn(async move {
            let mut running = RUNNING.lock().await;
            for (task_id, media) in jobs {
                while running.try_join_next().is_some() {}
                // Read each time, so a changed setting applies to a batch that's underway.
                while running.len() >= crate::services::ai_settings::bulk_transcriptions_at_once(&db_pool).await {
                    running.join_next().await;
                }
                if !task_manager.still_queued(&task_id).await {
                    continue;
                }
                let (db_pool, task_manager) = (db_pool.clone(), task_manager.clone());
                running.spawn(async move {
                    run_transcribe_task(&db_pool, task_manager, task_id, media, user_id, force).await;
                });
            }
        });
        Ok(task_ids)
    }

    /// Detect ads for a single episode or video as a tracked background task, reporting live progress
    /// (one step per detection window). Transcribes first if needed (#790), shown as its own step.
    pub async fn spawn_detect_ads(&self, media: MediaRef, user_id: i32, force: bool) -> AppResult<String> {
        self.refuse_on_demo()?;
        use crate::services::ad_detection::AdStage;
        use crate::services::ai_client::JobProgress;
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::time::Duration;
        let episode_id = media.id();

        let db_pool = self.db_pool.clone();
        let task_manager = self.task_manager.clone();
        let task_id = task_manager
            .create_media_task("detect_ads", user_id, media)
            .await?;
        let task_id_clone = task_id.clone();

        tokio::spawn(async move {
            // A ticker publishes the latest progress (0–100) at once and every 2 s, and each new
            // step or waiting state at once; it stops when the detection is done and every step
            // has been shown.
            let progress = Arc::new(AtomicU32::new(1));
            let (step_tx, mut step_rx) = tokio::sync::mpsc::unbounded_channel::<(AdStage, bool)>();
            let ticker = {
                let tm = task_manager.clone();
                let tid = task_id_clone.clone();
                let prog = progress.clone();
                tokio::spawn(async move {
                    let (mut text, mut transcribed) = ("Detecting ads…".to_string(), false);
                    loop {
                        let p = prog.load(Ordering::Relaxed).max(1) as f64;
                        let _ = tm
                            .update_task_progress_with_item_id(&tid, p, Some(text.clone()), Some(episode_id), Some("detect_ads".to_string()))
                            .await;
                        tokio::select! {
                            biased;
                            step = step_rx.recv() => match step {
                                Some((AdStage::Transcribing, waiting)) => {
                                    transcribed = true;
                                    text = format!("Step 1 of 2: {}", if waiting { WAITING_FOR_AI } else { "Transcribing…" });
                                }
                                Some((AdStage::Detecting, waiting)) => {
                                    let step = if transcribed { "Step 2 of 2: " } else { "" };
                                    text = format!("{step}{}", if waiting { WAITING_FOR_AI } else { "Detecting ads…" });
                                }
                                None => break,
                            },
                            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                        }
                    }
                })
            };

            let cb_progress = progress.clone();
            let mut last = None;
            let on_progress = move |step: AdStage, p: JobProgress| {
                cb_progress.store((p.fraction * 100.0).round() as u32, Ordering::Relaxed);
                if last.replace((step, p.waiting)) != Some((step, p.waiting)) {
                    let _ = step_tx.send((step, p.waiting));
                }
            };

            let result = crate::services::ad_detection::detect_episode_ads(
                &db_pool, media, force, Some(user_id), on_progress,
            )
            .await;
            let _ = ticker.await;

            match result {
                Ok(count) => {
                    if let Err(e) = task_manager
                        .complete_task(
                            &task_id_clone,
                            Some(serde_json::json!({
                                "episode_id": episode_id, "is_youtube": media.is_video(), "ads": count,
                            })),
                            None,
                        )
                        .await
                    {
                        tracing::error!("Failed to mark detect_ads task {} completed: {}", task_id_clone, e);
                    }
                }
                Err(e) => {
                    tracing::error!("Detect-ads task {} failed: {}", task_id_clone, e);
                    let _ = task_manager.fail_task(&task_id_clone, e).await;
                }
            }
        });

        Ok(task_id)
    }

    /// Pull a model into the AI sidecar as a tracked background task, reporting download progress.
    pub async fn spawn_pull_model(&self, spec: crate::services::ai_client::PullSpec, user_id: i32) -> AppResult<String> {
        self.refuse_on_demo()?;
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::time::Duration;

        let task_manager = self.task_manager.clone();
        let task_id = task_manager
            .create_task_with_item_id("pull_model".to_string(), user_id, None)
            .await?;
        let task_id_clone = task_id.clone();
        let label = spec.model.clone();

        tokio::spawn(async move {
            let msg = format!("Pulling {}…", label);
            let _ = task_manager
                .update_task_progress_with_item_id(&task_id_clone, 1.0, Some(msg.clone()), None, Some("pull_model".to_string()))
                .await;

            let progress = Arc::new(AtomicU32::new(1));
            let ticker = {
                let tm = task_manager.clone();
                let tid = task_id_clone.clone();
                let prog = progress.clone();
                let msg = msg.clone();
                tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        let p = prog.load(Ordering::Relaxed).max(1) as f64;
                        let _ = tm
                            .update_task_progress_with_item_id(&tid, p, Some(msg.clone()), None, Some("pull_model".to_string()))
                            .await;
                    }
                })
            };

            let cb_progress = progress.clone();
            let on_progress = move |p: f64| {
                cb_progress.store((p * 100.0).round() as u32, Ordering::Relaxed);
            };

            let result = crate::services::ai_client::pull_model(&spec, on_progress).await;
            ticker.abort();

            match result {
                Ok(_) => {
                    if let Err(e) = task_manager
                        .complete_task(&task_id_clone, Some(serde_json::json!({ "model": label })), None)
                        .await
                    {
                        tracing::error!("Failed to mark pull_model task {} completed: {}", task_id_clone, e);
                    }
                }
                Err(e) => {
                    tracing::error!("Pull-model task {} failed: {}", task_id_clone, e);
                    let _ = task_manager.fail_task(&task_id_clone, e).await;
                }
            }
        });

        Ok(task_id)
    }

    pub async fn spawn_download_youtube_video(&self, video_id: i32, user_id: i32) -> AppResult<String> {
        self.refuse_on_demo()?;
        self.spawn_task(
            "download_video".to_string(),
            user_id,
            move |task_id, task_manager, db_pool| async move {
                tracing::info!("Downloading YouTube video {} for user {}", video_id, user_id);
                
                // Get the video from database using the video ID
                let (youtube_video_id, video_title) = dialect_match!(&db_pool, {
                    pg(pool) => {
                        let row = q::query(r#"SELECT youtubevideoid, videotitle FROM "YouTubeVideos" WHERE videoid = $1"#)
                            .bind(video_id)
                            .fetch_one(pool)
                            .await
                            .map_err(|e| crate::error::AppError::internal(&format!("Failed to get video: {}", e)))?;
                        
                        let youtube_video_id: String = row.try_get("youtubevideoid")
                            .map_err(|e| crate::error::AppError::internal(&format!("Failed to get YouTube video ID: {}", e)))?;
                        let video_title: String = row.try_get("videotitle")
                            .map_err(|e| crate::error::AppError::internal(&format!("Failed to get video title: {}", e)))?;
                        
                        (youtube_video_id, video_title)
                    },
                    mysql(pool) => {
                        let row = sqlx::query("SELECT YouTubeVideoID, VideoTitle FROM YouTubeVideos WHERE VideoID = ?")
                            .bind(video_id)
                            .fetch_one(pool)
                            .await
                            .map_err(|e| crate::error::AppError::internal(&format!("Failed to get video: {}", e)))?;
                        
                        let youtube_video_id: String = row.try_get("YouTubeVideoID")
                            .map_err(|e| crate::error::AppError::internal(&format!("Failed to get YouTube video ID: {}", e)))?;
                        let video_title: String = row.try_get("VideoTitle")
                            .map_err(|e| crate::error::AppError::internal(&format!("Failed to get video title: {}", e)))?;
                        
                        (youtube_video_id, video_title)
                    },
                });
                
                task_manager.set_task_metadata(&task_id, Some(video_title.clone()), Some("YouTube".to_string())).await?;

                let output_path = format!("{}/{}.mp3", crate::paths::youtube_downloads_dir(), youtube_video_id);

                // Check if file already exists
                if tokio::fs::metadata(&output_path).await.is_ok() {
                    tracing::info!("Video {} already downloaded", video_title);
                    // The file may predate download recording; make sure the download is
                    // registered so it appears on the Downloads page.
                    record_youtube_download(&db_pool, user_id, video_id, &output_path).await?;
                    crate::services::transcription::after_download(db_pool.clone(), MediaRef::Video(video_id), user_id);
                    return Ok(serde_json::json!({
                        "video_id": video_id,
                        "status": "already_downloaded",
                        "path": output_path
                    }));
                }
                
                // Download the video using the YouTube handler function
                match crate::handlers::youtube::download_youtube_audio(&youtube_video_id, &output_path).await {
                    Ok(_) => {
                        tracing::info!("Successfully downloaded YouTube video: {}", video_title);
                        
                        // Get duration from the downloaded file and update database
                        if let Some(duration) = crate::services::audio_duration::audio_duration(std::path::Path::new(&output_path)) {
                            if let Err(e) = db_pool.update_youtube_video_duration(&youtube_video_id, duration).await {
                                tracing::error!("Failed to update duration for video {}: {}", youtube_video_id, e);
                            } else {
                                tracing::info!("Updated duration for video {} to {} seconds", youtube_video_id, duration);
                            }
                        } else {
                            tracing::warn!("Could not read duration from MP3 file: {}", output_path);
                        }

                        // Record the download so it appears on the Downloads page and
                        // in the per-video "downloaded" badge.
                        record_youtube_download(&db_pool, user_id, video_id, &output_path).await?;

                        crate::services::transcription::after_download(db_pool.clone(), MediaRef::Video(video_id), user_id);
                        Ok(serde_json::json!({
                            "video_id": video_id,
                            "user_id": user_id,
                            "status": "downloaded",
                            "path": output_path,
                            "title": video_title
                        }))
                    }
                    Err(e) => {
                        tracing::error!("Failed to download YouTube video {}: {}", video_title, e);
                        Err(e)
                    }
                }
            },
        ).await
    }

    pub async fn spawn_download_all_podcast_episodes(&self, podcast_id: i32, user_id: i32) -> AppResult<String> {
        self.refuse_on_demo()?;
        // Create the task first
        let task_id = self.task_manager.create_task("download_all_episodes".to_string(), user_id).await?;
        let task_manager = self.task_manager.clone();
        let _task_spawner = self.clone();
        let db_pool = self.db_pool.clone();
        let task_id_clone = task_id.clone();
        let task_manager_for_completion = task_manager.clone();
        let task_id_for_completion = task_id_clone.clone();

        tokio::spawn(async move {
            let result: Result<serde_json::Value, crate::error::AppError> = (async move {
                tracing::info!("Downloading all episodes for podcast {} for user {}", podcast_id, user_id);
                
                // Update progress to starting
                task_manager.update_task_progress_with_details(&task_id_clone, 0.0, Some("Getting episode list...".to_string()), None, Some("bulk_download".to_string()), None).await?;
                
                // Get episode IDs that are NOT already downloaded (replicating check_downloaded logic)
                let episode_ids = dialect_match!(&db_pool, {
                    pg(pool) => {
                        let rows = q::query(r#"
                            SELECT e.episodeid 
                            FROM "Episodes" e
                            LEFT JOIN "DownloadedEpisodes" de ON e.episodeid = de.episodeid AND de.userid = $2
                            WHERE e.feedid = (SELECT feedid FROM "Podcasts" WHERE podcastid = $1) AND de.episodeid IS NULL
                              AND NOT EXISTS (SELECT 1 FROM "UserEpisodeState" hs WHERE hs.episodeid = e.episodeid AND hs.userid = $2 AND hs.hidden = TRUE)
                            ORDER BY e.episodepubdate DESC
                        "#)
                            .bind(podcast_id)
                            .bind(user_id)
                            .fetch_all(pool)
                            .await?;
                        
                        rows.into_iter()
                            .map(|row| row.try_get::<i32, _>("episodeid"))
                            .collect::<Result<Vec<i32>, _>>()?
                    },
                    mysql(pool) => {
                        let rows = sqlx::query("
                            SELECT e.EpisodeID 
                            FROM Episodes e
                            LEFT JOIN DownloadedEpisodes de ON e.EpisodeID = de.EpisodeID AND de.UserID = ?
                            WHERE e.FeedID = (SELECT FeedID FROM Podcasts WHERE PodcastID = ?) AND de.EpisodeID IS NULL
                              AND NOT EXISTS (SELECT 1 FROM UserEpisodeState hs WHERE hs.EpisodeID = e.EpisodeID AND hs.UserID = ? AND hs.Hidden = 1)
                            ORDER BY e.EpisodePubDate DESC
                        ")
                            .bind(user_id)
                            .bind(podcast_id)
                            .bind(user_id)
                            .fetch_all(pool)
                            .await?;
                        
                        rows.into_iter()
                            .map(|row| row.try_get::<i32, _>("EpisodeID"))
                            .collect::<Result<Vec<i32>, _>>()?
                    },
                });
                
                let total_episodes = episode_ids.len();
                tracing::info!("Found {} episodes for podcast {} to download", total_episodes, podcast_id);
                
                if total_episodes == 0 {
                    task_manager.update_task_progress_with_details(&task_id_clone, 100.0, Some("No episodes found to download".to_string()), None, Some("bulk_download".to_string()), None).await?;
                    return Ok(serde_json::json!({
                        "podcast_id": podcast_id,
                        "user_id": user_id,
                        "status": "no_episodes_found",
                        "total_episodes": 0
                    }));
                }
                
                // Download episodes ONE at a time sequentially
                let mut successful_downloads = 0;
                
                for (index, episode_id) in episode_ids.iter().enumerate() {
                    tracing::info!("Starting download {}/{}: episode {}", index + 1, total_episodes, episode_id);
                    
                    // Update progress before starting download
                    let progress = (index as f64 / total_episodes as f64) * 100.0;
                    task_manager.update_task_progress_with_details(
                        &task_id_clone, 
                        progress, 
                        Some(format!("Starting download {}/{} episodes...", index + 1, total_episodes)), 
                        None, 
                        Some("bulk_download".to_string()), 
                        None
                    ).await?;
                    
                    // Actually download the episode and wait for it to complete
                    match download_episode_and_wait(&db_pool, *episode_id, user_id).await {
                        Ok(episode_title) => {
                            successful_downloads += 1;
                            tracing::info!("Successfully downloaded episode {} - {}", episode_id, episode_title);
                            
                            // Update progress after actual completion
                            let completed_progress = ((index + 1) as f64 / total_episodes as f64) * 100.0;
                            task_manager.update_task_progress_with_details(
                                &task_id_clone, 
                                completed_progress, 
                                Some(format!("Downloaded {}/{} episodes: {}", index + 1, total_episodes, episode_title)), 
                                None, 
                                Some("bulk_download".to_string()), 
                                None
                            ).await?;
                        }
                        Err(e) => {
                            tracing::warn!("Failed to download episode {}: {}", episode_id, e);
                        }
                    }
                }
                
                tracing::info!("Successfully started {} out of {} episode downloads", successful_downloads, total_episodes);
                
                task_manager.update_task_progress_with_details(
                    &task_id_clone, 
                    100.0, 
                    Some(format!("Successfully started {}/{} episode downloads", successful_downloads, total_episodes)), 
                    None, 
                    Some("bulk_download".to_string()), 
                    None
                ).await?;
                
                tracing::info!("Successfully started {} out of {} episode downloads for podcast {} for user {}", successful_downloads, total_episodes, podcast_id, user_id);
                
                Ok(serde_json::json!({
                    "podcast_id": podcast_id,
                    "user_id": user_id,
                    "status": "episodes_queued_sequentially",
                    "total_episodes": total_episodes,
                    "queued_episodes": successful_downloads
                }))
            }).await;

            match result {
                Ok(response) => {
                    if let Err(e) = task_manager_for_completion.complete_task(&task_id_for_completion, Some(response), Some("All episodes queued for download".to_string())).await {
                        tracing::error!("Failed to complete download all episodes task: {}", e);
                    }
                }
                Err(e) => {
                    if let Err(err) = task_manager_for_completion.fail_task(&task_id_for_completion, format!("Download all episodes failed: {}", e)).await {
                        tracing::error!("Failed to mark download all episodes task as failed: {}", err);
                    }
                }
            }
        });

        Ok(task_id)
    }

    pub async fn spawn_download_all_youtube_videos(&self, channel_id: i32, user_id: i32) -> AppResult<String> {
        self.refuse_on_demo()?;
        self.spawn_task(
            "download_all_videos".to_string(),
            user_id,
            move |task_id, task_manager, db_pool| async move {
                tracing::info!("Downloading all videos for channel {} for user {}", channel_id, user_id);
                
                // Get all videos for the channel from database
                let videos_data = dialect_match!(&db_pool, {
                    pg(pool) => {
                        let rows = q::query(r#"SELECT videoid, youtubevideoid, videotitle FROM "YouTubeVideos" WHERE podcastid = $1"#)
                            .bind(channel_id)
                            .fetch_all(pool)
                            .await
                            .map_err(|e| crate::error::AppError::internal(&format!("Failed to get videos: {}", e)))?;
                        
                        rows.into_iter().map(|row| {
                            let video_id: i32 = row.try_get("videoid")
                                .map_err(|e| crate::error::AppError::internal(&format!("Failed to get video ID: {}", e)))?;
                            let youtube_video_id: String = row.try_get("youtubevideoid")
                                .map_err(|e| crate::error::AppError::internal(&format!("Failed to get YouTube video ID: {}", e)))?;
                            let video_title: String = row.try_get("videotitle")
                                .map_err(|e| crate::error::AppError::internal(&format!("Failed to get video title: {}", e)))?;
                            Ok((video_id, youtube_video_id, video_title))
                        }).collect::<Result<Vec<(i32, String, String)>, crate::error::AppError>>()?
                    },
                    mysql(pool) => {
                        let rows = sqlx::query("SELECT VideoID, YouTubeVideoID, VideoTitle FROM YouTubeVideos WHERE PodcastID = ?")
                            .bind(channel_id)
                            .fetch_all(pool)
                            .await
                            .map_err(|e| crate::error::AppError::internal(&format!("Failed to get videos: {}", e)))?;
                        
                        rows.into_iter().map(|row| {
                            let video_id: i32 = row.try_get("VideoID")
                                .map_err(|e| crate::error::AppError::internal(&format!("Failed to get video ID: {}", e)))?;
                            let youtube_video_id: String = row.try_get("YouTubeVideoID")
                                .map_err(|e| crate::error::AppError::internal(&format!("Failed to get YouTube video ID: {}", e)))?;
                            let video_title: String = row.try_get("VideoTitle")
                                .map_err(|e| crate::error::AppError::internal(&format!("Failed to get video title: {}", e)))?;
                            Ok((video_id, youtube_video_id, video_title))
                        }).collect::<Result<Vec<(i32, String, String)>, crate::error::AppError>>()?
                    },
                });
                
                let total_videos = videos_data.len();
                let mut downloaded = 0;
                let mut already_downloaded = 0;
                let mut failed = 0;
                
                for (index, (video_id, youtube_video_id, video_title)) in videos_data.iter().enumerate() {
                    
                    let output_path = format!("{}/{}.mp3", crate::paths::youtube_downloads_dir(), youtube_video_id);
                    
                    // Update progress
                    let progress = (index as f64 / total_videos as f64) * 100.0;
                    task_manager.update_task_progress(&task_id, progress, Some(format!("Downloading: {}", video_title))).await?;
                    
                    // Check if file already exists
                    if tokio::fs::metadata(&output_path).await.is_ok() {
                        tracing::info!("Video {} already downloaded", video_title);
                        // The file may predate download recording; register it so it
                        // appears on the Downloads page.
                        record_youtube_download(&db_pool, user_id, *video_id, &output_path).await?;
                        already_downloaded += 1;
                        continue;
                    }
                    
                    // Download the video
                    match crate::handlers::youtube::download_youtube_audio(youtube_video_id, &output_path).await {
                        Ok(_) => {
                            tracing::info!("Successfully downloaded: {}", video_title);
                            downloaded += 1;
                            
                            // Get duration from the downloaded file and update database
                            if let Some(duration) = crate::services::audio_duration::audio_duration(std::path::Path::new(&output_path)) {
                                if let Err(e) = db_pool.update_youtube_video_duration(youtube_video_id, duration).await {
                                    tracing::error!("Failed to update duration for video {}: {}", youtube_video_id, e);
                                } else {
                                    tracing::info!("Updated duration for video {} to {} seconds", youtube_video_id, duration);
                                }
                            } else {
                                tracing::warn!("Could not read duration from MP3 file: {}", output_path);
                            }

                            // Record the download so it appears on the Downloads page and
                            // in the per-video "downloaded" badge.
                            record_youtube_download(&db_pool, user_id, *video_id, &output_path).await?;
                        }
                        Err(e) => {
                            tracing::error!("Failed to download {}: {}", video_title, e);
                            failed += 1;
                            // Continue with next video instead of failing entire batch
                        }
                    }
                }
                
                // Final progress update
                task_manager.update_task_progress(&task_id, 100.0, Some("Download batch completed".to_string())).await?;
                
                Ok(serde_json::json!({
                    "channel_id": channel_id,
                    "user_id": user_id,
                    "status": "completed",
                    "total_videos": total_videos,
                    "downloaded": downloaded,
                    "already_downloaded": already_downloaded,
                    "failed": failed
                }))
            },
        ).await
    }
}

impl TaskSpawner {
    pub async fn spawn_add_podcast_episodes_task(
        &self,
        podcast_id: i32,
        feed_url: String,
        artwork_url: String,
        user_id: i32,
        username: Option<String>,
        password: Option<String>,
        // The feed as already fetched by the caller; fetched again only when None.
        feed_body: Option<String>,
    ) -> AppResult<String> {
        let task_type = "add_podcast_episodes".to_string();
        
        self.spawn_task(
            task_type,
            user_id,
            move |task_id, task_manager, db_pool| {
                Box::pin(async move {
                    debug!("Starting episode processing for podcast {} (user {})", podcast_id, user_id);
                    
                    // Update progress - starting
                    task_manager.update_task_progress(&task_id, 10.0, Some("Fetching podcast feed...".to_string())).await?;
                    
                    // Add episodes to the existing podcast
                    match db_pool.add_episodes(
                        podcast_id,
                        &feed_url,
                        &artwork_url,
                        false, // auto_download
                        username.as_deref(),
                        password.as_deref(),
                        feed_body.as_deref(),
                    ).await {
                        Ok(first_episode_id) => {
                            // Update progress - fetching count
                            task_manager.update_task_progress(&task_id, 80.0, Some("Counting episodes...".to_string())).await?;
                            
                            // Count episodes for logging and notification
                            let episode_count: i64 = dialect_match!(&db_pool, {
                                pg(pool) => {
                                    q::query_scalar(r#"SELECT COUNT(*) FROM "Episodes" WHERE feedid = (SELECT feedid FROM "Podcasts" WHERE podcastid = $1)"#)
                                        .bind(podcast_id)
                                        .fetch_one(pool)
                                        .await?
                                },
                                mysql(pool) => {
                                    sqlx::query_scalar("SELECT COUNT(*) FROM Episodes WHERE FeedID = (SELECT FeedID FROM Podcasts WHERE PodcastID = ?)")
                                        .bind(podcast_id)
                                        .fetch_one(pool)
                                        .await?
                                },
                            });
                            
                            // Final progress update
                            task_manager.update_task_progress(&task_id, 100.0, Some(format!("Added {} episodes", episode_count))).await?;
                            
                            debug!("✅ Added {} episodes for podcast {} (user {})", episode_count, podcast_id, user_id);
                            
                            Ok(serde_json::json!({
                                "podcast_id": podcast_id,
                                "user_id": user_id,
                                "episode_count": episode_count,
                                "first_episode_id": first_episode_id,
                                "status": "completed"
                            }))
                        }
                        Err(e) => {
                            warn!("Failed to add episodes for podcast {}: {}", podcast_id, e);
                            task_manager.update_task_progress(&task_id, 0.0, Some(format!("Failed to add episodes: {}", e))).await?;
                            Err(e)
                        }
                    }
                })
            },
        ).await
    }
}

impl TaskSpawner {
    /// Import a feed a sync source subscribed to (sync::apply_subscription_changes; never
    /// fetched inside the sync request). `claim` marks the (user, url) as in flight until
    /// the task ends; at most a few of these fetch at once. Failures are kept for retrying.
    pub async fn spawn_sync_add_podcast(
        &self,
        user_id: i32,
        feed_url: String,
        origin: crate::services::sync::SyncOrigin,
        claim: crate::services::sync::apply::InFlightAdd,
    ) -> AppResult<String> {
        self.spawn_task("sync_add_podcast".to_string(), user_id, move |task_id, task_manager, db_pool| {
            Box::pin(async move {
                let _claim = claim;
                let _permit = crate::services::sync::apply::add_permit().await;
                task_manager.update_task_progress(&task_id, 10.0, Some("Fetching podcast feed...".to_string())).await?;
                if let Err(e) = db_pool.add_podcast_from_url(user_id, &feed_url, None, origin).await {
                    warn!("Sync subscription add of {} for user {} failed: {}", feed_url, user_id, e);
                    crate::services::sync::imports::failed(&db_pool, &task_manager, user_id, &feed_url, origin, &e).await;
                    return Err(e);
                }
                if let Err(e) = db_pool.sync_import_succeeded(user_id, &feed_url).await {
                    warn!("Clearing the failed import of {} for user {} failed: {}", feed_url, user_id, e);
                }
                Ok(serde_json::json!({ "user_id": user_id, "feed_url": feed_url, "status": "completed" }))
            })
        })
        .await
    }
}

fn is_web_page(content_type: &str) -> bool {
    let media_type = content_type.split(';').next().unwrap_or_default().trim();
    media_type.eq_ignore_ascii_case("text/html") || media_type.eq_ignore_ascii_case("application/xhtml+xml")
}

/// An HLS stream: a list of short pieces, not a file, and endless when it's live.
fn is_stream(content_type: &str, url: &reqwest::Url) -> bool {
    let media_type = content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    matches!(media_type.as_str(), "application/vnd.apple.mpegurl" | "application/x-mpegurl" | "audio/mpegurl" | "audio/x-mpegurl")
        || url.path().to_ascii_lowercase().ends_with(".m3u8")
}

/// A web page or a stream is never an episode's file, however the feed labels it.
pub(crate) fn ensure_episode_file(response: &reqwest::Response) -> Result<(), crate::error::AppError> {
    let content_type = response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok());
    if content_type.is_some_and(is_web_page) {
        return Err(crate::error::AppError::Internal(format!("Episode URL returned a web page: {}", response.url())));
    }
    if is_stream(content_type.unwrap_or_default(), response.url()) {
        return Err(crate::error::AppError::Internal("This episode is a stream (HLS), which can be played but not downloaded".to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod episode_file_tests {
    use super::{is_stream, is_web_page};

    #[test]
    fn recognises_streams() {
        let url = |u: &str| reqwest::Url::parse(u).unwrap();
        assert!(is_stream("", &url("https://radio.example/live.m3u8?token=1")));
        assert!(is_stream("application/vnd.apple.mpegURL", &url("https://radio.example/live")));
        assert!(!is_stream("audio/mpeg", &url("https://radio.example/show.mp3")));
    }

    #[test]
    fn recognises_web_pages_only() {
        assert!(is_web_page("text/html; charset=utf-8"));
        assert!(is_web_page("TEXT/HTML"));
        assert!(is_web_page("application/xhtml+xml"));
        assert!(!is_web_page("audio/mpeg"));
        assert!(!is_web_page("application/octet-stream"));
        assert!(!is_web_page("text/plain"));
    }
}
