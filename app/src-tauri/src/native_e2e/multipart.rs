//! External Telegram boundary. Documents and message history survive a child
//! restart. The real IPC, SQLite journals, vault and HTTP services remain live.
use super::{child, error, raw_inventory_row, text, Driver};
use crate::{
    commands::fs,
    db::DbConnection,
    workspace::{self, AccountGuard},
    TelegramState,
};
use grammers_client::{
    types::{Message, Peer, PeerMap, User},
    Client,
};
use grammers_tl_types as tl;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};
use tauri::Manager;

static REMOTE: OnceLock<Mutex<Remote>> = OnceLock::new();
#[derive(Clone, Default, Deserialize, Serialize)]
struct Row {
    id: i32,
    folder: Option<i64>,
    document: i64,
    name: String,
    caption: String,
    mime: String,
    size: usize,
    random: i64,
    #[serde(skip)]
    raw_message: Option<Box<tl::enums::Message>>,
}
impl Row {
    fn message(&self, client: &Client) -> Message {
        let peer = self.folder.unwrap_or(101);
        let peers = PeerMap::new([tl::types::UserEmpty { id: peer }.into()], []);
        if let Some(raw) = self.raw_message.as_deref() {
            return Message::from_raw(client, raw.clone(), None, &peers);
        }
        let mut raw = raw_inventory_row(&json!({"id":self.id,"documentId":self.document,
            "name":self.name,"caption":self.caption,"size":self.size,"mime":self.mime}))
        .0;
        if let tl::enums::Message::Message(value) = &mut raw {
            value.peer_id = tl::types::PeerUser { user_id: peer }.into();
        }
        Message::from_raw(client, raw, None, &peers)
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Remote {
    rows: BTreeMap<i32, Row>,
    next: i32,
    events: Vec<Value>,
    #[serde(skip)]
    path: PathBuf,
    #[serde(skip)]
    fault: String,
    #[serde(skip)]
    reads: Vec<(&'static str, i32)>,
}

pub(crate) fn read_request(
    stage: &'static str,
    id: i32,
) -> Result<(), grammers_mtsender::InvocationError> {
    let Some(remote) = REMOTE.get() else {
        return Ok(());
    };
    let mut remote = remote.lock().unwrap();
    remote.reads.push((stage, id));
    if matches!(
        (remote.fault.as_str(), stage),
        ("wait_reference", "lookup") | ("wait_probe", "probe") | ("wait_body", "body")
    ) {
        return Err(super::flood_wait::rpc("FLOOD_PREMIUM_WAIT_7200"));
    }
    Ok(())
}
impl Remote {
    fn file(&self, doc: i64) -> PathBuf {
        self.path.join(format!("document-{doc}"))
    }
    fn save(&self) -> Result<(), String> {
        crate::atomic_fs::write_private_atomic(
            &self.path.join("state.json"),
            &serde_json::to_vec(self).map_err(error)?,
        )
        .map_err(error)
    }
    fn lookup(&self, peer: &Peer, id: i32) -> Option<&Row> {
        self.rows.get(&id).filter(|r| r.folder == folder(peer))
    }
}

fn folder(peer: &Peer) -> Option<i64> {
    let id = peer.id().bare_id();
    (id != 101).then_some(id)
}
fn user(id: i64) -> User {
    User::from_raw(tl::types::UserEmpty { id }.into())
}
pub(crate) fn installed() -> bool {
    REMOTE.get().is_some()
}
pub(crate) fn part_size() -> u64 {
    if REMOTE
        .get()
        .is_some_and(|r| r.lock().is_ok_and(|r| r.fault == "multi_record"))
    {
        2 * 1024 * 1024
    } else {
        256 * 1024
    }
}
pub(crate) fn me() -> Option<User> {
    installed().then(|| user(101))
}
pub(crate) fn lookup(client: &Client, peer: &Peer, ids: &[i32]) -> Option<Vec<Option<Message>>> {
    let remote = REMOTE.get()?.lock().unwrap_or_else(|e| e.into_inner());
    Some(
        ids.iter()
            .map(|id| remote.lookup(peer, *id).map(|row| row.message(client)))
            .collect(),
    )
}
pub(crate) fn scan(client: &Client, peer: &Peer) -> Option<Vec<Message>> {
    let remote = REMOTE.get()?.lock().unwrap_or_else(|e| e.into_inner());
    Some(
        remote
            .rows
            .values()
            .rev()
            .filter(|row| row.folder == folder(peer))
            .map(|row| row.message(client))
            .collect(),
    )
}
/// Hold a selected remote body so a test can revoke its authorization
/// after receiving data but before all remaining records have arrived.
pub(crate) async fn wait_for_read(id: i32) -> Result<(), String> {
    let path = REMOTE
        .get()
        .ok_or("Missing fixture")?
        .lock()
        .map_err(error)?
        .path
        .parent()
        .ok_or("Missing fixture root")?
        .join("tdmp-hold");
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while tokio::fs::read_to_string(&path)
            .await
            .is_ok_and(|v| v == id.to_string())
        {
            let reached = path.with_file_name("tdmp-reached");
            if !reached.exists() {
                std::fs::write(&reached, id.to_string()).unwrap();
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
    })
    .await
    .map_err(error)
}
pub(crate) fn read(peer: &Peer, message: &Message) -> Option<Result<Vec<u8>, String>> {
    let remote = REMOTE.get()?.lock().unwrap_or_else(|e| e.into_inner());
    Some((|| {
        let row = remote
            .lookup(peer, message.id())
            .ok_or("Fixture object missing")?;
        if !matches!(message.media(), Some(grammers_client::types::Media::Document(d)) if d.id()==row.document)
        {
            return Err("Fixture object replaced".into());
        }
        std::fs::read(remote.file(row.document)).map_err(error)
    })())
}

pub(crate) async fn after_acceptance() {
    let path = {
        let remote = REMOTE.get().unwrap().lock().unwrap();
        if !matches!(
            remote.fault.as_str(),
            "cancel_after_accept" | "exit_after_accept"
        ) {
            return;
        }
        remote.path.join("accepted")
    };
    std::fs::write(path, b"accepted").unwrap();
    std::future::pending::<()>().await;
}

pub(crate) fn publish(
    client: &Client,
    peer: &Peer,
    name: String,
    caption: String,
    mime: String,
    random: i64,
    bytes: Vec<u8>,
) -> Result<Message, String> {
    let mut r = REMOTE
        .get()
        .ok_or("Missing fixture")?
        .lock()
        .map_err(error)?;
    if (r.fault == "wait_part" && caption == "TDMP1_PART")
        || (r.fault == "wait_manifest" && caption == "TDMP1")
    {
        return Err("SLOWMODE_WAIT_600".into());
    }
    if random != 0 {
        if let Some(row) = r.rows.values().find(|row| row.random == random) {
            return Ok(row.message(client));
        }
    }
    r.next += 1;
    let id = r.next;
    let row = Row {
        id,
        folder: folder(peer),
        document: i64::from(id) + 1000,
        name,
        caption,
        mime,
        size: bytes.len(),
        random,
        raw_message: None,
    };
    std::fs::write(r.file(row.document), bytes).map_err(error)?;
    let reply = row.message(client);
    let mut row = row;
    if r.fault == "swapped_after_receipt" && id == 1 && row.caption == "TDMP1_PART" {
        let mut bytes = std::fs::read(r.file(row.document)).map_err(error)?;
        bytes[0] ^= 1;
        row.document += 10000;
        std::fs::write(r.file(row.document), bytes).map_err(error)?;
    }
    r.events
        .push(json!({"event":"publish","id":id,"caption":row.caption}));
    r.rows.insert(id, row);
    r.save()?;
    if r.fault == "lost_reply" || (r.fault == "lost_manifest_reply" && reply.text() == "TDMP1") {
        return Err("Synthetic Telegram reply was lost".into());
    }
    Ok(reply)
}
pub(crate) fn after_commit(index: usize) -> Result<(), String> {
    if let Some(r) = REMOTE.get() {
        if index == 0 && r.lock().map_err(error)?.fault == "interrupt" {
            return Err("Synthetic part interruption".into());
        }
    }
    Ok(())
}
pub(crate) fn forward(
    client: &Client,
    source: &Peer,
    target: &Peer,
    ids: &[i32],
) -> Option<Vec<Option<Message>>> {
    let mut r = REMOTE.get()?.lock().unwrap_or_else(|e| e.into_inner());
    let rows = ids
        .iter()
        .map(|id| {
            let mut row = r.lookup(source, *id)?.clone();
            r.next += 1;
            row.id = r.next;
            row.folder = folder(target);
            row.random = 0;
            let reply = row.message(client);
            r.events
                .push(json!({"event":"forward","id":row.id,"source":id}));
            r.rows.insert(row.id, row);
            Some(reply)
        })
        .collect();
    r.save().expect("Synthetic Telegram index");
    Some(rows)
}
pub(crate) fn delete(peer: &Peer, ids: &[i32]) -> Option<Result<(), String>> {
    let mut r = REMOTE.get()?.lock().unwrap_or_else(|e| e.into_inner());
    Some((|| {
        for &id in ids {
            let row = r.lookup(peer, id).ok_or("Unexpected synthetic deletion")?;
            if row.caption == "TDMP1_PART" && r.fault == "delete_slice" {
                return Err("Synthetic slice deletion interrupted".into());
            }
            r.events.push(json!({"event":"delete","id":id}));
            r.rows.remove(&id);
            r.save()?;
        }
        Ok(())
    })())
}
impl Driver {
    async fn start_multipart(
        &mut self,
        app: &tauri::AppHandle,
        root: &std::path::Path,
    ) -> Result<Value, String> {
        let session = workspace::open_session(root).map_err(error)?;
        workspace::register_session(root, &session)?;
        let account = AccountGuard::open(root, Some("101"))?;
        let state = app.state::<TelegramState>();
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
        let path = self.root.join("synthetic-telegram");
        std::fs::create_dir_all(&path).map_err(error)?;
        let mut r: Remote = match std::fs::read(path.join("state.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(error)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Remote::default(),
            Err(e) => return Err(error(e)),
        };
        r.path = path;
        REMOTE.set(Mutex::new(r)).map_err(|_| "Already started")?;
        let database = app.state::<DbConnection>().inner().clone();
        crate::db::switch_database(&database, &crate::db::init_db_at(root)?)?;
        app.manage(crate::transfer_engine::TransferEngine::initialize(
            app.clone(),
        )?);
        let folder_ids = [None, Some(10), Some(11)];
        let folders = folder_ids
            .iter()
            .map(|id| crate::api_catalog::Folder {
                id: *id,
                name: id.map_or("Saved Messages".into(), |n| format!("Folder {n}")),
            })
            .collect();
        crate::api_catalog::seed(account.owner, folders, vec![], true);
        for id in folder_ids {
            crate::api_catalog::invalidate_scope(&account, id, &[]);
        }
        let bind = || std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(error);
        let listener = bind()?;
        let rest = listener.local_addr().map_err(error)?;
        let telegram = Arc::new(state.inner().clone());
        let server = crate::api_routes::serve(
            listener,
            crate::api_routes::ApiServerParts {
                telegram: telegram.clone(),
                key_hash: Some(crate::commands::api_settings::hash_key("multipart-fixture")),
                cache_dirs: crate::api_routes::CacheDirs {
                    account_root: root.into(),
                    thumbnail_dir: root.join("thumbnails"),
                    preview_dir: root.join("previews"),
                },
                bandwidth: self.bandwidth.clone(),
                network: self.network.clone(),
                database: database.clone(),
            },
        )
        .map_err(error)?;
        self.servers.push((server.handle(), tokio::spawn(server)));
        let listener = bind()?;
        let dav = listener.local_addr().map_err(error)?;
        let token = "b".repeat(64);
        let fs = crate::webdav::TelegramDavFs::new(
            telegram,
            self.bandwidth.clone(),
            self.network.clone(),
            true,
            root.join("dav-staging"),
            root.into(),
        );
        let server = crate::webdav::serve(
            listener,
            fs,
            crate::commands::webdav_settings::hash_token(&token),
        )
        .map_err(error)?;
        self.servers.push((server.handle(), tokio::spawn(server)));
        Ok(
            json!({"root":root,"rest":format!("http://{rest}/api/v1/files"),"dav":format!("http://{dav}/dav/{token}/")}),
        )
    }
    pub(super) async fn multipart_fixture(&mut self, request: Value) -> Result<Value, String> {
        let root = self.profile_root(&json!({"integrationProfile":true}))?;
        let app = self.sync_app()?.handle().clone();
        let action = text(&request, "action")?;
        if action == "prepare" {
            return self.start_multipart(&app, &root).await;
        }
        let remote = REMOTE.get().ok_or("Missing fixture")?;
        let folder = request["folder"].as_i64();
        let id = request["id"].as_i64().unwrap_or(-1) as i32;
        let target = request["target"].as_i64();
        remote.lock().map_err(error)?.fault = request["fault"].as_str().unwrap_or("").into();
        let prompt = request["prompt"]
            .as_str()
            .map(|s| self.crypto.stage_prompt_secret(s.as_bytes()).map_err(error))
            .transpose()?;
        let owner = Some("101".to_string());
        match action {
            "saved_history" => {
                // Present the same Telegram messages to both real listing paths.
                let mut remote = remote.lock().map_err(error)?;
                for value in request["rows"].as_array().ok_or("Expected history")? {
                    let raw = super::saved_links::telegram_message(value)?;
                    let id = raw.id();
                    remote.rows.insert(
                        id,
                        Row {
                            id,
                            raw_message: Some(Box::new(raw)),
                            ..Row::default()
                        },
                    );
                }
                Ok(json!(true))
            }
            "cached_files" => Ok(json!(
                crate::commands::cmd_get_cached_files(folder, owner, app.clone()).await?
            )),
            "read_events" => Ok(json!(std::mem::take(
                &mut remote.lock().map_err(error)?.reads
            ))),
            "clock" => {
                super::flood_wait::set_clock(request["now"].as_i64().ok_or("Expected clock")?);
                Ok(json!(true))
            }
            "encryption" => Ok(json!(
                crate::crypto_commands::cmd_get_file_encryption_info(
                    app.clone(),
                    id,
                    folder,
                    owner,
                    app.state(),
                    app.state()
                )
                .await?
            )),
            "cancel_download" => Ok(json!(
                fs::cmd_cancel_transfer("multipart-download".into(), app.clone(), app.state())
                    .await?
            )),
            "download" => {
                let revoke = request["revoke"].as_str();
                let request = fs::DownloadFileRequest {
                    expected_identity: None,
                    expected_protection: request["expectedProtection"].as_str().map(str::to_owned),
                    owner_id: owner,
                    message_id: id,
                    folder_id: folder,
                    save_path: self
                        .root
                        .join("download.bin")
                        .to_string_lossy()
                        .into_owned(),
                    transfer_id: Some("multipart-download".into()),
                    prompt_token: prompt,
                    collision_policy: serde_json::from_value(json!(request["policy"]
                        .as_str()
                        .unwrap_or("replace")))
                    .map_err(error)?,
                };
                let transfer = fs::cmd_download_file(
                    request,
                    app.clone(),
                    app.state(),
                    app.state(),
                    app.state(),
                    app.state(),
                    app.state(),
                );
                let saved = if let Some(revoke) = revoke {
                    tokio::pin!(transfer);
                    let reached = self.root.join("tdmp-reached");
                    tokio::select! {
                        result=&mut transfer=>return Err(format!("Transfer did not reach held read: {result:?}")),
                        _=async {while !reached.exists(){tokio::time::sleep(std::time::Duration::from_millis(20)).await;}}=>{}
                    }
                    if revoke == "sibling_wait" {
                        let owner = AccountGuard::open(&root, Some("101"))?;
                        let wait = crate::commands::flood::Wait::from_error(
                            &super::flood_wait::rpc("FLOOD_PREMIUM_WAIT_7200"),
                        )
                        .unwrap();
                        app.state::<TelegramState>()
                            .record_wait(&owner, crate::commands::flood::Operation::Download, wait)
                            .await?;
                        std::fs::remove_file(self.root.join("tdmp-hold")).map_err(error)?;
                    } else if revoke == "lock" {
                        self.crypto.lock();
                    } else {
                        fs::cmd_cancel_transfer(
                            "multipart-download".into(),
                            app.clone(),
                            app.state(),
                        )
                        .await?;
                    }
                    tokio::time::timeout(std::time::Duration::from_secs(3), transfer)
                        .await
                        .map_err(|_| "Transfer waited for a stalled remote after revocation")??
                } else {
                    transfer.await?
                };
                serde_json::from_str(&saved).map_err(error)
            }
            "export" => {
                if app.try_state::<crate::file_export::ExportJobs>().is_none() {
                    app.manage(crate::file_export::ExportJobs::default());
                }
                let dir = self.root.join("exports");
                std::fs::create_dir_all(&dir).map_err(error)?;
                let path = crate::file_export::cmd_export_selected_files(
                    app.clone(),
                    "101".into(),
                    uuid::Uuid::new_v4().to_string(),
                    vec![workspace::store::file_key(folder, id.into())],
                    dir,
                    request["consent"].as_bool(),
                    prompt.map(Into::into),
                )
                .await?;
                let verified = crate::file_export::cmd_verify_file_export(path.clone()).await?;
                Ok(json!({"path":path,"verified":verified}))
            }
            "copy" => Ok(json!(
                crate::multipart::cmd_copy_multipart(
                    app.clone(),
                    "101".into(),
                    folder,
                    target,
                    id,
                    prompt.map(Into::into)
                )
                .await?
            )),
            "stream" | "stream_info" => {
                use crate::commands::streaming::{cmd_get_stream_info, StreamConfig};
                if action == "stream" {
                    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(error)?;
                    let port = listener.local_addr().map_err(error)?.port();
                    let config = StreamConfig {
                        token: crate::generate_stream_token().into(),
                        port,
                    };
                    let server = crate::server::start_server_with_listener(
                        crate::server::StreamContext {
                            token: config.token.clone(),
                            state: Arc::new(app.state::<TelegramState>().inner().clone()),
                            crypto_state: self.crypto.clone(),
                            db_pool: app.state::<DbConnection>().inner().clone(),
                            network: self.network.clone(),
                            bandwidth: self.bandwidth.clone(),
                            transcode_manager: Arc::new(crate::transcode::TranscodeManager::new(
                                root.join("streaming"),
                            )),
                            account_root: root.clone(),
                        },
                        listener,
                    )
                    .map_err(error)?;
                    self.servers.push((server.handle(), tokio::spawn(server)));
                    app.manage(config);
                }
                let info = cmd_get_stream_info(app.state(), app.state());
                Ok(
                    json!({"token":info.token,"credential":info.operation_token,"url":format!("http://127.0.0.1:{}",app.state::<StreamConfig>().port)}),
                )
            }
            "pending" => Ok(json!(
                crate::multipart::cmd_pending_multipart(app, text(&request, "owner")?.to_string())
                    .await?
            )),
            "snapshot" => {
                let r = remote.lock().map_err(error)?;
                Ok(json!({"rows":r.rows.values().collect::<Vec<_>>(),"events":r.events}))
            }
            "inject" => {
                let client = app
                    .state::<TelegramState>()
                    .client
                    .lock()
                    .await
                    .clone()
                    .ok_or("No client")?;
                let peer = Peer::User(user(folder.unwrap_or(101)));
                let bytes = std::fs::read(child(&self.root, text(&request, "data_path")?)?)
                    .map_err(error)?;
                let m = publish(
                    &client,
                    &peer,
                    text(&request, "name")?.into(),
                    text(&request, "caption")?.into(),
                    text(&request, "mime")?.into(),
                    0,
                    bytes,
                )?;
                crate::file_inventory::changed(
                    &AccountGuard::open(&root, Some("101"))?,
                    folder,
                    &[m.id()],
                )?;
                Ok(json!(m.id()))
            }
            "replace" => {
                let mut r = remote.lock().map_err(error)?;
                let mut row = r.rows.get(&id).cloned().ok_or("Missing object")?;
                row.document += 10000;
                let bytes = std::fs::read(child(&self.root, text(&request, "data_path")?)?)
                    .map_err(error)?;
                row.size = bytes.len();
                std::fs::write(r.file(row.document), bytes).map_err(error)?;
                r.rows.insert(id, row);
                r.save()?;
                Ok(json!(true))
            }
            "upload" => {
                let path = child(&self.root, text(&request, "path")?)?
                    .to_string_lossy()
                    .into_owned();
                let mode = request["mode"]
                    .as_str()
                    .unwrap_or(if request["encrypted"] == true {
                        "vault"
                    } else {
                        "standard"
                    });
                let pending = fs::cmd_upload_file(
                    path,
                    folder,
                    request["id"].as_str().map(str::to_owned),
                    Some(mode.into()),
                    prompt.map(Into::into),
                    Some(false),
                    None,
                    None,
                    app.clone(),
                    app.state(),
                    app.state(),
                    app.state(),
                    app.state(),
                    app.state(),
                    owner,
                    None,
                );
                let result = if request["fault"] == "cancel_after_accept" {
                    tokio::pin!(pending);
                    let accepted = self.root.join("synthetic-telegram/accepted");
                    tokio::select! {
                        result=&mut pending => return Err(format!("Upload left before acceptance: {result:?}")),
                        _=async {while !accepted.exists(){tokio::time::sleep(std::time::Duration::from_millis(10)).await;}}=>{}
                    }
                    fs::cmd_cancel_transfer(
                        text(&request, "id")?.to_owned(),
                        app.clone(),
                        app.state(),
                    )
                    .await?;
                    pending.await?
                } else {
                    pending.await?
                };
                Ok(json!(result.parse::<i32>().map_err(error)?))
            }
            "list" => Ok(json!(
                fs::cmd_get_files(
                    folder,
                    None,
                    Some(true),
                    owner,
                    app.clone(),
                    app.state(),
                    app.state()
                )
                .await?
            )),
            "move" => Ok(json!(
                fs::cmd_move_files(
                    vec![id],
                    folder,
                    target,
                    app.state(),
                    app.state(),
                    app.clone(),
                    owner
                )
                .await?
            )),
            "delete" => Ok(json!(
                fs::cmd_delete_file(id, folder, app.state(), app.state(), app.clone(), owner)
                    .await?
            )),
            _ => Err("Unknown multipart action".into()),
        }
    }
}
