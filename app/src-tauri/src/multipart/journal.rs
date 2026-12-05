//! Additional records in the active profile's transfer database. Keyed by
//! Telegram account and typed peer ID; never borrow another queued job's claim.
use super::Scope;
use serde::{de::DeserializeOwned, Serialize};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS transfer_multipart_parts (
    owner INTEGER NOT NULL, peer INTEGER NOT NULL, id TEXT NOT NULL,
    value TEXT NOT NULL, PRIMARY KEY(owner,id,peer)
);";

fn db_error(e: sqlite::Error) -> String {
    format!("Multipart transfer journal: {e}")
}

/// Create privately before SQLite opens any WAL. An existing queue is
/// tightened in place only for a singly linked regular file in the same profile.
pub(crate) fn open(path: &std::path::Path) -> Result<sqlite::Connection, String> {
    if path.file_name().is_none_or(|name| name != "transfers.db") {
        return Err("Unexpected transfer database path".into());
    }
    #[cfg(unix)]
    {
        use std::{
            fs::{self, OpenOptions},
            io::ErrorKind,
            os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        };
        let parent = fs::symlink_metadata(path.parent().ok_or("No transfer profile")?)
            .map_err(|e| e.to_string())?;
        if !parent.is_dir() {
            return Err("Invalid transfer profile".into());
        }
        if !path.try_exists().map_err(|e| e.to_string())? {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
            {
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if !metadata.is_file() || metadata.nlink() != 1 || metadata.uid() != parent.uid() {
            return Err("Unsafe transfer database path".into());
        }
        if metadata.mode() & 0o777 != 0o600 {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)
                .map_err(|e| e.to_string())?;
            let opened = file.metadata().map_err(|e| e.to_string())?;
            if opened.nlink() != 1
                || opened.dev() != metadata.dev()
                || opened.ino() != metadata.ino()
                || opened.uid() != parent.uid()
            {
                return Err("Transfer database changed while preparing permissions".into());
            }
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
    }
    let db = sqlite::open(path).map_err(db_error)?;
    db.execute("PRAGMA busy_timeout=5000; PRAGMA synchronous=FULL")
        .map_err(db_error)?;
    db.execute(SCHEMA).map_err(db_error)?;
    Ok(db)
}

async fn access<T: Send + 'static>(
    scope: &Scope<'_>,
    id: &str,
    action: impl FnOnce(&sqlite::Connection, i64, i64, &str) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let guard = scope.account.clone();
    let peer = scope.peer.id().bot_api_dialog_id();
    let id = id.to_owned();
    tokio::task::spawn_blocking(move || {
        guard.validate()?;
        let path = crate::profiles::transfers_db_path_for_owner(&guard.root, guard.owner)?;
        let db = open(&path)?;
        guard.validate()?;
        let result = action(&db, guard.owner, peer, &id)?;
        guard.validate()?;
        Ok(result)
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) async fn get<T: DeserializeOwned + Send + 'static>(
    scope: &Scope<'_>,
    id: &str,
) -> Result<Option<T>, String> {
    access(scope, id, |db, owner, peer, id| {
        let mut row = db
            .prepare("SELECT value FROM transfer_multipart_parts WHERE owner=? AND peer=? AND id=?")
            .map_err(db_error)?;
        row.bind((1, owner)).map_err(db_error)?;
        row.bind((2, peer)).map_err(db_error)?;
        row.bind((3, id)).map_err(db_error)?;
        if row.next().map_err(db_error)? == sqlite::State::Done {
            return Ok(None);
        }
        let value = row.read::<String, _>(0).map_err(db_error)?;
        serde_json::from_str(&value)
            .map(Some)
            .map_err(|_| "Unreadable multipart receipt; remote objects were retained".into())
    })
    .await
}
pub(crate) async fn put(scope: &Scope<'_>, id: &str, value: &impl Serialize) -> Result<(), String> {
    let value = serde_json::to_string(value).map_err(|e| e.to_string())?;
    access(scope,id,move|db,owner,peer,id|{
        let mut stmt=db.prepare("INSERT INTO transfer_multipart_parts(owner,peer,id,value) VALUES(?,?,?,?) ON CONFLICT(owner,id,peer) DO UPDATE SET value=excluded.value").map_err(db_error)?;
        stmt.bind((1,owner)).map_err(db_error)?;
        stmt.bind((2,peer)).map_err(db_error)?;
        stmt.bind((3,id)).map_err(db_error)?;
        stmt.bind((4,value.as_str())).map_err(db_error)?;
        stmt.next().map_err(db_error)?;
        if db.change_count()!=1 {return Err("Multipart receipt was not persisted".into());}
        Ok(())
    }).await
}

pub(crate) async fn remove(scope: &Scope<'_>, id: &str) -> Result<(), String> {
    access(scope, id, |db, owner, peer, id| {
        let mut stmt = db
            .prepare("DELETE FROM transfer_multipart_parts WHERE owner=? AND peer=? AND id=?")
            .map_err(db_error)?;
        stmt.bind((1, owner)).map_err(db_error)?;
        stmt.bind((2, peer)).map_err(db_error)?;
        stmt.bind((3, id)).map_err(db_error)?;
        stmt.next().map_err(db_error)?;
        Ok(())
    })
    .await
}

/// A resumed upload may have shrunk below the single-file threshold. Never
/// switch protocols with a pending manifest or already-published slices.
pub(super) async fn started(
    account: &crate::workspace::AccountGuard,
    id: String,
) -> Result<bool, String> {
    let guard = account.clone();
    tokio::task::spawn_blocking(move || {
        guard.validate()?;
        let path = crate::profiles::transfers_db_path_for_owner(&guard.root, guard.owner)?;
        if !path.try_exists().map_err(|e| e.to_string())? {
            return Ok(false);
        }
        let db = open(&path)?;
        let mut row = db
            .prepare("SELECT 1 FROM transfer_multipart_parts WHERE owner=? AND id=? LIMIT 1")
            .map_err(db_error)?;
        row.bind((1, guard.owner)).map_err(db_error)?;
        row.bind((2, id.as_str())).map_err(db_error)?;
        let exists = row.next().map_err(db_error)? == sqlite::State::Row;
        guard.validate()?;
        Ok(exists)
    })
    .await
    .map_err(|e| e.to_string())?
}
