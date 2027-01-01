//! Local uploads, protection options, cancellation and dropped paths.

use crate::bandwidth::{BandwidthManager, BandwidthReservation};
#[cfg(desktop)]
use crate::commands::content_upload::{Decision, Dedup, Source};
#[cfg(not(desktop))]
use crate::commands::utils::map_error;
use crate::commands::utils::resolve_peer;
use crate::crypto::policy;
use crate::crypto::registry::{upsert_encrypted_file, EncryptedFileRecord, EncryptedFileState};
use crate::db::DbConnection;
use crate::resumable_upload::{
    parts_unusable, session_key, ResumableUpload, SourceFingerprint, RESUMABLE_FROM_BYTES,
};
use crate::vpn_optimizer::{backoff_ms, NetworkConfig};
use crate::{upload_publication, TelegramState};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::sync::Arc;
use tauri::{Manager, State};

#[cfg(not(desktop))]
use super::prepare_file_message;
use super::{
    cancel_running_transfer, capture_transfer_account, cmd_upload_file_owned, emit_upload_event,
    prepare_video_upload_metadata, protected_metadata_bytes, protected_upload_stream_off_worker,
    recovered_upload_envelope, send_upload_stream, spawn_upload_progress,
    video_filename_caption_text, wait_for_telegram_cooldown, ProgressReader, ProtectedUploadStream,
    SentParts, TransferContext, UploadCancellation, UploadStreamSpec,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum UploadProtectionMode {
    Standard,
    Vault,
    Passphrase,
    VaultAndPassphrase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VideoUploadMode {
    File,
    Media,
}

impl VideoUploadMode {
    pub(super) fn parse(value: Option<&str>) -> Result<Self, String> {
        match value.unwrap_or("file") {
            "file" => Ok(Self::File),
            "media" => Ok(Self::Media),
            _ => Err("[POLICY_REJECTED] Unknown video upload mode".to_string()),
        }
    }
}

impl UploadProtectionMode {
    pub(super) fn parse(value: Option<&str>) -> Result<Self, String> {
        match value.unwrap_or("standard") {
            "standard" => Ok(Self::Standard),
            "vault" => Ok(Self::Vault),
            "passphrase" | "file_key" => Ok(Self::Passphrase),
            "vault_and_passphrase" => Ok(Self::VaultAndPassphrase),
            _ => Err("[POLICY_REJECTED] Unknown upload protection mode".to_string()),
        }
    }

    pub(super) fn needs_vault(self) -> bool {
        matches!(self, Self::Vault | Self::VaultAndPassphrase)
    }

    pub(super) fn needs_passphrase(self) -> bool {
        matches!(self, Self::Passphrase | Self::VaultAndPassphrase)
    }

    pub(super) fn registry_name(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Vault => "vault",
            Self::Passphrase => "passphrase",
            Self::VaultAndPassphrase => "vault_and_passphrase",
        }
    }
}

#[tauri::command]
pub async fn cmd_cancel_transfer(
    transfer_id: String,
    app: tauri::AppHandle,
    state: State<'_, TelegramState>,
) -> Result<bool, String> {
    cancel_running_transfer(transfer_id.clone(), state).await?;
    if let Ok(account) = capture_transfer_account(&app, &transfer_id, None).await {
        super::discard_interrupted_url(&transfer_id, &account)?;
    }
    Ok(true)
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct DroppedPathRejection {
    path: String,
    reason: &'static str,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct DroppedPathValidation {
    accepted: Vec<String>,
    rejected: Vec<DroppedPathRejection>,
}

async fn validate_dropped_paths(paths: Vec<String>) -> DroppedPathValidation {
    let mut accepted = Vec::new();
    let mut rejected = Vec::new();
    let mut seen = HashSet::new();

    for path in paths {
        if path.trim().is_empty() || !seen.insert(path.clone()) {
            continue;
        }

        let metadata = match tokio::fs::metadata(&path).await {
            Ok(metadata) => metadata,
            Err(error) => {
                let reason = if error.kind() == std::io::ErrorKind::NotFound {
                    "missing"
                } else {
                    "unreadable"
                };
                rejected.push(DroppedPathRejection { path, reason });
                continue;
            }
        };

        if metadata.is_dir() {
            rejected.push(DroppedPathRejection {
                path,
                reason: "directory",
            });
            continue;
        }
        if !metadata.is_file() {
            rejected.push(DroppedPathRejection {
                path,
                reason: "unsupported",
            });
            continue;
        }

        match tokio::fs::File::open(&path).await {
            Ok(_) => accepted.push(path),
            Err(_) => rejected.push(DroppedPathRejection {
                path,
                reason: "unreadable",
            }),
        }
    }

    DroppedPathValidation { accepted, rejected }
}

#[tauri::command]
pub async fn cmd_validate_dropped_paths(paths: Vec<String>) -> DroppedPathValidation {
    validate_dropped_paths(paths).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri injects the command state parameters individually.
pub async fn cmd_upload_file(
    path: String,
    folder_id: Option<i64>,
    transfer_id: Option<String>,
    protection_mode: Option<String>,
    prompt_token: Option<crate::crypto::prompt::PromptToken>,
    protect_metadata: Option<bool>,
    video_upload_mode: Option<String>,
    video_filename_caption: Option<bool>,
    app_handle: tauri::AppHandle,
    state: State<'_, TelegramState>,
    bw_state: State<'_, Arc<BandwidthManager>>,
    net_config: State<'_, std::sync::Arc<NetworkConfig>>,
    crypto_state: State<'_, crate::crypto::state::CryptoState>,
    db_pool: State<'_, DbConnection>,
    owner_id: Option<String>,
    dedup_mode: Option<String>,
) -> Result<String, String> {
    upload_local_file(
        LocalUpload {
            path,
            transfer_id,
            sync_path: None,
            options: UploadOptions {
                dedup_mode,
                folder_id,
                protection_mode,
                prompt_token: prompt_token.map(|token| token.0),
                protect_metadata,
                video_upload_mode,
                video_filename_caption,
            },
        },
        TransferContext {
            app_handle,
            state,
            bw_state,
            net_config,
            crypto_state,
            db_pool,
        },
        owner_id,
    )
    .await
}

pub(crate) struct UploadOptions {
    pub dedup_mode: Option<String>,
    pub folder_id: Option<i64>,
    pub protection_mode: Option<String>,
    pub prompt_token: Option<u64>,
    pub protect_metadata: Option<bool>,
    pub video_upload_mode: Option<String>,
    pub video_filename_caption: Option<bool>,
}

pub(crate) struct LocalUpload {
    pub path: String,
    pub transfer_id: Option<String>,
    pub sync_path: Option<String>,
    pub options: UploadOptions,
}

/// Upload a local file. `sync_path` is set by Folder Sync: the file's path
/// inside its mapped folder, kept in a protected file's encrypted metadata.
pub(crate) async fn upload_local_file(
    request: LocalUpload,
    context: TransferContext<'_>,
    owner_id: Option<String>,
) -> Result<String, String> {
    let account = capture_transfer_account(
        &context.app_handle,
        request.transfer_id.as_deref().unwrap_or_default(),
        owner_id.as_deref(),
    )
    .await?;
    let operation = crate::commands::flood::Operation::Upload(request.options.folder_id);
    let state = context.state.inner();
    let result = crate::workspace::with_operation_account(
        &account,
        Box::pin(cmd_upload_file_owned(request, context)),
    )
    .await;
    state.finish_operation(&account, operation, result).await
}

pub(super) async fn cmd_upload_file_inner(
    request: LocalUpload,
    context: TransferContext<'_>,
    admitted_upload: Option<BandwidthReservation>,
) -> Result<String, String> {
    let transfer_account = capture_transfer_account(
        &context.app_handle,
        request.transfer_id.as_deref().unwrap_or_default(),
        None,
    )
    .await?;

    let plaintext_size = upload_publication::source_size(&request.path).await?;
    let protection_mode = UploadProtectionMode::parse(request.options.protection_mode.as_deref())?;
    let video_upload_mode = VideoUploadMode::parse(request.options.video_upload_mode.as_deref())?;

    super::validate_zip_size(
        &context.app_handle,
        &request.path,
        plaintext_size,
        protection_mode != UploadProtectionMode::Standard,
    )?;
    #[cfg(desktop)]
    if crate::multipart::required(&request, &transfer_account, plaintext_size).await? {
        drop(admitted_upload);
        return Box::pin(crate::multipart::upload(
            &request,
            &context.app_handle,
            &transfer_account,
            plaintext_size,
            protection_mode.registry_name(),
        ))
        .await;
    }

    if protection_mode != UploadProtectionMode::Standard {
        #[cfg(desktop)]
        upload_publication::allow_data_upload(&transfer_account)?;
        if !context.crypto_state.get_features().upload_enabled {
            return Err(
                "[ENCRYPTION_BLOCKED] Encrypted uploads are temporarily disabled while the corrected envelope and persistent vault are being completed. The file was not uploaded."
                    .to_string(),
            );
        }
        transfer_account.validate()?;
        return cmd_upload_file_encrypted(
            request,
            context,
            plaintext_size,
            protection_mode,
            admitted_upload,
        )
        .await;
    }

    #[cfg(desktop)]
    let sync_upload = request.sync_path.is_some();
    let TransferContext {
        app_handle,
        state,
        bw_state,
        net_config,
        ..
    } = context;
    let LocalUpload {
        path,
        transfer_id,
        options,
        ..
    } = request;
    let folder_id = options.folder_id;
    let video_filename_caption = options.video_filename_caption;
    let size = plaintext_size;
    let file_name = std::path::Path::new(&path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    // Inspect metadata before reserving transfer quota so a malformed video
    // cannot strand a bandwidth reservation.
    let tid = transfer_id.unwrap_or_default();
    #[cfg(desktop)]
    let (_cancellation, mut cancel_rx) = UploadCancellation::register(&tid);
    #[cfg(desktop)]
    if state.cancelled_transfers.read().await.contains(&tid) {
        state.cancelled_transfers.write().await.remove(&tid);
        return Err("Transfer cancelled".into());
    }
    #[cfg(desktop)]
    let video_metadata = if upload_publication::copy_intent().is_some() {
        None
    } else {
        prepare_video_upload_metadata(
            &path,
            &file_name,
            video_upload_mode,
            &transfer_account,
            &mut cancel_rx,
            app_handle.path().resource_dir().ok(),
            bw_state.inner().clone(),
        )
        .await?
    };
    #[cfg(not(desktop))]
    let video_metadata =
        prepare_video_upload_metadata(&path, &file_name, video_upload_mode).await?;
    let video_caption = video_filename_caption_text(&file_name, video_filename_caption);
    #[cfg(feature = "native-e2e")]
    if let Some(result) = crate::native_e2e::flood_wait::publish(&app_handle, &path, &tid) {
        return result;
    }

    let client_opt = { state.client.lock().await.clone() };
    #[cfg(debug_assertions)]
    if client_opt.is_none() && !upload_publication::queued() {
        log::info!("[MOCK] Uploaded file {} to {:?}", path, folder_id);
        return Ok("Mock upload successful".to_string());
    }
    let client = client_opt.ok_or_else(|| "Client not connected".to_string())?;
    let respect = net_config.should_respect_flood_wait();
    let ready = || {
        state.wait_for_operation(
            &transfer_account,
            crate::commands::flood::Operation::Upload(folder_id),
            &tid,
            respect,
        )
    };
    ready().await?;
    transfer_account.validate_client(&client).await?;

    let source_path = std::path::Path::new(&path);
    #[cfg(desktop)]
    let source = Source {
        account: &transfer_account,
        client: &client,
        folder: folder_id,
        name: &file_name,
        size,
    };
    #[cfg(desktop)]
    let mut captured = {
        // Sync may roll back its own post. Never hand it a pre-existing
        // message. Playable video also has separate publication semantics.
        let mode = if sync_upload || video_metadata.is_some() {
            Dedup::Off
        } else {
            Dedup::parse(options.dedup_mode.as_deref(), &file_name)?
        };
        match Box::pin(source.check(mode, &state, source_path, &mut cancel_rx)).await? {
            Decision::Finished(receipt) => {
                emit_upload_event(&app_handle, &tid, 100, 0, size);
                return Ok(receipt);
            }
            Decision::Upload(bytes) => bytes,
        }
    };
    #[cfg(not(desktop))]
    let mut captured = None;
    let mut upload_reservation = match admitted_upload {
        Some(mut hold) => {
            hold.resize(size)?;
            hold
        }
        None => BandwidthReservation::upload(bw_state.inner().clone(), size)?,
    };

    emit_upload_event(&app_handle, &tid, 0, 0, size);

    // A large upload continues an earlier attempt for the same unchanged file.
    let resumable = if size > RESUMABLE_FROM_BYTES {
        Some(ResumableUpload::new(
            &transfer_account,
            session_key(folder_id, source_path, "plain"),
            SourceFingerprint::of(source_path).await?,
        ))
    } else {
        None
    };

    if state.cancelled_transfers.read().await.contains(&tid) {
        state.cancelled_transfers.write().await.remove(&tid);
        return Err("Transfer cancelled".to_string());
    }
    #[cfg(not(desktop))]
    let (_cancellation, mut cancel_rx) = UploadCancellation::register(&tid);

    let peer = resolve_peer(&client, folder_id, &state.peer_cache).await?;

    let max_retries = net_config.retry_attempts();
    let base_ms = net_config.retry_base_backoff_ms();
    let max_ms = net_config.retry_max_backoff_ms();
    let mut restarted = false;

    loop {
        if restarted {
            emit_upload_event(&app_handle, &tid, 0, 0, size);
        }
        let bytes_counter = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let progress = spawn_upload_progress(
            &app_handle,
            state.cancelled_transfers.clone(),
            &tid,
            size,
            bytes_counter.clone(),
        );
        let (reader, file_size) =
            ProgressReader::from_source(&path, bytes_counter.clone(), size, captured.take())
                .await?;
        let mut reader =
            crate::workspace::content_hash::DigestReader::new(reader).exclude_name(&file_name);
        if file_size != size {
            return Err("Source file size changed before the upload started".to_string());
        }
        ready().await?;
        let (uploaded_file, resumed) = match send_upload_stream(
            &client,
            resumable.as_ref(),
            &mut reader,
            UploadStreamSpec {
                state: &state,
                folder: folder_id,
                total_bytes: size,
                remote_name: file_name.clone(),
                checkpoint: None,
            },
            &mut cancel_rx,
            crate::traffic::Traffic {
                network: net_config.inner().clone(),
                account: transfer_account.clone(),
                direction: crate::traffic::Direction::Upload,
            },
        )
        .await?
        {
            SentParts::Done { file, resumed } => (file, resumed),
            SentParts::Restart if !restarted => {
                restarted = true;
                continue;
            }
            SentParts::Restart => {
                return Err("The upload could not be restarted cleanly; try again".to_string())
            }
            SentParts::Cancelled => {
                log::info!("Aborting upload task for transfer ID: {}", tid);
                state.cancelled_transfers.write().await.remove(&tid);
                return Err("Transfer cancelled".to_string());
            }
        };

        let digest = reader.finish(size);
        #[cfg(desktop)]
        let (media, caption) = (
            upload_publication::document(uploaded_file.clone(), None),
            String::new(),
        );
        #[cfg(not(desktop))]
        let message = prepare_file_message(video_metadata, video_caption.clone(), uploaded_file);
        let mut last_err = String::new();
        for attempt in 0..=max_retries {
            ready().await?;
            #[cfg(desktop)]
            let publication = if let Some(video) = video_metadata.as_ref() {
                crate::desktop_video_upload::publish(
                    video,
                    uploaded_file.clone(),
                    video_caption.clone(),
                    &crate::desktop_video_upload::TelegramTransport {
                        client: &client,
                        peer: &peer,
                        state: &state,
                        account: &transfer_account,
                        folder: folder_id,
                    },
                    crate::desktop_video_upload::VideoUploadContext {
                        account: &transfer_account,
                        bandwidth: bw_state.inner().clone(),
                        cancel: &mut cancel_rx,
                    },
                    net_config.inner().clone(),
                )
                .await
            } else {
                upload_publication::send(&client, &peer, media.clone(), caption.clone()).await
            }
            .map(upload_publication::MessageId);
            #[cfg(not(desktop))]
            let publication = client
                .send_message(&peer, message.clone())
                .await
                .map_err(map_error);
            match publication {
                Ok(sent) => {
                    let posted_id = sent.id();
                    crate::file_inventory::changed(&transfer_account, folder_id, &[])?;
                    upload_reservation.commit();
                    if let Some(resumable) = &resumable {
                        // Published: there is nothing left to continue.
                        if let Err(error) = resumable.discard().await {
                            log::warn!("Could not clear finished upload progress: {error}");
                        }
                    }
                    drop(progress);
                    emit_upload_event(&app_handle, &tid, 100, size, size);
                    #[cfg(desktop)]
                    if !restarted && video_metadata.is_none() {
                        Box::pin(source.index(&peer, posted_id, digest, &state)).await;
                    }
                    #[cfg(not(desktop))]
                    crate::workspace::content_hash::index_publication(
                        &transfer_account,
                        folder_id,
                        &sent,
                        digest,
                        size,
                    )
                    .await;
                    return Ok(posted_id.to_string());
                }
                Err(err) => {
                    #[cfg(desktop)]
                    if err == crate::commands::flood::DEFERRED
                        || err.starts_with("PERSISTENCE_ERROR:")
                        || err == "Transfer cancelled"
                        || err.starts_with(crate::error_codes::ACCOUNT_CHANGED)
                        || err.starts_with("[VIDEO_SOURCE_CHANGED]")
                    {
                        return Err(err);
                    }
                    log::warn!(
                        "send_message attempt {}/{}: {}",
                        attempt + 1,
                        max_retries + 1,
                        err
                    );
                    if parts_unusable(&err) {
                        // Repeating the request cannot bring the parts back.
                        last_err = err;
                        break;
                    }
                    if let Some(wait) = crate::commands::flood::Wait::parse(&err) {
                        wait_for_telegram_cooldown(
                            &app_handle,
                            "Upload",
                            folder_id,
                            wait,
                            &transfer_account,
                            &tid,
                            attempt < max_retries,
                        )
                        .await?;
                        last_err = err;
                        continue;
                    }
                    last_err = err;
                    if attempt < max_retries {
                        let delay = backoff_ms(attempt, base_ms, max_ms);
                        log::info!("Retrying in {}ms...", delay);
                        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                    }
                }
            }
        }

        if parts_unusable(&last_err) {
            if let Some(resumable) = &resumable {
                resumable.discard().await?;
            }
            // Telegram no longer holds what an earlier attempt sent.
            let can_restart = resumed || (cfg!(desktop) && video_metadata.is_some());
            if can_restart && !restarted {
                restarted = true;
                continue;
            }
        }
        return Err(format!(
            "Upload failed after {} attempts: {}",
            max_retries + 1,
            last_err
        ));
    }
}

/// Encrypted upload path: wraps the file with EncryptingReader, uploads TDENC2 bytes.
async fn cmd_upload_file_encrypted(
    request: LocalUpload,
    context: TransferContext<'_>,
    plaintext_size: u64,
    protection_mode: UploadProtectionMode,
    mut admitted_upload: Option<BandwidthReservation>,
) -> Result<String, String> {
    let TransferContext {
        app_handle,
        state,
        bw_state,
        net_config,
        crypto_state,
        db_pool,
    } = context;
    let LocalUpload {
        path,
        transfer_id,
        sync_path,
        options,
    } = request;
    let folder_id = options.folder_id;
    let prompt_token = options.prompt_token;
    let protect_metadata = options.protect_metadata.unwrap_or(true);
    let transfer_account = capture_transfer_account(
        &app_handle,
        transfer_id.as_deref().unwrap_or_default(),
        None,
    )
    .await?;

    let vault_credential = if protection_mode.needs_vault() {
        Some(crypto_state.current_credential().map_err(|_| {
            crate::error_codes::tagged(
                crate::error_codes::VAULT_LOCKED,
                "Unlock the vault before starting this upload",
            )
        })?)
    } else {
        None
    };
    let vault_session = vault_credential.as_ref().map(|(id, _)| *id);
    let vault_wrapping_key = vault_credential.map(|(_, key)| key);
    let prompt_secret = if protection_mode.needs_passphrase() {
        let token = prompt_token.ok_or_else(|| {
            "[KEY_REQUIRED] Enter a file passphrase before starting this upload".to_string()
        })?;
        Some(
            crypto_state
                .consume_prompt_secret(token)
                .map_err(|error| error.to_string())?,
        )
    } else {
        None
    };

    // The protected original name and MIME type, and for Folder Sync the
    // file's path inside its mapped folder.
    let metadata_plaintext =
        protected_metadata_bytes(&path, protect_metadata, sync_path.as_deref())?;

    // A large upload continues an earlier attempt for the same unchanged file.
    let source_path = std::path::Path::new(&path);
    let resumable = if plaintext_size > RESUMABLE_FROM_BYTES {
        Some(ResumableUpload::new(
            &transfer_account,
            session_key(
                folder_id,
                source_path,
                &format!(
                    "protected:{}:{protect_metadata}",
                    protection_mode.registry_name()
                ),
            ),
            SourceFingerprint::of(source_path).await?,
        ))
    } else {
        None
    };

    let tid = transfer_id.unwrap_or_default();

    let client_opt = { state.client.lock().await.clone() };
    #[cfg(debug_assertions)]
    if client_opt.is_none() && !upload_publication::queued() {
        log::info!("[MOCK] Uploaded encrypted file {} to {:?}", path, folder_id);
        return Ok("Mock encrypted upload successful".to_string());
    }
    let client = client_opt.ok_or_else(|| "Client not connected".to_string())?;
    let respect = net_config.should_respect_flood_wait();
    let ready = || {
        state.wait_for_operation(
            &transfer_account,
            crate::commands::flood::Operation::Upload(folder_id),
            &tid,
            respect,
        )
    };
    ready().await?;
    transfer_account.validate_client(&client).await?;

    // Emit start progress (based on plaintext size for user familiarity)
    emit_upload_event(&app_handle, &tid, 0, 0, plaintext_size);

    if state.cancelled_transfers.read().await.contains(&tid) {
        state.cancelled_transfers.write().await.remove(&tid);
        return Err("Transfer cancelled".to_string());
    }
    let (_cancellation, mut cancel_rx) = UploadCancellation::register(&tid);

    let peer = resolve_peer(&client, folder_id, &state.peer_cache).await?;

    let max_retries = net_config.retry_attempts();
    let base_ms = net_config.retry_base_backoff_ms();
    let max_ms = net_config.retry_max_backoff_ms();
    let mut restarted = false;

    loop {
        if restarted {
            emit_upload_event(&app_handle, &tid, 0, 0, plaintext_size);
        }
        let proof = match &resumable {
            Some(job) => Some(tokio::select! {
                proof=job.source_proof(source_path)=>proof?,
                _=&mut cancel_rx=>{
                    state.cancelled_transfers.write().await.remove(&tid);
                    return Err("Transfer cancelled".into())
                }
            }),
            None => None,
        };
        let bytes_counter = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let progress = spawn_upload_progress(
            &app_handle,
            state.cancelled_transfers.clone(),
            &tid,
            plaintext_size,
            bytes_counter.clone(),
        );
        let (reader, observed_plaintext_size) =
            ProgressReader::with_counter(&path, bytes_counter.clone()).await?;
        if observed_plaintext_size != plaintext_size {
            return Err("Source file size changed before encryption started".to_string());
        }
        let ProtectedUploadStream {
            reader: mut encrypting_reader,
            header: header_bytes_for_registry,
            file_uuid,
            remote_name,
            ciphertext_size,
            checkpoint,
            ..
        } = protected_upload_stream_off_worker(
            reader,
            plaintext_size,
            protection_mode.registry_name(),
            vault_wrapping_key.as_ref(),
            prompt_secret.as_ref(),
            metadata_plaintext.clone(),
            proof,
        )
        .await?;
        transfer_account.validate()?;
        if let Some(session) = vault_session {
            crypto_state
                .with_current_session(session, || ())
                .map_err(|_| {
                    crate::error_codes::tagged(
                        crate::error_codes::VAULT_LOCKED,
                        "Upload credential changed during preparation",
                    )
                })?;
        }
        if state.cancelled_transfers.read().await.contains(&tid) {
            return Err("Transfer cancelled".to_string());
        }
        // RAII reservation prevents quota leaks on every error and cancellation path.
        let mut bandwidth_reservation = match admitted_upload.take() {
            Some(mut hold) => {
                hold.resize(ciphertext_size)?;
                hold
            }
            None => BandwidthReservation::upload(bw_state.inner().clone(), ciphertext_size)?,
        };

        ready().await?;
        let (uploaded_file, resumed) = match send_upload_stream(
            &client,
            resumable.as_ref(),
            &mut encrypting_reader,
            UploadStreamSpec {
                state: &state,
                folder: folder_id,
                total_bytes: ciphertext_size,
                remote_name: remote_name.clone(),
                checkpoint: checkpoint.as_ref(),
            },
            &mut cancel_rx,
            crate::traffic::Traffic {
                network: net_config.inner().clone(),
                account: transfer_account.clone(),
                direction: crate::traffic::Direction::Upload,
            },
        )
        .await?
        {
            SentParts::Done { file, resumed } => (file, resumed),
            SentParts::Restart if !restarted => {
                restarted = true;
                continue;
            }
            SentParts::Restart => {
                return Err("The upload could not be restarted cleanly; try again".to_string())
            }
            SentParts::Cancelled => {
                log::info!("Aborting encrypted upload for transfer ID: {}", tid);
                state.cancelled_transfers.write().await.remove(&tid);
                return Err("Transfer cancelled".to_string());
            }
        };

        let media = upload_publication::document(uploaded_file, None);

        let mut last_err = String::new();
        for attempt in 0..=max_retries {
            ready().await?;
            match upload_publication::send(&client, &peer, media.clone(), "TDENC2".to_owned()).await
            {
                Ok(sent_id) => {
                    crate::file_inventory::changed(&transfer_account, folder_id, &[])?;
                    bandwidth_reservation.commit();
                    if let Some(resumable) = &resumable {
                        // Published: there is nothing left to continue.
                        if let Err(error) = resumable.discard().await {
                            log::warn!("Could not clear finished upload progress: {error}");
                        }
                    }
                    drop(progress);
                    emit_upload_event(&app_handle, &tid, 100, plaintext_size, plaintext_size);
                    let record = if upload_publication::replaying()
                        || (restarted && upload_publication::queued())
                    {
                        Box::pin(recovered_upload_envelope(
                            &transfer_account,
                            &client,
                            &peer,
                            folder_id,
                            sent_id,
                        ))
                        .await
                    } else {
                        let folder_key = folder_id
                            .map(|id| id.to_string())
                            .unwrap_or_else(|| "home".to_string());
                        let header_sha256 = Sha256::digest(&header_bytes_for_registry).to_vec();
                        Ok(EncryptedFileRecord {
                            folder_key,
                            message_id: sent_id,
                            file_uuid: file_uuid.to_vec(),
                            envelope_version: policy::FORMAT_VERSION,
                            cipher_suite: policy::CIPHER_SUITE_XCHACHA20_POLY1305,
                            ciphertext_size,
                            plaintext_size: Some(plaintext_size),
                            remote_name: remote_name.clone(),
                            key_profile_id: Some(protection_mode.registry_name().to_string()),
                            protection_mode: protection_mode.registry_name().to_string(),
                            metadata_protected: protect_metadata,
                            header_blob: Some(header_bytes_for_registry.clone()),
                            header_sha256: Some(header_sha256),
                            record_state: EncryptedFileState::Active,
                            reconciliation_state: "ok".to_string(),
                            created_at: crate::app_time::unix_seconds(),
                            last_verified_at: None,
                        })
                    };
                    let record = state
                        .finish_operation(
                            &transfer_account,
                            crate::commands::flood::Operation::Upload(folder_id),
                            record,
                        )
                        .await;
                    let registry_result = match record {
                        Ok(record) => {
                            let account = transfer_account.clone();
                            crate::db::with_connection(db_pool.inner().clone(), move |connection| {
                                account.validate()?;
                                upsert_encrypted_file(connection, &record)
                                    .map_err(|error| error.to_string())
                            })
                            .await
                        }
                        Err(error) => Err(error),
                    };
                    if let Err(error) = registry_result {
                        log::error!(
                            "Encrypted upload {} succeeded as message {}, but registry reconciliation is required: {}",
                            remote_name,
                            sent_id,
                            error
                        );
                    }
                    return Ok(sent_id.to_string());
                }
                Err(err) => {
                    log::warn!(
                        "send_message attempt {}/{}: {}",
                        attempt + 1,
                        max_retries + 1,
                        err
                    );
                    if parts_unusable(&err) {
                        // Repeating the request cannot bring the parts back.
                        last_err = err;
                        break;
                    }
                    if let Some(wait) = crate::commands::flood::Wait::parse(&err) {
                        wait_for_telegram_cooldown(
                            &app_handle,
                            "Protected upload",
                            folder_id,
                            wait,
                            &transfer_account,
                            &tid,
                            attempt < max_retries,
                        )
                        .await?;
                        last_err = err;
                        continue;
                    }
                    last_err = err;
                    if attempt < max_retries {
                        let delay = backoff_ms(attempt, base_ms, max_ms);
                        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                    }
                }
            }
        }

        if parts_unusable(&last_err) {
            // Discarding the record also retires this envelope: the next
            // attempt encrypts under new keys.
            if let Some(resumable) = &resumable {
                resumable.discard().await?;
            }
            if resumed && !restarted {
                restarted = true;
                continue;
            }
        }
        return Err(format!(
            "Encrypted upload failed after {} attempts: {}",
            max_retries + 1,
            last_err
        ));
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri command dependency injection is intentionally explicit.
pub async fn initiate_upload(
    path: String,
    folder_id: Option<i64>,
    transfer_id: Option<String>,
    protection_mode: Option<String>,
    prompt_token: Option<crate::crypto::prompt::PromptToken>,
    protect_metadata: Option<bool>,
    video_upload_mode: Option<String>,
    video_filename_caption: Option<bool>,
    app_handle: tauri::AppHandle,
    state: State<'_, TelegramState>,
    bw_state: State<'_, Arc<BandwidthManager>>,
    net_config: State<'_, std::sync::Arc<NetworkConfig>>,
    crypto_state: State<'_, crate::crypto::state::CryptoState>,
    db_pool: State<'_, DbConnection>,
    owner_id: Option<String>,
    dedup_mode: Option<String>,
) -> Result<String, String> {
    crate::upload_service::start_foreground_service();
    cmd_upload_file(
        path,
        folder_id,
        transfer_id,
        protection_mode,
        prompt_token,
        protect_metadata,
        video_upload_mode,
        video_filename_caption,
        app_handle,
        state,
        bw_state,
        net_config,
        crypto_state,
        db_pool,
        owner_id,
        dedup_mode,
    )
    .await
}
