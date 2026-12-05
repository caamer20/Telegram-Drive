//! Update only the initiating account's cache after a verified remote mutation.
//! Unowned legacy encryption/inventory rows are never reassigned or erased.
use super::{
    store::{file_key, Store},
    AccountGuard,
};

pub enum Change {
    Rename {
        folder: Option<i64>,
        message: i32,
        name: String,
    },
    Delete {
        folder: Option<i64>,
        message: i32,
    },
    Move {
        source: Option<i64>,
        message: i32,
        target: Option<i64>,
        new_message: i32,
    },
}

fn apply_current(account: &AccountGuard, changes: Vec<Change>) -> Result<(), String> {
    account.validate()?;
    let store = Store::open(&account.root, account.owner)?;
    store.transaction(|| {
        for change in changes {
            account.validate()?;
            match change {
                Change::Rename {
                    folder,
                    message,
                    name,
                } => {
                    let key = file_key(folder, i64::from(message));
                    if name == "TDENC1" || super::envelope_cache::suspected_envelope(&name, &name) {
                        store.remove_content_hash(&key)?;
                    }
                    if let Some(mut file) = store.file(&key)? {
                        file.file.name = name;
                        store.remember_local_file(&file.file)?;
                    }
                }
                Change::Delete { folder, message } => {
                    let key = file_key(folder, i64::from(message));
                    store.execute(
                        "DELETE FROM workspace_files WHERE key=?",
                        &[key.clone().into()],
                    )?;
                    store.remove_record("envelope-v1", &key)?;
                    store.remove_content_hash(&key)?;
                }
                Change::Move {
                    source,
                    message,
                    target,
                    new_message,
                } => {
                    let old_key = file_key(source, i64::from(message));
                    let new_key = file_key(target, i64::from(new_message));
                    if let Some(mut file) = store.file(&old_key)? {
                        file.file.folder_id = target;
                        file.file.id = i64::from(new_message);
                        store.remember_local_file(&file.file)?;
                        for table in ["workspace_tags", "workspace_membership"] {
                            store.execute(
                                &format!("UPDATE OR IGNORE {table} SET file=? WHERE file=?"),
                                &[new_key.clone().into(), old_key.clone().into()],
                            )?;
                        }
                        for kind in ["favorite", "pin", "activity"] {
                            if let Some(value) =
                                store.record::<serde_json::Value>(kind, &old_key)?
                            {
                                store.put_record(kind, &new_key, &value)?;
                            }
                        }
                    }
                    // An upload can have a receipt before it has an inventory row.
                    if let Some(record) = store.content_hash(&old_key)? {
                        store.put_content_hash(
                            &new_key,
                            &record.sha256,
                            record.size,
                            record.document_id,
                        )?;
                    } else {
                        store.remove_content_hash(&new_key)?;
                    }
                    store.remove_content_hash(&old_key)?;
                    store.execute("DELETE FROM workspace_files WHERE key=?", &[old_key.into()])?;
                    store.remove_record("envelope-v1", &file_key(source, i64::from(message)))?;
                }
            }
        }
        account.validate()
    })
}

/// Switching owners discards catalog and inventory generations and notifies
/// WebDAV observers without treating a profile change as a remote mutation.
#[cfg(desktop)]
pub(crate) fn invalidate_owner(owner: i64) {
    crate::api_catalog::invalidate(owner);
}

/// Directory discovery has a separate inventory scope from Saved Messages.
pub(crate) fn folders_changed(account: &AccountGuard) -> Result<(), String> {
    crate::file_inventory::changed(account, Some(i64::MIN), &[])
}

/// Apply the complete verified mutation to the initiating account. Group
/// affected IDs so even a large bulk move emits only one update per folder.
pub async fn record_and_invalidate(
    account: &AccountGuard,
    changes: Vec<Change>,
) -> Result<(), String> {
    let account = account.clone();
    tokio::task::spawn_blocking(move || {
        let mut folders = std::collections::BTreeMap::<_, Vec<i32>>::new();
        for change in &changes {
            match change {
                Change::Rename {
                    folder, message, ..
                }
                | Change::Delete { folder, message } => {
                    folders.entry(*folder).or_default().push(*message);
                }
                Change::Move {
                    source,
                    message,
                    target,
                    ..
                } => {
                    folders.entry(*source).or_default().push(*message);
                    folders.entry(*target).or_default();
                }
            }
        }
        crate::file_inventory::commit_remote_changes(&account, folders, || {
            apply_current(&account, changes)
        })
    })
    .await
    .map_err(|error| error.to_string())?
}
