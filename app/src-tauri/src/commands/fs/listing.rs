//! Telegram inventory, protected metadata, folder scans and search.

use crate::commands::flood::Operation;
use crate::commands::utils::{map_error, media_size, resolve_peer};
use crate::crypto::envelope::header::EnvelopeHeader;
use crate::crypto::policy;
use crate::crypto::registry::{EncryptedFileRecord, EncryptedFileState};
use crate::crypto::secret::SecretKey;
use crate::db::DbConnection;
use crate::models::{FileMetadata, FolderMetadata};
use crate::TelegramState;
use grammers_client::types::{Media, Peer};
use grammers_tl_types as tl;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use tauri::{Emitter, Manager, State};

use super::{file_mutation_account, folder_client, initialize_tdenc2_decryptor, FOLDER_OPERATIONS};

#[derive(Deserialize)]
pub(super) struct DecodedProtectedFileMetadata {
    pub(super) schema_version: u16,
    pub(super) original_name: String,
    pub(super) mime_type: String,
    #[serde(default)]
    pub(super) sync_path: Option<String>,
}

/// Shared by folder/search hydration and the download credential picker. An
/// open vault is only a candidate. Authenticate this document's header before
/// exposing any protected metadata, even when it contains no encrypted name.
pub(crate) struct EnvelopeAccess {
    pub state: &'static str,
    metadata: Option<DecodedProtectedFileMetadata>,
}

impl EnvelopeAccess {
    fn unavailable(state: &'static str) -> Self {
        Self {
            state,
            metadata: None,
        }
    }

    pub(crate) fn inspect(info: &EncryptedFileRecord, vault_key: Option<&SecretKey>) -> Self {
        if info.envelope_version != policy::FORMAT_VERSION {
            return Self::unavailable("encrypted_unsupported_version");
        }
        let Some(key) = vault_key.filter(|_| {
            matches!(
                info.protection_mode.as_str(),
                "vault" | "vault_and_passphrase"
            )
        }) else {
            return Self::unavailable("encrypted_locked");
        };
        let Some(header) = info.header_blob.as_deref() else {
            return Self::unavailable("encrypted_verifying");
        };
        let Ok(reader) = initialize_tdenc2_decryptor(header, Some(key), None) else {
            // A mismatch and an authentication failure cannot be distinguished.
            return Self::unavailable("encrypted_key_missing");
        };
        let metadata = if info.metadata_protected {
            let Ok(metadata) = DecodedProtectedFileMetadata::decode(reader.metadata_plaintext())
            else {
                return Self::unavailable("encrypted_metadata_invalid");
            };
            Some(metadata)
        } else {
            None
        };
        Self {
            state: "encrypted_unlocked",
            metadata,
        }
    }
}

impl DecodedProtectedFileMetadata {
    pub(super) fn decode(bytes: &[u8]) -> Result<Self, String> {
        let invalid = || "[ENCRYPTED_METADATA_INVALID] Encrypted metadata is invalid".to_string();
        let metadata: Self = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        if metadata.schema_version != 1
            || metadata.original_name.is_empty()
            || metadata.mime_type.is_empty()
        {
            return Err(invalid());
        }
        Ok(metadata)
    }
}

/// Only explicit format errors justify a damaged-file notice. Network delays,
/// RPC waits and local cache failures do not prove anything about integrity.
fn probe_failure_state(error: &str) -> &'static str {
    if error.starts_with("[UnsupportedVersion]")
        || error == "[HeaderInvalid] Unsupported cipher suite"
    {
        "encrypted_unsupported_version"
    } else if error.starts_with("[HeaderInvalid]")
        || error.starts_with("[SizeOverflow]")
        || error == "Invalid encrypted header length"
        || error == "Encrypted envelope length does not match Telegram media size"
        || error == "Encrypted file has no supported unlock slot"
    {
        "encrypted_corrupt"
    } else {
        "encrypted_verifying"
    }
}

pub(crate) fn header_access_error(error: String) -> String {
    // Keep account and Telegram wait markers intact for their callers.
    if error.starts_with("ACCOUNT_")
        || error.starts_with("[ACCOUNT_")
        || error.starts_with("MULTIPART_")
        || crate::commands::flood::Wait::parse(&error).is_some()
    {
        return error;
    }
    match probe_failure_state(&error) {
        "encrypted_corrupt" => "[ENCRYPTED_HEADER_INVALID] Invalid encrypted header",
        "encrypted_unsupported_version" => {
            "[ENCRYPTED_UNSUPPORTED_VERSION] Unsupported encrypted file version"
        }
        _ => "[ENCRYPTED_HEADER_PENDING] Encrypted header is temporarily unavailable",
    }
    .into()
}

/// What Folder Sync needs to place a protected file it has no record of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProtectedSyncMetadata {
    /// `None` when the file was not uploaded by Folder Sync.
    pub sync_path: Option<String>,
    pub plaintext_size: u64,
    pub authenticated: bool,
}

/// Only authenticated metadata may establish the absence of a sync path.
/// File-passphrase-only documents cannot have been authored by Folder Sync.
pub(crate) fn protected_sync_metadata(
    header: &[u8],
    vault_key: &SecretKey,
) -> Result<ProtectedSyncMetadata, String> {
    let parsed = EnvelopeHeader::parse(header).map_err(|error| error.to_string())?;
    let plaintext_size = parsed.core.total_plaintext_length;
    if protection_mode_from_header(&parsed)? == "passphrase" {
        return Ok(ProtectedSyncMetadata {
            sync_path: None,
            plaintext_size,
            authenticated: false,
        });
    }
    let reader = initialize_tdenc2_decryptor(header, Some(vault_key), None).map_err(|_| {
        "[WRONG_KEY_OR_CORRUPT] Verify the original vault before syncing this folder".to_string()
    })?;
    let sync_path = if parsed.core.encrypted_metadata_length == 0 {
        None
    } else {
        DecodedProtectedFileMetadata::decode(reader.metadata_plaintext())?.sync_path
    };
    Ok(ProtectedSyncMetadata {
        sync_path,
        plaintext_size,
        authenticated: true,
    })
}

pub(crate) fn protection_mode_from_header(header: &EnvelopeHeader) -> Result<&'static str, String> {
    let has_vault = header
        .key_slots
        .iter()
        .any(|slot| slot.kind == policy::SlotKind::Vault as u8);
    let has_passphrase = header
        .key_slots
        .iter()
        .any(|slot| slot.kind == policy::SlotKind::Passphrase as u8);
    match (has_vault, has_passphrase) {
        (true, true) => Ok("vault_and_passphrase"),
        (true, false) => Ok("vault"),
        (false, true) => Ok("passphrase"),
        (false, false) => Err("Encrypted file has no supported unlock slot".to_string()),
    }
}

pub(super) fn registry_record_from_header(
    folder_id: Option<i64>,
    message_id: i32,
    remote_name: String,
    ciphertext_size: u64,
    header_bytes: Vec<u8>,
    reconciliation_state: &str,
) -> Result<EncryptedFileRecord, String> {
    let header = EnvelopeHeader::parse(&header_bytes).map_err(|error| error.to_string())?;
    let expected_size = crate::crypto::envelope::length::calculate_ciphertext_length(
        header.core.total_plaintext_length,
        header.core.chunk_size,
        header.core.header_length,
    )
    .map_err(|error| error.to_string())?;
    if expected_size != ciphertext_size {
        return Err("Encrypted envelope length does not match Telegram media size".to_string());
    }
    let protection_mode = protection_mode_from_header(&header)?.to_string();
    let header_sha256 = Sha256::digest(&header_bytes).to_vec();
    Ok(EncryptedFileRecord {
        folder_key: folder_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| "home".to_string()),
        message_id,
        file_uuid: header.core.file_uuid.to_vec(),
        envelope_version: header.core.format_version,
        cipher_suite: header.core.cipher_suite,
        ciphertext_size,
        plaintext_size: Some(header.core.total_plaintext_length),
        remote_name,
        key_profile_id: Some(protection_mode.clone()),
        protection_mode,
        metadata_protected: header.core.encrypted_metadata_length > 0,
        header_blob: Some(header_bytes),
        header_sha256: Some(header_sha256),
        record_state: EncryptedFileState::Active,
        reconciliation_state: reconciliation_state.to_string(),
        created_at: crate::app_time::unix_seconds(),
        last_verified_at: None,
    })
}

pub(crate) async fn probe_tdenc2_header(
    account: &crate::workspace::AccountGuard,
    client: &grammers_client::Client,
    media: &Media,
) -> Result<Vec<u8>, String> {
    #[cfg(feature = "native-e2e")]
    if let Some(result) = crate::native_e2e::encrypted_moves::probe(media).await {
        return result;
    }
    let mut download = client
        .iter_download(media)
        .chunk_size(policy::MAX_HEADER_LENGTH as i32);
    let mut probe = crate::workspace::envelope_cache::HeaderProbe::default();
    loop {
        account.validate()?;
        let chunk =
            download.next().await.map_err(map_error)?.ok_or_else(|| {
                "Encrypted envelope ended before its header was complete".to_string()
            })?;
        account.validate()?;
        if let Some(header) = probe.push(&chunk)? {
            return Ok(header);
        }
    }
}

/// Invoked only on a document-bound cache miss. A Telegram wait stops more
/// network probes without hiding already verified rows elsewhere in the scan.
pub(crate) async fn probe_view_header(
    account: &crate::workspace::AccountGuard,
    client: &grammers_client::Client,
    media: &Media,
    state: &TelegramState,
) -> Result<Vec<u8>, String> {
    state
        .wait_for_operation(account, Operation::Download, "", false)
        .await?;
    let result = probe_tdenc2_header(account, client, media).await;
    state
        .finish_operation(account, Operation::Download, result)
        .await
}

pub(super) async fn resolve_remote_envelope_with_probe(
    account: &crate::workspace::AccountGuard,
    folder_id: Option<i64>,
    message_id: i32,
    media: &Media,
    caption: &str,
    probe: impl std::future::Future<Output = Result<Vec<u8>, String>>,
) -> Result<Option<EncryptedFileRecord>, String> {
    use crate::workspace::envelope_cache;
    account.validate()?;
    let Media::Document(document) = media else {
        return Ok(None);
    };
    if !envelope_cache::suspected_envelope(document.name(), caption) {
        return Ok(None);
    }
    let identity = envelope_cache::RemoteEnvelopeIdentity {
        owner: account.owner,
        folder: folder_id,
        message: message_id,
        document: document.id(),
        ciphertext_size: media_size(media),
    };
    let header = envelope_cache::resolve(account, &identity, probe).await?;
    registry_record_from_header(
        folder_id,
        message_id,
        document.name().to_string(),
        identity.ciphertext_size,
        header,
        "owner_document_bound",
    )
    .map(Some)
}

pub(crate) const HEADER_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(desktop)]
const LISTING_HEADER_DEFERRED: &str =
    "Encrypted metadata is temporarily unavailable; open the file or refresh to retry";

/// A first scan after upgrading must not wait forever for an encrypted file's
/// media datacenter. Limit both one probe and the total network wait per scan.
/// The owned cache is checked before this future is polled, so cached headers
/// remain usable even after the network budget has been spent.
#[cfg(desktop)]
struct ListingHeaderBudget {
    remaining: std::time::Duration,
    per_file: std::time::Duration,
}

#[cfg(desktop)]
impl Default for ListingHeaderBudget {
    fn default() -> Self {
        Self {
            remaining: std::time::Duration::from_secs(15),
            per_file: HEADER_PROBE_TIMEOUT,
        }
    }
}

#[cfg(desktop)]
impl ListingHeaderBudget {
    async fn probe(
        &mut self,
        fetch: impl std::future::Future<Output = Result<Vec<u8>, String>>,
    ) -> Result<Vec<u8>, String> {
        if self.remaining.is_zero() {
            return Err(LISTING_HEADER_DEFERRED.into());
        }
        let started = tokio::time::Instant::now();
        let result = tokio::time::timeout(self.per_file.min(self.remaining), fetch).await;
        self.remaining = self.remaining.saturating_sub(started.elapsed());
        result.map_err(|_| LISTING_HEADER_DEFERRED.to_string())?
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderLoadResult {
    pub owner_id: String,
    pub folder_id: Option<i64>,
    pub request_id: String,
    pub complete: bool,
    pub files: Vec<FileMetadata>,
}

impl FolderLoadResult {
    fn incomplete(
        account: &crate::workspace::AccountGuard,
        folder_id: Option<i64>,
        request_id: &str,
    ) -> Self {
        Self {
            owner_id: account.owner.to_string(),
            folder_id,
            request_id: request_id.into(),
            complete: false,
            files: Vec::new(),
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct FolderLoadPayload {
    owner_id: String,
    folder_id: Option<i64>,
    request_id: String,
    files: Vec<FileMetadata>,
}

async fn finalize_folder_scan(
    publication: &crate::file_inventory::Publication,
    crypto: &crate::crypto::state::CryptoState,
    folder_id: Option<i64>,
    request_id: &str,
    files: Vec<FileMetadata>,
    complete: bool,
    database: DbConnection,
) -> Result<FolderLoadResult, String> {
    let account = &publication.account;
    publication.ticket.validate(account)?;
    if !complete {
        return Ok(FolderLoadResult::incomplete(account, folder_id, request_id));
    }
    crate::commands::file_inventory::complete_inventory_scan(
        database,
        crate::commands::file_inventory::folder_key(folder_id),
        request_id.into(),
        Some(publication.clone()),
    )
    .await?;
    crate::workspace::complete_scan(publication, folder_id, request_id).await?;
    publication.output(crypto, &files, || {
        Ok(FolderLoadResult {
            owner_id: account.owner.to_string(),
            folder_id,
            request_id: request_id.into(),
            complete: true,
            files: files.clone(),
        })
    })
}

struct FolderChunkPublisher<'a> {
    app: &'a tauri::AppHandle,
    publication: &'a crate::file_inventory::Publication,
    crypto: &'a crate::crypto::state::CryptoState,
    peer: &'a Peer,
    folder_id: Option<i64>,
    request_id: &'a str,
    database: &'a DbConnection,
}

impl FolderChunkPublisher<'_> {
    async fn publish(&self, files: Vec<FileMetadata>) -> Result<Vec<FileMetadata>, String> {
        crate::workspace::record_chunk(self.publication, &files, self.peer, self.request_id)
            .await?;
        crate::commands::file_inventory::upsert_inventory_chunk(
            self.database.clone(),
            crate::commands::file_inventory::folder_key(self.folder_id),
            self.request_id.into(),
            files.clone(),
            Some(self.publication.clone()),
        )
        .await?;
        self.publication.output(self.crypto, &files, || {
            let _ = self.app.emit(
                "folder-load-chunk",
                FolderLoadPayload {
                    owner_id: self.publication.account.owner.to_string(),
                    folder_id: self.folder_id,
                    request_id: self.request_id.into(),
                    files: files.clone(),
                },
            );
            Ok(files.clone())
        })
    }
}

pub(crate) struct InventoryMetadataReader<'a> {
    pub account: &'a crate::workspace::AccountGuard,
    pub client: &'a grammers_client::Client,
    state: &'a TelegramState,
    pub folder: Option<i64>,
    pub vault_key: Option<&'a SecretKey>,
    #[cfg(desktop)]
    header_budget: ListingHeaderBudget,
}
impl<'a> InventoryMetadataReader<'a> {
    pub(crate) fn new(
        account: &'a crate::workspace::AccountGuard,
        client: &'a grammers_client::Client,
        state: &'a TelegramState,
        folder: Option<i64>,
        vault_key: Option<&'a SecretKey>,
    ) -> Self {
        Self {
            account,
            client,
            state,
            folder,
            vault_key,
            #[cfg(desktop)]
            header_budget: ListingHeaderBudget::default(),
        }
    }
    pub(crate) async fn envelope(
        &mut self,
        id: i32,
        media: &Media,
        caption: &str,
    ) -> Result<Option<EncryptedFileRecord>, String> {
        crate::multipart::presentation::require_ordinary(media, caption)?;
        let probe = probe_view_header(self.account, self.client, media, self.state);
        #[cfg(desktop)]
        let probe = self.header_budget.probe(probe);
        resolve_remote_envelope_with_probe(self.account, self.folder, id, media, caption, probe)
            .await
    }

    pub(crate) async fn read(
        &mut self,
        msg: &grammers_client::types::Message,
        flags: (bool, bool),
    ) -> Result<Option<FileMetadata>, String> {
        use crate::multipart::{kind, presentation::metadata, Kind};
        let workspace_account = self.account;
        let client = self.client;
        let folder_id = self.folder;
        let vault_key = self.vault_key;
        match kind(msg) {
            Kind::Slice => return Ok(None),
            Kind::Manifest => {
                let item = metadata(
                    self.account,
                    client,
                    self.state,
                    folder_id,
                    msg,
                    vault_key,
                    flags,
                )
                .await;
                self.account.validate()?;
                return Ok(Some(item));
            }
            Kind::Ordinary => {}
        }
        let (is_favorite, is_pinned) = flags;
        workspace_account.validate()?;
        if let Some(doc) = msg.media() {
            let declared_size = media_size(&doc);
            let (mut name, mut size, mut mime, mut ext, remote_document_name) = match &doc {
                Media::Document(d) => {
                    let doc_name = d.name().to_string();
                    // Prefer the message caption (set by rename via EditMessage) over the
                    // document's built-in filename attribute, so renames persist across refreshes.
                    let caption = msg.text();
                    let display_name = if caption.is_empty() {
                        doc_name.clone()
                    } else {
                        caption.to_string()
                    };
                    let m = d.mime_type().map(|s| s.to_string());
                    // Extension always from the original document name for correct file-type icon
                    let e = std::path::Path::new(&doc_name)
                        .extension()
                        .map(|os| os.to_str().unwrap_or("").to_string());
                    (display_name, declared_size, m, e, doc_name)
                }
                Media::Photo(_) => (
                    "Photo.jpg".to_string(),
                    declared_size,
                    Some("image/jpeg".into()),
                    Some("jpg".into()),
                    "Photo.jpg".to_string(),
                ),
                _ => ("Unknown".to_string(), 0, None, None, "Unknown".to_string()),
            };
            let file_id_i64 = msg.id() as i64;
            let msg_id_i32 = msg.id();
            let suspected_tdenc2 = name == "TDENC2"
                || remote_document_name
                    .to_ascii_lowercase()
                    .ends_with(".tdenc");
            let envelope_result = self.envelope(msg_id_i32, &doc, msg.text()).await;
            let (encrypted_record, access) = match envelope_result {
                Ok(Some(record)) => {
                    let access = EnvelopeAccess::inspect(&record, vault_key);
                    (Some(record), access)
                }
                Ok(None) if suspected_tdenc2 => {
                    (None, EnvelopeAccess::unavailable("encrypted_verifying"))
                }
                Ok(None) => (None, EnvelopeAccess::unavailable("plain")),
                Err(error) => {
                    workspace_account.validate()?;
                    let state = probe_failure_state(&error);
                    log::warn!("Encrypted header unavailable during file listing: {state}");
                    (None, EnvelopeAccess::unavailable(state))
                }
            };
            let enc_state = access.state;
            if let Some(info) = encrypted_record.as_ref() {
                if let Some(plaintext_size) = info.plaintext_size {
                    size = plaintext_size;
                }
                if info.metadata_protected {
                    if let Some(metadata) = access.metadata {
                        name = metadata.original_name;
                        mime = Some(metadata.mime_type);
                        ext = std::path::Path::new(&name)
                            .extension()
                            .and_then(|value| value.to_str())
                            .map(str::to_string);
                    } else {
                        name = "Encrypted file".to_string();
                        mime = Some("application/octet-stream".to_string());
                        ext = None;
                    }
                } else if !info.remote_name.is_empty() && name == "TDENC2" {
                    name = info.remote_name.clone();
                }
                if enc_state == "encrypted_unlocked" {
                    if let (Media::Document(doc), Some(key)) = (&doc, vault_key) {
                        if let Some(alias) = crate::workspace::encrypted_alias::read(
                            workspace_account,
                            doc.id(),
                            info,
                            key,
                        )
                        .await?
                        {
                            ext = std::path::Path::new(&alias)
                                .extension()
                                .and_then(|e| e.to_str())
                                .map(str::to_owned);
                            name = alias;
                        }
                    }
                }
            } else if suspected_tdenc2 {
                name = "Encrypted file".to_string();
                mime = Some("application/octet-stream".to_string());
                ext = None;
            }
            Ok(Some(FileMetadata {
                is_multipart: false,
                part_count: None,
                id: file_id_i64,
                document_id: crate::workspace::content_hash::plaintext_document_id(
                    &doc,
                    msg.text(),
                ),
                folder_id,
                name,
                size,
                mime_type: mime,
                file_ext: ext,
                created_at: msg.date().to_string(),
                icon_type: "file".into(),
                encryption_state: enc_state.to_string(),
                is_favorite,
                is_pinned,
            }))
        } else {
            Ok(None)
        }
    }
}

#[tauri::command]
pub async fn cmd_get_files(
    folder_id: Option<i64>,
    request_id: Option<String>,
    force_poll: Option<bool>,
    owner_id: Option<String>,
    app_handle: tauri::AppHandle,
    state: State<'_, TelegramState>,
    crypto_state: State<'_, crate::crypto::state::CryptoState>,
) -> Result<FolderLoadResult, String> {
    let db_pool = app_handle.state::<DbConnection>();
    let root = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?;
    let workspace_account = crate::workspace::AccountGuard::open(&root, owner_id.as_deref())?;
    let scan_started_at = std::time::Instant::now();
    let request_id = match request_id {
        Some(request_id) if !request_id.trim().is_empty() && request_id.len() <= 128 => request_id,
        Some(_) => return Err("A valid file-load request identifier is required".to_string()),
        None => format!("legacy-{}", crate::app_time::unix_nanos()),
    };
    let inventory_key = crate::commands::file_inventory::folder_key(folder_id);
    let registration_key = format!("{}:{inventory_key}", workspace_account.owner);
    let active_file_loads = state.active_file_loads.clone();
    active_file_loads
        .write()
        .await
        .insert(registration_key.clone(), request_id.clone());

    // Keep the nested listing future out of the WebView dispatcher stack.
    // Await it in this task so cancellation and request cleanup stay coupled.
    let result = Box::pin(async {
        let client_opt = { state.client.lock().await.clone() };
        workspace_account.validate()?;
        let client = match client_opt {
            Some(client) => client,
            None => {
                let mut active = active_file_loads.write().await;
                if active
                    .get(&registration_key)
                    .is_some_and(|current| current == &request_id)
                {
                    active.remove(&registration_key);
                }
                return Err("Client not connected".to_string());
            }
        };

        state
            .wait_for_operation(&workspace_account, Operation::General, "", false)
            .await?;
        workspace_account.validate_client(&client).await?;
        let activity_flags =
            crate::commands::file_activity::folder_flags(&workspace_account, folder_id).await?;

        let peer = match resolve_peer(&client, folder_id, &state.peer_cache).await {
            Ok(peer) => peer,
            Err(error) => {
                let mut active = active_file_loads.write().await;
                if active
                    .get(&registration_key)
                    .is_some_and(|current| current == &request_id)
                {
                    active.remove(&registration_key);
                }
                return Err(error);
            }
        };
        let credential = crypto_state.current_credential().ok();
        let (vault_session, vault_key) = match credential {
            Some((session, key)) => (Some(session), Some(key)),
            None => (None, None),
        };
        workspace_account.validate()?;

        let listing = crate::file_inventory::messages_refresh(
            &workspace_account,
            state.inner(),
            folder_id,
            force_poll.unwrap_or(false),
        )
        .await?;
        let publication = crate::file_inventory::Publication {
            account: workspace_account.clone(),
            ticket: listing.ticket,
            credential: vault_session,
        };
        let publisher = FolderChunkPublisher {
            app: &app_handle,
            publication: &publication,
            crypto: crypto_state.inner(),
            peer: &peer,
            folder_id,
            request_id: &request_id,
            database: db_pool.inner(),
        };
        let mut msgs = listing.rows.iter();
        let mut last_msg_id: Option<i32> = None;
        let mut file_count = 0usize;
        let mut scan_complete = listing.complete;
        const FILE_CHUNK_SIZE: usize = 50;
        const FILE_CHUNK_MAX_LATENCY: std::time::Duration = std::time::Duration::from_millis(400);

        let mut chunk = Vec::new();
        let mut all_files = Vec::new();
        let mut last_chunk_emitted = std::time::Instant::now();
        let mut metadata_reader = InventoryMetadataReader::new(
            &workspace_account,
            &client,
            state.inner(),
            folder_id,
            vault_key.as_ref(),
        );

        loop {
            let next_message = msgs.next();
            let Some(msg) = next_message else {
                break;
            };
            workspace_account.validate()?;

            if active_file_loads
                .read()
                .await
                .get(&registration_key)
                .is_none_or(|current| current != &request_id)
            {
                log::info!(
                    "Cancelled stale file scan request {} for folder {} after {:?}",
                    request_id,
                    inventory_key,
                    scan_started_at.elapsed()
                );
                return Ok(FolderLoadResult::incomplete(
                    &workspace_account,
                    folder_id,
                    &request_id,
                ));
            }

            // Prevent infinite loop if API returns same message ID
            let current_msg_id = msg.id();
            if let Some(last_id) = last_msg_id {
                if current_msg_id == last_id {
                    scan_complete = false;
                    break;
                }
            }
            last_msg_id = Some(current_msg_id);

            if let Some(file) = metadata_reader
                .read(
                    msg,
                    activity_flags
                        .get(&msg.id())
                        .copied()
                        .unwrap_or((false, false)),
                )
                .await?
            {
                chunk.push(file);
                file_count += 1;

                if chunk.len() >= FILE_CHUNK_SIZE
                    || last_chunk_emitted.elapsed() >= FILE_CHUNK_MAX_LATENCY
                {
                    let active = active_file_loads.read().await;
                    if active
                        .get(&registration_key)
                        .is_none_or(|current| current != &request_id)
                    {
                        return Ok(FolderLoadResult::incomplete(
                            &workspace_account,
                            folder_id,
                            &request_id,
                        ));
                    }
                    all_files.extend(publisher.publish(std::mem::take(&mut chunk)).await?);
                    drop(active);
                    last_chunk_emitted = std::time::Instant::now();
                }
            }
        }

        if !chunk.is_empty() {
            let active = active_file_loads.read().await;
            if active
                .get(&registration_key)
                .is_none_or(|current| current != &request_id)
            {
                return Ok(FolderLoadResult::incomplete(
                    &workspace_account,
                    folder_id,
                    &request_id,
                ));
            }
            all_files.extend(publisher.publish(std::mem::take(&mut chunk)).await?);
            drop(active);
        }

        // Hold the generation write lock across finalization. A newer request can
        // neither register nor persist its first chunk while this scan prunes rows.
        let active = active_file_loads.write().await;
        let request_is_current = active
            .get(&registration_key)
            .is_some_and(|current| current == &request_id);
        let response = finalize_folder_scan(
            &publication,
            crypto_state.inner(),
            folder_id,
            &request_id,
            all_files,
            request_is_current && scan_complete,
            db_pool.inner().clone(),
        )
        .await?;
        drop(active);
        log::info!(
            "File scan request {} for folder {} completed with {} files in {:?} (complete={})",
            request_id,
            inventory_key,
            file_count,
            scan_started_at.elapsed(),
            scan_complete
        );

        Ok(response)
    })
    .await;
    // Every exit (including a persistence error) retires only this request.
    let mut active = active_file_loads.write().await;
    if active
        .get(&registration_key)
        .is_some_and(|current| current == &request_id)
    {
        active.remove(&registration_key);
    }
    drop(active);
    state
        .finish_operation(&workspace_account, Operation::General, result)
        .await
}

#[tauri::command]
pub async fn cmd_search_global(
    query: String,
    owner_id: Option<String>,
    app_handle: tauri::AppHandle,
    _state: State<'_, TelegramState>,
) -> Result<Vec<FileMetadata>, String> {
    let reply = crate::commands::search::with_app(
        app_handle,
        owner_id.as_deref(),
        crate::local_search::Query {
            query,
            limit: Some(512),
            ..Default::default()
        },
    )
    .await?;
    Ok(reply.files.into_iter().map(|row| row.file).collect())
}

#[tauri::command]
pub async fn cmd_scan_folders(
    app: tauri::AppHandle,
    owner_id: Option<String>,
    state: State<'_, TelegramState>,
    db_pool: State<'_, DbConnection>,
) -> Result<Vec<FolderMetadata>, String> {
    Box::pin(scan_folders(app, owner_id, state, db_pool)).await
}

async fn scan_folders(
    app: tauri::AppHandle,
    owner_id: Option<String>,
    state: State<'_, TelegramState>,
    db_pool: State<'_, DbConnection>,
) -> Result<Vec<FolderMetadata>, String> {
    let scan_started_at = std::time::Instant::now();
    let account = file_mutation_account(&app, owner_id.as_deref())?;
    let _lock = FOLDER_OPERATIONS.lock().await;
    let client = folder_client(&state, &account).await?;
    let layout_scope = Some((account.root.clone(), Some(account.owner)));
    let scope_for_known = layout_scope.clone();
    let known_account = account.clone();
    let known_folder_ids = crate::db::with_connection(db_pool.inner().clone(), move |connection| {
        known_account.validate()?;
        crate::commands::folder_groups::prepare_layout(connection, scope_for_known.as_ref())?;
        let mut statement = connection
            .prepare("SELECT channel_id FROM folder_metadata")
            .map_err(|error| error.to_string())?;
        let mut ids = HashSet::new();
        while statement.next().map_err(|error| error.to_string())? == sqlite::State::Row {
            ids.insert(
                statement
                    .read::<i64, _>(0)
                    .map_err(|error| error.to_string())?,
            );
        }
        Ok(ids)
    })
    .await?;

    let mut folders = Vec::new();
    let mut dialogs = client.iter_dialogs();
    let mut legacy_candidates = Vec::new();
    let dialog_stream = async_stream::try_stream! {
        while let Some(dialog) = dialogs.next().await.map_err(|error| error.to_string())? {
            yield dialog;
        }
    };

    log::info!("Starting Folder Scan...");

    let cache_len = crate::commands::utils::scan_peer_snapshot(
        &state.peer_cache,
        dialog_stream,
        |dialog| {
            let cached_peer = match &dialog.peer {
                Peer::Channel(channel) => Some((channel.raw.id, dialog.peer.clone())),
                Peer::User(user) => Some((user.raw.id(), dialog.peer.clone())),
                _ => None,
            };
            match &dialog.peer {
                Peer::Channel(c) => {
                    let id = c.raw.id;

                    let name = c.raw.title.clone();
                    let access_hash = c.raw.access_hash.unwrap_or(0);

                    log::debug!("[SCAN] Processing Channel: '{}' (ID: {})", name, id);

                    // Strategy 1: Title
                    if name.to_lowercase().contains("[td]") {
                        log::info!(" -> MATCH via Title: {}", name);
                        let display_name = name
                            .replace(" [TD]", "")
                            .replace(" [td]", "")
                            .replace("[TD]", "")
                            .replace("[td]", "")
                            .trim()
                            .to_string();
                        let username = c.raw.username.clone();
                        let is_public = username.is_some();
                        folders.push(FolderMetadata {
                            id,
                            name: display_name,
                            parent_id: None,
                            username,
                            is_public,
                            group_id: None,
                            display_order: 0,
                        });
                        return cached_peer;
                    }

                    // A channel already verified and persisted by a previous scan
                    // does not need another GetFullChannel network round trip just
                    // because it uses the legacy About marker.
                    if known_folder_ids.contains(&id) {
                        let username = c.raw.username.clone();
                        folders.push(FolderMetadata {
                            id,
                            name,
                            parent_id: None,
                            is_public: username.is_some(),
                            username,
                            group_id: None,
                            display_order: 0,
                        });
                        return cached_peer;
                    }

                    // Strategy 2: About. Unknown legacy candidates are checked in
                    // a small bounded batch after dialog enumeration.
                    if c.raw.creator {
                        legacy_candidates.push((id, access_hash, name, c.raw.username.clone()));
                    }
                }
                Peer::User(u) => {
                    log::debug!("[SCAN] Cached User Peer: {}", u.raw.id());
                }
                peer => {
                    log::debug!("[SCAN] Skipped Peer: {:?}", peer);
                }
            }
            cached_peer
        },
        &account,
    )
    .await?;

    use futures::stream::{self, StreamExt};
    let legacy_results = stream::iter(legacy_candidates.into_iter().map(
        |(id, access_hash, name, username)| {
            let client = client.clone();
            async move {
                let channel = tl::enums::InputChannel::Channel(tl::types::InputChannel {
                    channel_id: id,
                    access_hash,
                });
                match client
                    .invoke(&tl::functions::channels::GetFullChannel { channel })
                    .await
                {
                    Ok(tl::enums::messages::ChatFull::Full(full)) => {
                        let is_drive_folder = matches!(
                            full.full_chat,
                            tl::enums::ChatFull::Full(ref details)
                                if details.about.contains("[telegram-drive-folder]")
                        );
                        if is_drive_folder {
                            log::info!(" -> MATCH via About: {}", name);
                            Some(FolderMetadata {
                                id,
                                name,
                                parent_id: None,
                                is_public: username.is_some(),
                                username,
                                group_id: None,
                                display_order: 0,
                            })
                        } else {
                            None
                        }
                    }
                    Err(error) => {
                        log::warn!(" -> Failed to get full info: {}", error);
                        None
                    }
                }
            }
        },
    ))
    .buffer_unordered(2)
    .collect::<Vec<_>>()
    .await;
    folders.extend(legacy_results.into_iter().flatten());

    log::info!(
        "Scan complete. Found {} folders. Peer cache size: {}. Elapsed: {:?}.",
        folders.len(),
        cache_len,
        scan_started_at.elapsed()
    );

    let catalog_account = account.clone();
    // Enrich folders via the local DB
    let enriched = crate::db::with_connection(db_pool.inner().clone(), move |conn| {
        account.validate()?;
        crate::commands::folder_groups::prepare_layout(conn, layout_scope.as_ref())?;
        crate::commands::folder_groups::get_enriched_folders_internal(conn, folders)
    })
    .await?;
    crate::commands::search::verified_catalog(&catalog_account, &enriched)?;
    Ok(enriched)
}
