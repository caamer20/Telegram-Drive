//! Collect the writes for a reconciliation phase before taking the shared
//! database mutex. Keep Telegram requests and file hashing outside it.
use super::{canonical_sync_key, settled_mtime, DbConnection, SyncedEntry, SyncedTree, TreeEntry};
use crate::db;

enum Update {
    Rename { old: String, new: String },
    Refresh(TreeEntry),
    Remove(String),
    Status(String, String),
    Put(SyncedEntry),
}

pub(super) struct StateBatch {
    pair: i64,
    updates: Vec<Update>,
}

impl StateBatch {
    pub fn new(pair: i64) -> Self {
        Self {
            pair,
            updates: Vec::new(),
        }
    }

    pub fn normalize_keys(&mut self, synced: &mut SyncedTree) {
        for (key, row) in synced.iter_mut() {
            if key != &row.relative_path {
                self.updates.push(Update::Rename {
                    old: std::mem::replace(&mut row.relative_path, key.clone()),
                    new: key.clone(),
                });
            }
        }
    }

    pub fn refresh(&mut self, entries: impl Iterator<Item = TreeEntry>) {
        self.updates.extend(entries.map(Update::Refresh));
    }

    pub fn remove(&mut self, path: &str) {
        self.updates.push(Update::Remove(path.to_owned()));
    }

    pub fn status(&mut self, path: &str, status: &str) {
        self.updates
            .push(Update::Status(path.to_owned(), status.to_owned()));
    }

    pub fn put(
        &mut self,
        path: &str,
        local: Option<&TreeEntry>,
        remote: Option<&TreeEntry>,
        status: &str,
    ) {
        self.updates.push(Update::Put(SyncedEntry {
            relative_path: canonical_sync_key(path),
            local_hash: local.map(|entry| entry.hash.clone()),
            remote_hash: remote.map(|entry| entry.hash.clone()),
            file_size: local.or(remote).map_or(0, |entry| entry.file_size),
            // A recent timestamp cannot distinguish same-second edits.
            local_mtime: settled_mtime(
                local.and_then(|e| e.modified_at),
                crate::app_time::unix_seconds(),
            ),
            remote_date: remote.and_then(|e| e.modified_at),
            message_id: remote.and_then(|e| e.message_id),
            sync_status: status.to_owned(),
        }));
    }

    pub fn receipt(
        &mut self,
        path: &str,
        local: &TreeEntry,
        id: i32,
        proof: Option<&crate::upload_publication::PublicationProof>,
    ) {
        let mut remote = local.clone();
        remote.message_id = Some(id);
        remote.hash = proof
            .filter(|proof| proof.message_id == id)
            .and_then(|proof| proof.identity())
            .unwrap_or_default();
        self.put(path, Some(local), Some(&remote), "syncing");
    }

    pub async fn commit(self, db: &DbConnection) -> Result<(), String> {
        if self.updates.is_empty() {
            return Ok(());
        }
        db::with_connection(db.clone(), move |connection| {
            db::transaction(connection, || {
                self.apply(connection).map_err(|error| error.to_string())
            })
        })
        .await
    }

    fn apply(self, c: &sqlite::Connection) -> sqlite::Result<()> {
        let mut rename = c.prepare(
            "UPDATE OR ABORT sync_state SET relative_path=? WHERE pair_id=? AND relative_path=?",
        )?;
        let mut refresh=c.prepare("UPDATE sync_state SET file_size=?,local_mtime=? WHERE pair_id=? AND relative_path=? AND local_hash=? AND sync_status='synced'")?;
        let mut remove = c.prepare("DELETE FROM sync_state WHERE pair_id=? AND relative_path=?")?;
        let mut status =
            c.prepare("UPDATE sync_state SET sync_status=? WHERE pair_id=? AND relative_path=?")?;
        let mut put=c.prepare(
            "INSERT INTO sync_state(pair_id,relative_path,local_hash,remote_hash,file_size,local_mtime,remote_date,message_id,sync_status)
             VALUES (?,?,?,?,?,?,?,?,?)
             ON CONFLICT(pair_id,relative_path) DO UPDATE SET
             local_hash=excluded.local_hash, remote_hash=excluded.remote_hash, file_size=excluded.file_size,
             local_mtime=excluded.local_mtime, remote_date=excluded.remote_date,
             message_id=excluded.message_id, sync_status=excluded.sync_status",
        )?;
        let pair = self.pair;
        for op in self.updates {
            match op {
                Update::Rename { old, new } => {
                    rename.reset()?;
                    rename.bind((1, new.as_str()))?;
                    rename.bind((2, pair))?;
                    rename.bind((3, old.as_str()))?;
                    rename.next()?;
                    if c.change_count() != 1 {
                        return Err(sqlite::Error {
                            code: None,
                            message: Some("Sync history changed during key normalization".into()),
                        });
                    }
                }
                Update::Refresh(entry) => {
                    refresh.reset()?;
                    refresh.bind((1, db_size(entry.file_size)?))?;
                    refresh.bind((2, entry.modified_at))?;
                    refresh.bind((3, pair))?;
                    refresh.bind((4, entry.relative_path.as_str()))?;
                    refresh.bind((5, entry.hash.as_str()))?;
                    refresh.next()?;
                }
                Update::Remove(path) => {
                    remove.reset()?;
                    remove.bind((1, pair))?;
                    remove.bind((2, path.as_str()))?;
                    remove.next()?;
                }
                Update::Status(path, value) => {
                    status.reset()?;
                    status.bind((1, value.as_str()))?;
                    status.bind((2, pair))?;
                    status.bind((3, path.as_str()))?;
                    status.next()?;
                }
                Update::Put(row) => {
                    put.reset()?;
                    put.bind((1, pair))?;
                    put.bind((2, row.relative_path.as_str()))?;
                    put.bind((3, row.local_hash.as_deref()))?;
                    put.bind((4, row.remote_hash.as_deref()))?;
                    put.bind((5, db_size(row.file_size)?))?;
                    put.bind((6, row.local_mtime))?;
                    put.bind((7, row.remote_date))?;
                    put.bind((8, row.message_id.map(i64::from)))?;
                    put.bind((9, row.sync_status.as_str()))?;
                    put.next()?;
                }
            }
        }
        Ok(())
    }
}
fn db_size(size: u64) -> sqlite::Result<i64> {
    i64::try_from(size).map_err(|_| sqlite::Error {
        code: None,
        message: Some("Sync file size exceeds the database limit".into()),
    })
}
