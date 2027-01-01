//! Durable, backend-owned desktop transfer scheduling.
//!
//! Transfer metadata is stored in a dedicated SQLite database. Credential
//! handles are intentionally memory-only and are never serialized or emitted.

mod profile;
use commands::flood::{now_millis, Deadlines, Operation, Scope, Wait};
pub(crate) use profile::PreparedStore;

use crate::bandwidth::BandwidthManager;
use crate::commands::download_destination::{
    destination_key, reserve_destination, DownloadCollisionPolicy, DownloadOutcome,
    DownloadPublication,
};
use crate::commands::{self, fs::DownloadFileRequest, TelegramState};
use crate::crypto::state::CryptoState;
use crate::db::DbConnection;
use crate::vpn_optimizer::NetworkConfig;
pub(crate) use crate::workspace::operation_account;
use crate::workspace::AccountGuard;
use serde::{Deserialize, Serialize};
use sqlite::State as SqliteState;
use std::collections::HashMap;
use std::num::NonZeroI64;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Listener, Manager, State};
use tokio::sync::{Mutex as AsyncMutex, Notify, RwLock};

/// Progress is shown live but written to disk at most this often per job.
/// State changes are always written immediately; a crash can lose at most
/// this much progress display, never a transition.
const PROGRESS_CHECKPOINT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
/// A removed job's id is remembered this long so a late update from the
/// operation that was running cannot recreate it.
const TOMBSTONE_RETENTION_SECS: i64 = 30 * 24 * 60 * 60;
/// Waits before retrying a transfer that failed on a connection problem.
/// After the last one the job is reported as failed for the user to retry.
const NETWORK_RETRY_BACKOFF_SECS: [i64; 5] = [5, 15, 45, 120, 300];
/// A supervised transfer that cannot start because Telegram is disconnected
/// is handed back to its supervisor after this long.
const SUPERVISED_OFFLINE_GRACE: std::time::Duration = std::time::Duration::from_secs(15);
/// After a supervised transfer is withdrawn, how long to wait for the
/// operation that was running to stop touching its files.
const WITHDRAW_SETTLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// `origin` of a transfer Folder Sync runs and waits for.
pub const ORIGIN_SYNC: &str = "sync";

const DATABASE_SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA synchronous = FULL;
PRAGMA busy_timeout = 5000;
CREATE TABLE IF NOT EXISTS transfer_schema (
    version INTEGER PRIMARY KEY,
    applied_at INTEGER NOT NULL
);
INSERT OR IGNORE INTO transfer_schema (version, applied_at)
VALUES (1, CAST(strftime('%s', 'now') AS INTEGER));
CREATE TABLE IF NOT EXISTS transfer_jobs (
    id TEXT PRIMARY KEY NOT NULL,
    direction TEXT NOT NULL CHECK(direction IN ('upload', 'download')),
    status TEXT NOT NULL,
    queue_position INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    payload_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS transfer_tombstones (id TEXT PRIMARY KEY NOT NULL);
CREATE INDEX IF NOT EXISTS idx_transfer_jobs_schedule
ON transfer_jobs(direction, status, queue_position);
"#;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    Upload,
    Download,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransferKind {
    LocalUpload,
    UrlUpload,
    Download,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransferStatus {
    Pending,
    Paused,
    WaitingForNetwork,
    Cooldown,
    Downloading,
    Uploading,
    Encrypting,
    Decrypting,
    Verifying,
    WaitingForUnlock,
    Completed,
    Failed,
    Cancelled,
}

impl TransferStatus {
    fn is_active(self) -> bool {
        matches!(
            self,
            Self::Downloading
                | Self::Uploading
                | Self::Encrypting
                | Self::Decrypting
                | Self::Verifying
        )
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }

    pub fn is_tray_active(self) -> bool {
        self.is_active() || self == Self::Pending
    }

    pub fn is_tray_waiting(self) -> bool {
        matches!(
            self,
            Self::WaitingForNetwork | Self::WaitingForUnlock | Self::Cooldown
        )
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransferErrorCategory {
    Network,
    RateLimit,
    Unlock,
    SourceMissing,
    Storage,
    Integrity,
    Account,
    Interrupted,
    Persistence,
    Cancelled,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferJob {
    pub id: String,
    #[serde(default)]
    pub owner_id: Option<String>,
    pub direction: TransferDirection,
    pub kind: TransferKind,
    pub status: TransferStatus,
    #[serde(default)]
    pub download_outcome: Option<DownloadOutcome>,
    pub path: Option<String>,
    pub url: Option<String>,
    pub folder_id: Option<i64>,
    pub message_id: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expected_identity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) publication_proof: Option<crate::upload_publication::PublicationProof>,
    // Stored in this job's existing SQLite claim transaction before the first send.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) publication_random_id: Option<NonZeroI64>,
    #[serde(skip)]
    pub(crate) publication_replay: bool,
    #[serde(skip)]
    strict_publication: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scheduled_post: Option<crate::scheduled_publication::PendingPost>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) copy_intent: Option<crate::upload_publication::CopyIntent>,
    pub filename: String,
    pub save_path: Option<String>,
    #[serde(default)]
    pub collision_policy: DownloadCollisionPolicy,
    pub protection_mode: Option<String>,
    pub protect_metadata: Option<bool>,
    pub video_upload_mode: Option<String>,
    #[serde(default)]
    pub video_filename_caption: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedup_mode: Option<String>,
    pub temp_zip_path: Option<String>,
    pub progress: u8,
    pub transferred_bytes: u64,
    pub total_bytes: u64,
    pub speed_bytes_per_sec: u64,
    pub error: Option<String>,
    #[serde(default)]
    pub error_category: Option<TransferErrorCategory>,
    /// Derived on outbound display copies. Never trust a reason from disk.
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    #[serde(default)]
    pub persistence_pending: bool,
    pub retry_at: Option<i64>,
    /// Automatic retries already spent on connection failures for this job.
    #[serde(default)]
    pub network_retries: u32,
    /// Set when another part of the application runs this transfer and waits
    /// for it. Such a transfer is never left to finish on its own: its owner
    /// removes it when it stops waiting, and any left by a crash are dropped
    /// at the next start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// For a Folder Sync upload, the file's path inside its mapped folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_path: Option<String>,
    pub queue_position: i64,
    pub revision: u64,
    pub created_at: i64,
    pub updated_at: i64,
}

impl TransferJob {
    fn operation(&self) -> Operation {
        match self.direction {
            TransferDirection::Upload => Operation::Upload(self.folder_id),
            TransferDirection::Download => Operation::Download,
        }
    }

    /// Only a later server deadline replaces a timed network retry in the
    /// UI. An offline job has no known retry time and stays offline.
    fn local_retry_floor(&self) -> Option<i64> {
        if self.persistence_pending {
            return None;
        }
        match (self.status, self.error_category) {
            (TransferStatus::Pending, _) => Some(0),
            (TransferStatus::Cooldown, Some(TransferErrorCategory::Network)) => self.retry_at,
            _ => None,
        }
    }

    fn visible_wait(&self, waits: &Deadlines, now: i64) -> Option<(i64, Scope)> {
        let local = self.local_retry_floor()?;
        let (at, scope) = waits.applicable(self.operation(), now);
        (at > local).then_some((at, scope))
    }

    /// Only the display copy changes. Keep the stored reason, network
    /// budget and retry time intact even after the initiating job is cleared.
    fn project_wait(&mut self, waits: &Deadlines, now: i64) {
        if let Some((at, scope)) = self.visible_wait(waits, now) {
            apply_rate_limit(self, at, scope);
            self.reason = activity_reason(self);
        }
    }

    pub(crate) fn apply_success(&mut self, response: &str) {
        if self.direction == TransferDirection::Upload {
            let Some(message_id) = response.parse::<i32>().ok().filter(|id| *id > 0) else {
                self.status = TransferStatus::Failed;
                self.error = Some("Telegram did not confirm the posted message. Retry this upload to reconcile it.".into());
                self.error_category = Some(TransferErrorCategory::Interrupted);
                self.retry_at = None;
                self.speed_bytes_per_sec = 0;
                return;
            };
            self.message_id = Some(message_id);
            self.scheduled_post = None;
        }
        self.status = TransferStatus::Completed;
        self.progress = 100;
        self.transferred_bytes = self.total_bytes.max(self.transferred_bytes);
        self.speed_bytes_per_sec = 0;
        self.error = None;
        self.retry_at = None;
        self.error_category = None;
        self.network_retries = 0;
        if self.direction == TransferDirection::Download {
            record_download_response(self, response);
        }
    }

    fn queue_order(&self) -> (i64, i64, &str) {
        (self.queue_position, self.created_at, &self.id)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferEnqueueRequest {
    pub id: String,
    #[serde(default)]
    pub owner_id: Option<String>,
    pub direction: TransferDirection,
    pub kind: TransferKind,
    pub path: Option<String>,
    pub url: Option<String>,
    pub folder_id: Option<i64>,
    pub message_id: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expected_identity: Option<String>,
    pub filename: String,
    pub save_path: Option<String>,
    #[serde(default)]
    pub collision_policy: DownloadCollisionPolicy,
    pub protection_mode: Option<String>,
    #[serde(default, deserialize_with = "crate::crypto::prompt::optional")]
    pub prompt_token: Option<u64>,
    pub protect_metadata: Option<bool>,
    pub video_upload_mode: Option<String>,
    #[serde(default)]
    pub video_filename_caption: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedup_mode: Option<String>,
    pub temp_zip_path: Option<String>,
    pub total_bytes: Option<u64>,
    pub initial_status: Option<TransferStatus>,
    /// Internal callers only; never read from a request made by the interface.
    #[serde(skip)]
    pub origin: Option<String>,
    #[serde(skip)]
    pub sync_path: Option<String>,
}

impl TransferEnqueueRequest {
    fn validate(&self) -> Result<(), String> {
        crate::temp_artifacts::validate_transfer_id(&self.id)?;
        if !matches!(
            self.dedup_mode.as_deref(),
            None | Some("off" | "skip" | "instant_copy")
        ) {
            return Err("[POLICY_REJECTED] Unknown duplicate upload mode".into());
        }
        if self.filename.trim().is_empty() {
            return Err("Transfer filename is required".to_string());
        }
        match self.kind {
            TransferKind::LocalUpload if self.path.as_deref().unwrap_or("").is_empty() => {
                Err("A local upload requires a source path".to_string())
            }
            TransferKind::UrlUpload if self.url.as_deref().unwrap_or("").is_empty() => {
                Err("A URL upload requires a URL".to_string())
            }
            TransferKind::Download
                if self.message_id.is_none()
                    || self.save_path.as_deref().unwrap_or("").is_empty() =>
            {
                Err("A download requires a message and destination path".to_string())
            }
            TransferKind::Download if self.direction != TransferDirection::Download => {
                Err("Download jobs must use the download direction".to_string())
            }
            TransferKind::LocalUpload | TransferKind::UrlUpload
                if self.direction != TransferDirection::Upload =>
            {
                Err("Upload jobs must use the upload direction".to_string())
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone)]
pub(crate) struct TransferStore {
    connection: Arc<Mutex<sqlite::Connection>>,
}

impl TransferStore {
    pub(crate) fn open(path: &Path) -> Result<(Self, Vec<TransferJob>), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let connection = crate::multipart::journal::open(path)?;
        connection
            .execute(DATABASE_SCHEMA)
            .map_err(|error| format!("Could not initialize transfer database: {error}"))?;
        Self::maintain_tombstones(&connection, crate::app_time::unix_seconds())?;
        let mut jobs = Self::load_all_from(&connection)?;
        commands::flood::prepare(&connection, &jobs)?;
        // A supervised transfer belongs to an operation that ended with the
        // previous process. Its supervisor plans the work again; a leftover
        // record must not run, or be resumed by hand, without it.
        for orphan in jobs.iter().filter(|job| job.origin.is_some()) {
            let mut remove = connection
                .prepare("DELETE FROM transfer_jobs WHERE id = ?")
                .map_err(|error| error.to_string())?;
            remove
                .bind((1, orphan.id.as_str()))
                .map_err(|error| error.to_string())?;
            remove.next().map_err(|error| error.to_string())?;
        }
        jobs.retain(|job| job.origin.is_none());
        for job in &mut jobs {
            if recover_after_restart(job) {
                Self::upsert_on(&connection, job)?;
            }
        }
        Ok((
            Self {
                connection: Arc::new(Mutex::new(connection)),
            },
            jobs,
        ))
    }

    /// Date tombstones and drop the ones past their retention. Databases
    /// written by earlier releases have no date column; it is added in place
    /// and stays compatible with those releases, which never read it.
    fn maintain_tombstones(connection: &sqlite::Connection, now: i64) -> Result<(), String> {
        let mut columns = connection
            .prepare("PRAGMA table_info(transfer_tombstones)")
            .map_err(|e| e.to_string())?;
        let mut dated = false;
        while columns.next().map_err(|e| e.to_string())? == SqliteState::Row {
            if columns.read::<String, _>(1).map_err(|e| e.to_string())? == "removed_at" {
                dated = true;
            }
        }
        drop(columns);
        if !dated {
            connection
                .execute("ALTER TABLE transfer_tombstones ADD COLUMN removed_at INTEGER")
                .map_err(|e| format!("Could not update transfer database: {e}"))?;
        }
        for sql in [
            "UPDATE transfer_tombstones SET removed_at = ?1 WHERE removed_at IS NULL",
            "DELETE FROM transfer_tombstones WHERE removed_at < ?1",
        ] {
            let mut statement = connection.prepare(sql).map_err(|e| e.to_string())?;
            let bound = if sql.starts_with("UPDATE") {
                now
            } else {
                now.saturating_sub(TOMBSTONE_RETENTION_SECS)
            };
            statement.bind((1, bound)).map_err(|e| e.to_string())?;
            statement.next().map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn load_all_from(connection: &sqlite::Connection) -> Result<Vec<TransferJob>, String> {
        let mut statement = connection
            .prepare(
                "SELECT payload_json FROM transfer_jobs ORDER BY queue_position, created_at, id",
            )
            .map_err(|error| error.to_string())?;
        let mut jobs = Vec::new();
        while statement.next().map_err(|error| error.to_string())? == SqliteState::Row {
            let payload = statement
                .read::<String, _>(0)
                .map_err(|error| error.to_string())?;
            jobs.push(
                serde_json::from_str(&payload)
                    .map_err(|error| format!("Invalid durable transfer record: {error}"))?,
            );
        }
        Ok(jobs)
    }

    pub(crate) async fn upsert(&self, job: &TransferJob) -> Result<(), String> {
        let connection = self.connection.clone();
        let job = job.clone();
        crate::db::with_connection(connection, move |connection| {
            Self::upsert_on(connection, &job)
        })
        .await
    }

    fn upsert_on(connection: &sqlite::Connection, job: &TransferJob) -> Result<(), String> {
        let mut tombstone = connection
            .prepare("SELECT id FROM transfer_tombstones WHERE id = ?")
            .map_err(|e| e.to_string())?;
        tombstone
            .bind((1, job.id.as_str()))
            .map_err(|e| e.to_string())?;
        if tombstone.next().map_err(|e| e.to_string())? == SqliteState::Row {
            return Err("Transfer was removed; stale updates are rejected".into());
        }
        let payload = serde_json::to_string(job).map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare(
                "INSERT INTO transfer_jobs
                 (id, direction, status, queue_position, revision, payload_json, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT(id) DO UPDATE SET
                   direction = excluded.direction,
                   status = excluded.status,
                   queue_position = excluded.queue_position,
                   revision = excluded.revision,
                   payload_json = excluded.payload_json,
                   updated_at = excluded.updated_at
                 WHERE excluded.revision >= transfer_jobs.revision",
            )
            .map_err(|error| error.to_string())?;
        statement
            .bind((1, job.id.as_str()))
            .map_err(|e| e.to_string())?;
        statement
            .bind((2, enum_json(&job.direction)?.as_str()))
            .map_err(|e| e.to_string())?;
        statement
            .bind((3, enum_json(&job.status)?.as_str()))
            .map_err(|e| e.to_string())?;
        statement
            .bind((4, job.queue_position))
            .map_err(|e| e.to_string())?;
        statement
            .bind((5, u64_to_i64(job.revision)?))
            .map_err(|e| e.to_string())?;
        statement
            .bind((6, payload.as_str()))
            .map_err(|e| e.to_string())?;
        statement
            .bind((7, job.created_at))
            .map_err(|e| e.to_string())?;
        statement
            .bind((8, job.updated_at))
            .map_err(|e| e.to_string())?;
        statement.next().map_err(|error| error.to_string())?;
        Ok(())
    }

    async fn upsert_many(&self, jobs: &[TransferJob]) -> Result<(), String> {
        let connection = self.connection.clone();
        let jobs = jobs.to_vec();
        crate::db::with_connection(connection, move |connection| {
            connection
                .execute("BEGIN IMMEDIATE")
                .map_err(|e| e.to_string())?;
            let result = jobs
                .iter()
                .try_for_each(|job| Self::upsert_on(connection, job));
            match result {
                Ok(()) => match connection.execute("COMMIT") {
                    Ok(()) => Ok(()),
                    Err(error) => {
                        let _ = connection.execute("ROLLBACK");
                        Err(error.to_string())
                    }
                },
                Err(error) => {
                    let _ = connection.execute("ROLLBACK");
                    Err(error)
                }
            }
        })
        .await
    }

    pub(crate) async fn delete_many(&self, ids: &[String]) -> Result<(), String> {
        let connection = self.connection.clone();
        let ids = ids.to_vec();
        crate::db::with_connection(connection, move |connection| {
            connection
                .execute("BEGIN IMMEDIATE")
                .map_err(|e| e.to_string())?;
            let removed_at = crate::app_time::unix_seconds();
            let result = (|| {
                for id in &ids {
                    let mut tombstone = connection
                        .prepare(
                            "INSERT OR IGNORE INTO transfer_tombstones(id, removed_at) VALUES (?, ?)",
                        )
                        .map_err(|e| e.to_string())?;
                    tombstone
                        .bind((1, id.as_str()))
                        .map_err(|e| e.to_string())?;
                    tombstone.bind((2, removed_at)).map_err(|e| e.to_string())?;
                    tombstone.next().map_err(|e| e.to_string())?;
                    let mut remove = connection
                        .prepare("DELETE FROM transfer_jobs WHERE id = ?")
                        .map_err(|e| e.to_string())?;
                    remove.bind((1, id.as_str())).map_err(|e| e.to_string())?;
                    remove.next().map_err(|e| e.to_string())?;
                }
                Ok::<(), String>(())
            })();
            match result {
                Ok(()) => match connection.execute("COMMIT") {
                    Ok(()) => Ok(()),
                    Err(error) => {
                        let _ = connection.execute("ROLLBACK");
                        Err(error.to_string())
                    }
                },
                Err(error) => {
                    let _ = connection.execute("ROLLBACK");
                    Err(error)
                }
            }
        })
        .await
    }
}

fn enum_json<T: Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string(value)
        .map(|value| value.trim_matches('"').to_string())
        .map_err(|error| error.to_string())
}

fn u64_to_i64(value: u64) -> Result<i64, String> {
    i64::try_from(value).map_err(|_| "Transfer revision overflow".to_string())
}

fn recover_after_restart(job: &mut TransferJob) -> bool {
    if job.status.is_active()
        || (job.owner_id.is_none()
            && !job.status.is_terminal()
            && job.status != TransferStatus::Paused)
    {
        job.status = TransferStatus::Paused;
        job.error = Some("Interrupted transfer. Inspect the destination before resuming; publication may already have completed.".into());
        job.error_category = Some(if job.owner_id.is_none() {
            TransferErrorCategory::Account
        } else {
            TransferErrorCategory::Interrupted
        });
        job.retry_at = None;
        job.speed_bytes_per_sec = 0;
    } else {
        return false;
    }
    job.persistence_pending = false;
    job.revision = job.revision.saturating_add(1);
    job.updated_at = now_millis();
    true
}

/// Essential state becomes visible only after its complete SQLite transaction succeeds.
async fn commit_jobs(
    store: &TransferStore,
    jobs: &mut HashMap<String, TransferJob>,
    updated: &[TransferJob],
) -> Result<(), String> {
    store
        .upsert_many(updated)
        .await
        .map_err(|error| format!("PERSISTENCE_ERROR: Transfer changes were not saved: {error}"))?;
    for job in updated {
        jobs.insert(job.id.clone(), job.clone());
    }
    Ok(())
}

pub(crate) async fn commit_result(
    store: &TransferStore,
    jobs: &mut HashMap<String, TransferJob>,
    pending: &mut HashMap<String, TransferJob>,
    mut result: TransferJob,
) -> TransferJob {
    result.persistence_pending = false;
    if let Err(error) = commit_jobs(store, jobs, &[result.clone()]).await {
        pending.insert(result.id.clone(), result.clone());
        result.persistence_pending = true;
        result.error = Some(format!("{error}. The transfer result will be saved again; its data will not be transferred again."));
        result.error_category = Some(TransferErrorCategory::Persistence);
        jobs.insert(result.id.clone(), result.clone());
    } else {
        pending.remove(&result.id);
    }
    result
}

/// Failed-upload retry keeps the durable record and its single-use credential
/// handle together. Callers serialize mutations before entering this workflow.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RetryFailedUploadResult {
    pub job: TransferJob,
    pub retried: bool,
}

pub(crate) async fn retry_failed_upload(
    store: &TransferStore,
    jobs: &mut HashMap<String, TransferJob>,
    pending: &mut HashMap<String, TransferJob>,
    prompt_tokens: &mut HashMap<String, u64>,
    account: &AccountGuard,
    id: &str,
    prompt_token: Option<u64>,
) -> Result<RetryFailedUploadResult, String> {
    account.validate()?;
    let mut job = jobs
        .get(id)
        .cloned()
        .ok_or_else(|| "Transfer was not found".to_string())?;
    if job.owner_id.as_deref() != Some(account.owner.to_string().as_str()) {
        return Err("ACCOUNT_CHANGED: Transfer is not owned by this account".into());
    }
    if job.direction != TransferDirection::Upload {
        return Ok(RetryFailedUploadResult {
            job,
            retried: false,
        });
    }
    // A saved publication result always wins over a stale failed-row snapshot.
    // Repair its checkpoint without ever scheduling the external operation again.
    if let Some(mut result) = pending.get(id).cloned() {
        result.revision = job.revision.saturating_add(1);
        result.persistence_pending = false;
        account.validate()?;
        commit_jobs(store, jobs, &[result.clone()]).await?;
        pending.remove(id);
        return Ok(RetryFailedUploadResult {
            job: result,
            retried: false,
        });
    }
    if job.status != TransferStatus::Failed || job.persistence_pending {
        return Ok(RetryFailedUploadResult {
            job,
            retried: false,
        });
    }
    job.status = TransferStatus::Pending;
    job.progress = 0;
    job.transferred_bytes = 0;
    job.speed_bytes_per_sec = 0;
    // A manual retry gets a fresh automatic retry budget.
    job.network_retries = 0;
    job.error = None;
    job.error_category = None;
    job.retry_at = None;
    job.revision = job.revision.saturating_add(1);
    job.updated_at = now_millis();
    account.validate()?;
    commit_jobs(store, jobs, &[job.clone()]).await?;
    prompt_tokens.remove(id);
    if let Some(token) = prompt_token {
        prompt_tokens.insert(id.to_string(), token);
    }
    Ok(RetryFailedUploadResult { job, retried: true })
}

#[derive(Debug, Deserialize)]
struct ProgressPayload {
    id: String,
    percent: u8,
    uploaded_bytes: u64,
    total_bytes: u64,
    speed_bytes_per_sec: u64,
}

#[derive(Debug, Deserialize)]
struct RemoteProgressPayload {
    id: String,
    phase: TransferStatus,
    percent: u8,
    speed: u64,
    uploaded_bytes: u64,
    total_bytes: u64,
}

#[derive(Clone, Copy)]
pub(crate) struct TransferLimits {
    uploads: usize,
    downloads: usize,
    strict_upload_order: bool,
}

impl TransferLimits {
    pub(crate) fn load(root: &Path) -> Self {
        let defaults = Self {
            uploads: 6,
            downloads: 6,
            strict_upload_order: false,
        };
        let settings = match std::fs::read(root.join("settings.json")) {
            Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()
                .filter(serde_json::Value::is_object),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return defaults,
            Err(_) => None,
        };
        let Some(settings) = settings else {
            // Preserve ordering until the loaded UI settings can be applied.
            log::warn!("Could not read saved transfer settings; starting uploads in strict order");
            return Self {
                strict_upload_order: true,
                ..defaults
            };
        };
        let settings = settings.get("settings").unwrap_or(&settings);
        let limit = |key: &str, fallback| {
            settings[key]
                .as_u64()
                .map_or(fallback, |value| value.clamp(1, 32) as usize)
        };
        Self {
            uploads: limit("maxConcurrentUploads", defaults.uploads),
            downloads: limit("maxConcurrentDownloads", defaults.downloads),
            strict_upload_order: settings["strictUploadOrder"].as_bool().unwrap_or(false),
        }
    }

    pub(crate) fn update(&mut self, uploads: usize, downloads: usize, strict: Option<bool>) {
        self.uploads = uploads.clamp(1, 32);
        self.downloads = downloads.clamp(1, 32);
        if let Some(strict) = strict {
            self.strict_upload_order = strict;
        }
    }
}

pub struct TransferEngine {
    app: AppHandle,
    store: TransferStore,
    jobs: RwLock<HashMap<String, TransferJob>>,
    startup_jobs: Mutex<Option<Vec<TransferJob>>>,
    // Owner, observation time and deadlines last shown to event subscribers.
    displayed_waits: Mutex<Option<(i64, i64, Deadlines)>>,
    active: AsyncMutex<HashMap<String, TransferDirection>>,
    mutation_lock: AsyncMutex<()>,
    pending_commits: AsyncMutex<HashMap<String, TransferJob>>,
    prompt_tokens: AsyncMutex<HashMap<String, u64>>,
    /// When each running job's progress was last written to disk.
    progress_checkpoints: AsyncMutex<HashMap<String, std::time::Instant>>,
    notify: Notify,
    video_controls: Notify,
    /// Wakes supervisors waiting for a transfer to settle.
    changes: Notify,
    limits: RwLock<TransferLimits>,
    shutting_down: AtomicBool,
    profile_paused: AtomicBool,
}

pub(crate) fn reconcile_startup_upload_receipts<'a>(
    quota: &crate::bandwidth::BandwidthManager,
    jobs: impl Iterator<Item = &'a TransferJob>,
) {
    // Accounting is device-wide. Opening one profile must not erase
    // replay receipts for durable transfers in an unopened profile.
    let mut owners = std::collections::HashSet::new();
    let replayable: std::collections::HashSet<_> = jobs
        .inspect(|job| {
            if let Some(owner) = job.owner_id.as_deref() {
                owners.insert(owner);
            }
        })
        .filter(|job| {
            job.status != TransferStatus::Completed
                && !job
                    .scheduled_post
                    .is_some_and(|post| post.resources_finalized)
        })
        .filter_map(|job| {
            Some(format!(
                "{}:{}",
                job.owner_id.as_deref()?,
                job.publication_random_id?
            ))
        })
        .collect();
    quota.retain_upload_receipts(|publication| {
        publication
            .split_once(':')
            .is_some_and(|(owner, _)| !owners.contains(owner))
            || replayable.contains(publication)
    });
}

impl TransferEngine {
    pub fn initialize(app: AppHandle) -> Result<Arc<Self>, String> {
        let root = app
            .path()
            .app_data_dir()
            .map_err(|error| error.to_string())?;
        let limits = TransferLimits::load(&root);
        let database_path = crate::profiles::active_data_dir(&root)?.join("transfers.db");
        let (store, loaded_jobs) = TransferStore::open(&database_path)?;
        let mut startup_jobs = loaded_jobs.clone();
        let mut displayed_waits = None;
        // A legacy queue may also contain jobs from prior logins. Only
        // the verified account's mounted queue can retire its receipts.
        if let Ok(account) = AccountGuard::open(&root, None) {
            let owner = account.owner.to_string();
            let waits = {
                let db = store
                    .connection
                    .lock()
                    .map_err(|_| "Transfer database unavailable")?;
                commands::flood::load(&db, account.owner)?
            };
            let now = now_millis();
            for job in startup_jobs
                .iter_mut()
                .filter(|job| job.owner_id.as_deref() == Some(&owner))
            {
                job.project_wait(&waits, now);
                job.reason = activity_reason(job);
            }
            displayed_waits = Some((account.owner, now, waits));
            reconcile_startup_upload_receipts(
                &app.state::<Arc<crate::bandwidth::BandwidthManager>>(),
                loaded_jobs
                    .iter()
                    .filter(|job| job.owner_id.as_deref() == Some(owner.as_str())),
            );
        }
        let mut jobs = HashMap::new();
        for job in loaded_jobs {
            jobs.insert(job.id.clone(), job);
        }

        Ok(Arc::new(Self {
            app,
            store,
            jobs: RwLock::new(jobs),
            startup_jobs: Mutex::new(Some(startup_jobs)),
            displayed_waits: Mutex::new(displayed_waits),
            active: AsyncMutex::new(HashMap::new()),
            mutation_lock: AsyncMutex::new(()),
            pending_commits: AsyncMutex::new(HashMap::new()),
            prompt_tokens: AsyncMutex::new(HashMap::new()),
            progress_checkpoints: AsyncMutex::new(HashMap::new()),
            notify: Notify::new(),
            video_controls: Notify::new(),
            changes: Notify::new(),
            limits: RwLock::new(limits),
            shutting_down: AtomicBool::new(false),
            profile_paused: AtomicBool::new(false),
        }))
    }

    pub fn start(self: &Arc<Self>) {
        self.install_progress_listeners();
        let engine = self.clone();
        self.app
            .listen("vault-unlocked", move |_| engine.notify.notify_one());
        let mut connection = self.app.state::<TelegramState>().sync_readiness.subscribe();
        let waits = self.app.state::<TelegramState>().flood_notify.clone();
        let engine = self.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                if engine.shutting_down.load(Ordering::Acquire) {
                    break;
                }
                #[cfg(feature = "native-e2e")]
                crate::native_e2e::flood_wait::scheduling(&engine.app);
                let changed = waits.notified();
                let next = engine.schedule_once().await;
                // notify_one retains its permit even if the mutation took
                // place while we were committing the current batch.
                tokio::select! {
                    _ = engine.notify.notified() => {},
                    _ = connection.changed() => {},
                    _ = changed => {},
                    _ = async {
                        if let Some(at)=next {
                            // The native driver advances its frozen clock by
                            // command, which already wakes this scheduler.
                            #[cfg(feature = "native-e2e")]
                            if crate::native_e2e::flood_wait::clock().is_some() {
                                std::future::pending::<()>().await;
                            }
                            let delay=at.saturating_sub(now_millis()).max(0) as u64;
                            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                        }else{
                            std::future::pending::<()>().await;
                        }
                    } => {},
                }
            }
        });
        self.notify.notify_one();
    }

    pub fn startup_snapshot(&self) -> Vec<TransferJob> {
        self.startup_jobs
            .lock()
            .ok()
            .and_then(|mut jobs| jobs.take())
            .unwrap_or_default()
            .into_iter()
            .filter(|job| self.is_current_owner(job))
            .collect()
    }

    fn install_progress_listeners(self: &Arc<Self>) {
        let engine = self.clone();
        self.app.listen("upload-progress", move |event| {
            if let Ok(payload) = serde_json::from_str::<ProgressPayload>(event.payload()) {
                let engine = engine.clone();
                let epoch = crate::workspace::database_epoch();
                tauri::async_runtime::spawn(async move {
                    engine
                        .record_progress(
                            (epoch, payload.id),
                            Some(TransferStatus::Uploading),
                            payload.percent,
                            payload.uploaded_bytes,
                            payload.total_bytes,
                            payload.speed_bytes_per_sec,
                        )
                        .await;
                });
            }
        });

        let engine = self.clone();
        self.app.listen("download-progress", move |event| {
            if let Ok(payload) = serde_json::from_str::<ProgressPayload>(event.payload()) {
                let engine = engine.clone();
                let epoch = crate::workspace::database_epoch();
                tauri::async_runtime::spawn(async move {
                    engine
                        .record_progress(
                            (epoch, payload.id),
                            Some(TransferStatus::Downloading),
                            payload.percent,
                            payload.uploaded_bytes,
                            payload.total_bytes,
                            payload.speed_bytes_per_sec,
                        )
                        .await;
                });
            }
        });

        let engine = self.clone();
        self.app.listen("remote-upload-progress", move |event| {
            if let Ok(payload) = serde_json::from_str::<RemoteProgressPayload>(event.payload()) {
                let engine = engine.clone();
                let epoch = crate::workspace::database_epoch();
                tauri::async_runtime::spawn(async move {
                    engine
                        .record_progress(
                            (epoch, payload.id),
                            Some(payload.phase),
                            payload.percent,
                            payload.uploaded_bytes,
                            payload.total_bytes,
                            payload.speed,
                        )
                        .await;
                });
            }
        });
    }

    async fn record_progress(
        &self,
        (epoch, id): (u64, String),
        phase: Option<TransferStatus>,
        progress: u8,
        transferred_bytes: u64,
        total_bytes: u64,
        speed_bytes_per_sec: u64,
    ) {
        let _mutation = self.mutation_lock.lock().await;
        if epoch != crate::workspace::database_epoch()
            || !self.active.lock().await.contains_key(&id)
        {
            return;
        }
        let updated = {
            let mut jobs = self.jobs.write().await;
            let Some(job) = jobs.get_mut(&id) else {
                return;
            };
            if !job.status.is_active() {
                return;
            }
            if let Some(phase) = phase {
                job.status = phase;
            }
            job.progress = progress;
            job.transferred_bytes = transferred_bytes;
            job.total_bytes = total_bytes;
            job.speed_bytes_per_sec = speed_bytes_per_sec;
            job.revision = job.revision.saturating_add(1);
            job.updated_at = now_millis();
            job.clone()
        };
        // The interface gets every update; the database gets a checkpoint.
        // Each write is a synchronous commit, so writing all of them made the
        // disk the busiest part of a fast transfer.
        let checkpoint_due = {
            let mut checkpoints = self.progress_checkpoints.lock().await;
            let due = checkpoints
                .get(&updated.id)
                .is_none_or(|last| last.elapsed() >= PROGRESS_CHECKPOINT_INTERVAL);
            if due {
                checkpoints.insert(updated.id.clone(), std::time::Instant::now());
            }
            due
        };
        if checkpoint_due {
            self.persist_and_emit(updated).await;
        } else {
            self.emit_job(&updated);
        }
    }

    fn account(&self, expected: Option<&str>) -> Result<AccountGuard, String> {
        if self.profile_paused.load(Ordering::Acquire) {
            return Err("ACCOUNT_CHANGED: Transfer queue suspended".into());
        }
        AccountGuard::open(
            &self.app.path().app_data_dir().map_err(|e| e.to_string())?,
            expected,
        )
    }

    fn is_current_owner(&self, job: &TransferJob) -> bool {
        job.owner_id
            .as_deref()
            .is_some_and(|owner| self.account(Some(owner)).is_ok())
    }

    fn project_cached_wait(&self, job: &mut TransferJob) {
        if job.local_retry_floor().is_some() {
            let displayed = self
                .displayed_waits
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some((owner, _, waits)) = displayed.as_ref() {
                if job
                    .owner_id
                    .as_deref()
                    .and_then(|id| id.parse::<i64>().ok())
                    == Some(*owner)
                {
                    job.project_wait(waits, now_millis());
                }
            }
        }
        // Jobs that caused a wait (or need credentials) have no local
        // retry floor. Their own reason still belongs in the display copy.
        job.reason = activity_reason(job);
    }

    fn emit_job(&self, job: &TransferJob) {
        if job.scheduled_post.is_some() && !job.status.is_active() {
            self.video_controls.notify_waiters();
        }
        if self.is_current_owner(job) {
            let mut visible = job.clone();
            self.project_cached_wait(&mut visible);
            visible.publication_proof = None;
            let _ = self.app.emit("transfer-upserted", &visible);
        }
        self.changes.notify_waiters();
    }

    /// Run one transfer on behalf of another part of the application and wait
    /// for it to settle. It shares the queue's limits, retries, cooldowns and
    /// progress reporting, and can be paused or cancelled like any other.
    ///
    /// The caller owns the outcome: whatever happens, including the caller
    /// being dropped, the transfer is withdrawn so that it can never finish
    /// later with nobody to record the result.
    pub async fn run_supervised(
        self: &Arc<Self>,
        request: TransferEnqueueRequest,
        mut stop: tokio::sync::watch::Receiver<bool>,
    ) -> Result<TransferJob, String> {
        struct Withdraw {
            engine: Arc<TransferEngine>,
            id: String,
            armed: bool,
            epoch: u64,
        }
        impl Drop for Withdraw {
            fn drop(&mut self) {
                if self.armed {
                    let engine = self.engine.clone();
                    let id = std::mem::take(&mut self.id);
                    let epoch = self.epoch;
                    tauri::async_runtime::spawn(async move { engine.withdraw(&id, epoch).await });
                }
            }
        }
        if request.origin.is_none() {
            return Err("A supervised transfer must name its origin".into());
        }
        let mut guard = Withdraw {
            engine: self.clone(),
            id: request.id.clone(),
            armed: true,
            epoch: crate::workspace::database_epoch(),
        };
        self.enqueue_many(vec![request]).await?;
        let outcome = self.wait_settled(&guard.id, &mut stop).await;
        guard.armed = false;
        self.withdraw(&guard.id, guard.epoch).await;
        outcome
    }

    async fn wait_settled(
        &self,
        id: &str,
        stop: &mut tokio::sync::watch::Receiver<bool>,
    ) -> Result<TransferJob, String> {
        let mut offline_since: Option<std::time::Instant> = None;
        loop {
            if *stop.borrow() {
                return Err("Folder sync shutdown requested".into());
            }
            // Registered before the state is read, so no change is missed.
            let changed = self.changes.notified();
            let Some(job) = self.jobs.read().await.get(id).cloned() else {
                return Err("The transfer was removed".into());
            };
            if let Some(outcome) = supervised_outcome(&job) {
                return outcome.map(|()| job);
            }
            // A queued transfer does not start while Telegram is disconnected.
            // Give the supervisor its turn back instead of holding it here.
            let waiting_to_start = matches!(
                job.status,
                TransferStatus::Pending | TransferStatus::WaitingForNetwork
            );
            let connected = self
                .app
                .state::<TelegramState>()
                .client
                .lock()
                .await
                .is_some();
            if waiting_to_start && !connected {
                let since = *offline_since.get_or_insert_with(std::time::Instant::now);
                if since.elapsed() >= SUPERVISED_OFFLINE_GRACE {
                    return Err("Client not connected".into());
                }
            } else {
                offline_since = None;
            }
            tokio::select! {
                _ = changed => {}
                _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
                result = stop.changed() => {
                    if result.is_err() {
                        return Err("Folder sync shutdown requested".into());
                    }
                }
            }
        }
    }

    /// Stop and forget a supervised transfer. Returns once the operation that
    /// was running has stopped, or after a bounded wait.
    async fn withdraw(&self, id: &str, epoch: u64) {
        let was_active = {
            let _mutation = self.mutation_lock.lock().await;
            if epoch != crate::workspace::database_epoch() {
                return;
            }
            let was_active = self.active.lock().await.contains_key(id);
            let mut jobs = self.jobs.write().await;
            if jobs.remove(id).is_some() {
                if let Err(error) = self.store.delete_many(&[id.to_string()]).await {
                    log::warn!("Could not remove supervised transfer {id}: {error}");
                }
                let _ = self.app.emit("transfer-removed", id);
            }
            drop(jobs);
            self.prompt_tokens.lock().await.remove(id);
            self.pending_commits.lock().await.remove(id);
            if was_active {
                let _ = commands::fs::cancel_running_transfer(
                    id.to_string(),
                    self.app.state::<TelegramState>(),
                )
                .await;
            }
            was_active
        };
        self.changes.notify_waiters();
        self.notify.notify_one();
        if was_active {
            let deadline = std::time::Instant::now() + WITHDRAW_SETTLE_TIMEOUT;
            while self.active.lock().await.contains_key(id) && std::time::Instant::now() < deadline
            {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            let _mutation = self.mutation_lock.lock().await;
            if epoch != crate::workspace::database_epoch() {
                return;
            }
            // The cancellation request is single-use; do not leave it behind.
            self.app
                .state::<TelegramState>()
                .cancelled_transfers
                .write()
                .await
                .remove(id);
        }
    }

    async fn schedule_once(self: &Arc<Self>) -> Option<i64> {
        if self.shutting_down.load(Ordering::Acquire) {
            return None;
        }
        let _mutation = self.mutation_lock.lock().await;
        if self.profile_paused.load(Ordering::Acquire) {
            return None;
        }
        // Failed final checkpoints retry metadata only, never the external operation.
        let retries: Vec<_> = self
            .pending_commits
            .lock()
            .await
            .values()
            .cloned()
            .collect();
        for mut job in retries {
            job.revision = job.revision.saturating_add(1);
            job.persistence_pending = false;
            let mut jobs = self.jobs.write().await;
            if commit_jobs(&self.store, &mut jobs, &[job.clone()])
                .await
                .is_ok()
            {
                self.pending_commits.lock().await.remove(&job.id);
                drop(jobs);
                self.emit_job(&job);
                if job.status == TransferStatus::Completed {
                    self.cleanup_temporary_source(&job).await;
                }
            }
        }
        // Retry failed metadata commits only while there is work to save.
        let checkpoint = (!self.pending_commits.lock().await.is_empty())
            .then(|| now_millis().saturating_add(5000));
        if self.jobs.read().await.is_empty() {
            return checkpoint;
        }
        let Ok(account) = self.account(None) else {
            return checkpoint;
        };
        let connected = self
            .app
            .state::<TelegramState>()
            .client
            .lock()
            .await
            .is_some();
        #[cfg(feature = "native-e2e")]
        let connected = connected
            || self
                .app
                .try_state::<crate::native_e2e::flood_wait::Transport>()
                .is_some();
        let waits = match self.app.state::<TelegramState>().deadlines(&account).await {
            Ok(waits) => waits,
            Err(error) => {
                log::warn!("Transfer deadline read failed: {error}");
                return Some(now_millis().saturating_add(5_000));
            }
        };
        let limits = *self.limits.read().await;
        let mut active = self.active.lock().await;
        let mut jobs = self.jobs.write().await;
        // Compute wakeups and claims from the same snapshot. Suspended
        // accounts and network backoff must not block unrelated operations.
        let now = now_millis();
        let owner = account.owner.to_string();
        // A change originating outside this queue (REST, sync, another
        // worker) can change the displayed retry without altering the job.
        let previous = self
            .displayed_waits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace((account.owner, now, waits.clone()));
        for job in jobs.values().filter(|job| {
            job.owner_id.as_deref() == Some(&owner) && job.local_retry_floor().is_some()
        }) {
            let prior = previous
                .as_ref()
                .filter(|(id, _, _)| *id == account.owner)
                .and_then(|(_, then, old)| job.visible_wait(old, *then));
            if prior != job.visible_wait(&waits, now) {
                self.emit_job(job);
            }
        }
        // A later response can extend a job's displayed wait and change its
        // reason. Keep the durable job projection in step with admission,
        // even when the job that imposed the longer limit has been removed.
        let extensions: Vec<_> = jobs
            .values()
            .filter_map(|job| {
                if job.owner_id.as_deref() != Some(&owner)
                    || job.status != TransferStatus::Cooldown
                    || job.error_category != Some(TransferErrorCategory::RateLimit)
                    || job.persistence_pending
                    || active.contains_key(&job.id)
                {
                    return None;
                }
                let (at, scope) = waits.applicable(job.operation(), now);
                if at <= job.retry_at.unwrap_or(0) {
                    return None;
                }
                let mut updated = job.clone();
                apply_rate_limit(&mut updated, at, scope);
                updated.revision = updated.revision.saturating_add(1);
                updated.updated_at = now;
                Some(updated)
            })
            .collect();
        if !extensions.is_empty() {
            if let Err(error) = commit_jobs(&self.store, &mut jobs, &extensions).await {
                log::warn!("Could not save updated transfer waits: {error}");
                return Some(now.saturating_add(5_000));
            }
            for updated in &extensions {
                self.emit_job(updated);
            }
        }
        let delayed = jobs
            .values()
            .filter(|job| {
                job.owner_id.as_deref() == Some(owner.as_str())
                    && !job.persistence_pending
                    && !active.contains_key(&job.id)
                    && matches!(
                        job.status,
                        TransferStatus::Pending
                            | TransferStatus::WaitingForNetwork
                            | TransferStatus::Cooldown
                    )
            })
            .filter_map(|job| {
                let local = if job.status == TransferStatus::Cooldown {
                    job.retry_at?
                } else {
                    0
                };
                let at = local.max(waits.applicable(job.operation(), now).0);
                (at > now).then_some(at)
            })
            .min();
        if !connected {
            return [checkpoint, delayed].into_iter().flatten().min();
        }
        let updates = claim_with_deadlines(
            &self.store,
            &mut jobs,
            &mut active,
            &account,
            limits,
            &waits,
            now,
        )
        .await;
        drop(jobs);
        drop(active);
        for job in updates {
            self.emit_job(&job);
            if job.status == TransferStatus::Paused {
                continue;
            }
            let engine = self.clone();
            let scoped = job
                .publication_random_id
                .filter(|_| job.strict_publication || job.scheduled_post.is_some())
                .map(|id| {
                    let checkpoint = crate::scheduled_publication::Checkpoint {
                        engine: engine.clone(),
                        account: account.clone(),
                        job_id: job.id.clone(),
                        folder_id: job.folder_id,
                        publication_id: id,
                        pending: Mutex::new(job.scheduled_post),
                    };
                    let receipts = self.app.state::<TelegramState>().scheduled_receipts.clone();
                    (checkpoint, receipts)
                });
            let owner = account.owner;
            tauri::async_runtime::spawn(async move {
                let publication_id = job.publication_random_id;
                let replay = job.publication_replay;
                // The upload task-local scopes each own their future. Pass one
                // pinned job through them instead of copying the complete transfer
                // state machine into every wrapper on the worker stack.
                let execution = Box::pin(engine.execute(job));
                if let Some(id) = publication_id {
                    let upload =
                        crate::upload_publication::with_upload_id(owner, id, replay, execution);
                    if let Some((checkpoint, receipts)) = scoped {
                        receipts.with_strict_order(checkpoint.run(upload)).await;
                    } else {
                        upload.await;
                    }
                } else {
                    execution.await;
                }
            });
        }
        [checkpoint, delayed].into_iter().flatten().min()
    }

    pub(crate) async fn scheduled_client(
        &self,
        account: &AccountGuard,
        folder: Option<i64>,
    ) -> Result<grammers_client::Client, String> {
        let state = self.app.state::<TelegramState>();
        state.flood_owners.admit_upload(account, folder).await?;
        let client = state
            .client
            .lock()
            .await
            .clone()
            .ok_or("Client not connected")?;
        account.validate_client(&client).await?;
        Ok(client)
    }

    // Retain the driver's task-local Telegram transport while exercising the
    // same queue, durable claim, publication ID and completion as a worker.
    #[cfg(feature = "native-e2e")]
    pub(crate) async fn execute_dedup_fixture(
        self: &Arc<Self>,
        request: Option<TransferEnqueueRequest>,
        account: &AccountGuard,
    ) -> Result<TransferJob, String> {
        let id = if let Some(request) = request {
            let id = request.id.clone();
            self.enqueue_many(vec![request]).await?;
            id
        } else {
            let id = "fixture-copy".to_string();
            self.transition(&id, TransferAction::Retry, Some(&account.owner.to_string()))
                .await?;
            id
        };
        let job = {
            let mut active = self.active.lock().await;
            let mut jobs = self.jobs.write().await;
            let limits = *self.limits.read().await;
            claim_ready_jobs(&self.store, &mut jobs, &mut active, account, limits, true)
                .await
                .into_iter()
                .find(|job| job.id == id)
                .ok_or("Fixture did not claim upload")?
        };
        let publication = job
            .publication_random_id
            .ok_or("Missing fixture publication")?;
        crate::upload_publication::with_upload_id(
            account.owner,
            publication,
            job.publication_replay,
            Box::pin(self.clone().execute(job)),
        )
        .await;
        self.jobs
            .read()
            .await
            .get(&id)
            .cloned()
            .ok_or_else(|| "Missing fixture result".into())
    }

    pub(crate) async fn save_copy_intent(
        &self,
        account: &AccountGuard,
        id: &str,
        publication_id: NonZeroI64,
        intent: crate::upload_publication::CopyIntent,
    ) -> Result<(), String> {
        let _mutation = self.mutation_lock.lock().await;
        account.validate()?;
        let mut jobs = self.jobs.write().await;
        let mut job = jobs
            .get(id)
            .filter(|job| {
                job.owner_id.as_deref() == Some(account.owner.to_string().as_str())
                    && job.publication_random_id == Some(publication_id)
                    && job.scheduled_post.is_none()
                    && job.dedup_mode.as_deref() == Some("instant_copy")
            })
            .cloned()
            .ok_or("The queued copy is unavailable for this account.")?;
        job.copy_intent = Some(intent);
        job.revision = job.revision.saturating_add(1);
        commit_jobs(&self.store, &mut jobs, &[job]).await
    }

    pub(crate) async fn save_scheduled_post(
        &self,
        account: &AccountGuard,
        id: &str,
        publication_id: NonZeroI64,
        post: crate::scheduled_publication::PendingPost,
    ) -> Result<(), String> {
        let _mutation = self.mutation_lock.lock().await;
        account.validate()?;
        let mut jobs = self.jobs.write().await;
        let mut job = jobs
            .get(id)
            .filter(|job| {
                job.owner_id.as_deref() == Some(account.owner.to_string().as_str())
                    && job.publication_random_id == Some(publication_id)
            })
            .cloned()
            .ok_or("The queued upload is no longer available for this account.")?;
        if job.scheduled_post == Some(post) {
            return Ok(());
        }
        job.scheduled_post = Some(post);
        job.revision = job.revision.saturating_add(1);
        commit_jobs(&self.store, &mut jobs, &[job]).await?;
        if post.resources_finalized {
            self.app
                .state::<Arc<crate::bandwidth::BandwidthManager>>()
                .finalized_upload(&account.owner.to_string(), publication_id);
        }
        Ok(())
    }

    // The scheduled upload is accepted before its optional update cursor
    // is fetched. A deferred cursor lookup may delay future work but must
    // still let the original payload settle its resources.
    pub(crate) async fn scheduled_snapshot<T>(
        &self,
        account: &AccountGuard,
        folder: Option<i64>,
        reply: Result<T, String>,
    ) -> Result<T, String> {
        self.app
            .state::<TelegramState>()
            .finish_operation(account, Operation::Upload(folder), reply)
            .await
    }

    pub(crate) async fn scheduled_destination(
        &self,
        account: &AccountGuard,
        folder: Option<i64>,
    ) -> Result<(grammers_client::Client, grammers_session::types::PeerId), String> {
        let client = self.scheduled_client(account, folder).await?;
        let state = self.app.state::<TelegramState>();
        let peer = commands::utils::resolve_peer(&client, folder, &state.peer_cache).await?;
        account.validate()?;
        Ok((client, peer.id()))
    }

    pub(crate) async fn while_waiting_for_video<
        F: std::future::Future<Output = Result<i32, String>>,
    >(
        &self,
        account: &AccountGuard,
        id: &str,
        work: F,
    ) -> Result<i32, String> {
        let interrupted = async {
            loop {
                let change = self.video_controls.notified();
                let running = self
                    .jobs
                    .read()
                    .await
                    .get(id)
                    .is_some_and(|job| job.status.is_active());
                if !running || self.shutting_down.load(Ordering::Acquire) {
                    return Err("Transfer cancelled".to_owned());
                }
                account.validate()?;
                tokio::select! { _=change=>{}, _=tokio::time::sleep(std::time::Duration::from_secs(5))=>{} }
            }
        };
        tokio::select! { result=work=>result, result=interrupted=>result }
    }

    #[cfg(feature = "native-e2e")]
    pub(crate) async fn fixture_active(&self, id: &str) -> bool {
        self.active.lock().await.contains_key(id)
    }

    async fn execute(self: Arc<Self>, job: TransferJob) {
        #[cfg(feature = "native-e2e")]
        crate::native_e2e::flood_wait::claimed(&self.app, &job.id).await;

        let account = job
            .owner_id
            .as_deref()
            .ok_or_else(|| "ACCOUNT_REQUIRED: Review this legacy transfer first".to_string())
            .and_then(|owner| self.account(Some(owner)));
        let leaf = async {
            let prompt_token = self.prompt_tokens.lock().await.remove(&job.id);
            match job.kind {
                TransferKind::LocalUpload => {
                    commands::fs::upload_local_file(
                        commands::fs::LocalUpload {
                            path: job.path.clone().unwrap_or_default(),
                            transfer_id: Some(job.id.clone()),
                            sync_path: job.sync_path.clone(),
                            options: commands::fs::UploadOptions {
                                folder_id: job.folder_id,
                                protection_mode: job.protection_mode.clone(),
                                prompt_token,
                                protect_metadata: job.protect_metadata,
                                video_upload_mode: job.video_upload_mode.clone(),
                                video_filename_caption: job.video_filename_caption,
                                dedup_mode: job.dedup_mode.clone(),
                            },
                        },
                        commands::fs::TransferContext::from_app(&self.app),
                        job.owner_id.clone(),
                    )
                    .await
                }
                TransferKind::UrlUpload => {
                    commands::cmd_upload_from_url(
                        job.url.clone().unwrap_or_default(),
                        job.folder_id,
                        job.id.clone(),
                        job.protection_mode.clone(),
                        prompt_token.map(Into::into),
                        job.protect_metadata,
                        job.video_upload_mode.clone(),
                        job.video_filename_caption,
                        self.app.clone(),
                        self.app.state::<TelegramState>(),
                        self.app.state::<Arc<BandwidthManager>>(),
                        self.app.state::<Arc<NetworkConfig>>(),
                        self.app.state::<CryptoState>(),
                        self.app.state::<DbConnection>(),
                        job.owner_id.clone(),
                        job.dedup_mode.clone(),
                    )
                    .await
                }
                TransferKind::Download => {
                    commands::cmd_download_file(
                        DownloadFileRequest {
                            expected_protection: job.protection_mode.clone(),
                            expected_identity: job.expected_identity.clone(),
                            owner_id: job.owner_id.clone(),
                            message_id: job.message_id.unwrap_or_default(),
                            save_path: job.save_path.clone().unwrap_or_default(),
                            folder_id: job.folder_id,
                            transfer_id: Some(job.id.clone()),
                            prompt_token,
                            collision_policy: job.collision_policy,
                        },
                        self.app.clone(),
                        self.app.state::<TelegramState>(),
                        self.app.state::<Arc<BandwidthManager>>(),
                        self.app.state::<Arc<NetworkConfig>>(),
                        self.app.state::<CryptoState>(),
                        self.app.state::<DbConnection>(),
                    )
                    .await
                }
            }
        };
        tokio::pin!(leaf);
        // Check the deadline even if a durable receipt bypasses the leaf.
        // Keep reconciliation and its original publication ID intact.
        let reconcile = async {
            let account = account.as_ref().map_err(Clone::clone)?;
            let state = self.app.state::<TelegramState>();
            let respect = self
                .app
                .state::<Arc<NetworkConfig>>()
                .should_respect_flood_wait();
            state
                .wait_for_operation(account, job.operation(), &job.id, respect)
                .await?;
            crate::scheduled_publication::checkpoint::settle(leaf).await
        };
        let ((result, shortcut), publication_proof) = crate::upload_publication::capture_proof(
            crate::upload_publication::track_copy(self.clone(), &job, reconcile),
        )
        .await;

        // Honor a server reply even when pause or cancellation wins the
        // local checkpoint race. Never attribute a late reply to a new owner.
        let deadline = match (&result, &account) {
            (Err(error), Ok(owner)) => {
                let state = self.app.state::<TelegramState>();
                let op = job.operation();
                if error == commands::flood::DEFERRED {
                    Some(state.deadlines(owner).await.map(|waits| {
                        let now = now_millis();
                        let applicable = waits.applicable(op, now);
                        if applicable.0 == 0 && matches!(op, Operation::Upload(_)) {
                            // Reconciliation may need to read an accepted
                            // multipart object under a download-only wait.
                            waits.applicable(Operation::Download, now)
                        } else {
                            applicable
                        }
                    }))
                } else if let Some(wait) = Wait::parse(error) {
                    Some(state.record_wait_scope(owner, op, wait).await)
                } else {
                    None
                }
            }
            _ => None,
        };
        let _mutation = self.mutation_lock.lock().await;
        self.active.lock().await.remove(&job.id);
        self.progress_checkpoints.lock().await.remove(&job.id);
        let updated = {
            let mut jobs = self.jobs.write().await;
            let Some(mut current) = jobs.get(&job.id).cloned() else {
                self.notify.notify_one();
                self.changes.notify_waiters();
                return;
            };
            match result {
                Ok(response) => {
                    // Successful publication wins over a late pause/cancel race.
                    current.apply_success(&response);
                    if job.sync_path.is_some() {
                        current.publication_proof = publication_proof
                            .filter(|proof| Some(proof.message_id) == current.message_id);
                    }
                    if current.status == TransferStatus::Completed {
                        if let Some(done) = shortcut {
                            current.transferred_bytes = 0;
                            if done.skipped {
                                current.folder_id = done.folder;
                            }
                        }
                        current.copy_intent = None;
                    }
                }
                Err(_error)
                    if matches!(
                        current.status,
                        TransferStatus::Pending
                            | TransferStatus::Paused
                            | TransferStatus::Cancelled
                    ) =>
                {
                    current.speed_bytes_per_sec = 0;
                    if matches!(
                        current.status,
                        TransferStatus::Pending | TransferStatus::Paused
                    ) {
                        current.error = None;
                    }
                }
                Err(error) => match deadline {
                    Some(Ok((at, scope))) => apply_rate_limit(&mut current, at, scope),
                    Some(Err(err)) => apply_failure(&mut current, err, now_millis()),
                    None => apply_failure(&mut current, error, now_millis()),
                },
            }
            current.revision = current.revision.saturating_add(1);
            current.updated_at = now_millis();
            let mut pending = self.pending_commits.lock().await;
            commit_result(&self.store, &mut jobs, &mut pending, current).await
        };
        self.emit_job(&updated);
        if !updated.persistence_pending && updated.status == TransferStatus::Completed {
            if let (Some(owner), Some(id)) =
                (updated.owner_id.as_deref(), updated.publication_random_id)
            {
                self.app
                    .state::<Arc<crate::bandwidth::BandwidthManager>>()
                    .finalized_upload(owner, id);
            }
            self.cleanup_temporary_source(&updated).await;
        }
        self.notify.notify_one();
    }

    async fn persist_and_emit(&self, job: TransferJob) {
        match self.store.upsert(&job).await {
            Ok(()) => {
                self.emit_job(&job);
            }
            Err(error) => log::error!("Could not persist transfer {}: {}", job.id, error),
        }
    }

    async fn enqueue_many(
        &self,
        requests: Vec<TransferEnqueueRequest>,
    ) -> Result<Vec<TransferJob>, String> {
        for request in &requests {
            request.validate()?;
        }
        let _mutation = self.mutation_lock.lock().await;
        let account = self.account(None)?;
        for request in &requests {
            if request
                .owner_id
                .as_deref()
                .is_some_and(|owner| owner != account.owner.to_string())
            {
                return Err("ACCOUNT_CHANGED: Transfer belongs to another account".into());
            }
        }
        let mut jobs = self.jobs.write().await;
        let mut position = jobs
            .values()
            .map(|job| job.queue_position)
            .max()
            .unwrap_or(0);
        let now = now_millis();
        let mut changed = Vec::with_capacity(requests.len());
        let mut tokens = Vec::new();
        let mut created_ids = std::collections::HashSet::new();
        for request in requests {
            if changed.iter().any(|job: &TransferJob| job.id == request.id) {
                return Err("Duplicate transfer ID in batch".into());
            }
            if let Some(existing) = jobs.get(&request.id) {
                if existing.owner_id != request.owner_id {
                    return Err("Transfer ID belongs to a different owner".into());
                }
                changed.push(existing.clone());
                continue;
            }
            created_ids.insert(request.id.clone());
            position = position.saturating_add(1);
            let requested = request.initial_status.unwrap_or(TransferStatus::Pending);
            let status = if request.owner_id.is_none() && !requested.is_terminal() {
                TransferStatus::Paused
            } else if requested.is_active() {
                TransferStatus::Pending
            } else {
                requested
            };
            if let Some(token) = request.prompt_token {
                if request.owner_id.is_some() {
                    tokens.push((request.id.clone(), token));
                }
            }
            changed.push(TransferJob {
                id: request.id,
                owner_id: request.owner_id,
                direction: request.direction,
                kind: request.kind,
                status,
                download_outcome: None,
                path: request.path,
                url: request.url,
                folder_id: request.folder_id,
                message_id: request.message_id,
                expected_identity: request.expected_identity,
                publication_proof: None,
                publication_random_id: None,
                publication_replay: false,
                strict_publication: false,
                scheduled_post: None,
                filename: request.filename,
                save_path: request.save_path,
                collision_policy: request.collision_policy,
                protection_mode: request.protection_mode,
                protect_metadata: request.protect_metadata,
                video_upload_mode: request.video_upload_mode,
                video_filename_caption: request.video_filename_caption,
                dedup_mode: request.dedup_mode,
                copy_intent: None,
                temp_zip_path: request.temp_zip_path,
                progress: 0,
                transferred_bytes: 0,
                total_bytes: request.total_bytes.unwrap_or(0),
                speed_bytes_per_sec: 0,
                error: None,
                error_category: None,
                reason: None,
                persistence_pending: false,
                retry_at: None,
                network_retries: 0,
                origin: request.origin,
                sync_path: request.sync_path,
                queue_position: position,
                revision: 1,
                created_at: now,
                updated_at: now,
            });
        }
        let reserved_paths: Vec<PathBuf> = jobs
            .values()
            .filter(|job| {
                job.direction == TransferDirection::Download
                    && job.status != TransferStatus::Completed
            })
            .filter_map(|job| job.save_path.as_ref().map(PathBuf::from))
            .collect();
        let changed = tokio::task::spawn_blocking(move || {
            reserve_new_downloads(changed, &created_ids, &reserved_paths)
        })
        .await
        .map_err(|error| format!("Download reservation task failed: {error}"))??;
        account.validate()?;
        commit_jobs(&self.store, &mut jobs, &changed).await?;
        drop(jobs);
        self.prompt_tokens.lock().await.extend(tokens);
        for job in &changed {
            self.emit_job(job);
        }
        self.notify.notify_one();
        Ok(changed)
    }

    async fn retry_failed_upload(
        &self,
        id: &str,
        owner_id: &str,
        prompt_token: Option<u64>,
    ) -> Result<RetryFailedUploadResult, String> {
        let _mutation = self.mutation_lock.lock().await;
        let account = self.account(Some(owner_id))?;
        let mut jobs = self.jobs.write().await;
        let before = jobs.get(id).map(|job| job.revision);
        let mut pending = self.pending_commits.lock().await;
        let mut tokens = self.prompt_tokens.lock().await;
        let result = retry_failed_upload(
            &self.store,
            &mut jobs,
            &mut pending,
            &mut tokens,
            &account,
            id,
            prompt_token,
        )
        .await?;
        drop(tokens);
        drop(pending);
        drop(jobs);
        if before != Some(result.job.revision) {
            self.emit_job(&result.job);
            if result.job.status == TransferStatus::Completed && !result.job.persistence_pending {
                self.cleanup_temporary_source(&result.job).await;
            }
            self.notify.notify_one();
        }
        Ok(result)
    }

    async fn transition(
        &self,
        id: &str,
        action: TransferAction,
        expected: Option<&str>,
    ) -> Result<TransferJob, String> {
        let _mutation = self.mutation_lock.lock().await;
        let account = self.account(expected)?;
        let active = self.active.lock().await.contains_key(id);
        let mut jobs = self.jobs.write().await;
        let mut job = jobs
            .get(id)
            .cloned()
            .ok_or_else(|| "Transfer was not found".to_string())?;
        if job.owner_id.as_deref() != Some(account.owner.to_string().as_str()) {
            return Err("ACCOUNT_CHANGED: Transfer is not owned by this account".into());
        }
        let pending_result = self.pending_commits.lock().await.get(id).cloned();
        if let Some(mut pending) = pending_result {
            pending.revision = job.revision.saturating_add(1);
            pending.persistence_pending = false;
            account.validate()?;
            commit_jobs(&self.store, &mut jobs, &[pending.clone()]).await?;
            self.pending_commits.lock().await.remove(id);
            self.emit_job(&pending);
            self.notify.notify_one();
            return Ok(pending);
        }
        let should_cancel =
            active && matches!(action, TransferAction::Pause | TransferAction::Cancel);
        match action {
            TransferAction::Pause if !job.status.is_terminal() => {
                job.status = TransferStatus::Paused
            }
            TransferAction::Cancel if !job.status.is_terminal() => {
                job.status = TransferStatus::Cancelled
            }
            TransferAction::Resume if job.status == TransferStatus::Paused => {
                job.status = TransferStatus::Pending;
                job.network_retries = 0;
            }
            TransferAction::Retry
                if matches!(
                    job.status,
                    TransferStatus::Failed
                        | TransferStatus::Cancelled
                        | TransferStatus::WaitingForUnlock
                        | TransferStatus::WaitingForNetwork
                        | TransferStatus::Cooldown
                ) =>
            {
                job.status = TransferStatus::Pending;
                job.progress = 0;
                job.transferred_bytes = 0;
                // A manual retry gets a fresh automatic retry budget.
                job.network_retries = 0;
            }
            _ => return Ok(job),
        }
        job.error = None;
        job.error_category = None;
        job.retry_at = None;
        job.speed_bytes_per_sec = 0;
        job.revision = job.revision.saturating_add(1);
        job.updated_at = now_millis();
        account.validate()?;
        commit_jobs(&self.store, &mut jobs, &[job.clone()]).await?;
        drop(jobs);
        self.emit_job(&job);
        if should_cancel {
            let _ = commands::fs::cancel_running_transfer(
                id.to_string(),
                self.app.state::<TelegramState>(),
            )
            .await;
        }
        self.notify.notify_one();
        if job.kind == TransferKind::UrlUpload && job.status == TransferStatus::Cancelled {
            commands::fs::discard_interrupted_url(id, &account)?;
        }
        Ok(job)
    }

    async fn transition_all(
        &self,
        direction: TransferDirection,
        action: TransferAction,
        expected: Option<&str>,
    ) -> Result<Vec<TransferJob>, String> {
        let account = self.account(expected)?;
        let owner = account.owner.to_string();
        let ids: Vec<_> = self
            .jobs
            .read()
            .await
            .values()
            .filter(|job| {
                job.owner_id.as_deref() == Some(owner.as_str())
                    && job.direction == direction
                    && !job.status.is_terminal()
            })
            .map(|job| job.id.clone())
            .collect();
        let mut changed = Vec::new();
        for id in ids {
            changed.push(self.transition(&id, action, Some(&owner)).await?);
        }
        Ok(changed)
    }

    async fn clear_terminal(
        &self,
        direction: TransferDirection,
        include_failed_and_cancelled: bool,
        expected: &str,
        approved_records: Vec<(String, TransferStatus)>,
    ) -> Result<Vec<String>, String> {
        let _mutation = self.mutation_lock.lock().await;
        let account = self.account(Some(expected))?;
        let owner = account.owner.to_string();
        let active = self.active.lock().await;
        let mut jobs = self.jobs.write().await;
        let mut current: HashMap<_, _> = jobs
            .values()
            .filter(|job| {
                job.owner_id.as_deref() == Some(owner.as_str())
                    && !job.persistence_pending
                    && job.direction == direction
                    && (job.status == TransferStatus::Completed
                        || (include_failed_and_cancelled
                            && matches!(
                                job.status,
                                TransferStatus::Failed | TransferStatus::Cancelled
                            )))
            })
            .map(|job| (job.id.as_str(), job.status))
            .collect();
        // Validate the full reviewed set under the locks, before touching
        // URL staging, persistent jobs, prompt handles or removal events.
        // Removing each match also rejects duplicates and status swaps.
        if approved_records.is_empty()
            || current.len() != approved_records.len()
            || approved_records
                .iter()
                .any(|(id, status)| current.remove(id.as_str()) != Some(*status))
        {
            return Err("TRANSFER_QUEUE_CHANGED".into());
        }
        // A cancellation can be visible before its worker settles. Keep the
        // whole batch intact so a late publication receipt can still win.
        if approved_records
            .iter()
            .any(|(id, _)| active.contains_key(id))
        {
            return Err("TRANSFER_QUEUE_BUSY".into());
        }
        drop(active);
        let ids: Vec<_> = approved_records.into_iter().map(|(id, _)| id).collect();
        account.validate()?;
        for id in &ids {
            if jobs
                .get(id)
                .is_some_and(|j| j.kind == TransferKind::UrlUpload)
            {
                commands::fs::discard_interrupted_url(id, &account)?;
            }
        }
        self.store.delete_many(&ids).await?;
        for id in &ids {
            jobs.remove(id);
            self.prompt_tokens.lock().await.remove(id);
            let _ = self.app.emit("transfer-removed", id);
        }
        self.notify.notify_one();
        Ok(ids)
    }

    pub async fn active_paths(&self) -> Vec<PathBuf> {
        let jobs = self.jobs.read().await;
        let mut paths = Vec::new();
        for job in jobs
            .values()
            .filter(|job| job.status != TransferStatus::Completed || job.persistence_pending)
        {
            paths.extend(
                [
                    job.path.as_ref(),
                    job.temp_zip_path.as_ref(),
                    job.save_path.as_ref(),
                ]
                .into_iter()
                .flatten()
                .map(PathBuf::from),
            );
            if job.kind == TransferKind::UrlUpload {
                // Current private staging directory, plus the shared temporary
                // directory used by releases before 4.0.
                let mut roots = vec![std::env::temp_dir()];
                if let Ok(staging) = crate::temp_artifacts::staging_root() {
                    roots.push(staging);
                }
                for root in roots {
                    // Historical queue entries may predate ID validation.
                    for (prefix, suffix) in [
                        ("tg_drive_", ".tmp"),
                        ("tg_drive_", ".tmp.meta.json"),
                        ("tg_drive_encrypted_", ""),
                    ] {
                        if let Ok(path) =
                            crate::temp_artifacts::staging_file_path(&root, prefix, &job.id, suffix)
                        {
                            paths.push(path);
                        }
                    }
                }
            }
        }
        paths
    }

    pub async fn completed_downloads(&self, owner_id: &str) -> Result<Vec<TransferJob>, String> {
        let account = self.account(Some(owner_id))?;
        let jobs = self
            .jobs
            .read()
            .await
            .values()
            .filter(|job| {
                job.owner_id.as_deref() == Some(owner_id)
                    && job.direction == TransferDirection::Download
                    && job.status == TransferStatus::Completed
                    && job.download_outcome != Some(DownloadOutcome::Skipped)
                    && !job.persistence_pending
            })
            .cloned()
            .collect();
        account.validate()?;
        Ok(jobs)
    }

    async fn cleanup_temporary_source(&self, job: &TransferJob) {
        if let Some(path) = job.temp_zip_path.as_ref() {
            if let Err(error) = commands::cmd_delete_temp_zip(path.clone(), self.app.clone()).await
            {
                log::warn!(
                    "Could not clean transfer temporary source {}: {}",
                    job.id,
                    error
                );
            }
        }
    }

    pub fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        self.notify.notify_one();
    }

    pub async fn snapshot(&self) -> Vec<TransferJob> {
        let owner = self
            .account(None)
            .ok()
            .map(|account| account.owner.to_string());
        let mut jobs: Vec<_> = self
            .jobs
            .read()
            .await
            .values()
            .filter(|job| owner.is_some() && job.owner_id == owner)
            .cloned()
            .collect();
        jobs.sort_unstable_by(|left, right| left.queue_order().cmp(&right.queue_order()));
        jobs
    }

    pub async fn pause_all_directions(&self) -> Result<usize, String> {
        let mut changed = 0;
        for direction in [TransferDirection::Upload, TransferDirection::Download] {
            changed += self
                .transition_all(direction, TransferAction::Pause, None)
                .await?
                .into_iter()
                .filter(|job| job.status == TransferStatus::Paused)
                .count();
        }
        Ok(changed)
    }

    pub async fn resume_all_directions(&self) -> Result<usize, String> {
        let mut changed = 0;
        for direction in [TransferDirection::Upload, TransferDirection::Download] {
            changed += self
                .transition_all(direction, TransferAction::Resume, None)
                .await?
                .into_iter()
                .filter(|job| job.status == TransferStatus::Pending)
                .count();
        }
        Ok(changed)
    }
}

/// Reserve runnable work in SQLite before giving it to the transport.
/// A failed intent write pauses those jobs in memory and starts no transfer.
#[cfg(feature = "native-e2e")]
pub(crate) async fn claim_ready_jobs(
    store: &TransferStore,
    jobs: &mut HashMap<String, TransferJob>,
    active: &mut HashMap<String, TransferDirection>,
    account: &AccountGuard,
    limits: TransferLimits,
    connected: bool,
) -> Vec<TransferJob> {
    if !connected {
        return Vec::new();
    }
    claim_with_deadlines(
        store,
        jobs,
        active,
        account,
        limits,
        &Deadlines::default(),
        now_millis(),
    )
    .await
}

async fn claim_with_deadlines(
    store: &TransferStore,
    jobs: &mut HashMap<String, TransferJob>,
    active: &mut HashMap<String, TransferDirection>,
    account: &AccountGuard,
    limits: TransferLimits,
    waits: &Deadlines,
    now: i64,
) -> Vec<TransferJob> {
    let owner = account.owner.to_string();
    let upload_count = active
        .values()
        .filter(|&&direction| direction == TransferDirection::Upload)
        .count();
    let mut uploads = limits.uploads.saturating_sub(upload_count);
    let mut downloads = limits.downloads.saturating_sub(active.len() - upload_count);
    if limits.strict_upload_order
        && active.iter().any(|(id, direction)| {
            *direction == TransferDirection::Upload
                && jobs
                    .get(id)
                    .is_none_or(|job| job.owner_id.as_deref() == Some(&owner))
        })
    {
        uploads = 0;
    }
    if uploads == 0 && downloads == 0 {
        return Vec::new();
    }

    let mut head: Option<(&TransferJob, bool)> = None;
    let mut candidates: Vec<_> = jobs
        .values()
        .filter_map(|job| {
            if job.owner_id.as_deref() != Some(&owner) {
                return None;
            }
            let ready = !job.persistence_pending
                && !active.contains_key(&job.id)
                && waits.applicable(job.operation(), now).0 <= now
                && (matches!(
                    job.status,
                    TransferStatus::Pending | TransferStatus::WaitingForNetwork
                ) || (job.status == TransferStatus::Cooldown
                    && job.retry_at.is_some_and(|at| at <= now)));
            if limits.strict_upload_order && job.direction == TransferDirection::Upload {
                // Only one upload can be claimed. Find its head in one pass so a
                // large paused queue is not re-sorted on every scheduler wakeup.
                let unresolved = job.persistence_pending
                    || !matches!(
                        job.status,
                        TransferStatus::Completed | TransferStatus::Cancelled
                    );
                if unresolved
                    && head.is_none_or(|(first, _)| job.queue_order() < first.queue_order())
                {
                    head = Some((job, ready));
                }
                None
            } else {
                ready.then_some((job, true))
            }
        })
        .collect();
    candidates.extend(head);
    candidates
        .sort_unstable_by(|(left, _), (right, _)| left.queue_order().cmp(&right.queue_order()));
    let mut selected = Vec::new();
    for (job, ready) in candidates {
        if uploads == 0 && downloads == 0 {
            break;
        }
        let slots = match job.direction {
            TransferDirection::Upload => &mut uploads,
            TransferDirection::Download => &mut downloads,
        };
        if *slots == 0 {
            continue;
        }
        if ready {
            let mut next = job.clone();
            if next.direction == TransferDirection::Upload {
                next.publication_replay = next.publication_random_id.is_some();
                next.strict_publication = limits.strict_upload_order;
                next.publication_random_id.get_or_insert_with(rand::random);
            }
            next.status = if job.kind == TransferKind::LocalUpload {
                TransferStatus::Uploading
            } else {
                TransferStatus::Downloading
            };
            next.error = None;
            next.error_category = None;
            next.retry_at = None;
            next.speed_bytes_per_sec = 0;
            next.revision = next.revision.saturating_add(1);
            next.updated_at = now;
            selected.push(next);
            *slots -= 1;
        }
    }
    if selected.is_empty() || account.validate().is_err() {
        return Vec::new();
    }
    if let Err(error) = commit_jobs(store, jobs, &selected).await {
        if error.starts_with("ACCOUNT_") {
            return Vec::new();
        }
        return selected
            .into_iter()
            .filter_map(|selection| {
                let job = jobs.get_mut(&selection.id)?;
                job.status = TransferStatus::Paused;
                job.error = Some(error.clone());
                job.error_category = Some(TransferErrorCategory::Persistence);
                job.revision = job.revision.saturating_add(1);
                Some(job.clone())
            })
            .collect();
    }
    for job in &selected {
        active.insert(job.id.clone(), job.direction);
    }
    selected
}

/// Whether a supervised transfer has reached a state its supervisor must act
/// on. `None` while the queue is still working on it, including while the user
/// has it paused.
pub(crate) fn supervised_outcome(job: &TransferJob) -> Option<Result<(), String>> {
    let failure = |fallback: &str| {
        Err(job
            .error
            .clone()
            .filter(|error| !error.is_empty())
            .unwrap_or_else(|| fallback.to_string()))
    };
    match job.status {
        TransferStatus::Completed => Some(Ok(())),
        TransferStatus::Failed => Some(failure("The transfer failed")),
        TransferStatus::Cancelled => Some(failure("Transfer cancelled")),
        // Only the user can supply what is missing; the supervisor reports it.
        TransferStatus::WaitingForUnlock => {
            Some(failure("[VAULT_LOCKED] Unlock the vault to continue"))
        }
        // The queue paused it for a reason the user did not choose.
        TransferStatus::Paused if job.error_category.is_some() => {
            Some(failure("The transfer was paused"))
        }
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum TransferAction {
    Pause,
    Cancel,
    Resume,
    Retry,
}

fn apply_rate_limit(job: &mut TransferJob, at: i64, scope: Scope) {
    job.speed_bytes_per_sec = 0;
    job.status = TransferStatus::Cooldown;
    job.retry_at = Some(at);
    job.error_category = Some(TransferErrorCategory::RateLimit);
    job.error = Some(scope.name().into());
}

pub(crate) fn apply_failure(job: &mut TransferJob, error: String, now: i64) {
    job.speed_bytes_per_sec = 0;
    job.retry_at = None;
    job.error_category = Some(classify_failure(&error));
    if job.error_category == Some(TransferErrorCategory::Unlock) {
        job.status = TransferStatus::WaitingForUnlock;
        job.error = Some(error);
        return;
    }
    if let Some(wait) = Wait::parse(&error) {
        apply_rate_limit(job, wait.deadline(now), wait.scope(job.operation()));
        return;
    }
    if error.contains("ACCOUNT_") {
        job.status = TransferStatus::Paused;
    } else if error.contains("Client not connected") {
        job.status = TransferStatus::WaitingForNetwork;
    } else if error.contains("Transfer cancelled") {
        job.status = TransferStatus::Cancelled;
    } else if job.error_category == Some(TransferErrorCategory::Network) {
        // A dropped connection is usually temporary. Retry a few times with
        // growing waits before asking the user to step in.
        match NETWORK_RETRY_BACKOFF_SECS.get(job.network_retries as usize) {
            Some(wait) => {
                job.network_retries += 1;
                job.status = TransferStatus::Cooldown;
                job.retry_at = Some(now.saturating_add(wait * 1_000));
            }
            None => job.status = TransferStatus::Failed,
        }
    } else {
        job.status = TransferStatus::Failed;
    }
    job.error = Some(error);
}

fn classify_failure(error: &str) -> TransferErrorCategory {
    let lower = error.to_lowercase();
    if error.starts_with("PERSISTENCE_ERROR:") {
        TransferErrorCategory::Persistence
    } else if error.contains("ACCOUNT_") {
        TransferErrorCategory::Account
    } else if error.contains("VAULT_LOCKED")
        || error.contains("KEY_REQUIRED")
        || error.starts_with("[VaultLocked]")
        || error.starts_with("[KeyRequired]")
    {
        TransferErrorCategory::Unlock
    } else if Wait::parse(error).is_some() {
        TransferErrorCategory::RateLimit
    } else if lower.contains("cancelled") {
        TransferErrorCategory::Cancelled
    } else if lower.contains("no such file") || lower.contains("not found") {
        TransferErrorCategory::SourceMissing
    } else if lower.contains("no space")
        || lower.contains("disk full")
        || lower.contains("permission denied")
    {
        TransferErrorCategory::Storage
    } else if lower.contains("integrity")
        || lower.contains("authentication failed")
        || lower.contains("verification")
    {
        TransferErrorCategory::Integrity
    } else if lower.contains("network")
        || lower.contains("connection")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("broken pipe")
        || lower.contains("reset by peer")
        || lower.contains("unexpected eof")
        || lower.contains("early eof")
        || lower.contains("temporarily unavailable")
        || lower.contains("client not connected")
    {
        TransferErrorCategory::Network
    } else {
        TransferErrorCategory::Other
    }
}

/// Capture the original scoped operation or durable queue owner. Its epoch is
/// checked again against the actual connected client and before publication.
pub async fn capture_job_account(app: &AppHandle, id: &str) -> Result<AccountGuard, String> {
    if let Some(account) = operation_account()? {
        return Ok(account);
    }
    let root = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let expected = if let Some(engine) = app.try_state::<Arc<TransferEngine>>() {
        match engine.jobs.read().await.get(id) {
            Some(job) => Some(job.owner_id.clone().ok_or_else(|| {
                "ACCOUNT_REQUIRED: Review this legacy transfer first".to_string()
            })?),
            None => None,
        }
    } else {
        None
    };
    AccountGuard::open(&root, expected.as_deref())
}

fn reserve_new_downloads(
    mut jobs: Vec<TransferJob>,
    created_ids: &std::collections::HashSet<String>,
    reserved_paths: &[PathBuf],
) -> Result<Vec<TransferJob>, String> {
    let mut reserved = reserved_paths
        .iter()
        .filter_map(|path| destination_key(path).ok())
        .collect();
    for job in &mut jobs {
        if job.direction != TransferDirection::Download
            || !created_ids.contains(&job.id)
            || job.status.is_terminal()
        {
            continue;
        }
        // Legacy imports may refer to unavailable removable drives. Preserve
        // their original paused metadata for review; never silently adopt them.
        if job.owner_id.is_none() {
            continue;
        }
        let path = Path::new(
            job.save_path
                .as_deref()
                .ok_or("Download destination is missing")?,
        );
        let reserved_path = reserve_destination(path, job.collision_policy, &mut reserved)?;
        // A supervised download is staged under an internal name; it keeps
        // the name its supervisor gave it for display.
        if job.origin.is_none() {
            job.filename = reserved_path
                .file_name()
                .ok_or("Download filename is missing")?
                .to_string_lossy()
                .into_owned();
        }
        job.save_path = Some(reserved_path.to_string_lossy().into_owned());
    }
    Ok(jobs)
}

fn record_download_response(job: &mut TransferJob, response: &str) {
    if let Ok(publication) = serde_json::from_str::<DownloadPublication>(response) {
        job.download_outcome = Some(publication.outcome);
        job.filename = Path::new(&publication.save_path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| job.filename.clone());
        job.save_path = Some(publication.save_path);
        if publication.outcome == DownloadOutcome::Skipped {
            job.transferred_bytes = 0;
        }
    }
}

pub(crate) fn protected_activity_metadata(job: &TransferJob) -> bool {
    job.protection_mode
        .as_deref()
        .is_some_and(|mode| mode != "standard")
        || (job.protect_metadata == Some(true)
            && job.protection_mode.as_deref() != Some("standard"))
        || matches!(
            job.status,
            TransferStatus::WaitingForUnlock
                | TransferStatus::Encrypting
                | TransferStatus::Decrypting
        )
}

fn activity_reason(job: &TransferJob) -> Option<&'static str> {
    match job.error_category {
        Some(TransferErrorCategory::RateLimit) => {
            return Some(match job.error.as_deref() {
                Some("FLOOD_PREMIUM_WAIT") => "media_wait",
                Some("SLOWMODE_WAIT") => "slow_mode",
                _ => "telegram_wait",
            })
        }
        Some(TransferErrorCategory::Unlock) => return Some("credentials"),
        _ => {}
    }
    let error = job.error.as_deref()?;
    if error.starts_with("Weekly bandwidth limit") {
        Some("quota")
    } else if error.starts_with("Invalid bandwidth accounting")
        || error.starts_with("Unable to read bandwidth accounting")
        || error.starts_with("Bandwidth accounting")
        || error.starts_with("Bandwidth clock moved backward")
    {
        Some("accounting")
    } else if error.starts_with("[WRONG_KEY_OR_CORRUPT]")
        || error.starts_with("[WrongKeyOrCorrupt]")
    {
        Some("unverified")
    } else {
        None
    }
}

fn activity_projection(job: &TransferJob) -> TransferJob {
    let mut projected = job.clone();
    projected.reason = activity_reason(job);
    projected.publication_random_id = None;
    projected.publication_proof = None;
    projected.expected_identity = None;
    projected.scheduled_post = None;
    if protected_activity_metadata(job) {
        // The queue keeps its retry inputs privately. Activity receives no
        // protected names, source URLs, paths, sizes, or raw failure payloads.
        projected.filename.clear();
        projected.path = None;
        projected.url = None;
        projected.save_path = None;
        projected.sync_path = None;
        projected.temp_zip_path = None;
        projected.error = None;
        projected.total_bytes = 0;
        projected.transferred_bytes = 0;
        projected.speed_bytes_per_sec = 0;
    }
    projected
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyTransfer {
    id: String,
    filename: String,
    direction: TransferDirection,
    kind: TransferKind,
    status: TransferStatus,
    created_at: i64,
    total_bytes: u64,
    can_adopt: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferActivitySnapshot {
    owner_id: String,
    total_jobs: usize,
    jobs: Vec<TransferJob>,
    legacy: Vec<LegacyTransfer>,
}

fn adopt_legacy(job: &TransferJob, owner: &str) -> Result<TransferJob, String> {
    if job.owner_id.is_some() {
        return Err("Only unassigned transfers can be reviewed".into());
    }
    if job.direction == TransferDirection::Download && job.status != TransferStatus::Completed {
        return Err(
            "Requeue unfinished legacy downloads from the current account's file list".into(),
        );
    }
    let mut adopted = job.clone();
    adopted.owner_id = Some(owner.into());
    if !adopted.status.is_terminal() || adopted.status != TransferStatus::Completed {
        adopted.status = TransferStatus::Paused;
    }
    adopted.error = None;
    adopted.error_category = None;
    adopted.retry_at = None;
    adopted.speed_bytes_per_sec = 0;
    adopted.revision = adopted.revision.saturating_add(1);
    adopted.updated_at = now_millis();
    Ok(adopted)
}

#[tauri::command]
pub async fn cmd_transfer_activity(
    owner_id: String,
    engine: State<'_, Arc<TransferEngine>>,
) -> Result<TransferActivitySnapshot, String> {
    let account = engine.account(Some(&owner_id))?;
    let records = engine.jobs.read().await;
    let mut view = activity_for_account(&account, &records)?;
    drop(records);
    let waits = engine
        .app
        .state::<TelegramState>()
        .visible_deadlines(&account)
        .await?;
    let now = now_millis();
    for job in &mut view.jobs {
        job.project_wait(&waits, now);
        if protected_activity_metadata(job) {
            job.error = None;
        }
    }
    account.validate()?;
    Ok(view)
}

pub(crate) fn activity_for_account(
    account: &AccountGuard,
    records: &HashMap<String, TransferJob>,
) -> Result<TransferActivitySnapshot, String> {
    let owner_id = account.owner.to_string();
    let mut jobs: Vec<_> = records
        .values()
        .filter(|job| job.owner_id.as_deref() == Some(&owner_id))
        .collect();
    jobs.sort_by_key(|job| std::cmp::Reverse((job.updated_at, job.queue_position)));
    let total_jobs = jobs.len();
    // Project and redact only the displayed entries, in the original stable order.
    let jobs = jobs
        .into_iter()
        .take(500)
        .map(activity_projection)
        .collect();
    let legacy = records
        .values()
        .filter(|job| job.owner_id.is_none())
        .map(|job| LegacyTransfer {
            id: job.id.clone(),
            filename: if protected_activity_metadata(job) {
                String::new()
            } else {
                job.filename.clone()
            },
            direction: job.direction,
            kind: job.kind,
            status: job.status,
            created_at: job.created_at,
            total_bytes: if protected_activity_metadata(job) {
                0
            } else {
                job.total_bytes
            },
            can_adopt: job.direction == TransferDirection::Upload
                || job.status == TransferStatus::Completed,
        })
        .collect();
    account.validate()?;
    Ok(TransferActivitySnapshot {
        owner_id,
        total_jobs,
        jobs,
        legacy,
    })
}

#[tauri::command]
pub async fn cmd_transfer_adopt_legacy(
    owner_id: String,
    ids: Vec<String>,
    confirmed_ownership: bool,
    engine: State<'_, Arc<TransferEngine>>,
) -> Result<(), String> {
    if !confirmed_ownership {
        return Err("Confirm that these transfers belong to the current account".into());
    }
    let _mutation = engine.mutation_lock.lock().await;
    let account = engine.account(Some(&owner_id))?;
    let mut jobs = engine.jobs.write().await;
    let updates = ids
        .iter()
        .map(|id| {
            jobs.get(id)
                .ok_or_else(|| "Legacy transfer was not found".into())
                .and_then(|job| adopt_legacy(job, &owner_id))
        })
        .collect::<Result<Vec<_>, String>>()?;
    account.validate()?;
    commit_jobs(&engine.store, &mut jobs, &updates).await?;
    for job in &updates {
        engine.emit_job(job);
    }
    engine.notify.notify_one();
    Ok(())
}

#[tauri::command]
pub async fn cmd_transfer_discard_legacy(
    owner_id: String,
    ids: Vec<String>,
    engine: State<'_, Arc<TransferEngine>>,
) -> Result<(), String> {
    let _mutation = engine.mutation_lock.lock().await;
    let account = engine.account(Some(&owner_id))?;
    let mut jobs = engine.jobs.write().await;
    if ids
        .iter()
        .any(|id| jobs.get(id).is_none_or(|job| job.owner_id.is_some()))
    {
        return Err("Only unassigned queue records can be discarded".into());
    }
    account.validate()?;
    engine.store.delete_many(&ids).await?;
    for id in ids {
        jobs.remove(&id);
        engine.prompt_tokens.lock().await.remove(&id);
    }
    engine.notify.notify_one();
    // Source files and download destinations are never deleted by record removal.
    Ok(())
}

#[tauri::command]
pub async fn cmd_transfer_enqueue_many(
    requests: Vec<TransferEnqueueRequest>,
    engine: State<'_, Arc<TransferEngine>>,
) -> Result<Vec<TransferJob>, String> {
    let mut jobs = engine.enqueue_many(requests).await?;
    for job in &mut jobs {
        engine.project_cached_wait(job);
    }
    Ok(jobs)
}

#[tauri::command]
pub async fn cmd_transfer_list(
    engine: State<'_, Arc<TransferEngine>>,
) -> Result<Vec<TransferJob>, String> {
    let mut jobs = engine.snapshot().await;
    if let Some(owner) = jobs.first().and_then(|job| job.owner_id.as_deref()) {
        let account = engine.account(Some(owner))?;
        let waits = engine
            .app
            .state::<TelegramState>()
            .visible_deadlines(&account)
            .await?;
        let now = now_millis();
        for job in &mut jobs {
            job.project_wait(&waits, now);
            job.reason = activity_reason(job);
        }
        account.validate()?;
    }
    Ok(jobs)
}

#[tauri::command]
pub async fn cmd_transfer_set_limits(
    max_uploads: usize,
    max_downloads: usize,
    strict_upload_order: Option<bool>,
    engine: State<'_, Arc<TransferEngine>>,
) -> Result<(), String> {
    // Acknowledging the new limits and claiming a batch are serialized.
    let _mutation = engine.mutation_lock.lock().await;
    engine
        .limits
        .write()
        .await
        .update(max_uploads, max_downloads, strict_upload_order);
    engine.notify.notify_one();
    Ok(())
}

macro_rules! item_action_command {
    ($name:ident, $action:expr) => {
        #[tauri::command]
        pub async fn $name(
            id: String,
            owner_id: Option<String>,
            engine: State<'_, Arc<TransferEngine>>,
        ) -> Result<TransferJob, String> {
            let mut job = engine.transition(&id, $action, owner_id.as_deref()).await?;
            engine.project_cached_wait(&mut job);
            Ok(job)
        }
    };
}

item_action_command!(cmd_transfer_pause, TransferAction::Pause);
item_action_command!(cmd_transfer_resume, TransferAction::Resume);
item_action_command!(cmd_transfer_cancel, TransferAction::Cancel);
item_action_command!(cmd_transfer_retry, TransferAction::Retry);

#[tauri::command]
pub async fn cmd_transfer_retry_failed_upload(
    id: String,
    owner_id: String,
    prompt_token: Option<crate::crypto::prompt::PromptToken>,
    engine: State<'_, Arc<TransferEngine>>,
) -> Result<RetryFailedUploadResult, String> {
    let mut result = engine
        .retry_failed_upload(&id, &owner_id, prompt_token.map(|token| token.0))
        .await?;
    engine.project_cached_wait(&mut result.job);
    Ok(result)
}

#[tauri::command]
pub async fn cmd_transfer_supply_prompt_token(
    id: String,
    prompt_token: crate::crypto::prompt::PromptToken,
    engine: State<'_, Arc<TransferEngine>>,
    owner_id: Option<String>,
) -> Result<(), String> {
    let _mutation = engine.mutation_lock.lock().await;
    let account = engine.account(owner_id.as_deref())?;
    let jobs = engine.jobs.read().await;
    if jobs
        .get(&id)
        .is_none_or(|job| job.owner_id.as_deref() != Some(account.owner.to_string().as_str()))
    {
        return Err("ACCOUNT_CHANGED: Transfer is not owned by this account".into());
    }
    account.validate()?;
    drop(jobs);
    engine.prompt_tokens.lock().await.insert(id, prompt_token.0);
    engine.notify.notify_one();
    Ok(())
}

#[tauri::command]
pub async fn cmd_transfer_pause_all(
    direction: TransferDirection,
    owner_id: Option<String>,
    engine: State<'_, Arc<TransferEngine>>,
) -> Result<Vec<TransferJob>, String> {
    engine
        .transition_all(direction, TransferAction::Pause, owner_id.as_deref())
        .await
}

#[tauri::command]
pub async fn cmd_transfer_resume_all(
    direction: TransferDirection,
    owner_id: Option<String>,
    engine: State<'_, Arc<TransferEngine>>,
) -> Result<Vec<TransferJob>, String> {
    let mut jobs = engine
        .transition_all(direction, TransferAction::Resume, owner_id.as_deref())
        .await?;
    for job in &mut jobs {
        engine.project_cached_wait(job);
    }
    Ok(jobs)
}

#[tauri::command]
pub async fn cmd_transfer_cancel_all(
    direction: TransferDirection,
    owner_id: Option<String>,
    engine: State<'_, Arc<TransferEngine>>,
) -> Result<Vec<TransferJob>, String> {
    engine
        .transition_all(direction, TransferAction::Cancel, owner_id.as_deref())
        .await
}

#[tauri::command]
pub async fn cmd_transfer_clear_terminal(
    direction: TransferDirection,
    owner_id: String,
    include_failed_and_cancelled: bool,
    approved_records: Vec<(String, TransferStatus)>,
    engine: State<'_, Arc<TransferEngine>>,
) -> Result<Vec<String>, String> {
    engine
        .clear_terminal(
            direction,
            include_failed_and_cancelled,
            &owner_id,
            approved_records,
        )
        .await
}
