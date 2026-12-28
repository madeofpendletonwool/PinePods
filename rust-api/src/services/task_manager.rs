use crate::{error::AppResult, redis_client::RedisClient};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::broadcast;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub enum TaskStatus {
    #[serde(rename = "PENDING")]
    Pending,
    #[serde(rename = "DOWNLOADING")]
    Running,
    #[serde(rename = "SUCCESS")]
    Completed,
    #[serde(rename = "FAILED")]
    Failed,
}

/// Durable in-app notification severity. Mirrored on the frontend
/// (`web/src/components/context.rs`). `warning`/`error` count toward the bell
/// badge; `info`/`success` do not.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum MsgSeverity {
    Info,
    Success,
    Warning,
    Error,
}

impl Default for MsgSeverity {
    fn default() -> Self {
        MsgSeverity::Info
    }
}

/// A durable, no-progress notification ("message"/"alert") shown in the Activity
/// center's Messages / "Needs attention" sections. Distinct from a `TaskInfo`
/// (which has progress and a lifecycle). Persisted per-user in Redis and streamed
/// over the same task WebSocket. See the notification redesign plan.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct InAppNotification {
    pub id: String,
    pub user_id: i32,
    /// Free-form category tag (e.g. "feed_refresh", "ai", "new_episode").
    pub category: String,
    pub severity: MsgSeverity,
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub episode_id: Option<i32>,
    #[serde(default)]
    pub podcast_id: Option<i32>,
    #[serde(default)]
    pub art_url: Option<String>,
    /// Optional in-app link the message can deep-link to.
    #[serde(default)]
    pub link: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    #[serde(default)]
    pub read: bool,
    /// Server-authoritative expiry. List reads drop anything past this instant.
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct TaskInfo {
    pub id: String,
    pub task_type: String,
    pub user_id: i32,
    /// What the task is about, usually an episode.
    #[serde(default)]
    pub item_id: Option<i32>,
    /// `item_id` is a YouTube video's.
    #[serde(default)]
    pub is_youtube: bool,
    pub status: TaskStatus,
    pub progress: f64,
    pub message: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub result: Option<serde_json::Value>,
    #[serde(default)]
    pub episode_title: Option<String>,
    #[serde(default)]
    pub podcast_name: Option<String>,
    // ---- Direction-2 activity-center enrichment ----
    /// When the task reached SUCCESS/FAILED — drives "Done" ordering + relative time.
    #[serde(default)]
    pub completed_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Cover art for the card thumbnail.
    #[serde(default)]
    pub art_url: Option<String>,
    /// Sub-line detail (e.g. "72 of 128 feeds"; on failure, the reason).
    #[serde(default)]
    pub detail: Option<String>,
    /// Shared key folding sibling tasks into one collapsible group.
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub group_label: Option<String>,
    /// Total item count a grouped run is working through (for "x of N").
    #[serde(default)]
    pub total: Option<i32>,
    /// API process running the task. A pending/running task whose process is gone
    /// (restart, crash) is failed on the next read instead of sitting there for days.
    #[serde(default)]
    pub owner: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskUpdate {
    pub task_id: String,
    pub user_id: i32,
    #[serde(rename = "type")]
    pub task_type: String,
    #[serde(default)]
    pub item_id: Option<i32>,
    #[serde(default)]
    pub is_youtube: bool,
    pub progress: f64,
    pub status: TaskStatus,
    pub details: serde_json::Value,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    // ---- Direction-2 activity-center enrichment (top-level for the frontend) ----
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<i32>,
}

// WebSocket message format. `task`/`tasks` carry progress items; `notification`/
// `notifications` carry durable messages. `initial`/`refresh` populate the list
// forms; `update`/`notification` events carry a single item.
#[derive(Debug, Clone, Serialize)]
pub struct WebSocketMessage {
    pub event: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskUpdate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tasks: Option<Vec<TaskInfo>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notification: Option<InAppNotification>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notifications: Option<Vec<InAppNotification>>,
}

impl WebSocketMessage {
    pub fn tasks(event: &str, tasks: Vec<TaskInfo>, notifications: Vec<InAppNotification>) -> Self {
        Self {
            event: event.to_string(),
            task: None,
            tasks: Some(tasks),
            notification: None,
            notifications: Some(notifications),
        }
    }

    pub fn update(task: TaskUpdate) -> Self {
        Self {
            event: "update".to_string(),
            task: Some(task),
            tasks: None,
            notification: None,
            notifications: None,
        }
    }

    pub fn notification(notification: InAppNotification) -> Self {
        Self {
            event: "notification".to_string(),
            task: None,
            tasks: None,
            notification: Some(notification),
            notifications: None,
        }
    }
}

/// Cross-replica bridge packet. Every task update / notification is published to
/// `TASK_EVENTS_CHANNEL` stamped with the origin `instance_id`; each replica
/// re-injects packets from *other* instances into its local broadcast so sockets
/// it holds receive events that originated elsewhere. Mirrors the now-playing
/// bridge pattern.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgePacket {
    pub instance_id: String,
    #[serde(flatten)]
    pub event: BridgeEvent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "bridge_kind", rename_all = "snake_case")]
pub enum BridgeEvent {
    Task(TaskUpdate),
    Notification(InAppNotification),
}

pub const TASK_EVENTS_CHANNEL: &str = "pinepods:events";

/// Durable message TTL backstops (a user can always clear sooner). Non-critical
/// info/success fade on their own; errors/warnings linger until acknowledged.
const NOTIF_TTL_TRANSIENT_SECS: i64 = 24 * 60 * 60; // info / success
const NOTIF_TTL_STICKY_SECS: i64 = 30 * 24 * 60 * 60; // warning / error

/// Each API process refreshes its liveness key this often; the key outlives a few misses.
const INSTANCE_ALIVE_REFRESH_SECS: u64 = 20;
const INSTANCE_ALIVE_TTL_SECS: u64 = 90;

/// Task types whose queued items check for cancellation before they start.
const CANCELLABLE_TASK_TYPES: &[&str] = &["transcribe_episode"];

const INTERRUPTED_MESSAGE: &str = "Interrupted when the server restarted";
const CANCELLED_MESSAGE: &str = "Cancelled";

pub type TaskProgressSender = broadcast::Sender<TaskUpdate>;
pub type TaskProgressReceiver = broadcast::Receiver<TaskUpdate>;

#[derive(Clone)]
pub struct TaskManager {
    redis: RedisClient,
    /// Where in-app notifications are kept.
    db: crate::database::DatabasePool,
    progress_sender: TaskProgressSender,
    notification_sender: broadcast::Sender<InAppNotification>,
    /// This process's id, stamped on bridge packets so we ignore our own.
    instance_id: Arc<str>,
}

impl TaskManager {
    pub fn new(redis: RedisClient, db: crate::database::DatabasePool, instance_id: Arc<str>) -> Self {
        let (progress_sender, _) = broadcast::channel(1000);
        let (notification_sender, _) = broadcast::channel(1000);

        Self {
            redis,
            db,
            progress_sender,
            notification_sender,
            instance_id,
        }
    }

    fn instance_alive_key(instance_id: &str) -> String {
        format!("instance:alive:{}", instance_id)
    }

    /// Keep this process's liveness key fresh so other replicas (and this one after a
    /// restart, under a new id) can tell which tasks still have a worker behind them.
    pub fn spawn_liveness(self: &Arc<Self>) {
        let this = self.clone();
        tokio::spawn(async move {
            let key = Self::instance_alive_key(&this.instance_id);
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(INSTANCE_ALIVE_REFRESH_SECS));
            loop {
                tick.tick().await;
                if let Err(e) = this.redis.set_ex(&key, "1", INSTANCE_ALIVE_TTL_SECS).await {
                    tracing::debug!("Refreshing instance liveness failed: {}", e);
                }
            }
        });
    }

    /// Whether the process that owns a task is still running. Tasks written before
    /// owners were recorded have no owner and count as orphaned.
    async fn owner_alive(&self, owner: Option<&str>) -> bool {
        match owner {
            None => false,
            Some(id) if id == &*self.instance_id => true,
            Some(id) => self.redis.exists(&Self::instance_alive_key(id)).await.unwrap_or(true),
        }
    }

    pub fn subscribe_to_progress(&self) -> TaskProgressReceiver {
        self.progress_sender.subscribe()
    }

    pub fn subscribe_to_notifications(&self) -> broadcast::Receiver<InAppNotification> {
        self.notification_sender.subscribe()
    }

    /// Send a task update to local sockets AND fan it out to other replicas.
    /// All internal call sites go through this so bridging is automatic.
    async fn emit_update(&self, update: TaskUpdate) {
        let _ = self.progress_sender.send(update.clone());
        self.publish_bridge(BridgeEvent::Task(update)).await;
    }

    /// Re-inject a task update received from another replica (no re-publish).
    pub fn reinject_update(&self, update: TaskUpdate) {
        let _ = self.progress_sender.send(update);
    }

    /// Re-inject a notification received from another replica (no re-publish).
    pub fn reinject_notification(&self, notification: InAppNotification) {
        let _ = self.notification_sender.send(notification);
    }

    async fn publish_bridge(&self, event: BridgeEvent) {
        let packet = BridgePacket {
            instance_id: self.instance_id.to_string(),
            event,
        };
        if let Ok(payload) = serde_json::to_string(&packet) {
            let _ = self.redis.publish(TASK_EVENTS_CHANNEL, &payload).await;
        }
    }

    pub async fn create_task(
        &self,
        task_type: String,
        user_id: i32,
    ) -> AppResult<String> {
        self.create_task_with_item_id(task_type, user_id, None).await
    }

    pub async fn create_task_with_item_id(
        &self,
        task_type: String,
        user_id: i32,
        item_id: Option<i32>,
    ) -> AppResult<String> {
        self.create_item_task(task_type, user_id, item_id, false, (None, None)).await
    }

    /// A task about an episode or video, named after it and its podcast so its card says what
    /// it's for.
    pub async fn create_media_task(&self, task_type: &str, user_id: i32, media: crate::services::media::MediaRef) -> AppResult<String> {
        let names = self.db.get_media_names(media, user_id).await.unwrap_or_else(|e| {
            tracing::warn!("Could not look up the names of {}: {}", media, e);
            (None, None)
        });
        self.create_item_task(task_type.to_string(), user_id, Some(media.id()), media.is_video(), names).await
    }

    async fn create_item_task(
        &self,
        task_type: String,
        user_id: i32,
        item_id: Option<i32>,
        is_youtube: bool,
        (episode_title, podcast_name): (Option<String>, Option<String>),
    ) -> AppResult<String> {
        let task_id = Uuid::new_v4().to_string();
        let task = TaskInfo {
            id: task_id.clone(),
            task_type: task_type.clone(),
            user_id,
            item_id,
            is_youtube,
            status: TaskStatus::Pending,
            progress: 0.0,
            message: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            result: None,
            episode_title,
            podcast_name,
            completed_at: None,
            art_url: None,
            detail: None,
            group: None,
            group_label: None,
            total: None,
            owner: Some(self.instance_id.to_string()),
        };

        self.save_task(&task).await?;

        // Send initial task update with item_id for frontend compatibility
        let update = self.build_update(&task, item_id, serde_json::json!({}));
        self.emit_update(update).await;

        Ok(task_id)
    }

    pub async fn create_download_task(
        &self,
        task_type: String,
        user_id: i32,
        item_id: Option<i32>,
        episode_title: Option<String>,
        podcast_name: Option<String>,
    ) -> AppResult<String> {
        let task_id = Uuid::new_v4().to_string();
        let task = TaskInfo {
            id: task_id.clone(),
            task_type: task_type.clone(),
            user_id,
            item_id,
            is_youtube: false,
            status: TaskStatus::Pending,
            progress: 0.0,
            message: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            result: None,
            episode_title,
            podcast_name,
            completed_at: None,
            art_url: None,
            detail: None,
            group: None,
            group_label: None,
            total: None,
            owner: Some(self.instance_id.to_string()),
        };

        self.save_task(&task).await?;

        let update = self.build_update(&task, item_id, serde_json::json!({}));
        self.emit_update(update).await;

        Ok(task_id)
    }

    /// Build a wire `TaskUpdate` from the stored `TaskInfo`, carrying the
    /// activity-center enrichment fields so the frontend always has art/group/
    /// detail without a separate fetch. `details` holds the transient JSON blob.
    fn build_update(
        &self,
        task: &TaskInfo,
        item_id: Option<i32>,
        mut details: serde_json::Value,
    ) -> TaskUpdate {
        // Every update names the episode and podcast once the task knows them, so a card keeps
        // its title between updates that don't pass one.
        if details.is_object() {
            for (key, name) in [("episode_title", &task.episode_title), ("podcast_name", &task.podcast_name)] {
                if let (Some(name), None) = (name, details.get(key)) {
                    details[key] = serde_json::json!(name);
                }
            }
        }
        TaskUpdate {
            task_id: task.id.clone(),
            user_id: task.user_id,
            task_type: task.task_type.clone(),
            item_id: item_id.or(task.item_id),
            is_youtube: task.is_youtube,
            progress: task.progress,
            status: task.status.clone(),
            details,
            started_at: task.created_at.to_rfc3339(),
            completed_at: task.completed_at.map(|t| t.to_rfc3339()),
            art_url: task.art_url.clone(),
            detail: task.detail.clone(),
            group: task.group.clone(),
            group_label: task.group_label.clone(),
            total: task.total,
        }
    }

    /// Set the activity-center enrichment on a task (art, sub-line, grouping).
    /// Called by spawners so cards render with cover art and bulk runs fold into
    /// one group. Emits a refreshed update.
    pub async fn set_task_display(
        &self,
        task_id: &str,
        art_url: Option<String>,
        detail: Option<String>,
        group: Option<String>,
        group_label: Option<String>,
        total: Option<i32>,
    ) -> AppResult<()> {
        let mut task = self.get_task(task_id).await?;
        if art_url.is_some() {
            task.art_url = art_url;
        }
        if detail.is_some() {
            task.detail = detail;
        }
        if group.is_some() {
            task.group = group;
        }
        if group_label.is_some() {
            task.group_label = group_label;
        }
        if total.is_some() {
            task.total = total;
        }
        task.updated_at = chrono::Utc::now();
        self.save_task(&task).await?;
        let update = self.build_update(&task, None, serde_json::json!({}));
        self.emit_update(update).await;
        Ok(())
    }

    pub async fn set_task_metadata(
        &self,
        task_id: &str,
        episode_title: Option<String>,
        podcast_name: Option<String>,
    ) -> AppResult<()> {
        let mut task = self.get_task(task_id).await?;
        task.episode_title = episode_title;
        task.podcast_name = podcast_name;
        task.updated_at = chrono::Utc::now();
        self.save_task(&task).await
    }

    pub async fn update_task_progress(
        &self,
        task_id: &str,
        progress: f64,
        message: Option<String>,
    ) -> AppResult<()> {
        self.update_task_progress_with_item_id(task_id, progress, message, None, None).await
    }

    pub async fn update_task_progress_with_item_id(
        &self,
        task_id: &str,
        progress: f64,
        message: Option<String>,
        item_id: Option<i32>,
        task_type: Option<String>,
    ) -> AppResult<()> {
        self.update_task_progress_with_details(task_id, progress, message, item_id, task_type, None).await
    }

    pub async fn update_task_progress_with_details(
        &self,
        task_id: &str,
        progress: f64,
        message: Option<String>,
        item_id: Option<i32>,
        task_type: Option<String>,
        episode_title: Option<String>,
    ) -> AppResult<()> {
        let mut task = self.get_task(task_id).await?;
        task.progress = progress.clamp(0.0, 100.0);
        task.message = message.clone();
        task.updated_at = chrono::Utc::now();

        if progress > 0.0 && matches!(task.status, TaskStatus::Pending) {
            task.status = TaskStatus::Running;
        }

        self.save_task(&task).await?;

        let mut details = serde_json::json!({
            "status_text": message.as_deref().unwrap_or("Processing...")
        });

        // Add episode details if provided
        if let Some(episode_id) = item_id {
            details["episode_id"] = serde_json::json!(episode_id);
        }
        if let Some(title) = episode_title {
            details["episode_title"] = serde_json::json!(title);
        }

        let mut update = self.build_update(&task, item_id, details);
        if let Some(tt) = task_type {
            update.task_type = tt;
        }
        self.emit_update(update).await;
        Ok(())
    }

    pub async fn complete_task(
        &self,
        task_id: &str,
        result: Option<serde_json::Value>,
        message: Option<String>,
    ) -> AppResult<()> {
        let mut task = self.get_task(task_id).await?;
        task.status = TaskStatus::Completed;
        task.progress = 100.0;
        task.message = message.clone();
        task.result = result.clone();
        task.completed_at = Some(chrono::Utc::now());
        task.updated_at = chrono::Utc::now();

        self.save_task(&task).await?;

        let details = serde_json::json!({
            "status_text": message.as_deref().unwrap_or("Completed"),
            "result": result
        });
        let update = self.build_update(&task, None, details);
        self.emit_update(update).await;
        Ok(())
    }

    pub async fn fail_task(
        &self,
        task_id: &str,
        error_message: String,
    ) -> AppResult<()> {
        let mut task = self.get_task(task_id).await?;
        task.status = TaskStatus::Failed;
        task.message = Some(error_message.clone());
        // Surface the reason as the card sub-line ("Server returned 404").
        task.detail = Some(error_message.clone());
        task.completed_at = Some(chrono::Utc::now());
        task.updated_at = chrono::Utc::now();

        self.save_task(&task).await?;

        let details = serde_json::json!({
            "status_text": error_message,
            "error": error_message
        });
        let update = self.build_update(&task, None, details);
        self.emit_update(update).await;
        Ok(())
    }

    pub async fn get_task(&self, task_id: &str) -> AppResult<TaskInfo> {
        let key = format!("task:{}", task_id);
        let task_json: String = self
            .redis
            .get(&key)
            .await?
            .ok_or_else(|| crate::error::AppError::not_found("Task not found"))?;
        let task: TaskInfo = serde_json::from_str(&task_json)?;
        Ok(task)
    }

    fn task_key(task_id: &str) -> String {
        format!("task:{}", task_id)
    }
    fn task_index_key(user_id: i32) -> String {
        format!("task:index:{}", user_id)
    }

    /// List a user's tasks via their per-user index SET (no global `KEYS` scan),
    /// pruning any index members whose task key has expired, and failing unfinished
    /// tasks whose process is gone. Most-recent first.
    pub async fn get_user_tasks(&self, user_id: i32) -> AppResult<Vec<TaskInfo>> {
        let index = Self::task_index_key(user_id);
        let ids = self.redis.smembers(&index).await?;

        let mut alive: std::collections::HashMap<Option<String>, bool> = std::collections::HashMap::new();
        let mut user_tasks = Vec::with_capacity(ids.len());
        for id in ids {
            let key = Self::task_key(&id);
            match self.redis.get::<String>(&key).await {
                Ok(Some(json)) => match serde_json::from_str::<TaskInfo>(&json) {
                    Ok(mut task) => {
                        if is_unfinished(&task.status) {
                            let owner_alive = match alive.get(&task.owner) {
                                Some(v) => *v,
                                None => {
                                    let v = self.owner_alive(task.owner.as_deref()).await;
                                    alive.insert(task.owner.clone(), v);
                                    v
                                }
                            };
                            if !owner_alive {
                                if let Err(e) = self.fail_task(&task.id, INTERRUPTED_MESSAGE.to_string()).await {
                                    tracing::warn!("Failing orphaned task {} failed: {}", task.id, e);
                                }
                                if let Ok(updated) = self.get_task(&task.id).await {
                                    task = updated;
                                }
                            }
                        }
                        user_tasks.push(task)
                    }
                    Err(_) => self.redis.srem(&index, &id).await?,
                },
                // Task key expired: drop the stale index member.
                Ok(None) => self.redis.srem(&index, &id).await?,
                Err(_) => {}
            }
        }

        user_tasks.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(user_tasks)
    }

    /// Remove a finished task from the user's activity list.
    pub async fn dismiss_task(&self, user_id: i32, task_id: &str) -> AppResult<()> {
        let task = self.get_task(task_id).await?;
        if task.user_id != user_id {
            return Err(crate::error::AppError::not_found("Task not found"));
        }
        if is_unfinished(&task.status) {
            return Err(crate::error::AppError::bad_request("Only finished tasks can be dismissed"));
        }
        self.remove_task(&task).await
    }

    /// Remove every finished task from the user's activity list. Returns how many went.
    pub async fn clear_finished_tasks(&self, user_id: i32) -> AppResult<usize> {
        let mut removed = 0;
        for task in self.get_user_tasks(user_id).await? {
            if !is_unfinished(&task.status) {
                self.remove_task(&task).await?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Cancel a task that is still waiting its turn. Running tasks can't be cancelled.
    pub async fn cancel_task(&self, user_id: i32, task_id: &str) -> AppResult<()> {
        let task = self.get_task(task_id).await?;
        if task.user_id != user_id {
            return Err(crate::error::AppError::not_found("Task not found"));
        }
        if !matches!(task.status, TaskStatus::Pending) || !CANCELLABLE_TASK_TYPES.contains(&task.task_type.as_str()) {
            return Err(crate::error::AppError::bad_request("Only queued tasks can be cancelled"));
        }
        self.fail_task(task_id, CANCELLED_MESSAGE.to_string()).await
    }

    /// Whether a queued task should still run: false once it was cancelled or removed.
    pub async fn still_queued(&self, task_id: &str) -> bool {
        match self.get_task(task_id).await {
            Ok(task) => matches!(task.status, TaskStatus::Pending),
            Err(_) => false,
        }
    }

    async fn remove_task(&self, task: &TaskInfo) -> AppResult<()> {
        self.redis.delete(&Self::task_key(&task.id)).await?;
        self.redis.srem(&Self::task_index_key(task.user_id), &task.id).await?;
        Ok(())
    }

    async fn save_task(&self, task: &TaskInfo) -> AppResult<()> {
        let key = Self::task_key(&task.id);
        let index = Self::task_index_key(task.user_id);
        let task_json = serde_json::to_string(task)?;
        self.redis.set_ex(&key, task_json, 86400 * 7).await?; // 7 days TTL
        self.redis.sadd(&index, &task.id).await?;
        // Keep the index alive a bit past a single task so a quiet user's set isn't
        // dropped mid-run; stale members are pruned lazily on read.
        self.redis.expire(&index, 86400 * 8).await?;
        Ok(())
    }

    /// Best-effort sweep of tasks older than 7 days. Retained mainly as a safety
    /// net; the per-key TTL already reaps them and the index self-prunes on read.
    pub async fn cleanup_old_tasks(&self) -> AppResult<()> {
        // Per-key TTLs handle expiry; nothing to scan globally anymore.
        Ok(())
    }

    // ===================== Durable notifications (messages) =====================

    fn notif_ttl_secs(severity: MsgSeverity) -> i64 {
        match severity {
            MsgSeverity::Info | MsgSeverity::Success => NOTIF_TTL_TRANSIENT_SECS,
            MsgSeverity::Warning | MsgSeverity::Error => NOTIF_TTL_STICKY_SECS,
        }
    }

    /// Create, persist, and broadcast a durable notification. This is the single
    /// entry point for server-side alerts (feed errors, AI failures, new episodes).
    #[allow(clippy::too_many_arguments)]
    pub async fn push_notification(
        &self,
        user_id: i32,
        category: impl Into<String>,
        severity: MsgSeverity,
        title: impl Into<String>,
        body: Option<String>,
        episode_id: Option<i32>,
        podcast_id: Option<i32>,
        art_url: Option<String>,
        link: Option<String>,
    ) -> AppResult<InAppNotification> {
        let ttl = Self::notif_ttl_secs(severity);
        let now = chrono::Utc::now();
        let notif = InAppNotification {
            id: Uuid::new_v4().to_string(),
            user_id,
            category: category.into(),
            severity,
            title: title.into(),
            body,
            episode_id,
            podcast_id,
            art_url,
            link,
            created_at: now,
            read: false,
            expires_at: now + chrono::Duration::seconds(ttl),
        };

        self.save_notification(&notif).await?;
        let _ = self.notification_sender.send(notif.clone());
        self.publish_bridge(BridgeEvent::Notification(notif.clone())).await;
        Ok(notif)
    }

    async fn save_notification(&self, notif: &InAppNotification) -> AppResult<()> {
        let payload = serde_json::to_string(notif)?;
        self.db
            .save_in_app_notification(&crate::database::StoredInAppNotification {
                id: &notif.id,
                user_id: notif.user_id,
                payload: &payload,
                read: notif.read,
                created_at: notif.created_at.naive_utc(),
                expires_at: notif.expires_at.naive_utc(),
            })
            .await
    }

    /// List a user's live notifications, most recent first.
    pub async fn list_notifications(&self, user_id: i32) -> AppResult<Vec<InAppNotification>> {
        let mut out: Vec<InAppNotification> = self
            .db
            .list_in_app_notifications(user_id)
            .await?
            .iter()
            .filter_map(|json| serde_json::from_str(json).ok())
            .collect();
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(out)
    }

    pub async fn mark_notification_read(&self, user_id: i32, id: &str) -> AppResult<()> {
        if let Some(json) = self.db.get_in_app_notification(user_id, id).await? {
            if let Ok(mut n) = serde_json::from_str::<InAppNotification>(&json) {
                n.read = true;
                self.save_notification(&n).await?;
            }
        }
        Ok(())
    }

    pub async fn dismiss_notification(&self, user_id: i32, id: &str) -> AppResult<()> {
        self.db.delete_in_app_notification(user_id, id).await
    }

    /// Clear notifications for a user. `read_only` clears just already-read ones;
    /// otherwise all of them.
    pub async fn clear_notifications(&self, user_id: i32, read_only: bool) -> AppResult<()> {
        self.db.clear_in_app_notifications(user_id, read_only).await
    }
}

fn is_unfinished(status: &TaskStatus) -> bool {
    matches!(status, TaskStatus::Pending | TaskStatus::Running)
}
