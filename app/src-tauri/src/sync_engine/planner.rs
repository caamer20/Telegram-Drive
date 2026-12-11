use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeEntry {
    pub relative_path: String,
    /// Set if multiple raw entries normalize to this same key. None
    /// of their contents or message IDs may be selected for a transfer.
    #[serde(skip)]
    pub(super) ambiguous: bool,
    pub hash: String,
    pub file_size: u64,
    pub modified_at: Option<i64>,
    pub message_id: Option<i32>,
    #[serde(skip)]
    pub(crate) publication_identity: Option<String>,
}

pub type FileTree = BTreeMap<String, TreeEntry>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncedEntry {
    pub relative_path: String,
    pub local_hash: Option<String>,
    pub remote_hash: Option<String>,
    pub file_size: u64,
    pub local_mtime: Option<i64>,
    pub remote_date: Option<i64>,
    pub message_id: Option<i32>,
    pub sync_status: String,
}

pub type SyncedTree = BTreeMap<String, SyncedEntry>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum SyncOperation {
    Upload {
        relative_path: String,
        local: TreeEntry,
    },
    Download {
        relative_path: String,
        remote: TreeEntry,
        keep_both: bool,
        expected_local_hash: Option<String>,
    },
    DeleteLocal {
        relative_path: String,
        expected_local_hash: String,
    },
    DeleteRemote {
        relative_path: String,
        message_id: i32,
        expected_remote_hash: String,
    },
    Conflict {
        relative_path: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<&'static str>,
    },
    Skip {
        relative_path: String,
    },
}

impl SyncOperation {
    pub fn path(&self) -> &str {
        match self {
            Self::Upload { relative_path, .. }
            | Self::Download { relative_path, .. }
            | Self::DeleteLocal { relative_path, .. }
            | Self::DeleteRemote { relative_path, .. }
            | Self::Conflict { relative_path, .. }
            | Self::Skip { relative_path } => relative_path,
        }
    }

    pub fn is_collision(&self) -> bool {
        matches!(
            self,
            Self::Conflict {
                reason: Some(COLLISION),
                ..
            }
        )
    }

    pub fn is_delete(&self) -> bool {
        matches!(self, Self::DeleteLocal { .. } | Self::DeleteRemote { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncError {
    MassDeletionProtection { deletes: usize, synced_files: usize },
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MassDeletionProtection { deletes, synced_files } => write!(
                formatter,
                "mass deletion protection stopped {deletes} deletes across {synced_files} synced files"
            ),
        }
    }
}

pub(super) const COLLISION: &str = "case_collision";

/// Index components, including their use as a file or directory. A
/// collision in a directory must block *every* descendant, even if the
/// leaf names have nothing in common. Compare normalized names across
/// devices but also detect distinct native spellings on the same side.
pub(super) fn collision_paths(local: &FileTree, remote: &FileTree) -> BTreeSet<String> {
    struct Node<'a> {
        parent: usize,
        name: &'a str,
        native: [Option<&'a str>; 2],
        leaf: bool,
        blocked: bool,
    }
    let mut names = HashMap::new();
    let mut nodes = vec![Node {
        parent: 0,
        name: "",
        native: [None; 2],
        leaf: false,
        blocked: false,
    }];
    let mut files = Vec::new();
    for (side, tree) in [local, remote].into_iter().enumerate() {
        for (key, entry) in tree {
            let mut parent = 0;
            let mut components = key.split('/').peekable();
            let mut native = entry.relative_path.split(['/', '\\']);
            while let Some(name) = components.next() {
                let raw = native.next().unwrap_or(name);
                let leaf = components.peek().is_none();
                let index = *names
                    .entry((parent, name.to_lowercase()))
                    .or_insert_with(|| {
                        nodes.push(Node {
                            parent,
                            name,
                            native: [None; 2],
                            leaf,
                            blocked: false,
                        });
                        nodes.len() - 1
                    });
                let node = &mut nodes[index];
                node.blocked |= node.leaf != leaf
                    || node.name != name
                    || node.native[side].is_some_and(|previous| previous != raw);
                node.native[side] = Some(raw);
                parent = index;
            }
            nodes[parent].blocked |= entry.ambiguous;
            files.push((key, parent));
        }
    }
    // Parents precede their children. Propagate once, in linear space,
    // without constructing every possible prefix of an untrusted caption.
    for index in 1..nodes.len() {
        if nodes[nodes[index].parent].blocked {
            nodes[index].blocked = true;
        }
    }
    files
        .into_iter()
        .filter(|(_, id)| nodes[*id].blocked)
        .map(|(key, _)| key.clone())
        .collect()
}

/// Baseline files that exist on both sides of a mapping that has never
/// recorded them, when they share a path and a byte size. Local and Telegram
/// trees use different fingerprints, so without this an already-populated
/// folder reports every shared file as a conflict. Returns the adopted paths so
/// the caller can persist them; files that differ in size stay conflicts.
pub fn adopt_matching_files(
    local: &FileTree,
    remote: &FileTree,
    synced: &mut SyncedTree,
    collisions: &BTreeSet<String>,
) -> Vec<String> {
    let mut adopted = Vec::new();
    for (relative_path, local_entry) in local {
        let Some(remote_entry) = remote.get(relative_path) else {
            continue;
        };
        // A file with recorded history is never re-baselined, except the
        // conflict this same pair of copies produced before adoption was
        // turned on.
        let adoptable = synced.get(relative_path).is_none_or(|previous| {
            previous.sync_status == "conflict"
                && previous.local_hash.as_deref() == Some(local_entry.hash.as_str())
                && previous.remote_hash.as_deref() == Some(remote_entry.hash.as_str())
        });
        if !adoptable || collisions.contains(relative_path) {
            continue;
        }
        if local_entry.file_size != remote_entry.file_size {
            continue;
        }
        synced.insert(
            relative_path.clone(),
            SyncedEntry {
                relative_path: relative_path.clone(),
                local_hash: Some(local_entry.hash.clone()),
                remote_hash: Some(remote_entry.hash.clone()),
                file_size: local_entry.file_size,
                local_mtime: local_entry.modified_at,
                remote_date: remote_entry.modified_at,
                message_id: remote_entry.message_id,
                sync_status: "synced".to_string(),
            },
        );
        adopted.push(relative_path.clone());
    }
    adopted
}

/// An upload is journaled as `syncing` with its Telegram message id before the
/// uploaded message's fingerprint is known. Resume only with the document
/// identity captured from the original publication response. Legacy receipts
/// and replaced messages require explicit conflict recovery.
pub fn resume_interrupted_uploads(
    local: &FileTree,
    remote: &FileTree,
    synced: &mut SyncedTree,
    collisions: &BTreeSet<String>,
) -> Vec<String> {
    let mut resumed = Vec::new();
    for (relative_path, previous) in synced.iter_mut() {
        if previous.sync_status != "syncing"
            || previous.message_id.is_none()
            || collisions.contains(relative_path)
        {
            continue;
        }
        let (Some(local_entry), Some(remote_entry)) =
            (local.get(relative_path), remote.get(relative_path))
        else {
            previous.sync_status = "conflict".into();
            continue;
        };
        if previous
            .remote_hash
            .as_deref()
            .filter(|hash| hash.starts_with("receipt:"))
            .is_none()
            || previous.remote_hash != remote_entry.publication_identity
            || remote_entry.message_id != previous.message_id
            || previous.local_hash.as_deref() != Some(local_entry.hash.as_str())
        {
            previous.sync_status = "conflict".into();
            continue;
        }
        previous.remote_hash = Some(remote_entry.hash.clone());
        previous.remote_date = remote_entry.modified_at;
        previous.sync_status = "synced".to_string();
        resumed.push(relative_path.clone());
    }
    resumed
}

pub fn plan(
    local: &FileTree,
    remote: &FileTree,
    synced: &SyncedTree,
) -> Result<Vec<SyncOperation>, SyncError> {
    let operations = plan_unchecked(local, remote, synced, &collision_paths(local, remote));
    enforce_mass_deletion(operations, synced)
}

pub fn plan_for_direction(
    local: &FileTree,
    remote: &FileTree,
    synced: &SyncedTree,
    direction: &str,
) -> Result<Vec<SyncOperation>, SyncError> {
    plan_for_policy(
        local,
        remote,
        synced,
        direction,
        true,
        &collision_paths(local, remote),
    )
}

pub fn plan_for_policy(
    local: &FileTree,
    remote: &FileTree,
    synced: &SyncedTree,
    direction: &str,
    propagate_deletions: bool,
    collisions: &BTreeSet<String>,
) -> Result<Vec<SyncOperation>, SyncError> {
    enforce_mass_deletion(
        operations_for_policy(
            local,
            remote,
            synced,
            direction,
            propagate_deletions,
            collisions,
        ),
        synced,
    )
}

/// The preview retains every proposed operation even when the deletion guard
/// would prevent execution. No mutation is performed by planning.
pub fn operations_for_policy(
    local: &FileTree,
    remote: &FileTree,
    synced: &SyncedTree,
    direction: &str,
    propagate_deletions: bool,
    collisions: &BTreeSet<String>,
) -> Vec<SyncOperation> {
    plan_unchecked(local, remote, synced, collisions)
        .into_iter()
        .map(|operation| {
            // A user-selected conflict resolution is a single explicit action,
            // even when it goes against the automatic direction of the pair.
            if synced.get(operation.path()).is_some_and(|previous| {
                matches!(
                    previous.sync_status.as_str(),
                    "keep_local" | "keep_remote" | "keep_both"
                )
            }) {
                return operation;
            }
            match (direction, operation) {
                // If the remote copy was deleted in upload-only mode, restore it
                // from local instead of deleting the source that owns this pair.
                ("upload_only", SyncOperation::DeleteLocal { relative_path, .. }) => {
                    match local.get(&relative_path) {
                        Some(local) => SyncOperation::Upload {
                            relative_path,
                            local: local.clone(),
                        },
                        None => SyncOperation::Skip { relative_path },
                    }
                }
                ("upload_only", SyncOperation::Download { relative_path, .. }) => {
                    SyncOperation::Skip { relative_path }
                }
                (
                    "upload_only",
                    SyncOperation::Conflict {
                        relative_path,
                        reason: None,
                    },
                ) if local.contains_key(&relative_path) && !remote.contains_key(&relative_path) => {
                    SyncOperation::Upload {
                        local: local[&relative_path].clone(),
                        relative_path,
                    }
                }
                // The mirror image applies in download-only mode: a local deletion
                // restores from Telegram rather than deleting Telegram's source.
                ("download_only", SyncOperation::DeleteRemote { relative_path, .. }) => {
                    match remote.get(&relative_path) {
                        Some(remote) => SyncOperation::Download {
                            relative_path,
                            remote: remote.clone(),
                            keep_both: false,
                            expected_local_hash: None,
                        },
                        None => SyncOperation::Skip { relative_path },
                    }
                }
                ("download_only", SyncOperation::Upload { relative_path, .. }) => {
                    SyncOperation::Skip { relative_path }
                }
                (
                    "download_only",
                    SyncOperation::Conflict {
                        relative_path,
                        reason: None,
                    },
                ) if remote.contains_key(&relative_path) && !local.contains_key(&relative_path) => {
                    SyncOperation::Download {
                        remote: remote[&relative_path].clone(),
                        relative_path,
                        keep_both: false,
                        expected_local_hash: None,
                    }
                }
                (_, operation) => operation,
            }
        })
        .map(|operation| {
            if !propagate_deletions && operation.is_delete() {
                SyncOperation::Skip {
                    relative_path: operation.path().to_string(),
                }
            } else {
                operation
            }
        })
        .collect()
}

fn plan_unchecked(
    local: &FileTree,
    remote: &FileTree,
    synced: &SyncedTree,
    collisions: &BTreeSet<String>,
) -> Vec<SyncOperation> {
    let paths: BTreeSet<_> = local
        .keys()
        .chain(remote.keys())
        .chain(synced.keys())
        .cloned()
        .collect();
    let mut operations = Vec::new();

    for relative_path in paths {
        if collisions.contains(&relative_path) {
            operations.push(SyncOperation::Conflict {
                relative_path,
                reason: Some(COLLISION),
            });
            continue;
        }
        let local_entry = local.get(&relative_path);
        let remote_entry = remote.get(&relative_path);
        let synced_entry = synced.get(&relative_path);
        if let Some(previous) = synced_entry {
            let resolution = match previous.sync_status.as_str() {
                "keep_local" => Some(local_entry.map(|local| SyncOperation::Upload {
                    relative_path: relative_path.clone(),
                    local: local.clone(),
                })),
                "keep_remote" => Some(remote_entry.map(|remote| SyncOperation::Download {
                    relative_path: relative_path.clone(),
                    remote: remote.clone(),
                    keep_both: false,
                    expected_local_hash: local_entry.map(|local| local.hash.clone()),
                })),
                "keep_both" => Some(match (local_entry, remote_entry) {
                    (_, Some(remote)) => Some(SyncOperation::Download {
                        relative_path: relative_path.clone(),
                        remote: remote.clone(),
                        keep_both: local_entry.is_some(),
                        expected_local_hash: None,
                    }),
                    (Some(local), None) => Some(SyncOperation::Upload {
                        relative_path: relative_path.clone(),
                        local: local.clone(),
                    }),
                    (None, None) => None,
                }),
                _ => None,
            };
            if let Some(resolution) = resolution {
                if local_entry.is_some() || remote_entry.is_some() {
                    operations.push(resolution.unwrap_or_else(|| SyncOperation::Conflict {
                        reason: None,
                        relative_path: relative_path.clone(),
                    }));
                }
                continue;
            }
        }
        if synced_entry.is_some_and(|previous| previous.sync_status == "conflict")
            && (local_entry.is_some() || remote_entry.is_some())
        {
            operations.push(SyncOperation::Conflict {
                relative_path,
                reason: None,
            });
            continue;
        }
        let operation = match (local_entry, remote_entry, synced_entry) {
            (Some(local), None, None) => SyncOperation::Upload {
                relative_path: relative_path.clone(),
                local: local.clone(),
            },
            (None, Some(remote), None) => SyncOperation::Download {
                relative_path: relative_path.clone(),
                remote: remote.clone(),
                keep_both: false,
                expected_local_hash: None,
            },
            (Some(local), Some(remote), None) if local.hash == remote.hash => SyncOperation::Skip {
                relative_path: relative_path.clone(),
            },
            (Some(_), Some(_), None) => SyncOperation::Conflict {
                reason: None,
                relative_path: relative_path.clone(),
            },
            (Some(local), None, Some(previous)) if previous.remote_hash.is_none() => {
                if previous.sync_status == "skipped"
                    && previous.local_hash.as_deref() == Some(local.hash.as_str())
                {
                    SyncOperation::Skip {
                        relative_path: relative_path.clone(),
                    }
                } else {
                    SyncOperation::Upload {
                        relative_path: relative_path.clone(),
                        local: local.clone(),
                    }
                }
            }
            (Some(local), None, Some(previous))
                if previous.local_hash.as_deref() != Some(local.hash.as_str()) =>
            {
                SyncOperation::Conflict {
                    reason: None,
                    relative_path: relative_path.clone(),
                }
            }
            (Some(local), None, Some(_)) => SyncOperation::DeleteLocal {
                relative_path: relative_path.clone(),
                expected_local_hash: local.hash.clone(),
            },
            (None, Some(remote), Some(previous)) if previous.local_hash.is_none() => {
                SyncOperation::Download {
                    relative_path: relative_path.clone(),
                    remote: remote.clone(),
                    keep_both: false,
                    expected_local_hash: None,
                }
            }
            (None, Some(remote), Some(previous))
                if previous.remote_hash.as_deref() != Some(remote.hash.as_str()) =>
            {
                SyncOperation::Conflict {
                    reason: None,
                    relative_path: relative_path.clone(),
                }
            }
            (None, Some(remote), Some(_)) => remote.message_id.map_or_else(
                || SyncOperation::Conflict {
                    reason: None,
                    relative_path: relative_path.clone(),
                },
                |message_id| SyncOperation::DeleteRemote {
                    relative_path: relative_path.clone(),
                    message_id,
                    expected_remote_hash: remote.hash.clone(),
                },
            ),
            (Some(local), Some(remote), Some(previous)) => {
                let local_changed = previous.local_hash.as_deref() != Some(local.hash.as_str());
                let remote_changed = previous.remote_hash.as_deref() != Some(remote.hash.as_str());
                match (local_changed, remote_changed) {
                    (false, false) => SyncOperation::Skip {
                        relative_path: relative_path.clone(),
                    },
                    (true, false) => SyncOperation::Upload {
                        relative_path: relative_path.clone(),
                        local: local.clone(),
                    },
                    (false, true) => SyncOperation::Download {
                        relative_path: relative_path.clone(),
                        remote: remote.clone(),
                        keep_both: false,
                        expected_local_hash: Some(local.hash.clone()),
                    },
                    (true, true) if local.hash == remote.hash => SyncOperation::Skip {
                        relative_path: relative_path.clone(),
                    },
                    (true, true) => SyncOperation::Conflict {
                        reason: None,
                        relative_path: relative_path.clone(),
                    },
                }
            }
            (None, None, Some(_)) => continue,
            (None, None, None) => continue,
        };
        operations.push(operation);
    }

    operations
}

const MIN_MASS_DELETION_COUNT: usize = 2;

pub fn enforce_mass_deletion(
    operations: Vec<SyncOperation>,
    synced: &SyncedTree,
) -> Result<Vec<SyncOperation>, SyncError> {
    let deletes = operations
        .iter()
        .filter(|operation| operation.is_delete())
        .count();
    if deletes >= MIN_MASS_DELETION_COUNT && deletes.saturating_mul(2) > synced.len() {
        return Err(SyncError::MassDeletionProtection {
            deletes,
            synced_files: synced.len(),
        });
    }
    Ok(operations)
}
