//! Conditional local undo retains edits made after an import.
use super::*;

const RETENTION_MILLIS: i64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Default)]
pub(super) struct StateBefore {
    records: BTreeMap<(String, String), serde_json::Value>,
    tags: BTreeSet<(String, String)>,
    memberships: BTreeSet<(String, String)>,
}
#[derive(Clone, Serialize, Deserialize)]
struct RecordChange {
    kind: String,
    id: String,
    before: Option<serde_json::Value>,
    after: Option<serde_json::Value>,
}
#[derive(Clone, Serialize, Deserialize)]
struct EdgeChange {
    table: String,
    file: String,
    value: String,
    before: bool,
    after: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UndoLog {
    graph_digest: String,
    expires_at: i64,
    records: Vec<RecordChange>,
    edges: Vec<EdgeChange>,
    completed: Option<UndoResult>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoPreview {
    pub revision: String,
    pub expires_at: i64,
    pub restorable: usize,
    pub conflicts: Vec<String>,
    pub completed: bool,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoResult {
    pub restored: usize,
    pub retained: usize,
    pub conflicts: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportHistory {
    pub digest: String,
    pub expires_at: i64,
    pub completed: bool,
}
fn revision(state: &StateBefore) -> Result<String> {
    let records: Vec<_> = state
        .records
        .iter()
        .map(|((kind, id), value)| (kind, id, value))
        .collect();
    hash(&(records, &state.tags, &state.memberships))
}
pub fn recent_imports(account: &AccountGuard) -> Result<Vec<ImportHistory>> {
    let store = Store::open(&account.root, account.owner)?;
    account.commit(|| {
        let mut query=store.db.prepare("SELECT value FROM workspace_records WHERE kind='organization_undo_status' AND json_extract(value,'$.completed')=0 AND json_extract(value,'$.expiresAt')>=? ORDER BY updated DESC,id LIMIT 10").map_err(|error| error.to_string())?;
        query.bind((1, crate::app_time::unix_millis())).map_err(|error| error.to_string())?;
        let mut history=Vec::new();
        while query.next().map_err(|error| error.to_string())? == State::Row {
            history.push(serde_json::from_str(&query.read::<String,_>(0).map_err(|error|error.to_string())?).map_err(|_|"ORGANIZATION_INVALID")?);
        }
        Ok(history)
    })
}

pub(super) fn capture(store: &Store) -> Result<StateBefore> {
    let mut state = StateBefore::default();
    let mut query = store.db.prepare("SELECT kind,id,value FROM workspace_records WHERE kind IN ('collection','search','favorite','pin','organization_conflict') ORDER BY kind,id").map_err(|e| e.to_string())?;
    while query.next().map_err(|e| e.to_string())? == State::Row {
        state.records.insert(
            (
                query.read(0).map_err(|e| e.to_string())?,
                query.read(1).map_err(|e| e.to_string())?,
            ),
            serde_json::from_str(&query.read::<String, _>(2).map_err(|e| e.to_string())?)
                .map_err(|_| "ORGANIZATION_INVALID")?,
        );
    }
    for (table, column, target) in [
        ("workspace_tags", "tag", &mut state.tags),
        ("workspace_membership", "collection", &mut state.memberships),
    ] {
        let mut query = store
            .db
            .prepare(format!("SELECT file,{column} FROM {table}"))
            .map_err(|e| e.to_string())?;
        while query.next().map_err(|e| e.to_string())? == State::Row {
            target.insert((
                query.read(0).map_err(|e| e.to_string())?,
                query.read(1).map_err(|e| e.to_string())?,
            ));
        }
    }
    Ok(state)
}

pub(super) fn record(
    store: &Store,
    digest: &str,
    graph_digest: &str,
    before: StateBefore,
) -> Result<()> {
    let after = capture(store)?;
    let records = before
        .records
        .keys()
        .chain(after.records.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|key| {
            let previous = before.records.get(key).cloned();
            let current = after.records.get(key).cloned();
            (previous != current).then(|| RecordChange {
                kind: key.0.clone(),
                id: key.1.clone(),
                before: previous,
                after: current,
            })
        })
        .collect();
    let mut edges = Vec::new();
    for (table, previous, current) in [
        ("workspace_tags", &before.tags, &after.tags),
        (
            "workspace_membership",
            &before.memberships,
            &after.memberships,
        ),
    ] {
        for key in previous.union(current) {
            let was = previous.contains(key);
            let now = current.contains(key);
            if was != now {
                edges.push(EdgeChange {
                    table: table.into(),
                    file: key.0.clone(),
                    value: key.1.clone(),
                    before: was,
                    after: now,
                });
            }
        }
    }
    let log = UndoLog {
        graph_digest: graph_digest.into(),
        expires_at: crate::app_time::unix_millis().saturating_add(RETENTION_MILLIS),
        records,
        edges,
        completed: None,
    };
    if serde_json::to_vec(&log)
        .map_err(|_| "ORGANIZATION_INVALID")?
        .len()
        > 2 * MAX_PLAINTEXT
    {
        return Err("ORGANIZATION_UNDO_SIZE_LIMIT".into());
    }
    store.put_record("organization_undo", digest, &log)?;
    store.put_record(
        "organization_undo_status",
        digest,
        &ImportHistory {
            digest: digest.into(),
            expires_at: log.expires_at,
            completed: false,
        },
    )?;
    let now = crate::app_time::unix_millis();
    store.execute("DELETE FROM workspace_records WHERE kind IN ('organization_undo','organization_undo_status') AND json_extract(value,'$.expiresAt')<?", &[now.into()])
}

fn load(store: &Store, digest: &str) -> Result<UndoLog> {
    let log = store
        .record::<UndoLog>("organization_undo", digest)?
        .ok_or("ORGANIZATION_UNDO_UNAVAILABLE")?;
    if log.completed.is_none() && crate::app_time::unix_millis() > log.expires_at {
        return Err("ORGANIZATION_UNDO_EXPIRED".into());
    }
    Ok(log)
}
fn current_record(store: &Store, change: &RecordChange) -> Result<Option<serde_json::Value>> {
    store.record(&change.kind, &change.id)
}
fn edge_present(state: &StateBefore, change: &EdgeChange) -> bool {
    let key = (change.file.clone(), change.value.clone());
    if change.table == "workspace_tags" {
        state.tags.contains(&key)
    } else {
        state.memberships.contains(&key)
    }
}
fn later_references(state: &StateBefore, log: &UndoLog, id: &str) -> bool {
    state.memberships.iter().any(|(file, collection)| {
        collection == id
            && !log.edges.iter().any(|edge| {
                edge.table == "workspace_membership"
                    && &edge.file == file
                    && edge.value == id
                    && !edge.before
                    && edge.after
            })
    }) || state.records.iter().any(|((kind, key), value)| {
        kind == "search"
            && value.get("collectionId").and_then(|v| v.as_str()) == Some(id)
            && !log.records.iter().any(|row| {
                row.kind == "search"
                    && &row.id == key
                    && row.after.as_ref() == Some(value)
                    && row
                        .before
                        .as_ref()
                        .and_then(|v| v.get("collectionId"))
                        .and_then(|v| v.as_str())
                        != Some(id)
            })
    })
}
fn preview_at(store: &Store, log: &UndoLog, generation: u64) -> Result<UndoPreview> {
    if log.completed.is_some() {
        return Ok(UndoPreview {
            revision: String::new(),
            expires_at: log.expires_at,
            restorable: 0,
            conflicts: Vec::new(),
            completed: true,
        });
    }
    let state = capture(store)?;
    let mut conflicts = Vec::new();
    let mut restorable = 0;
    for row in &log.records {
        let has_later_edges = row.kind == "collection"
            && row.before.is_none()
            && later_references(&state, log, &row.id);
        if current_record(store, row)? != row.after || has_later_edges {
            conflicts.push(format!("{}:{}", row.kind, row.id));
        } else {
            restorable += 1;
        }
    }
    for edge in &log.edges {
        if edge_present(&state, edge) != edge.after {
            conflicts.push(format!("{}:{}:{}", edge.table, edge.file, edge.value));
        } else {
            restorable += 1;
        }
    }
    Ok(UndoPreview {
        revision: hash(&(generation, revision(&state)?))?,
        expires_at: log.expires_at,
        restorable,
        conflicts,
        completed: false,
    })
}

pub fn undo_preview(account: &AccountGuard, digest: &str) -> Result<UndoPreview> {
    let store = Store::open(&account.root, account.owner)?;
    account.commit(|| {
        store.transaction(|| preview_at(&store, &load(&store, digest)?, account.generation()))
    })
}

fn restore_record(store: &Store, row: &RecordChange, result: &mut UndoResult) -> Result<()> {
    if current_record(store, row)? != row.after {
        result.retained += 1;
        result.conflicts.push(format!("{}:{}", row.kind, row.id));
        return Ok(());
    }
    if let Some(previous) = &row.before {
        store.put_record(&row.kind, &row.id, previous)?;
    } else {
        store.remove_record(&row.kind, &row.id)?;
    }
    result.restored += 1;
    Ok(())
}
pub fn undo_import(
    account: &AccountGuard,
    digest: &str,
    expected_revision: &str,
) -> Result<UndoResult> {
    let store = Store::open(&account.root, account.owner)?;
    account.commit(|| {
        store.transaction(|| {
            let mut log = load(&store, digest)?;
            if let Some(result) = log.completed {
                return Ok(result);
            }
            if hash(&(account.generation(), revision(&capture(&store)?)?))? != expected_revision {
                return Err("ORGANIZATION_PREVIEW_CHANGED".into());
            }
            let mut result = UndoResult::default();
            for row in log
                .records
                .iter()
                .filter(|row| row.kind != "collection" && row.kind != "organization_conflict")
            {
                restore_record(&store, row, &mut result)?;
            }
            let state = capture(&store)?;
            for edge in &log.edges {
                if edge_present(&state, edge) != edge.after {
                    result.retained += 1;
                    result
                        .conflicts
                        .push(format!("{}:{}:{}", edge.table, edge.file, edge.value));
                    continue;
                }
                let column = if edge.table == "workspace_tags" {
                    "tag"
                } else {
                    "collection"
                };
                let sql = if edge.before {
                    format!(
                        "INSERT OR IGNORE INTO {} (file,{column}) VALUES(?,?)",
                        edge.table
                    )
                } else {
                    format!("DELETE FROM {} WHERE file=? AND {column}=?", edge.table)
                };
                store.execute(&sql, &[edge.file.clone().into(), edge.value.clone().into()])?;
                result.restored += 1;
            }
            for row in log.records.iter().filter(|row| row.kind == "collection") {
                if row.before.is_none() {
                    let current = capture(&store)?;
                    if current.memberships.iter().any(|(_, id)| id == &row.id)
                        || current.records.iter().any(|((kind, _), value)| {
                            kind == "search"
                                && value.get("collectionId").and_then(|v| v.as_str())
                                    == Some(&row.id)
                        })
                    {
                        result.retained += 1;
                        result.conflicts.push(format!("collection:{}", row.id));
                        continue;
                    }
                }
                restore_record(&store, row, &mut result)?;
            }
            for row in log
                .records
                .iter()
                .filter(|row| row.kind == "organization_conflict")
            {
                if let Some(id) = row.after.as_ref().and_then(|value| value.as_str()) {
                    if store
                        .record::<serde_json::Value>("collection", id)?
                        .is_some()
                        || store.record::<serde_json::Value>("search", id)?.is_some()
                    {
                        result.retained += 1;
                        continue;
                    }
                }
                restore_record(&store, row, &mut result)?;
            }
            store.remove_record("organization_import", digest)?;
            if store
                .record::<GraphReceipt>("organization_graph", &log.graph_digest)?
                .is_some_and(|receipt| receipt.undo_digest == digest)
            {
                store.remove_record("organization_graph", &log.graph_digest)?;
            }
            log.records.clear();
            log.edges.clear();
            log.completed = Some(result.clone());
            store.put_record("organization_undo", digest, &log)?;
            store.put_record(
                "organization_undo_status",
                digest,
                &ImportHistory {
                    digest: digest.into(),
                    expires_at: log.expires_at,
                    completed: true,
                },
            )?;
            Ok(result)
        })
    })
}
