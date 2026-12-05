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
    types::{Message, Peer, PeerMap, User},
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
}

fn user(id: i64) -> User {
    User::from_raw(grammers_tl_types::types::UserEmpty { id }.into())
}
pub(crate) fn me() -> Option<User> {
    REMOTE.get().map(|_| user(101))
}
fn folder(peer: &Peer) -> Option<i64> {
    let id = peer.id().bare_id();
    (id != 101).then_some(id)
}

impl Remote {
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
        let mut raw=raw_inventory_row(&json!({"id":at.1,"documentId":document,"name":name,"caption":caption,"size":self.bytes.len()})).0;
        if let grammers_tl_types::enums::Message::Message(value) = &mut raw {
            value.peer_id = grammers_tl_types::types::PeerUser {
                user_id: at.0.unwrap_or(101),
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
                let at = (folder(peer), *id);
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
            let src = (folder(source), *id);
            let mut document = *r.rows.get(&src)?;
            if r.failure == "incomplete" {
                return None;
            }
            if r.failure == "changed" {
                document += 100;
            }
            r.next_id += 1;
            let dst = (folder(target), r.next_id);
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
            let src = (folder(peer), *id);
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
        for id in ids {
            r.rows.remove(&(folder(peer), *id));
        }
        Ok(())
    })())
}

impl Driver {
    pub(super) async fn encrypted_move_fixture(&mut self, request: Value) -> Result<Value, String> {
        let app = self.sync_app()?.handle().clone();
        let state = app.state::<TelegramState>();
        let database = app.state::<DbConnection>().inner().clone();
        let account = AccountGuard::open(&self.root, Some("101"))?;
        let at = (
            request["folder"].as_i64(),
            request["id"].as_i64().unwrap_or(1) as i32,
        );
        let action = text(&request, "action")?;
        if action == "prepare" {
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
            let header = envelope_cache::HeaderProbe::default()
                .push(&bytes)?
                .ok_or("Missing header")?;
            let r = Remote {
                account: account.clone(),
                bytes,
                header,
                rows: BTreeMap::from([((None, 1), 501), ((None, 2), 502)]),
                copies: BTreeMap::new(),
                deletes: 0,
                next_id: 9,
                failure: String::new(),
            };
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
                let row = fs::InventoryMetadataReader::new(&account, &client, at.0, None)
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
                let file = fs::InventoryMetadataReader::new(&account, &client, at.0, key.as_ref())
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
