pub(crate) use crate::crypto::registry::transaction;
use crate::db_migrations;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Manager};

pub type DbConnection = Arc<Mutex<sqlite::Connection>>;

// Suspension invalidates operations already in flight. Also count swaps so
// work queued while suspended cannot straddle a switch or its rollback.
static SWAPS: AtomicU64 = AtomicU64::new(0);

fn epoch() -> (u64, u64) {
    (
        crate::workspace::database_epoch(),
        SWAPS.load(Ordering::Acquire),
    )
}

fn check_epoch(expected: (u64, u64)) -> Result<(), String> {
    if epoch() != expected {
        return Err("ACCOUNT_CHANGED: Database profile changed".into());
    }
    Ok(())
}

/// The candidate has already opened and migrated successfully. Keep the
/// original handle alive in the candidate for rollback without reopening it.
pub(crate) fn switch_database(
    current: &DbConnection,
    candidate: &DbConnection,
) -> Result<(), String> {
    if Arc::ptr_eq(current, candidate) {
        return Err("Cannot switch to the active database".into());
    }
    let mut live = current.lock().map_err(|_| "Database lock poisoned")?;
    let mut staged = candidate
        .lock()
        .map_err(|_| "Candidate database lock poisoned")?;
    std::mem::swap(&mut *live, &mut *staged);
    SWAPS.fetch_add(1, Ordering::Release);
    Ok(())
}

/// Run one complete SQLite operation on Tauri's blocking pool.
///
/// The connection mutex is acquired inside the blocking closure and can never
/// cross an async suspension point. Callers should keep an entire logical
/// operation or transaction in one closure rather than awaiting between SQL
/// statements.
pub async fn with_connection<T, F>(db: DbConnection, operation: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&sqlite::Connection) -> Result<T, String> + Send + 'static,
{
    let expected = epoch();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let connection = db
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        check_epoch(expected)?;
        operation(&connection)
    })
    .await
    .map_err(|error| format!("Database task failed: {error}"))?;
    check_epoch(expected)?;
    result
}

/// Maximum number of retry attempts for database initialization
const MAX_DB_INIT_RETRIES: u32 = 5;

fn retry_initialization_step<T, F>(step_name: &str, mut operation: F) -> Result<T, String>
where
    F: FnMut() -> Result<T, String>,
{
    let mut last_error = String::new();
    for attempt in 0..MAX_DB_INIT_RETRIES {
        match operation() {
            Ok(value) => return Ok(value),
            Err(error) => {
                last_error = error;
                if attempt < MAX_DB_INIT_RETRIES - 1 {
                    let wait_ms = 100 * 2u64.pow(attempt);
                    log::warn!(
                        "Failed to complete {} (attempt {}/{}): {}. Retrying in {}ms...",
                        step_name,
                        attempt + 1,
                        MAX_DB_INIT_RETRIES,
                        last_error,
                        wait_ms
                    );
                    std::thread::sleep(Duration::from_millis(wait_ms));
                }
            }
        }
    }
    Err(format!(
        "Failed to complete {step_name} after {MAX_DB_INIT_RETRIES} attempts: {last_error}"
    ))
}

fn recovery_note(backup_path: Option<&std::path::Path>) -> String {
    backup_path
        .and_then(|path| path.file_name())
        .and_then(|name| name.to_str())
        .map(|name| {
            format!(
                " A verified recovery backup was retained in the application data directory as '{name}'."
            )
        })
        .unwrap_or_default()
}

pub fn init_db(app: &AppHandle) -> Result<DbConnection, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    init_db_at(&crate::profiles::active_data_dir(&dir)?)
}

/// Initialize the same on-disk database for the desktop app and isolated native E2E driver.
pub(crate) fn init_db_at(dir: &std::path::Path) -> Result<DbConnection, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let db_path = dir.join("shares.db");

    // Retry opening the database with exponential backoff.
    // SQLite may report "database is locked" if another process or a stale
    // wal/shm journal hasn't been cleaned up yet (e.g., after a crash).
    let conn = {
        let mut last_err = String::new();
        let mut opened = None;
        for attempt in 0..MAX_DB_INIT_RETRIES {
            match sqlite::open(&db_path) {
                Ok(mut c) => {
                    c.set_busy_timeout(5000).map_err(|error| {
                        format!("Could not configure database busy timeout: {error}")
                    })?;
                    opened = Some(c);
                    break;
                }
                Err(e) => {
                    last_err = e.to_string();
                    if attempt < MAX_DB_INIT_RETRIES - 1 {
                        let wait_ms = 100 * 2u64.pow(attempt);
                        log::warn!(
                            "Failed to open SQLite database (attempt {}/{}): {}. Retrying in {}ms...",
                            attempt + 1, MAX_DB_INIT_RETRIES, last_err, wait_ms
                        );
                        std::thread::sleep(Duration::from_millis(wait_ms));
                    }
                }
            }
        }
        opened.ok_or_else(|| {
            format!(
                "Failed to open SQLite database after {} attempts: {}",
                MAX_DB_INIT_RETRIES, last_err
            )
        })?
    };

    let source_layout = retry_initialization_step("database preflight", || {
        db_migrations::inspect_schema(&conn)
    })?;
    log::info!(
        "Recognized SQLite database layout '{}' before initialization.",
        source_layout.label()
    );
    let recovery_backup = retry_initialization_step("database backup preparation", || {
        db_migrations::prepare_baseline_backup(&conn, &db_path, source_layout)
    })?;
    if let Some(backup_path) = recovery_backup.as_ref() {
        let backup_name = backup_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("pre-migration backup");
        log::info!("Verified SQLite recovery backup '{}'.", backup_name);
    }

    // Schema inspection and recovery backup precede any journal-mode change.
    // WAL lets a read snapshot coexist with shared-link and inventory writes.
    retry_initialization_step("database WAL configuration", || {
        conn.execute("PRAGMA journal_mode=WAL")
            .map_err(|error| error.to_string())
    })?;

    // Per-connection setting. Never change a legacy database before schema
    // inspection and its verified backup. Existing violations can still be
    // repaired below, once both parent tables are known to exist.
    conn.execute("PRAGMA foreign_keys = ON")
        .map_err(|e| e.to_string())?;
    let enforced = {
        let mut query = conn
            .prepare("PRAGMA foreign_keys")
            .map_err(|e| e.to_string())?;
        query.next().map_err(|e| e.to_string())? == sqlite::State::Row
            && query.read::<i64, _>(0).map_err(|e| e.to_string())? == 1
    };
    if !enforced {
        return Err("Database foreign-key enforcement is unavailable".into());
    }

    // Run migration (also with retry for locked-database scenarios)
    {
        let mut last_err = String::new();
        for attempt in 0..MAX_DB_INIT_RETRIES {
            match conn.execute(
                "CREATE TABLE IF NOT EXISTS shared_links (
                    id TEXT PRIMARY KEY,
                    folder_id INTEGER,
                    message_id INTEGER NOT NULL,
                    file_name TEXT NOT NULL,
                    file_size INTEGER NOT NULL DEFAULT 0,
                    password_hash TEXT,
                    password_salt TEXT,
                    expires_at INTEGER,
                    revoked INTEGER NOT NULL DEFAULT 0,
                    created_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS groups (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL,
                    color_hex TEXT DEFAULT '#3B82F6',
                    display_order INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS folder_metadata (
                    channel_id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL,
                    username TEXT,
                    is_public INTEGER NOT NULL DEFAULT 0,
                    display_order INTEGER NOT NULL DEFAULT 0,
                    group_id INTEGER,
                    FOREIGN KEY(group_id) REFERENCES groups(id) ON DELETE SET NULL
                );
                CREATE TABLE IF NOT EXISTS file_activity (
                    folder_key TEXT NOT NULL,
                    folder_id INTEGER,
                    message_id INTEGER NOT NULL,
                    file_name TEXT NOT NULL,
                    file_size INTEGER NOT NULL DEFAULT 0,
                    mime_type TEXT,
                    file_ext TEXT,
                    created_at TEXT NOT NULL DEFAULT '',
                    encryption_state TEXT NOT NULL DEFAULT 'plain',
                    last_opened_at INTEGER NOT NULL DEFAULT 0,
                    open_count INTEGER NOT NULL DEFAULT 0,
                    is_favorite INTEGER NOT NULL DEFAULT 0,
                    is_pinned INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY(folder_key, message_id)
                );
                CREATE INDEX IF NOT EXISTS idx_file_activity_recent ON file_activity(last_opened_at DESC);
                CREATE INDEX IF NOT EXISTS idx_file_activity_favorite ON file_activity(is_favorite, last_opened_at DESC);
                CREATE INDEX IF NOT EXISTS idx_file_activity_pinned ON file_activity(is_pinned, last_opened_at DESC);"
            ) {
                Ok(_) => {
                    last_err.clear();
                    break;
                }
                Err(e) => {
                    last_err = e.to_string();
                    if attempt < MAX_DB_INIT_RETRIES - 1 {
                        let wait_ms = 100 * 2u64.pow(attempt);
                        log::warn!(
                            "Failed to run SQLite migration (attempt {}/{}): {}. Retrying in {}ms...",
                            attempt + 1, MAX_DB_INIT_RETRIES, last_err, wait_ms
                        );
                        std::thread::sleep(Duration::from_millis(wait_ms));
                    }
                }
            }
        }
        if !last_err.is_empty() {
            return Err(format!(
                "Failed to run SQLite migration after {} attempts: {}{}",
                MAX_DB_INIT_RETRIES,
                last_err,
                recovery_note(recovery_backup.as_deref())
            ));
        }
    }

    // Encryption tables migration. Run the complete migration in one explicit
    // transaction so a crash cannot leave a partially upgraded registry.
    {
        let mut last_err = String::new();
        for attempt in 0..MAX_DB_INIT_RETRIES {
            match run_encryption_migration(&conn) {
                Ok(_) => {
                    last_err.clear();
                    break;
                }
                Err(e) => {
                    last_err = e.to_string();
                    if attempt < MAX_DB_INIT_RETRIES - 1 {
                        let wait_ms = 100 * 2u64.pow(attempt);
                        log::warn!(
                            "Failed to run encryption migration (attempt {}/{}): {}. Retrying in {}ms...",
                            attempt + 1, MAX_DB_INIT_RETRIES, last_err, wait_ms
                        );
                        std::thread::sleep(Duration::from_millis(wait_ms));
                    }
                }
            }
        }
        if !last_err.is_empty() {
            return Err(format!(
                "Failed to run encryption migration after {} attempts: {}{}",
                MAX_DB_INIT_RETRIES,
                last_err,
                recovery_note(recovery_backup.as_deref())
            ));
        }
    }

    // Record an application-wide baseline only after the existing, additive
    // initialization paths have completed.
    {
        let mut last_err = String::new();
        for attempt in 0..MAX_DB_INIT_RETRIES {
            match db_migrations::install_baseline(&conn) {
                Ok(()) => {
                    last_err.clear();
                    break;
                }
                Err(error) => {
                    last_err = error;
                    if attempt < MAX_DB_INIT_RETRIES - 1 {
                        let wait_ms = 100 * 2u64.pow(attempt);
                        log::warn!(
                            "Failed to install database migration baseline (attempt {}/{}): {}. Retrying in {}ms...",
                            attempt + 1,
                            MAX_DB_INIT_RETRIES,
                            last_err,
                            wait_ms
                        );
                        std::thread::sleep(Duration::from_millis(wait_ms));
                    }
                }
            }
        }
        if !last_err.is_empty() {
            return Err(format!(
                "Failed to install database migration baseline after {} attempts: {}{}",
                MAX_DB_INIT_RETRIES,
                last_err,
                recovery_note(recovery_backup.as_deref())
            ));
        }
    }

    // Folder sync schema v2. The master feature flag is inserted as false so
    // a new or upgraded installation never starts syncing without consent.
    {
        let (migration_name, migration_checksum) = db_migrations::sync_migration_record();
        let sql = format!(
            "BEGIN IMMEDIATE TRANSACTION;
            CREATE TABLE IF NOT EXISTS sync_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sync_pairs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                local_path TEXT NOT NULL UNIQUE,
                channel_id INTEGER NOT NULL,
                folder_key TEXT NOT NULL,
                label TEXT,
                sync_direction TEXT NOT NULL DEFAULT 'bidirectional',
                is_active INTEGER NOT NULL DEFAULT 1,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sync_state (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                pair_id INTEGER NOT NULL,
                relative_path TEXT NOT NULL,
                local_hash TEXT,
                remote_hash TEXT,
                file_size INTEGER NOT NULL DEFAULT 0,
                local_mtime INTEGER,
                remote_date INTEGER,
                message_id INTEGER,
                sync_status TEXT NOT NULL DEFAULT 'synced',
                UNIQUE (pair_id, relative_path),
                FOREIGN KEY (pair_id) REFERENCES sync_pairs(id) ON DELETE CASCADE
            );
            CREATE TABLE IF NOT EXISTS sync_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                pair_id INTEGER,
                action TEXT NOT NULL,
                relative_path TEXT,
                detail TEXT,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_sync_state_pair ON sync_state(pair_id);
            CREATE INDEX IF NOT EXISTS idx_sync_log_created ON sync_log(created_at DESC);
            INSERT OR IGNORE INTO sync_settings (key, value) VALUES
                ('sync_enabled', 'false'),
                ('sync_debounce_ms', '3000'),
                ('sync_encryption', 'inherit');
            INSERT OR IGNORE INTO app_schema_migrations
                (version, name, checksum, applied_at, app_version)
                VALUES (2, '{}', '{}', {}, '{}');
            COMMIT;",
            migration_name.replace('\'', "''"),
            migration_checksum,
            crate::app_time::unix_seconds(),
            env!("CARGO_PKG_VERSION").replace('\'', "''"),
        );
        retry_initialization_step("folder sync migration", || {
            conn.execute(&sql).map_err(|error| error.to_string())
        })?;
    }

    // Local-first Telegram file metadata inventory schema v3. Remote Telegram
    // messages remain authoritative; this index only makes warm folder opens
    // immediate while a request-correlated reconciliation runs in background.
    {
        let (migration_name, migration_checksum) = db_migrations::file_inventory_migration_record();
        let sql = format!(
            "BEGIN IMMEDIATE TRANSACTION;
            CREATE TABLE IF NOT EXISTS file_inventory (
                folder_key TEXT NOT NULL,
                folder_id INTEGER,
                message_id INTEGER NOT NULL,
                file_name TEXT NOT NULL,
                file_size INTEGER NOT NULL DEFAULT 0,
                mime_type TEXT,
                file_ext TEXT,
                created_at TEXT NOT NULL DEFAULT '',
                icon_type TEXT NOT NULL DEFAULT 'file',
                encryption_state TEXT NOT NULL DEFAULT 'plain',
                last_seen_scan TEXT NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (folder_key, message_id)
            );
            CREATE INDEX IF NOT EXISTS idx_file_inventory_folder
                ON file_inventory(folder_key, message_id DESC);
            CREATE TABLE IF NOT EXISTS file_inventory_state (
                folder_key TEXT PRIMARY KEY,
                completed_at INTEGER NOT NULL,
                file_count INTEGER NOT NULL DEFAULT 0
            );
            INSERT OR IGNORE INTO app_schema_migrations
                (version, name, checksum, applied_at, app_version)
                VALUES (3, '{}', '{}', {}, '{}');
            COMMIT;",
            migration_name.replace('\'', "''"),
            migration_checksum,
            crate::app_time::unix_seconds(),
            env!("CARGO_PKG_VERSION").replace('\'', "''"),
        );
        retry_initialization_step("file inventory migration", || {
            conn.execute(&sql).map_err(|error| error.to_string())
        })?;
    }

    retry_initialization_step("share ownership migration", || {
        db_migrations::install_share_ownership(&conn)
    })?;

    // Before FK enforcement an older writer could leave baselines with no
    // mapping, or a folder assigned to a deleted group. The repair is
    // idempotent. Preserve every mapped baseline and every folder.
    retry_initialization_step("foreign-key repair", || {
        transaction(&conn, || {
            conn.execute(
                "DELETE FROM sync_state WHERE pair_id NOT IN (SELECT id FROM sync_pairs);
             UPDATE folder_metadata SET group_id=NULL
             WHERE group_id IS NOT NULL AND group_id NOT IN (SELECT id FROM groups);",
            )
            .map_err(|e| e.to_string())
        })
    })?;

    log::info!("SQLite database initialized successfully using sqlite crate.");
    Ok(Arc::new(Mutex::new(conn)))
}

fn encryption_column_exists(conn: &sqlite::Connection, column_name: &str) -> Result<bool, String> {
    let mut statement = conn
        .prepare("SELECT COUNT(*) FROM pragma_table_info('encrypted_files') WHERE name = ?")
        .map_err(|error| error.to_string())?;
    statement
        .bind((1, column_name))
        .map_err(|error| error.to_string())?;
    if let sqlite::State::Row = statement.next().map_err(|error| error.to_string())? {
        return statement
            .read::<i64, _>(0)
            .map(|count| count > 0)
            .map_err(|error| error.to_string());
    }
    Ok(false)
}

fn run_encryption_migration(conn: &sqlite::Connection) -> Result<(), String> {
    conn.execute("BEGIN IMMEDIATE TRANSACTION")
        .map_err(|error| error.to_string())?;
    let result = (|| {
        conn.execute(
            "CREATE TABLE IF NOT EXISTS encrypted_files (
                folder_key TEXT NOT NULL,
                message_id INTEGER NOT NULL,
                file_uuid BLOB NOT NULL,
                envelope_version INTEGER NOT NULL,
                cipher_suite INTEGER NOT NULL,
                ciphertext_size INTEGER NOT NULL,
                plaintext_size INTEGER,
                remote_name TEXT NOT NULL,
                key_profile_id TEXT,
                protection_mode TEXT NOT NULL DEFAULT 'vault',
                metadata_protected INTEGER NOT NULL DEFAULT 0,
                header_blob BLOB,
                header_sha256 BLOB,
                record_state TEXT NOT NULL DEFAULT 'active',
                reconciliation_state TEXT NOT NULL DEFAULT 'ok',
                created_at INTEGER NOT NULL,
                last_verified_at INTEGER,
                PRIMARY KEY(folder_key, message_id)
            );
            CREATE TABLE IF NOT EXISTS encryption_profiles (
                id TEXT PRIMARY KEY,
                label TEXT NOT NULL,
                kind TEXT NOT NULL,
                vault_locator TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                is_deleted INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS schema_version (
                version INTEGER PRIMARY KEY,
                applied_at INTEGER NOT NULL
            );",
        )
        .map_err(|error| error.to_string())?;

        let additions = [
            ("plaintext_size", "INTEGER"),
            ("protection_mode", "TEXT NOT NULL DEFAULT 'vault'"),
            ("metadata_protected", "INTEGER NOT NULL DEFAULT 0"),
            ("reconciliation_state", "TEXT NOT NULL DEFAULT 'ok'"),
        ];
        for (name, declaration) in additions {
            if !encryption_column_exists(conn, name)? {
                conn.execute(format!(
                    "ALTER TABLE encrypted_files ADD COLUMN {name} {declaration}"
                ))
                .map_err(|error| error.to_string())?;
            }
        }
        conn.execute(format!(
            "INSERT OR IGNORE INTO schema_version (version, applied_at) VALUES (3, {})",
            crate::app_time::unix_seconds()
        ))
        .map_err(|error| error.to_string())?;
        Ok(())
    })();

    match result {
        Ok(()) => conn.execute("COMMIT").map_err(|error| error.to_string()),
        Err(error) => {
            let _ = conn.execute("ROLLBACK");
            Err(error)
        }
    }
}
