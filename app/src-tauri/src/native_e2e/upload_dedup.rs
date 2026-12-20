//! Only Telegram transport is simulated here. Bytes still cross the command's
//! reader and its quota ledger before publication in the disposable profile.
use super::{child, error, raw_inventory_row, text};
use crate::workspace::{store::Store, AccountGuard};
use grammers_client::{
    types::{media::Uploaded, Message, PeerMap, User},
    Client,
};
use serde_json::{json, Value};
use std::{cell::RefCell, path::Path};
use tauri::{AppHandle, Manager};
use tokio::io::{AsyncRead, AsyncReadExt};

tokio::task_local! {
    static REMOTE: RefCell<Remote>;
}
struct Remote {
    owner: i64,
    rows: Vec<Value>,
    sent: u64,
    copies: usize,
    lookups: usize,
    interrupt: Option<String>,
    forwards: Vec<i32>,
}

pub(crate) fn me() -> Option<User> {
    REMOTE
        .try_with(|r| {
            User::from_raw(
                grammers_tl_types::types::UserEmpty {
                    id: r.borrow().owner,
                }
                .into(),
            )
        })
        .ok()
}

pub(crate) async fn transmit<R: AsyncRead + Unpin>(
    reader: &mut R,
    size: u64,
    name: String,
) -> Result<Uploaded, String> {
    if size > 1024 * 1024 {
        return Err("Fixture transfer too large".into());
    }
    let mut bytes = Vec::new();
    reader
        .take(size + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(error)?;
    if bytes.len() as u64 != size {
        return Err("Incomplete fixture transfer".into());
    }
    REMOTE.with(|r| r.borrow_mut().sent += size);
    Ok(Uploaded::from_raw(
        grammers_tl_types::types::InputFileBig {
            id: 1,
            parts: 1,
            name,
        }
        .into(),
    ))
}

pub(crate) fn publish(
    media: &grammers_tl_types::types::InputMediaUploadedDocument,
    caption: &str,
) -> Option<Result<i32, String>> {
    REMOTE
        .try_with(|remote| {
            let mut r = remote.borrow_mut();
            let id = r.rows.len() as i32 + 1;
            let grammers_tl_types::enums::InputFile::Big(file) = &media.file else {
                return Err("Unexpected fixture file".into());
            };
            let row = json!({"owner":r.owner,"id":id,"documentId":10_000+id,"name":file.name,
            "caption":caption, "size":r.sent, "mime": media.mime_type});
            r.rows.push(row);
            Ok(id)
        })
        .ok()
}

fn message(client: &Client, row: &Value) -> Message {
    let mut raw = raw_inventory_row(row).0;
    if let grammers_tl_types::enums::Message::Message(value) = &mut raw {
        value.peer_id = grammers_tl_types::types::PeerUser {
            user_id: row["owner"].as_i64().unwrap(),
        }
        .into();
    }
    Message::from_raw(client, raw, None, &PeerMap::new([], []))
}

pub(crate) fn lookup(client: &Client, id: i32) -> Option<Option<Message>> {
    REMOTE
        .try_with(|remote| {
            let mut r = remote.borrow_mut();
            r.lookups += 1;
            r.rows
                .iter()
                .find(|row| row["id"] == id)
                .map(|row| message(client, row))
        })
        .ok()
}

pub(crate) fn forward(source: i32, random_id: Option<i64>) -> Option<Result<i32, String>> {
    REMOTE
        .try_with(|remote| {
            let mut r = remote.borrow_mut();
            r.forwards.push(source);
            // Telegram's random-ID ledger survives a lost response and restart.
            if let Some(id) = random_id {
                if let Some(existing) = r
                    .rows
                    .iter()
                    .find(|row| row["publication"].as_i64() == Some(id))
                {
                    if existing["source"] != source {
                        return Err("Reused copy identity for different input".into());
                    }
                    return Ok(existing["id"].as_i64().ok_or("Missing receipt")? as i32);
                }
            }
            let mut row = r
                .rows
                .iter()
                .find(|row| row["id"] == source)
                .cloned()
                .ok_or("Missing forward source")?;
            let id = r.rows.len() as i32 + 1;
            row["id"] = json!(id);
            row["publication"] = json!(random_id);
            row["source"] = json!(source);
            r.rows.push(row);
            r.copies += 1;
            if r.interrupt.as_deref() == Some("lost_reply") {
                return Err("Copy reply missing".into());
            }
            Ok(id)
        })
        .ok()
}

pub(crate) fn caption(id: i32, name: &str) -> Option<Result<(), String>> {
    REMOTE
        .try_with(|remote| {
            let mut r = remote.borrow_mut();
            if r.interrupt.as_deref() == Some("caption") {
                return Err("Caption interrupted".into());
            }
            let row = r
                .rows
                .iter_mut()
                .find(|row| row["id"] == id)
                .ok_or("Missing edit target")?;
            row["caption"] = json!(name);
            Ok(())
        })
        .ok()
}

pub(super) async fn run(
    app: AppHandle,
    root: &Path,
    data: &Path,
    request: &Value,
) -> Result<Value, String> {
    let owner = text(request, "owner")?;
    let session = crate::workspace::open_session(data).map_err(error)?;
    crate::workspace::register_session(data, &session)?;
    let account = AccountGuard::open(data, Some(owner))?;
    let pool = grammers_mtsender::SenderPool::new(session.clone(), 1);
    let client = Client::new(&pool);
    drop(pool);
    let state = app.state::<crate::TelegramState>();
    *state.session.lock().await = Some(session);
    let backing = root.join(format!("fixture-remote-{}.json", account.owner));
    let mut rows: Vec<Value> = if backing.is_file() {
        serde_json::from_slice(&std::fs::read(&backing).map_err(error)?).map_err(error)?
    } else {
        Vec::new()
    };
    match request["action"].as_str() {
        Some("upload") => {
            let source = child(root, text(request, "name")?)?;
            *state.client.lock().await = Some(client.clone());
            let protected = request["protected"] == true;
            let prompt = if protected {
                Some(
                    app.state::<crate::crypto::state::CryptoState>()
                        .stage_prompt_secret(b"synthetic fixture password")
                        .map_err(error)?,
                )
            } else {
                None
            };
            let transport = RefCell::new(Remote {
                owner: account.owner,
                rows,
                sent: 0,
                copies: 0,
                lookups: 0,
                interrupt: request["interrupt"].as_str().map(str::to_owned),
                forwards: Vec::new(),
            });
            REMOTE
                .scope(transport, async {
                    let mut job = Value::Null;
                    let result = if request["queue"] == true {
                        use crate::transfer_engine::TransferEngine;
                        use std::sync::Arc;
                        if app.try_state::<Arc<TransferEngine>>().is_none() {
                            app.manage(TransferEngine::initialize(app.clone())?);
                        }
                        let engine = app.state::<Arc<TransferEngine>>().inner().clone();
                        let input = if request["retry"]==true {None} else { Some(serde_json::from_value(json!({
                            "id":"fixture-copy", "ownerId":owner,"direction":"upload","kind":"local_upload",
                            "filename":request["name"],"protectionMode":"standard","dedupMode":request["mode"],
                            "path":source,"totalBytes":std::fs::metadata(&source).map_err(error)?.len(),
                        })).map_err(error)?) };
                        let completed = super::on_heap(|| engine.execute_dedup_fixture(input,&account)).await?;
                        job = serde_json::to_value(&completed).map_err(error)?;
                        completed.message_id.map(|id|id.to_string()).unwrap_or_default()
                    } else {
                        super::on_heap(|| crate::commands::fs::cmd_upload_file(
                            source.to_string_lossy().into_owned(),
                            None,
                            None,
                            Some(if protected { "passphrase" } else { "standard" }.into()),
                            prompt.map(Into::into),
                            Some(true),
                            Some("file".into()),
                            None,
                            app.clone(),
                            app.state(),
                            app.state(),
                            app.state(),
                            app.state(),
                            app.state(),
                            Some(owner.to_string()),
                            request["mode"].as_str().map(str::to_owned),
                        ))
                        .await?
                    };
                    REMOTE.with(|remote| {
                        let r = remote.borrow();
                        std::fs::write(&backing, serde_json::to_vec(&r.rows).map_err(error)?)
                            .map_err(error)?;
                        Ok(json!({
                            "job":job,"id":result,"sent":r.sent,
                            "copies":r.copies,"lookups":r.lookups,"forwards":r.forwards
                        }))
                    })
                })
                .await
        }
        Some("replace") => {
            let row = rows
                .iter_mut()
                .find(|r| r["id"] == request["id"])
                .ok_or("Unknown fixture row")?;
            row["documentId"] = json!(55_555);
            if request["deleted"] == true {
                *row = Value::Null;
            }
            std::fs::write(&backing, serde_json::to_vec(&rows).map_err(error)?).map_err(error)?;
            Ok(Value::Null)
        }
        Some("records") => {
            let store = Store::open(&account.root, account.owner)?;
            let mut records = json!({});
            for i in 1..=rows.len() {
                let key = format!("saved:{i}");
                if let Some(hash) = store.record::<Value>("content-sha256-v1", &key)? {
                    records[key] = hash;
                }
            }
            Ok(records)
        }
        Some("inspect") => {
            let mut files = Vec::new();
            let mut reader = crate::commands::fs::InventoryMetadataReader::new(
                &account,
                &client,
                state.inner(),
                None,
                None,
            );
            for row in rows.iter().filter(|r| !r.is_null()) {
                let msg = message(&client, row);
                let entry = crate::api_catalog::file_from_message(&msg, None)
                    .ok_or("Missing remote media")?;
                if !entry.encrypted {
                    if let Some(file) = reader.read(&msg, (false, false)).await? {
                        Store::open(data, account.owner)?.remember_local_file(&file)?;
                    }
                }
                files.push(entry);
            }
            crate::api_catalog::seed(
                account.owner,
                vec![crate::api_catalog::Folder {
                    id: None,
                    name: "Saved Messages".into(),
                }],
                files,
                true,
            );
            crate::api_catalog::fixture_allow_mutations(account.clone())?;
            *state.client.lock().await = None;
            let summary = crate::commands::storage_insights::cmd_get_storage_insight(
                app.clone(),
                Some(owner.into()),
                app.state(),
                app.state(),
                "duplicates".into(),
                None,
                None,
            )
            .await?;
            Ok(json!(summary))
        }
        Some("schedule") => {
            *state.client.lock().await = Some(client);
            let key = text(request, "key")?.to_string();
            let result = REMOTE
                .scope(
                    RefCell::new(Remote {
                        owner: account.owner,
                        rows,
                        sent: 0,
                        copies: 0,
                        lookups: 0,
                        interrupt: request["interrupt"].as_str().map(str::to_owned),
                        forwards: Vec::new(),
                    }),
                    crate::workspace::cleanup::cmd_cleanup_schedule(
                        app.clone(),
                        owner.into(),
                        vec![key],
                        7,
                    ),
                )
                .await?;
            Ok(json!(result))
        }
        Some("restore") => {
            let result = crate::workspace::cleanup::cmd_cleanup_restore(
                app.clone(),
                owner.into(),
                text(request, "key")?.into(),
            )
            .await?;
            Ok(json!(result))
        }
        Some("delete") => {
            let id = request["id"].as_i64().ok_or("Missing id")? as i32;
            let result = crate::commands::fs::cmd_delete_file(
                id,
                None,
                app.state(),
                app.state(),
                app.clone(),
                Some(owner.into()),
            )
            .await?;
            rows[(id - 1) as usize] = Value::Null;
            std::fs::write(&backing, serde_json::to_vec(&rows).map_err(error)?).map_err(error)?;
            Ok(json!(result))
        }
        _ => Err("Unknown upload fixture action".into()),
    }
}
