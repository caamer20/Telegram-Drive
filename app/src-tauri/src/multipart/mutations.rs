//! Telegram cannot transact across messages. Commit receipts before destructive
//! RPCs, and verify absence before advancing to the next removal step.
use super::*;
use crate::{
    commands::{fs, utils::resolve_peer},
    crypto::{
        secret::{SecretBytes, SecretKey},
        state::CryptoState,
    },
    workspace::{
        remote_changes::{self, Change},
        store::{file_key, Store},
    },
    TelegramState,
};
use tauri::{AppHandle, Manager};
use tokio::sync::Mutex;

const REMOVE: &str = "tdmp-removal-v1";
const FORWARD: &str = "tdmp-forward-v1";
const UNTRUSTED:&str="MULTIPART_UNVERIFIED: No matching local publication receipt. Preserve the messages for standalone recovery.";
static MUTATION: Mutex<()> = Mutex::const_new(());

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Removal {
    source: Receipt,
    target: Option<Receipt>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Receipt {
    peer: i64,
    folder: Option<i64>,
    objects: Vec<Object>,
    digest: String,
}
impl Receipt {
    async fn trusted(scope: &Scope<'_>, id: i32) -> Result<Self, String> {
        let saved = trusted_publication(scope, id).await?.ok_or(UNTRUSTED)?;
        if !(3..=MAX_PARTS + 1).contains(&saved.objects.len())
            || saved.objects.last().is_none_or(|m| m.id != id)
            || !digest(&saved.remote_sha256)
        {
            return Err(UNTRUSTED.into());
        }
        Ok(Self {
            peer: scope.peer.id().bot_api_dialog_id(),
            folder: scope.folder,
            objects: saved.objects,
            digest: saved.remote_sha256,
        })
    }
    fn check(&self, resolved: &read::Resolved) -> Result<(), String> {
        if self.objects != resolved.objects || self.digest != resolved.remote_sha256 {
            return Err(UNTRUSTED.into());
        }
        Ok(())
    }
}
fn record<T: serde::de::DeserializeOwned>(
    a: &AccountGuard,
    kind: &str,
    key: &str,
) -> Result<Option<T>, String> {
    a.validate()?;
    Store::open(&a.root, a.owner)?.record(kind, key)
}
fn save<T: Serialize + serde::de::DeserializeOwned + PartialEq>(
    a: &AccountGuard,
    kind: &str,
    key: &str,
    value: &T,
) -> Result<(), String> {
    a.commit(|| {
        let db = Store::open(&a.root, a.owner)?;
        db.transaction(|| {
            db.put_record(kind, key, value)?;
            if db.record::<T>(kind, key)?.as_ref() != Some(value) {
                return Err("Multipart journal write failed".into());
            }
            Ok(())
        })
    })
}
pub(crate) fn deleting(a: &AccountGuard, folder: Option<i64>, id: i32) -> Result<bool, String> {
    Ok(record::<Removal>(a, REMOVE, &file_key(folder, id.into()))?.is_some())
}

// A valid reference must match the grouping UUID in the remote filename.
// Conservatively retain the whole set whenever another manifest claims the
// same group, even if that manifest is locked or malformed. The ordinary
// inventory can be truncated, so it cannot prove exclusive ownership.
async fn exclusive(scope: &Scope<'_>, uuid: &str, except: i32) -> Result<(), String> {
    let check = |m: &Message| -> Result<(), String> {
        if m.peer_ref().id != scope.peer.id() {
            return Err(INVALID.into());
        }
        if m.id() != except && kind(m) == Kind::Manifest {
            let Some(Media::Document(d)) = m.media() else {
                return Err(INVALID.into());
            };
            let group = d.name().split('.').next().unwrap_or_default();
            if !valid_uuid(group) || group == uuid {
                return Err("MULTIPART_SHARED: A second manifest may reference these slices. Originals retained.".into());
            }
        }
        Ok(())
    };
    scope.account.validate()?;
    #[cfg(feature = "native-e2e")]
    if let Some(rows) = crate::native_e2e::multipart::scan(scope.client, scope.peer) {
        for m in rows {
            check(&m)?;
        }
        return scope.account.validate();
    }
    let mut history = scope.client.iter_messages(scope.peer);
    while let Some(m) = history.next().await.map_err(|e| e.to_string())? {
        scope.account.validate()?;
        check(&m)?;
    }
    scope.account.validate()
}

struct Credentials<'a> {
    crypto: Option<&'a CryptoState>,
    key: Option<SecretKey>,
    session: Option<u64>,
    prompt: Option<SecretBytes>,
}
impl<'a> Credentials<'a> {
    fn capture(crypto: Option<&'a CryptoState>, prompt: Option<u64>) -> Result<Self, String> {
        let (session, key) = crypto.and_then(|s| s.current_credential().ok()).unzip();
        let prompt = prompt
            .map(|p| {
                crypto
                    .ok_or(INVALID)?
                    .consume_prompt_secret(p)
                    .map_err(|e| e.to_string())
            })
            .transpose()?;
        Ok(Self {
            crypto,
            key,
            session,
            prompt,
        })
    }
    fn validate(&self) -> Result<(), String> {
        if let (Some(s), Some(crypto)) = (self.session, self.crypto) {
            crypto.validate_session(s).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

async fn delete_checked(scope: &Scope<'_>, objects: &[Object]) -> Result<(), String> {
    for batch in objects.chunks(100) {
        let all: Vec<_> = batch.iter().map(|o| o.id).collect();
        let live = scope.messages(&all).await?;
        let mut ids = Vec::new();
        for (expected, msg) in batch.iter().zip(live) {
            if let Some(msg) = msg {
                if Object::of(&msg, scope)? != *expected {
                    return Err(INVALID.into());
                }
                ids.push(expected.id);
            }
        }
        if ids.is_empty() {
            continue;
        }
        scope.account.validate()?;
        fs::delete_original(scope.client, scope.peer, &ids).await?;
        crate::file_inventory::changed(scope.account, scope.folder, &ids)?;
        if scope.messages(&ids).await?.iter().any(Option::is_some) {
            return Err(
                "MULTIPART_INCOMPLETE: Retry removal to verify the surviving messages".into(),
            );
        }
    }
    Ok(())
}

async fn remove_locked(
    scope: &Scope<'_>,
    id: i32,
    credentials: &Credentials<'_>,
    target: Option<(&Scope<'_>, &Receipt)>,
) -> Result<(), String> {
    let key = file_key(scope.folder, id.into());
    let receipt = Receipt::trusted(scope, id).await?;
    let intent = record::<Removal>(scope.account, REMOVE, &key)?;
    if intent.as_ref().is_some_and(|saved| {
        saved.source != receipt || saved.target.as_ref() != target.map(|(_, receipt)| receipt)
    }) {
        return Err(UNTRUSTED.into());
    }
    let (manifest, slices) = receipt.objects.split_last().ok_or(INVALID)?;
    let uuid = manifest.name.split('.').next().ok_or(INVALID)?;
    if !valid_uuid(uuid) {
        return Err(INVALID.into());
    }
    if let Some(message) = scope.messages(&[id]).await?.pop().flatten() {
        let resolved = scope
            .resolve(
                &message,
                credentials.key.as_ref(),
                credentials.prompt.as_ref(),
            )
            .await?;
        receipt.check(&resolved)?;
        exclusive(scope, uuid, id).await?;
        scope.verify(&receipt.objects).await?;
        if let Some((dst, objects)) = target {
            dst.verify(&objects.objects).await?;
        }
        credentials.validate()?;
        if intent.is_none() {
            save(
                scope.account,
                REMOVE,
                &key,
                &Removal {
                    source: receipt.clone(),
                    target: target.map(|(_, r)| r.clone()),
                },
            )?;
        }
        delete_checked(scope, std::slice::from_ref(manifest)).await?;
    } else if intent.is_none() {
        return Err(UNTRUSTED.into());
    }
    // An absent manifest is never sufficient evidence by itself. Resume
    // only this matching, previously authorized journal and exact IDs.
    exclusive(scope, uuid, id).await?;
    if let Some((dst, objects)) = target {
        dst.verify(&objects.objects).await?;
    }
    credentials.validate()?;
    delete_checked(scope, slices).await?;
    if let Some((dst, receipt)) = target {
        remote_changes::record_and_invalidate(
            scope.account,
            vec![Change::Move {
                source: scope.folder,
                message: id,
                target: dst.folder,
                new_message: receipt.objects.last().ok_or(INVALID)?.id,
                envelope: None,
            }],
        )
        .await?;
    }
    scope.account.commit(|| {
        Store::open(&scope.account.root, scope.account.owner)?.remove_record(REMOVE, &key)
    })
}
pub(crate) async fn remove(
    scope: &Scope<'_>,
    id: i32,
    crypto: Option<&CryptoState>,
) -> Result<(), String> {
    let _guard = MUTATION.lock().await;
    remove_locked(scope, id, &Credentials::capture(crypto, None)?, None).await
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Relocation {
    source: Receipt,
    destination: i64,
    pending: bool,
    mapped: Vec<Object>,
}

async fn relocate(
    src: &Scope<'_>,
    dst: &Scope<'_>,
    id: i32,
    credentials: &Credentials<'_>,
    app: &AppHandle,
    moving: bool,
) -> Result<i32, String> {
    if src.peer.id() == dst.peer.id() {
        return Err("Choose a different destination".into());
    }
    // The source manifest may already be gone. Its journal pins both sets
    // of identities. Never repeat the forwards or convert a move into a
    // standalone delete just because one of the manifests disappeared.
    if let Some(pending) = record::<Removal>(src.account, REMOVE, &file_key(src.folder, id.into()))?
    {
        if !moving {
            return Err(UNTRUSTED.into());
        }
        let saved = pending.target.ok_or(UNTRUSTED)?;
        let target_id = saved.objects.last().ok_or(INVALID)?.id;
        if saved != Receipt::trusted(dst, target_id).await? {
            return Err(UNTRUSTED.into());
        }
        let current = dst
            .messages(&[target_id])
            .await?
            .pop()
            .flatten()
            .ok_or(INVALID)?;
        let verified = dst
            .resolve(
                &current,
                credentials.key.as_ref(),
                credentials.prompt.as_ref(),
            )
            .await?;
        saved.check(&verified)?;
        credentials.validate()?;
        remove_locked(src, id, credentials, Some((dst, &saved))).await?;
        return Ok(target_id);
    }
    let source = src.messages(&[id]).await?.pop().flatten().ok_or(INVALID)?;
    let resolved = src
        .resolve(
            &source,
            credentials.key.as_ref(),
            credentials.prompt.as_ref(),
        )
        .await?;
    resolved
        .verify_credentials(credentials.key.as_ref(), credentials.prompt.as_ref())
        .await?;
    let trusted = Receipt::trusted(src, id).await?;
    trusted.check(&resolved)?;
    let mut manifest = resolved.manifest.clone();
    if moving {
        exclusive(src, &manifest.file_uuid, id).await?;
    }
    let destination = dst.peer.id().bot_api_dialog_id();
    let operation = format!("relocate-{}-{id}-{destination}", trusted.peer);
    let mut intent = match record::<Relocation>(src.account, FORWARD, &operation)? {
        Some(saved) => {
            if saved.source != trusted
                || saved.destination != destination
                || saved.mapped.len() > manifest.parts.len()
            {
                return Err(UNTRUSTED.into());
            }
            if saved.pending {
                return Err("MULTIPART_UNCERTAIN: Inspect the target peer before recovering an interrupted forward".into());
            }
            dst.verify(&saved.mapped).await?;
            saved
        }
        None => {
            exclusive(dst, &manifest.file_uuid, 0).await?;
            Relocation {
                source: trusted,
                destination,
                pending: false,
                mapped: Vec::new(),
            }
        }
    };
    let slices = &resolved.objects[..manifest.parts.len()];
    for batch in slices[intent.mapped.len()..].chunks(100) {
        src.verify(batch).await?;
        credentials.validate()?;
        intent.pending = true;
        save(src.account, FORWARD, &operation, &intent)?;
        let ids: Vec<_> = batch.iter().map(|o| o.id).collect();
        let forwarded = fs::forward(src.client, src.peer, dst.peer, &ids).await?;
        fs::verify_forwarded_messages(&ids, &forwarded)?;
        for (old, msg) in batch.iter().zip(forwarded.into_iter().flatten()) {
            let new = Object::of(&msg, dst)?;
            if new.name != old.name || new.size != old.size || new.document != old.document {
                return Err(INVALID.into());
            }
            intent.mapped.push(new);
        }
        intent.pending = false;
        save(src.account, FORWARD, &operation, &intent)?;
    }
    for ((part, original), target) in manifest.parts.iter_mut().zip(slices).zip(&intent.mapped) {
        if original.document != target.document
            || original.name != target.name
            || original.size != target.size
        {
            return Err(INVALID.into());
        }
        part.message_id = target.id;
    }
    let writer = Writer {
        key: credentials.key.as_ref().filter(|_| resolved.needs_vault),
        prompt: credentials
            .prompt
            .as_ref()
            .filter(|_| resolved.needs_prompt),
        app,
        session: credentials.session.filter(|_| resolved.needs_vault),
    };
    src.verify(&resolved.objects).await?;
    dst.verify(&intent.mapped).await?;
    credentials.validate()?;
    let target = publish_manifest(dst, &manifest, &intent.mapped, &writer, &operation).await?;
    let new = dst
        .messages(&[target.id])
        .await?
        .pop()
        .flatten()
        .ok_or(INVALID)?;
    let verified = dst.resolve(&new, writer.key, writer.prompt).await?;
    let target_receipt = Receipt::trusted(dst, target.id).await?;
    target_receipt.check(&verified)?;
    if verified.manifest != manifest || verified.objects.last() != Some(&target) {
        return Err(INVALID.into());
    }
    crate::file_inventory::changed(src.account, dst.folder, &[target.id])?;
    if moving {
        remove_locked(src, id, credentials, Some((dst, &target_receipt))).await?;
    }
    src.account.validate()?;
    Ok(target.id)
}

#[tauri::command]
pub async fn cmd_copy_multipart(
    app: AppHandle,
    owner_id: String,
    source_folder_id: Option<i64>,
    target_folder_id: Option<i64>,
    message_id: i32,
    prompt_handle: Option<crate::crypto::prompt::PromptToken>,
) -> Result<i32, String> {
    cmd_manage_multipart(
        app,
        owner_id,
        source_folder_id,
        target_folder_id,
        message_id,
        prompt_handle,
        "copy".into(),
    )
    .await
}

#[tauri::command]
pub async fn cmd_manage_multipart(
    app: AppHandle,
    owner_id: String,
    source_folder_id: Option<i64>,
    target_folder_id: Option<i64>,
    message_id: i32,
    prompt_handle: Option<crate::crypto::prompt::PromptToken>,
    action: String,
) -> Result<i32, String> {
    let root = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let account = AccountGuard::open(&root, Some(&owner_id))?;
    let _guard = MUTATION.lock().await;
    let state = app.state::<TelegramState>();
    let crypto = app.state::<CryptoState>();
    let credentials = Credentials::capture(Some(&crypto), prompt_handle.map(|token| token.0))?;
    let client = state
        .client
        .lock()
        .await
        .clone()
        .ok_or("Client not connected")?;
    account.validate_client(&client).await?;
    let peer = resolve_peer(&client, source_folder_id, &state.peer_cache).await?;
    let src = Scope {
        account: &account,
        telegram: state.inner(),
        lookup: crate::commands::flood::Operation::General,
        client: &client,
        peer: &peer,
        folder: source_folder_id,
    };
    match action.as_str() {
        "delete" => {
            remove_locked(&src, message_id, &credentials, None).await?;
            remote_changes::record_and_invalidate(
                &account,
                vec![Change::Delete {
                    folder: source_folder_id,
                    message: message_id,
                }],
            )
            .await?;
            Ok(message_id)
        }
        "copy" | "move" => {
            let target = resolve_peer(&client, target_folder_id, &state.peer_cache).await?;
            let dst = Scope {
                peer: &target,
                lookup: crate::commands::flood::Operation::Upload(target_folder_id),
                folder: target_folder_id,
                ..src
            };
            relocate(&src, &dst, message_id, &credentials, &app, action == "move").await
        }
        _ => Err(INVALID.into()),
    }
}

#[derive(Serialize)]
pub struct PendingRemoval {
    action: &'static str,
    message_id: i32,
    source_folder_id: Option<i64>,
    target_folder_id: Option<i64>,
    target_message_id: Option<i32>,
}

/// Show only enough information to retry a journalled operation. No remote
/// names, encrypted metadata or caller-provided slice identifiers cross IPC.
#[tauri::command]
pub async fn cmd_pending_multipart(
    app: AppHandle,
    owner_id: String,
) -> Result<Vec<PendingRemoval>, String> {
    let root = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let account = AccountGuard::open(&root, Some(&owner_id))?;
    tauri::async_runtime::spawn_blocking(move || {
        let db = Store::open(&root, account.owner)?;
        let mut pending = Vec::new();
        for entry in db.records::<Removal>(REMOVE)? {
            let message_id = entry.source.objects.last().ok_or(INVALID)?.id;
            let source_folder_id = entry.source.folder;
            let target = entry.target.as_ref();
            pending.push(PendingRemoval {
                action: if target.is_some() { "move" } else { "delete" },
                message_id,
                source_folder_id,
                target_folder_id: target.and_then(|r| r.folder),
                target_message_id: target.and_then(|r| r.objects.last()).map(|m| m.id),
            });
        }
        account.validate()?;
        Ok(pending)
    })
    .await
    .map_err(|e| e.to_string())?
}
