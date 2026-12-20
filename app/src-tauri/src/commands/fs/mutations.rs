//! Account-scoped message renames, moves and deletions.

use crate::commands::utils::resolve_peer;
use crate::crypto::{
    registry::{self, EncryptedFileRecord},
    state::CryptoState,
};
use crate::db::DbConnection;
use crate::workspace::{
    encrypted_alias,
    envelope_cache::RemoteEnvelopeIdentity,
    remote_changes::{self, Change},
    store::Store,
    AccountGuard,
};
use crate::TelegramState;
use grammers_client::types::Media;
use grammers_client::{
    types::{Message, Peer},
    Client,
};
use grammers_tl_types as tl;
use tauri::{Manager, State};

use super::resolve_remote_envelope;

pub(super) fn file_mutation_account(
    app: &tauri::AppHandle,
    expected: Option<&str>,
) -> Result<crate::workspace::AccountGuard, String> {
    if let Some(account) = crate::workspace::operation_account()? {
        if expected.is_some_and(|owner| owner != account.owner.to_string()) {
            return Err(
                "ACCOUNT_CHANGED: The file operation belongs to a different account".into(),
            );
        }
        return Ok(account);
    }
    let root = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    crate::workspace::AccountGuard::open(&root, expected)
}

pub(crate) async fn mutation_messages(
    client: &Client,
    peer: &Peer,
    ids: &[i32],
) -> Result<Vec<Option<Message>>, String> {
    #[cfg(feature = "native-e2e")]
    if let Some(found) = crate::native_e2e::encrypted_moves::lookup(client, peer, ids)
        .or_else(|| crate::native_e2e::multipart::lookup(client, peer, ids))
    {
        return Ok(found);
    }
    client
        .get_messages_by_id(peer, ids)
        .await
        .map_err(crate::commands::utils::map_error)
}
pub(crate) async fn forward(
    client: &Client,
    source: &Peer,
    target: &Peer,
    ids: &[i32],
) -> Result<Vec<Option<Message>>, String> {
    #[cfg(feature = "native-e2e")]
    if let Some(replies) = crate::native_e2e::encrypted_moves::forward(client, source, target, ids)
        .or_else(|| crate::native_e2e::multipart::forward(client, source, target, ids))
    {
        return Ok(replies);
    }
    client
        .forward_messages(target, ids, source)
        .await
        .map_err(|error| format!("Forward failed: {error}"))
}
pub(crate) async fn delete_original(
    client: &Client,
    source: &Peer,
    ids: &[i32],
) -> Result<(), String> {
    #[cfg(feature = "native-e2e")]
    if let Some(reply) = crate::native_e2e::encrypted_moves::delete(source, ids)
        .or_else(|| crate::native_e2e::multipart::delete(source, ids))
    {
        return reply;
    }
    client
        .delete_messages(source, ids)
        .await
        .map(|_| ())
        .map_err(|error| format!("Delete original failed: {error}"))
}

enum RenameKind {
    Caption,
    Alias,
}

async fn rename_remote(
    account: &crate::workspace::AccountGuard,
    state: &TelegramState,
    folder_id: Option<i64>,
    message_id: i32,
    new_name: &str,
    crypto: &CryptoState,
    local_only: Option<bool>,
) -> Result<RenameKind, String> {
    if crate::multipart::classify(new_name, new_name) != crate::multipart::Kind::Ordinary {
        return Err(crate::multipart::presentation::UNAVAILABLE.into());
    }
    #[cfg(feature = "native-e2e")]
    if local_only != Some(true)
        && crate::api_catalog::fixture_mutation(account, folder_id, message_id, Some(new_name))?
    {
        return Ok(RenameKind::Caption);
    }
    let client = state
        .client
        .lock()
        .await
        .clone()
        .ok_or("Client not connected")?;
    account.validate_client(&client).await?;
    let peer = resolve_peer(&client, folder_id, &state.peer_cache).await?;
    account.validate()?;
    let messages = mutation_messages(&client, &peer, &[message_id]).await?;
    let message = messages
        .first()
        .and_then(Option::as_ref)
        .ok_or("The file was not found; refresh the folder")?;
    if let Some(media) = message.media() {
        if let Some(record) = resolve_remote_envelope(
            account,
            &client,
            folder_id,
            message_id,
            &media,
            message.text(),
        )
        .await?
        {
            let Media::Document(document) = media else {
                return Err("Missing encrypted document".into());
            };
            if local_only == Some(false) {
                return Err("The file is now protected; refresh the folder".into());
            }
            encrypted_alias::set(account, crypto, document.id(), &record, new_name).await?;
            return Ok(RenameKind::Alias);
        }
    }
    // The UI marked this as a private name. Even if Telegram replaced
    // the document since the dialog opened, never send it as a caption.
    if local_only == Some(true) {
        return Err("The protected document changed; refresh the folder".into());
    }
    let input_peer = match &peer {
        Peer::User(u) => {
            let (id, access_hash) = match &u.raw {
                tl::enums::User::User(usr) => (usr.id, usr.access_hash.unwrap_or(0)),
                tl::enums::User::Empty(usr) => (usr.id, 0),
            };
            tl::enums::InputPeer::User(tl::types::InputPeerUser {
                user_id: id,
                access_hash,
            })
        }
        Peer::Channel(c) => tl::enums::InputPeer::Channel(tl::types::InputPeerChannel {
            channel_id: c.raw.id,
            access_hash: c.raw.access_hash.ok_or("No access hash for channel")?,
        }),
        _ => return Err("Unsupported peer type".to_string()),
    };

    account.validate()?;
    client
        .invoke(&tl::functions::messages::EditMessage {
            peer: input_peer,
            id: message_id,
            no_webpage: false,
            invert_media: false,
            message: Some(new_name.to_owned()),
            media: None,
            reply_markup: None,
            entities: None,
            schedule_date: None,
            quick_reply_shortcut_id: None,
            schedule_repeat_period: None,
        })
        .await
        .map_err(|e| format!("Failed to rename file: {}", e))?;

    Ok(RenameKind::Caption)
}

#[tauri::command]
pub async fn cmd_rename_file(
    message_id: i32,
    folder_id: Option<i64>,
    new_name: String,
    state: State<'_, TelegramState>,
    local_only: Option<bool>,
    app: tauri::AppHandle,
    owner_id: Option<String>,
) -> Result<bool, String> {
    let account = file_mutation_account(&app, owner_id.as_deref())?;
    if matches!(
        rename_remote(
            &account,
            state.inner(),
            folder_id,
            message_id,
            &new_name,
            app.state::<CryptoState>().inner(),
            local_only
        )
        .await?,
        RenameKind::Alias
    ) {
        return Ok(true);
    }
    if let Err(error) = crate::workspace::remote_changes::record_and_invalidate(
        &account,
        vec![crate::workspace::remote_changes::Change::Rename {
            folder: folder_id,
            message: message_id,
            name: new_name,
        }],
    )
    .await
    {
        log::warn!("Remote rename succeeded but its account cache could not be updated: {error}");
    }
    account.validate()?;
    Ok(true)
}

async fn delete_remote(
    app: &tauri::AppHandle,
    account: &crate::workspace::AccountGuard,
    state: &TelegramState,
    folder_id: Option<i64>,
    message_id: i32,
) -> Result<(), String> {
    #[cfg(feature = "native-e2e")]
    if crate::api_catalog::fixture_mutation(account, folder_id, message_id, None)? {
        return Ok(());
    }
    let client = state
        .client
        .lock()
        .await
        .clone()
        .ok_or("Client not connected")?;
    account.validate_client(&client).await?;
    let peer = resolve_peer(&client, folder_id, &state.peer_cache).await?;
    account.validate()?;
    use crate::multipart::{self, Kind, Scope};
    let scope = Scope {
        account,
        telegram: state,
        lookup: crate::commands::flood::Operation::General,
        client: &client,
        peer: &peer,
        folder: folder_id,
    };
    let message = scope.messages(&[message_id]).await?.pop().flatten();
    if message
        .as_ref()
        .is_some_and(|m| multipart::kind(m) == Kind::Manifest)
        || multipart::deleting(account, folder_id, message_id)?
    {
        let crypto = app.try_state::<CryptoState>();
        return multipart::remove(&scope, message_id, crypto.as_deref()).await;
    }
    let message = message.ok_or("The file was not found; refresh the folder")?;
    if multipart::kind(&message) != Kind::Ordinary {
        return Err("MULTIPART_UNAVAILABLE".into());
    }
    account.validate()?;
    delete_original(&client, &peer, &[message_id]).await
}

#[tauri::command]
pub async fn cmd_delete_file(
    message_id: i32,
    folder_id: Option<i64>,
    state: State<'_, TelegramState>,
    _db_pool: State<'_, DbConnection>,
    app: tauri::AppHandle,
    owner_id: Option<String>,
) -> Result<bool, String> {
    let account = file_mutation_account(&app, owner_id.as_deref())?;
    delete_remote(&app, &account, state.inner(), folder_id, message_id).await?;
    if let Err(error) = crate::workspace::remote_changes::record_and_invalidate(
        &account,
        vec![crate::workspace::remote_changes::Change::Delete {
            folder: folder_id,
            message: message_id,
        }],
    )
    .await
    {
        log::warn!("Remote delete succeeded but its account cache could not be updated: {error}");
    }
    account.validate()?;
    Ok(true)
}

/// A successful forward RPC can still contain failed individual messages.
/// Source deletion is safe only after every requested copy has an identifier.
pub(crate) fn verify_forwarded_messages<T>(
    message_ids: &[i32],
    forwarded: &[Option<T>],
) -> Result<(), String> {
    if forwarded.len() != message_ids.len() || forwarded.iter().any(Option::is_none) {
        return Err("Some files were not copied; the originals were kept".to_string());
    }
    Ok(())
}

pub(crate) struct MoveFailure {
    pub code: &'static str,
    pub message: String,
}
impl MoveFailure {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl From<String> for MoveFailure {
    fn from(message: String) -> Self {
        Self::new("LOCAL_UPDATE_FAILED", message)
    }
}

struct MovePlan {
    changes: Vec<Change>,
    protected: Vec<(EncryptedFileRecord, i32)>,
}
impl MovePlan {
    /// The two databases commit separately. Failure in either leaves the
    /// source and all its recovery records intact. Never retry a forward here.
    async fn stage(
        self,
        account: &AccountGuard,
        db: &DbConnection,
        target: Option<i64>,
    ) -> Result<Self, String> {
        let guard = account.clone();
        let target = target
            .map(|id| id.to_string())
            .unwrap_or_else(|| "home".into());
        crate::db::with_connection(db.clone(), move |conn| {
            guard.validate()?;
            if !self.protected.is_empty() {
                registry::transaction(conn, || {
                    for (record, id) in &self.protected {
                        registry::ensure_source(conn, record)?;
                        registry::clone_entry_for_move(
                            conn,
                            &record.folder_key,
                            record.message_id,
                            &target,
                            *id,
                        )?;
                    }
                    guard.validate()
                })?;
            }
            let store = Store::open(&guard.root, guard.owner)?;
            store.transaction(|| {
                for change in &self.changes {
                    remote_changes::stage_move(&store, change)?;
                }
                guard.validate()
            })?;
            Ok(self)
        })
        .await
    }
    async fn complete(self, account: &AccountGuard, db: &DbConnection) -> Result<(), String> {
        remote_changes::record_and_invalidate(account, self.changes).await?;
        if !self.protected.is_empty() {
            let guard = account.clone();
            crate::db::with_connection(db.clone(), move |conn| {
                guard.validate()?;
                registry::transaction(conn, || {
                    for (record, _) in &self.protected {
                        registry::ensure_source(conn, record)?;
                        registry::delete_entry(conn, &record.folder_key, record.message_id)?;
                    }
                    guard.validate()
                })
            })
            .await?;
        }
        account.validate()
    }
}

fn same_file(left: &Message, right: &Message) -> bool {
    if left.text() != right.text() {
        return false;
    }
    match (left.media(), right.media()) {
        (Some(Media::Document(a)), Some(Media::Document(b))) => {
            a.id() != 0 && a.id() == b.id() && a.size() == b.size() && a.name() == b.name()
        }
        (Some(Media::Photo(a)), Some(Media::Photo(b))) => {
            a.id() != 0 && a.id() == b.id() && a.size() == b.size()
        }
        _ => false,
    }
}

/// Shared by desktop and the two REST move endpoints. The caller verifies
/// the connected client; only that captured client may delete source files.
pub(crate) async fn move_files(
    account: &AccountGuard,
    client: &Client,
    state: &TelegramState,
    db: &DbConnection,
    source: Option<i64>,
    target: Option<i64>,
    ids: &[i32],
) -> Result<(), MoveFailure> {
    account.validate()?;
    if source == target {
        return Ok(());
    }
    let mut seen = std::collections::HashSet::new();
    if ids.is_empty() || ids.iter().any(|id| *id <= 0 || !seen.insert(*id)) {
        return Err(MoveFailure::new(
            "INVALID_FILE_IDS",
            "Select distinct valid message IDs",
        ));
    }
    let src = resolve_peer(client, source, &state.peer_cache)
        .await
        .map_err(|e| MoveFailure::new("PEER_ERROR", e))?;
    account.validate()?;
    let dst = resolve_peer(client, target, &state.peer_cache)
        .await
        .map_err(|e| MoveFailure::new("PEER_ERROR", e))?;
    if src.id() == dst.id() {
        return Err(MoveFailure::new(
            "PEER_ERROR",
            "Choose a different destination",
        ));
    }
    let mut originals = Vec::new();
    for batch in ids.chunks(100) {
        account.validate()?;
        let messages = mutation_messages(client, &src, batch)
            .await
            .map_err(|e| MoveFailure::new("FETCH_ERROR", e))?;
        if batch.len() != messages.len() {
            return Err(MoveFailure::new("FETCH_ERROR", "Incomplete source lookup"));
        }
        for (id, msg) in batch.iter().zip(messages) {
            let msg = msg
                .filter(|m| m.id() == *id && m.peer_ref().id == src.id())
                .ok_or_else(|| {
                    MoveFailure::new("MESSAGE_NOT_FOUND", "Refresh the source folder")
                })?;
            let media = msg
                .media()
                .ok_or_else(|| MoveFailure::new("MESSAGE_NOT_FOUND", "File has no media"))?;
            let record = resolve_remote_envelope(account, client, source, *id, &media, msg.text())
                .await
                .map_err(|e| MoveFailure::new("ENCRYPTION_STATE_UNKNOWN", e))?;
            originals.push((msg, record));
        }
    }
    let mut plan = MovePlan {
        changes: Vec::new(),
        protected: Vec::new(),
    };
    seen.clear();
    let mut destinations = Vec::with_capacity(ids.len());
    for (batch, sources) in ids.chunks(100).zip(originals.chunks_mut(100)) {
        account.validate()?;
        let replies = forward(client, &src, &dst, batch).await;
        crate::file_inventory::changed(account, target, &[])?;
        let forwarded = replies.map_err(|e| MoveFailure::new("MOVE_FORWARD_FAILED", e))?;
        verify_forwarded_messages(batch, &forwarded)
            .map_err(|e| MoveFailure::new("MOVE_COPY_INCOMPLETE", e))?;
        for ((old, record), new) in sources.iter_mut().zip(forwarded.into_iter().flatten()) {
            if new.id() <= 0
                || !seen.insert(new.id())
                || new.peer_ref().id != dst.id()
                || !same_file(old, &new)
            {
                return Err(MoveFailure::new(
                    "MOVE_COPY_INCOMPLETE",
                    "Forwarded file identity changed; originals were kept",
                ));
            }
            let envelope = if let Some(record) = record.take() {
                let Some(Media::Document(doc)) = new.media() else {
                    return Err(MoveFailure::new(
                        "MOVE_COPY_INCOMPLETE",
                        "Missing protected document",
                    ));
                };
                let identity = RemoteEnvelopeIdentity {
                    owner: account.owner,
                    folder: target,
                    message: new.id(),
                    document: doc.id(),
                    ciphertext_size: record.ciphertext_size,
                };
                plan.protected.push((record, new.id()));
                Some(identity)
            } else {
                None
            };
            destinations.push(new.id());
            plan.changes.push(Change::Move {
                source,
                message: old.id(),
                target,
                new_message: new.id(),
                envelope,
            });
        }
    }
    let plan = plan.stage(account, db, target).await?;
    // A remote edit or deletion on either side may have raced the local
    // commits. Check every location before authorizing any deletion.
    for (peer, locations) in [(&src, ids), (&dst, destinations.as_slice())] {
        for (batch, sources) in locations.chunks(100).zip(originals.chunks(100)) {
            account.validate()?;
            let current = mutation_messages(client, peer, batch)
                .await
                .map_err(|e| MoveFailure::new("FETCH_ERROR", e))?;
            if current.len() != sources.len()
                || batch
                    .iter()
                    .zip(sources)
                    .zip(&current)
                    .any(|((id, (before, _)), after)| {
                        after.as_ref().is_none_or(|after| {
                            after.id() != *id
                                || after.peer_ref().id != peer.id()
                                || !same_file(before, after)
                        })
                    })
            {
                return Err(MoveFailure::new(
                    "MOVE_COPY_INCOMPLETE",
                    "A file changed during the move; originals were kept",
                ));
            }
        }
    }
    for batch in ids.chunks(100) {
        account.validate()?;
        if let Err(error) = delete_original(client, &src, batch).await {
            crate::file_inventory::changed(account, source, ids)?;
            return Err(MoveFailure::new("MOVE_DELETE_FAILED", error));
        }
    }
    // Telegram returns an update-counter delta, not per-message deletion
    // receipts. Never retire protected recovery records for a surviving file.
    if !plan.protected.is_empty() {
        for batch in ids.chunks(100) {
            account.validate()?;
            let survivors = mutation_messages(client, &src, batch)
                .await
                .map_err(|e| MoveFailure::new("MOVE_DELETE_FAILED", e))?;
            if survivors.len() != batch.len()
                || survivors.iter().flatten().any(|msg| msg.media().is_some())
            {
                crate::file_inventory::changed(account, source, ids)?;
                return Err(MoveFailure::new(
                    "MOVE_DELETE_FAILED",
                    "Original deletion is incomplete; both sets of recovery records were kept",
                ));
            }
        }
    }
    plan.complete(account, db).await?;
    Ok(())
}

#[tauri::command]
pub async fn cmd_move_files(
    message_ids: Vec<i32>,
    source_folder_id: Option<i64>,
    target_folder_id: Option<i64>,
    state: State<'_, TelegramState>,
    db_pool: State<'_, DbConnection>,
    app: tauri::AppHandle,
    owner_id: Option<String>,
) -> Result<bool, String> {
    let account = file_mutation_account(&app, owner_id.as_deref())?;
    if source_folder_id == target_folder_id {
        return Ok(true);
    }
    let client = state
        .client
        .lock()
        .await
        .clone()
        .ok_or("Client not connected")?;
    account.validate_client(&client).await?;
    #[cfg(desktop)]
    if let [id] = message_ids.as_slice() {
        let peer = resolve_peer(&client, source_folder_id, &state.peer_cache).await?;
        let message = mutation_messages(&client, &peer, &[*id])
            .await?
            .pop()
            .flatten();
        if message
            .as_ref()
            .is_some_and(|m| crate::multipart::kind(m) == crate::multipart::Kind::Manifest)
            || crate::multipart::deleting(&account, source_folder_id, *id)?
        {
            account.validate()?;
            crate::multipart::cmd_manage_multipart(
                app.clone(),
                account.owner.to_string(),
                source_folder_id,
                target_folder_id,
                *id,
                None,
                "move".into(),
            )
            .await?;
            return Ok(true);
        }
    }
    move_files(
        &account,
        &client,
        state.inner(),
        db_pool.inner(),
        source_folder_id,
        target_folder_id,
        &message_ids,
    )
    .await
    .map_err(|error| error.message)?;
    Ok(true)
}
