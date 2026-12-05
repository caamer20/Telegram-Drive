use serde::Serialize;
use tauri::{Manager, State};

use crate::commands::TelegramState;
use crate::models::FileMetadata;
use crate::workspace::{
    content_hash::{classify, Candidate},
    store::Store,
    AccountGuard,
};

const DEFAULT_LARGE_FILE_BYTES: u64 = 100 * 1024 * 1024;
const DEFAULT_OLD_FILE_DAYS: i64 = 365;

#[derive(Debug, Serialize)]
pub struct StorageInsightResult {
    files: Vec<InsightFile>,
    scanned_count: usize,
    duplicate_groups: usize,
    complete: bool,
}

#[derive(Clone)]
struct IndexedFile {
    metadata: FileMetadata,
    created_at_unix: i64,
}

#[derive(Debug, Serialize)]
struct InsightFile {
    #[serde(flatten)]
    file: FileMetadata,
    #[serde(skip_serializing_if = "Option::is_none")]
    match_kind: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    content_sha256: Option<String>,
}

pub(crate) async fn from_source(
    account: AccountGuard,
    crypto: crate::crypto::state::CryptoState,
    source: &dyn crate::local_search::Source,
    view: String,
    large_threshold_bytes: Option<u64>,
    old_file_days: Option<i64>,
) -> Result<StorageInsightResult, String> {
    crate::local_search::inventory_summary(
        account.clone(),
        crypto,
        source,
        move |rows, complete| {
            if view == "duplicates" {
                let store = Store::open(&account.root, account.owner)?;
                let candidates = rows
                    .iter()
                    .map(|row| Candidate::from(&row.file))
                    .collect::<Vec<_>>();
                let groups = classify(&store, &candidates)?;
                let mut files = Vec::new();
                for group in &groups {
                    let mut entries = group.entries.clone();
                    entries.sort_by_key(|i| (rows[*i].file.folder_id, rows[*i].file.id));
                    files.extend(entries.into_iter().take(1000 - files.len()).map(|i| {
                        InsightFile {
                            file: rows[i].file.clone(),
                            match_kind: Some(group.kind()),
                            content_sha256: group.sha256.clone(),
                        }
                    }));
                    if files.len() == 1000 {
                        break;
                    }
                }
                return Ok(StorageInsightResult {
                    files,
                    scanned_count: rows.len(),
                    duplicate_groups: groups.len(),
                    complete,
                });
            }
            let indexed = rows
                .iter()
                .map(|row| IndexedFile {
                    metadata: row.file.clone(),
                    created_at_unix: crate::app_time::parse_rfc3339_seconds(&row.file.created_at)
                        .unwrap_or(i64::MAX),
                })
                .collect::<Vec<_>>();
            summarize(
                indexed,
                complete,
                &view,
                large_threshold_bytes,
                old_file_days,
            )
        },
    )
    .await
}

fn summarize(
    indexed: Vec<IndexedFile>,
    complete: bool,
    view: &str,
    large_threshold_bytes: Option<u64>,
    old_file_days: Option<i64>,
) -> Result<StorageInsightResult, String> {
    let scanned_count = indexed.len();

    let mut files = match view {
        "large" => {
            let threshold = large_threshold_bytes
                .unwrap_or(DEFAULT_LARGE_FILE_BYTES)
                .max(1);
            let mut matches: Vec<_> = indexed
                .into_iter()
                .filter(|file| file.metadata.size >= threshold)
                .map(|file| file.metadata)
                .collect();
            matches.sort_by_key(|file| std::cmp::Reverse(file.size));
            matches
        }
        "old" => {
            let days = old_file_days
                .unwrap_or(DEFAULT_OLD_FILE_DAYS)
                .clamp(1, 36500);
            let cutoff = crate::app_time::unix_seconds() - days * 86_400;
            let mut matches: Vec<_> = indexed
                .into_iter()
                .filter(|file| file.created_at_unix <= cutoff)
                .collect();
            matches.sort_by_key(|file| file.created_at_unix);
            matches.into_iter().map(|file| file.metadata).collect()
        }
        _ => return Err("Unknown storage insight".to_string()),
    };

    files.truncate(1_000);
    Ok(StorageInsightResult {
        files: files
            .into_iter()
            .map(|file| InsightFile {
                file,
                match_kind: None,
                content_sha256: None,
            })
            .collect(),
        scanned_count,
        duplicate_groups: 0,
        complete,
    })
}

#[tauri::command]
pub async fn cmd_get_storage_insight(
    app: tauri::AppHandle,
    owner_id: Option<String>,
    _state: State<'_, TelegramState>,
    crypto_state: State<'_, crate::crypto::state::CryptoState>,
    view: String,
    large_threshold_bytes: Option<u64>,
    old_file_days: Option<i64>,
) -> Result<StorageInsightResult, String> {
    let root = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let account = AccountGuard::open(&root, owner_id.as_deref())?;
    from_source(
        account,
        crypto_state.inner().clone(),
        &crate::commands::search::LiveSource(app),
        view,
        large_threshold_bytes,
        old_file_days,
    )
    .await
}
