//! A disposable Telegram boundary. The command, loopback API, both SQLite
//! stores, vault and TDENC2 reader run unchanged in this child.
use super::{error, raw_inventory_row, text, Driver};
use crate::{
    commands::fs,
    crypto::registry,
    db::DbConnection,
    workspace::{
        self,
        envelope_cache::{self, RemoteEnvelopeIdentity},
        store::{file_key, Store},
        AccountGuard,
    },
    TelegramState,
};
use grammers_client::{
    types::{Media, Message, Peer, PeerMap, User},
    Client,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, OnceLock},
};
use tauri::Manager;

type Location = (Option<i64>, i32);
static REMOTE: OnceLock<Mutex<Remote>> = OnceLock::new();
struct Remote {
    account: AccountGuard,
    bytes: Vec<u8>,
    header: Vec<u8>,
    rows: BTreeMap<Location, i64>,
    copies: BTreeMap<Location, Location>,
    deletes: usize,
    next_id: i32,
    failure: String,
    media: BTreeMap<i64, Vec<u8>>,
    probes: usize,
}

/// A new remote document ID can replace the file in an existing message.
/// Deliberately serve the actual envelope bytes, including malformed inputs.
pub(crate) async fn probe(media: &Media) -> Option<Result<Vec<u8>, String>> {
    let Media::Document(doc) = media else {
        return None;
    };
    let bytes = {
        let mut fixture = REMOTE.get()?.lock().unwrap();
        fixture.probes += 1;
        match fixture.failure.as_str() {
            "offline" => return Some(Err("Connection reset by peer".into())),
            "header_wait" => {
                return Some(Err(crate::commands::utils::map_error(
                    super::flood_wait::rpc("FLOOD_PREMIUM_WAIT_7000"),
                )))
            }
            "delayed" => None,
            _ => Some(
                fixture
                    .media
                    .get(&doc.id())
                    .unwrap_or(&fixture.bytes)
                    .clone(),
            ),
        }
    };
    let Some(bytes) = bytes else {
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        return Some(Err("Connection timed out".into()));
    };
    Some(
        envelope_cache::HeaderProbe::default()
            .push(&bytes)
            .and_then(|header| header.ok_or_else(|| "No header available".into())),
    )
}

pub(crate) fn replacement_body(media: &Media) -> Option<std::vec::IntoIter<Vec<u8>>> {
    let fixture = REMOTE.get()?.lock().ok()?;
    if fixture.failure != "replaced" || !matches!(media, Media::Document(doc) if doc.id() == 701) {
        return None;
    }
    Some(vec![vec![b'p'; fixture.bytes.len()]].into_iter())
}

pub(crate) fn download(media: &Media) -> Option<std::vec::IntoIter<Vec<u8>>> {
    let Media::Document(doc) = media else {
        return None;
    };
    let fixture = REMOTE.get()?.lock().unwrap();
    let id = if fixture.failure == "swapped_stream" {
        *fixture.rows.get(&(None, 2))?
    } else {
        doc.id()
    };
    let bytes = fixture.media.get(&id).unwrap_or(&fixture.bytes);
    let header = envelope_cache::HeaderProbe::default().push(bytes).ok()??;
    let body = bytes[header.len()..].to_vec();
    Some(vec![header, body].into_iter())
}

pub(crate) fn revoke(phase: &str, crypto: &crate::crypto::state::CryptoState) {
    let Some(remote) = REMOTE.get() else { return };
    let fixture = remote.lock().unwrap();
    if fixture.failure == phase {
        crypto.lock();
    } else if fixture.failure == "owner_at_publish" && phase == "lock_at_publish" {
        workspace::suspend();
    } else if fixture.failure == "replace_at_publish" && phase == "lock_at_publish" {
        crypto.switch_vault(Box::new(crate::crypto::vault::FileVault::new(
            fixture.account.root.join("replacement-vault"),
        )));
    }
}

fn user(id: i64) -> User {
    User::from_raw(grammers_tl_types::types::UserEmpty { id }.into())
}
pub(crate) fn me() -> Option<User> {
    REMOTE
        .get()
        .map(|remote| user(remote.lock().unwrap().account.owner))
}
fn folder(peer: &Peer, owner: i64) -> Option<i64> {
    let id = peer.id().bare_id();
    (id != owner).then_some(id)
}

/// Install one Saved Messages document for a running transfer fixture without
/// replacing its client, queue or profile.
pub(crate) fn install_read_fixture(account: &AccountGuard, bytes: Vec<u8>) -> Result<(), String> {
    let fixture = Remote::new(account, bytes)?;
    REMOTE
        .set(Mutex::new(fixture))
        .map_err(|_| "Fixture already started".to_owned())
}

/// Expose only the completed encrypted post from the disposable part sink.
pub(super) fn attach_uploaded_document(bytes: Vec<u8>) -> Result<(), String> {
    let mut remote = REMOTE.get().ok_or("Missing read fixture")?.lock().unwrap();
    if !bytes.starts_with(b"TDENC2") || remote.rows.contains_key(&(None, 884)) {
        return Err("Invalid or repeated encrypted post".into());
    }
    remote.rows.insert((None, 884), 5884);
    remote.media.insert(5884, bytes);
    Ok(())
}

impl Remote {
    fn new(account: &AccountGuard, bytes: Vec<u8>) -> Result<Self, String> {
        let header = envelope_cache::HeaderProbe::default()
            .push(&bytes)?
            .ok_or("Missing header")?;
        Ok(Self {
            account: account.clone(),
            bytes,
            header,
            rows: BTreeMap::from([((None, 1), 501)]),
            copies: BTreeMap::new(),
            deletes: 0,
            next_id: 9,
            failure: String::new(),
            media: BTreeMap::new(),
            probes: 0,
        })
    }
    fn identity(&self, (folder, message): Location, document: i64) -> RemoteEnvelopeIdentity {
        RemoteEnvelopeIdentity {
            owner: self.account.owner,
            folder,
            message,
            document,
            ciphertext_size: self.bytes.len() as u64,
        }
    }

    fn message(&self, client: &Client, at: Location) -> Option<Message> {
        let document = *self.rows.get(&at)?;
        let (name, caption, document) = if self.failure == "replaced"
            || (self.failure == "plain_destination" && at == (None, 2))
        {
            ("plain.txt", "", 701)
        } else {
            ("opaque.tdenc", "TDENC2", document)
        };
        let size = self.media.get(&document).unwrap_or(&self.bytes).len();
        let mut raw = raw_inventory_row(
            &json!({"id":at.1,"documentId":document,"name":name,"caption":caption,"size":size}),
        )
        .0;
        if let grammers_tl_types::enums::Message::Message(value) = &mut raw {
            value.peer_id = grammers_tl_types::types::PeerUser {
                user_id: at.0.unwrap_or(self.account.owner),
            }
            .into();
        }
        Some(Message::from_raw(client, raw, None, &PeerMap::new([], [])))
    }

    // Read committed state independently of the application's live handles.
    fn snapshot(&self, at: Location) -> Result<Value, String> {
        let conn = sqlite::open(self.account.root.join("shares.db")).map_err(error)?;
        let folder =
            at.0.map(|id| id.to_string())
                .unwrap_or_else(|| "home".into());
        let mut stmt=conn.prepare("SELECT header_blob,last_verified_at FROM encrypted_files WHERE folder_key=? AND message_id=?").map_err(error)?;
        stmt.bind((1, folder.as_str())).map_err(error)?;
        stmt.bind((2, i64::from(at.1))).map_err(error)?;
        let (registered, verified) = if stmt.next().map_err(error)? == sqlite::State::Row {
            (
                stmt.read::<Vec<u8>, _>(0).map_err(error)? == self.header,
                stmt.read::<Option<i64>, _>(1).map_err(error)?,
            )
        } else {
            (false, None)
        };
        let store = Store::open(&self.account.root, self.account.owner)?;
        let key = file_key(at.0, at.1.into());
        let remote = self.rows.get(&at);
        let header = match remote {
            Some(document) => {
                envelope_cache::read(&store, &self.identity(at, *document))?.as_ref()
                    == Some(&self.header)
            }
            None => store.record::<Value>("envelope-v1", &key)?.is_some(),
        };
        Ok(
            json!({"exists":remote.is_some(),"registered":registered,"verified":verified,"header":header,
            "alias":store.record::<Value>("encrypted-alias-v1",&key)?,
            "hash":store.content_hash(&key)?.is_some(),"deletes":self.deletes}),
        )
    }
}
pub(crate) fn lookup(client: &Client, peer: &Peer, ids: &[i32]) -> Option<Vec<Option<Message>>> {
    let r = REMOTE.get()?.lock().unwrap();
    Some(
        ids.iter()
            .map(|id| {
                let at = (folder(peer, r.account.owner), *id);
                let mut message = r.message(client, at)?;
                if (r.failure == "wrong_source_peer" && r.copies.contains_key(&at))
                    || (r.failure == "wrong_destination_peer" && at.0.is_some())
                {
                    if let grammers_tl_types::enums::Message::Message(raw) = &mut message.raw {
                        raw.peer_id = grammers_tl_types::types::PeerUser { user_id: 777 }.into();
                    }
                }
                Some(message)
            })
            .collect(),
    )
}
pub(crate) fn forward(
    client: &Client,
    source: &Peer,
    target: &Peer,
    ids: &[i32],
) -> Option<Vec<Option<Message>>> {
    let mut r = REMOTE.get()?.lock().unwrap();
    let replies = ids
        .iter()
        .map(|id| {
            let src = (folder(source, r.account.owner), *id);
            let mut document = *r.rows.get(&src)?;
            if r.failure == "incomplete" {
                return None;
            }
            if r.failure == "changed" {
                document += 100;
            }
            r.next_id += 1;
            let dst = (folder(target, r.account.owner), r.next_id);
            r.rows.insert(dst, document);
            r.copies.insert(src, dst);
            let reply = r.message(client, dst);
            match r.failure.as_str() {
                "destination_gone" => {
                    r.rows.remove(&dst);
                }
                "destination_replaced" => {
                    r.rows.insert(dst, document + 1);
                }
                _ => {}
            }
            reply
        })
        .collect();
    Some(replies)
}
pub(crate) fn delete(peer: &Peer, ids: &[i32]) -> Option<Result<(), String>> {
    let mut r = REMOTE.get()?.lock().unwrap();
    r.deletes += 1;
    Some((|| {
        for id in ids {
            let src = (folder(peer, r.account.owner), *id);
            let dst = r
                .copies
                .get(&src)
                .ok_or("Original deleted without a forward")?;
            let old = r.snapshot(src)?;
            let new = r.snapshot(*dst)?;
            if old["header"] != true
                || new["header"] != true
                || new["registered"] != true
                || old["alias"] != new["alias"]
                || old["verified"] != new["verified"]
            {
                return Err(
                    "Delete attempted before both durable target records were committed".into(),
                );
            }
        }
        if r.failure == "delete" {
            return Err("Simulated delete failure".into());
        }
        if r.failure == "survived" {
            return Ok(());
        }
        let source = folder(peer, r.account.owner);
        for id in ids {
            r.rows.remove(&(source, *id));
        }
        Ok(())
    })())
}

impl Driver {
    pub(super) async fn encrypted_move_fixture(&mut self, request: Value) -> Result<Value, String> {
        let app = self.sync_app()?.handle().clone();
        let state = app.state::<TelegramState>();
        let database = app.state::<DbConnection>().inner().clone();
        let account = AccountGuard::open(&self.profile_root(&request)?, Some("101"))?;
        let at = (
            request["folder"].as_i64(),
            request["id"].as_i64().unwrap_or(1) as i32,
        );
        let action = text(&request, "action")?;
        if action == "prepare" {
            app.manage(self.bandwidth.clone());
            app.manage(self.network.clone());
            let session = workspace::open_session(&self.root).map_err(error)?;
            workspace::register_session(&self.root, &session)?;
            let pool = grammers_mtsender::SenderPool::new(session.clone(), 1);
            let client = Client::new(&pool);
            drop(pool);
            *state.session.lock().await = Some(session);
            *state.client.lock().await = Some(client.clone());
            for id in [10, 11] {
                state
                    .peer_cache
                    .write()
                    .await
                    .insert(id, Peer::User(user(id)));
            }
            let bytes = std::fs::read(self.root.join("opaque.tdenc")).map_err(error)?;
            let mut r = Remote::new(&account, bytes)?;
            r.rows.insert((None, 2), 502);
            for (&at, &doc) in &r.rows {
                let store = Store::open(&self.root, account.owner)?;
                envelope_cache::write(&store, &r.identity(at, doc), &r.header)?;
                let message = r.message(&client, at).unwrap();
                // The second file represents a fresh installation with no legacy row.
                if at.1 == 1 {
                    let mut record = fs::resolve_remote_envelope(
                        &account,
                        &client,
                        at.0,
                        at.1,
                        &message.media().unwrap(),
                        message.text(),
                    )
                    .await?
                    .ok_or("Missing envelope")?;
                    record.last_verified_at = Some(98765);
                    registry::upsert_encrypted_file(&database.lock().unwrap(), &record)
                        .map_err(error)?;
                }
                let row =
                    fs::InventoryMetadataReader::new(&account, &client, state.inner(), at.0, None)
                        .read(&message, (false, false))
                        .await?
                        .ok_or("Missing inventory row")?;
                store.remember_local_file(&row)?;
            }
            REMOTE
                .set(Mutex::new(r))
                .map_err(|_| "Fixture already started")?;
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(error)?;
            let address = listener.local_addr().map_err(error)?;
            let server = crate::api_routes::serve(
                listener,
                crate::api_routes::ApiServerParts {
                    telegram: Arc::new(state.inner().clone()),
                    key_hash: Some(crate::commands::api_settings::hash_key("move-fixture")),
                    cache_dirs: crate::api_routes::CacheDirs {
                        account_root: self.root.clone(),
                        thumbnail_dir: self.root.join("thumbnails"),
                        preview_dir: self.root.join("previews"),
                    },
                    bandwidth: self.bandwidth.clone(),
                    network: self.network.clone(),
                    database,
                },
            )
            .map_err(error)?;
            self.servers.push((server.handle(), tokio::spawn(server)));
            return Ok(json!(format!("http://{address}/api/v1/files")));
        }
        let remote = REMOTE.get().ok_or("Missing fixture")?;
        match action {
            "clock" => {
                super::flood_wait::set_clock(request["now"].as_i64().ok_or("Missing clock")?);
                Ok(json!(remote.lock().unwrap().probes))
            }
            "install_document" => {
                let mut bytes = if request["original"] == true {
                    remote.lock().unwrap().bytes.clone()
                } else {
                    use tokio::io::AsyncReadExt;
                    let payload = std::fs::read(self.root.join("plain.bin")).map_err(error)?;
                    let metadata = match request["metadata"].as_str() {
                        Some("invalid") => b"{}".to_vec().into(),
                        Some("public") => Vec::new().into(),
                        _ => fs::protected_metadata_bytes("movie.mp4", true, None)?,
                    };
                    let mode = request["mode"].as_str().unwrap_or("vault");
                    let vault = if mode == "passphrase" {
                        None
                    } else {
                        Some(self.crypto.get_current_wrapping_key().map_err(error)?)
                    };
                    let password = request["filePassphrase"].as_str().map(|pass| {
                        crate::crypto::secret::SecretBytes::from_slice(pass.as_bytes())
                    });
                    let mut upload = fs::protected_upload_stream_off_worker(
                        payload.as_slice(),
                        payload.len() as u64,
                        mode,
                        vault.as_ref(),
                        password.as_ref(),
                        metadata,
                        None,
                    )
                    .await?;
                    let mut bytes = Vec::new();
                    upload.reader.read_to_end(&mut bytes).await.map_err(error)?;
                    bytes
                };
                match request["fault"].as_str() {
                    Some("body") => *bytes.last_mut().ok_or("Empty payload")? ^= 1,
                    Some("magic") => bytes[0] = 0,
                    Some("unsupported") => bytes[6] = 99,
                    Some("authentication") => {
                        let header = envelope_cache::HeaderProbe::default()
                            .push(&bytes)?
                            .ok_or("Missing header")?;
                        bytes[header.len() - 1] ^= 1;
                    }
                    _ => {}
                }
                let mut fixture = remote.lock().unwrap();
                for index in 0..request["count"].as_i64().unwrap_or(1).clamp(1, 220) as i32 {
                    let document = 9000 + fixture.media.len() as i64;
                    fixture.media.insert(document, bytes.clone());
                    fixture.rows.insert((at.0, at.1 + index), document);
                }
                Ok(json!(true))
            }
            "scan" => {
                let client = state.client.lock().await.clone().unwrap();
                let key = self.crypto.get_current_wrapping_key().ok();
                let mut reader = fs::InventoryMetadataReader::new(
                    &account,
                    &client,
                    state.inner(),
                    at.0,
                    key.as_ref(),
                );
                let mut files = Vec::new();
                let before = remote.lock().unwrap().probes;
                for index in 0..request["count"].as_i64().unwrap_or(1).clamp(1, 220) as i32 {
                    let row = remote
                        .lock()
                        .unwrap()
                        .message(&client, (at.0, at.1 + index))
                        .ok_or("Missing synthetic file")?;
                    files.push(
                        reader
                            .read(&row, (false, false))
                            .await?
                            .ok_or("Missing file")?,
                    );
                }
                Ok(json!({"files": files, "probes":remote.lock().unwrap().probes - before}))
            }
            "info" => {
                let info = crate::crypto_commands::cmd_get_file_encryption_info(
                    app.clone(),
                    at.1,
                    at.0,
                    Some("101".into()),
                    app.state(),
                    app.state(),
                )
                .await?;
                serde_json::to_value(info).map_err(error)
            }
            "enqueue_download" => {
                use crate::transfer_engine::{cmd_transfer_enqueue_many, TransferEngine};
                if app.try_state::<Arc<TransferEngine>>().is_none() {
                    app.manage(TransferEngine::initialize(app.clone())?);
                }
                let req = serde_json::from_value(json!({
                    "id":"recheck","ownerId":"101","direction":"download","kind":"download",
                    "initialStatus":"paused","protectionMode":request["mode"],
                    "expectedIdentity":request["expectedIdentity"],
                    "filename":"result.bin","savePath":self.root.join("result.bin"),
                    "messageId":at.1,"folderId":at.0,"collisionPolicy":"replace"
                }))
                .map_err(error)?;
                let jobs = cmd_transfer_enqueue_many(vec![req], app.state()).await?;
                Ok(json!(jobs[0].status))
            }
            "resume_download" => {
                use crate::transfer_engine::{cmd_transfer_resume, TransferEngine};
                let engine = app.state::<Arc<TransferEngine>>();
                cmd_transfer_resume("recheck".into(), Some("101".into()), app.state()).await?;
                engine.start();
                tokio::time::timeout(std::time::Duration::from_secs(15), async {
                    loop {
                        let jobs = engine.snapshot().await;
                        if let Some(job) = jobs.iter().find(|job| job.id == "recheck") {
                            let row = json!(job);
                            if matches!(
                                row["status"].as_str(),
                                Some("completed" | "failed" | "waiting_for_unlock")
                            ) {
                                return row;
                            }
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    }
                })
                .await
                .map_err(error)
            }
            "download" => {
                let prompt_token = request["filePassphrase"]
                    .as_str()
                    .map(|pass| {
                        self.crypto
                            .stage_prompt_secret(pass.as_bytes())
                            .map_err(error)
                    })
                    .transpose()?;
                let req = fs::DownloadFileRequest {
                    expected_identity: None,
                    expected_protection: request["expectedProtection"].as_str().map(str::to_owned),
                    owner_id: Some("101".into()),
                    collision_policy:
                        crate::commands::download_destination::DownloadCollisionPolicy::Replace,
                    message_id: at.1,
                    save_path: self.root.join("result.bin").to_string_lossy().into_owned(),
                    folder_id: at.0,
                    transfer_id: None,
                    prompt_token,
                };
                let saved = workspace::with_operation_account(
                    &account,
                    Box::pin(fs::cmd_download_file(
                        req,
                        app.clone(),
                        app.state(),
                        app.state(),
                        app.state(),
                        app.state(),
                        app.state(),
                    )),
                )
                .await?;
                serde_json::from_str(&saved).map_err(error)
            }
            "rename" => workspace::with_operation_account(
                &account,
                fs::cmd_rename_file(
                    at.1,
                    at.0,
                    text(&request, "name")?.to_owned(),
                    app.state(),
                    Some(true),
                    app.clone(),
                    Some("101".into()),
                ),
            )
            .await
            .map(Value::Bool),
            "move" => workspace::with_operation_account(
                &account,
                fs::cmd_move_files(
                    vec![at.1],
                    at.0,
                    Some(10),
                    app.state(),
                    app.state(),
                    app.clone(),
                    Some("101".into()),
                ),
            )
            .await
            .map(Value::Bool),
            "snapshot" => remote.lock().unwrap().snapshot(at),
            "fault" => {
                let failure = text(&request, "failure")?;
                let conn = database.lock().unwrap();
                conn.execute("DROP TRIGGER IF EXISTS reject_copy")
                    .map_err(error)?;
                if failure == "registry" {
                    conn.execute("CREATE TRIGGER reject_copy BEFORE INSERT ON encrypted_files BEGIN SELECT RAISE(ABORT,'fixture rejected copy'); END").map_err(error)?;
                }
                let work =
                    sqlite::open(self.root.join("workspace/101/workspace.db")).map_err(error)?;
                work.execute("DROP TRIGGER IF EXISTS reject_header")
                    .map_err(error)?;
                if failure == "ignored_header" {
                    work.execute("CREATE TRIGGER reject_header BEFORE INSERT ON workspace_records WHEN NEW.kind='envelope-v1' BEGIN SELECT RAISE(IGNORE); END").map_err(error)?;
                }
                if failure == "ignored_alias" {
                    work.execute("CREATE TRIGGER reject_header BEFORE INSERT ON workspace_records WHEN NEW.kind='encrypted-alias-v1' BEGIN SELECT RAISE(IGNORE); END").map_err(error)?;
                }
                if failure == "workspace" {
                    work.execute("CREATE TRIGGER reject_header BEFORE INSERT ON workspace_records WHEN NEW.kind='envelope-v1' BEGIN SELECT RAISE(ABORT,'fixture rejected header'); END").map_err(error)?;
                }
                let mut fixture = remote.lock().unwrap();
                fixture.copies.clear();
                fixture.failure = failure.into();
                Ok(Value::Null)
            }
            "open" => {
                let client = state.client.lock().await.clone().unwrap();
                let (message, body) = {
                    let r = remote.lock().unwrap();
                    (
                        r.message(&client, at).ok_or("Missing moved file")?,
                        r.bytes[r.header.len()..].to_vec(),
                    )
                };
                let key = self.crypto.get_current_wrapping_key().ok();
                let file = fs::InventoryMetadataReader::new(
                    &account,
                    &client,
                    state.inner(),
                    at.0,
                    key.as_ref(),
                )
                .read(&message, (false, false))
                .await?
                .ok_or("No moved file")?;
                let mut plaintext = None;
                if let Some(key) = key {
                    let record = fs::resolve_remote_envelope(
                        &account,
                        &client,
                        at.0,
                        at.1,
                        &message.media().unwrap(),
                        message.text(),
                    )
                    .await?
                    .ok_or("Missing envelope")?;
                    let mut reader = fs::initialize_tdenc2_decryptor(
                        &record.header_blob.unwrap(),
                        Some(&key),
                        None,
                    )?;
                    plaintext = Some(reader.feed(&body).map_err(error)?);
                    reader.finish().map_err(error)?;
                }
                Ok(
                    json!({"name":file.name,"plaintext":plaintext.as_deref(),"caption":message.text()}),
                )
            }
            _ => Err("Unknown encrypted move action".into()),
        }
    }
}
