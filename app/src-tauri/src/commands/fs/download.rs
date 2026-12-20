//! Account-scoped downloads, envelope verification and destination publication.

use crate::bandwidth::{BandwidthManager, BandwidthReservation};
use crate::commands::download_destination::{
    publish_download_file, skip_existing_download, DownloadCollisionPolicy, DownloadOutcome,
    ProtectedDownload,
};
use crate::commands::utils::{map_error, media_size, resolve_peer};
use crate::crypto::envelope::header::{EnvelopeHeader, KeySlotEntry};
use crate::crypto::envelope::key_slot::KeySlotContext;
use crate::crypto::registry::upsert_encrypted_file;
use crate::crypto::secret::{SecretBytes, SecretKey};
use crate::crypto::{kdf, policy, random};
use crate::db::DbConnection;
use crate::vpn_optimizer::{backoff_ms, NetworkConfig};
use crate::TelegramState;
use grammers_client::types::Media;
use std::sync::Arc;
use tauri::{Emitter, State};

use super::{
    capture_transfer_account, create_private_partial_file, download_partial_path, download_target,
    publish_cached_download, publish_cached_verified_download, resolve_remote_envelope,
    DecodedProtectedFileMetadata, PartialFileGuard, ProgressPayload, TransferContext,
};

pub(super) async fn pace_download(
    network: &NetworkConfig,
    account: &crate::workspace::AccountGuard,
    state: &TelegramState,
    transfer_id: &str,
    bytes: usize,
) -> Result<(), String> {
    tokio::select! {
        result=network.pacer.wait(network,crate::traffic::Direction::Download,bytes,||account.validate())=>result,
        _=async {loop {if state.cancelled_transfers.read().await.contains(transfer_id){break;}tokio::time::sleep(std::time::Duration::from_millis(100)).await;}}=>Err("Transfer cancelled".into()),
    }
}

/// Open one key slot with the credential of its kind, if that was supplied.
pub(crate) fn unwrap_slot_dek(
    header: &EnvelopeHeader,
    slot: &KeySlotEntry,
    vault_key: Option<&SecretKey>,
    prompt_passphrase: Option<&SecretBytes>,
) -> Option<SecretKey> {
    use crate::crypto::envelope::key_slot::unwrap_dek;
    let wrapping_key = if slot.kind == policy::SlotKind::Vault as u8 {
        kdf::derive_file_wrapping_key(
            vault_key?,
            &header.core.file_uuid,
            &slot.salt,
            slot.kind,
            slot.slot_id,
        )
    } else if slot.kind == policy::SlotKind::Passphrase as u8 {
        kdf::derive_passphrase_key(
            prompt_passphrase?.expose(),
            &slot.salt,
            slot.argon2_memory_kib,
            slot.argon2_iterations,
            slot.argon2_parallelism,
        )
    } else {
        return None;
    }
    .ok()?;
    unwrap_dek(
        &KeySlotContext {
            file_uuid: &header.core.file_uuid,
            format_version: header.core.format_version,
        },
        slot,
        &wrapping_key,
    )
    .ok()
}

pub(crate) fn initialize_tdenc2_decryptor(
    header_bytes: &[u8],
    vault_key: Option<&SecretKey>,
    prompt_passphrase: Option<&SecretBytes>,
) -> Result<crate::crypto::envelope::decrypt_reader::DecryptReader, String> {
    initialize_tdenc2_decryptor_with_kind(header_bytes, vault_key, prompt_passphrase)
        .map(|(reader, _)| reader)
}

pub(crate) async fn initialize_tdenc2_decryptor_off_worker(
    header_bytes: &[u8],
    vault_key: Option<&SecretKey>,
    prompt_passphrase: Option<&SecretBytes>,
) -> Result<(crate::crypto::envelope::decrypt_reader::DecryptReader, bool), String> {
    if prompt_passphrase.is_none() {
        return initialize_tdenc2_decryptor_with_kind(header_bytes, vault_key, None);
    }
    let header = header_bytes.to_vec();
    let vault_key = vault_key.cloned();
    let passphrase = prompt_passphrase.cloned();
    kdf::blocking(move || {
        initialize_tdenc2_decryptor_with_kind(&header, vault_key.as_ref(), passphrase.as_ref())
    })
    .await?
}

fn initialize_tdenc2_decryptor_with_kind(
    header_bytes: &[u8],
    vault_key: Option<&SecretKey>,
    prompt_passphrase: Option<&SecretBytes>,
) -> Result<(crate::crypto::envelope::decrypt_reader::DecryptReader, bool), String> {
    use crate::crypto::envelope::decrypt_reader::DecryptReader;
    use crate::crypto::envelope::header::EnvelopeHeader;
    use crate::crypto::envelope::key_slot::unwrap_dek;

    let header = EnvelopeHeader::parse(header_bytes)
        .map_err(|error| format!("Failed to parse encrypted header: {}", error))?;
    let context = KeySlotContext {
        file_uuid: &header.core.file_uuid,
        format_version: header.core.format_version,
    };

    for slot in &header.key_slots {
        let wrapping_key = if slot.kind == policy::SlotKind::Vault as u8 {
            let Some(master_key) = vault_key else {
                continue;
            };
            kdf::derive_file_wrapping_key(
                master_key,
                &header.core.file_uuid,
                &slot.salt,
                slot.kind,
                slot.slot_id,
            )
        } else if slot.kind == policy::SlotKind::Passphrase as u8 {
            let Some(passphrase) = prompt_passphrase else {
                continue;
            };
            kdf::derive_passphrase_key(
                passphrase.expose(),
                &slot.salt,
                slot.argon2_memory_kib,
                slot.argon2_iterations,
                slot.argon2_parallelism,
            )
        } else {
            continue;
        };
        let Ok(wrapping_key) = wrapping_key else {
            continue;
        };
        let Ok(dek) = unwrap_dek(&context, slot, &wrapping_key) else {
            continue;
        };
        return DecryptReader::new(header_bytes, dek)
            .map(|reader| (reader, slot.kind == policy::SlotKind::Vault as u8))
            .map_err(|error| {
                format!(
                    "[WRONG_KEY_OR_CORRUPT] Failed to authenticate encrypted header: {}",
                    error
                )
            });
    }

    if header
        .key_slots
        .iter()
        .any(|slot| slot.kind == policy::SlotKind::Passphrase as u8)
        && prompt_passphrase.is_none()
    {
        return Err("[KEY_REQUIRED] This file requires its file passphrase".to_string());
    }
    if header
        .key_slots
        .iter()
        .any(|slot| slot.kind == policy::SlotKind::Vault as u8)
        && vault_key.is_none()
        && !header.key_slots.iter().any(|slot| {
            slot.kind == policy::SlotKind::Passphrase as u8 && prompt_passphrase.is_some()
        })
    {
        return Err(crate::error_codes::tagged(
            crate::error_codes::VAULT_LOCKED,
            "Unlock the vault to decrypt this file",
        ));
    }
    Err("[WRONG_KEY_OR_CORRUPT] The supplied credential could not unlock this file".to_string())
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct DownloadFileRequest {
    /// Inherited from the original queue entry even after a restart.
    #[serde(default)]
    pub expected_protection: Option<String>,
    #[serde(default)]
    pub expected_identity: Option<String>,
    #[serde(default)]
    pub owner_id: Option<String>,
    #[serde(default)]
    pub collision_policy: DownloadCollisionPolicy,
    pub message_id: i32,
    pub save_path: String,
    pub folder_id: Option<i64>,
    pub transfer_id: Option<String>,
    #[serde(default, deserialize_with = "crate::crypto::prompt::optional")]
    pub prompt_token: Option<u64>,
}

/// Keep the document identifier exact across WebViews and process restarts.
/// Uses the same remote identity already recorded by Folder Sync.
pub(crate) fn download_identity(message_id: i32, media: &Media) -> Option<String> {
    let document_id = match media {
        Media::Document(document) => document.id(),
        Media::Photo(photo) => photo.id(),
        _ => return None,
    };
    crate::upload_publication::PublicationProof {
        message_id,
        document_id,
        stored_size: media_size(media),
    }
    .identity()
}

impl DownloadFileRequest {
    /// Telegram allows a document to be edited in place. Never let a
    /// replacement silently shed the protection the user selected.
    pub(crate) fn verify_protection(&self, actual: Option<&str>) -> Result<(), String> {
        if let Some(mode) = self.expected_protection.as_deref() {
            if !matches!(mode, "standard" | "none") && actual != Some(mode) {
                return Err(
                    "[WRONG_KEY_OR_CORRUPT] The document's protection changed before download"
                        .into(),
                );
            }
        }
        Ok(())
    }
}

#[tauri::command]
pub async fn cmd_download_file(
    req: DownloadFileRequest,
    app_handle: tauri::AppHandle,
    state: State<'_, TelegramState>,
    bw_state: State<'_, Arc<BandwidthManager>>,
    net_config: State<'_, std::sync::Arc<NetworkConfig>>,
    crypto_state: State<'_, crate::crypto::state::CryptoState>,
    db_pool: State<'_, DbConnection>,
) -> Result<String, String> {
    let account = capture_transfer_account(
        &app_handle,
        req.transfer_id.as_deref().unwrap_or_default(),
        req.owner_id.as_deref(),
    )
    .await?;
    let limiter = state.inner();
    let result = crate::workspace::with_operation_account(
        &account,
        Box::pin(cmd_download_file_owned(
            req,
            TransferContext {
                app_handle,
                state,
                bw_state,
                net_config,
                crypto_state,
                db_pool,
            },
        )),
    )
    .await;
    limiter
        .finish_operation(
            &account,
            crate::commands::flood::Operation::Download,
            result,
        )
        .await
}

async fn cmd_download_file_owned(
    req: DownloadFileRequest,
    context: TransferContext<'_>,
) -> Result<String, String> {
    let TransferContext {
        app_handle,
        state,
        bw_state,
        net_config,
        crypto_state,
        ..
    } = &context;
    let transfer_account = capture_transfer_account(
        app_handle,
        req.transfer_id.as_deref().unwrap_or_default(),
        req.owner_id.as_deref(),
    )
    .await?;
    let access = ProtectedDownload::capture(crypto_state);
    let publish_account = Some(transfer_account.clone());

    let tid = req.transfer_id.clone().unwrap_or_default();
    let save_path = req.save_path.clone();
    let folder_id = req.folder_id;
    let message_id = req.message_id;
    let prompt_token = req.prompt_token;
    let collision_policy = req.collision_policy;

    let (actual_save_path, public_name) = download_target(app_handle, save_path)?;

    if let Some(skipped) = skip_existing_download(
        std::path::PathBuf::from(&actual_save_path),
        collision_policy,
        publish_account.clone(),
    )
    .await?
    {
        return skipped.response();
    }

    let client_opt = { state.client.lock().await.clone() };
    #[cfg(debug_assertions)]
    if client_opt.is_none() && req.expected_identity.is_none() {
        req.verify_protection(None)?;
        log::info!(
            "[MOCK] Downloaded message {} from {:?} to {}",
            message_id,
            folder_id,
            actual_save_path
        );
        let destination = std::path::PathBuf::from(&actual_save_path);
        let partial = download_partial_path(&destination)?;
        let mut file = create_private_partial_file(&partial)?;
        let mut guard = PartialFileGuard::new(partial.clone());
        std::io::Write::write_all(&mut file, b"Mock Content").map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        drop(file);
        transfer_account.validate()?;
        let publication =
            publish_download_file(partial, destination, collision_policy, publish_account).await?;
        if publication.outcome == DownloadOutcome::Saved {
            guard.disarm();
        }
        return publication.response();
    }
    let client = client_opt.ok_or_else(|| "Client not connected".to_string())?;
    let respect = net_config.should_respect_flood_wait();
    state
        .wait_for_operation(
            &transfer_account,
            crate::commands::flood::Operation::Download,
            &tid,
            respect,
        )
        .await?;
    transfer_account.validate_client(&client).await?;

    transfer_account.validate()?;
    let peer = resolve_peer(&client, folder_id, &state.peer_cache).await?;
    transfer_account.validate()?;
    let messages = super::mutation_messages(&client, &peer, &[message_id]).await?;
    transfer_account.validate()?;
    let msg = messages
        .into_iter()
        .flatten()
        .next()
        .ok_or_else(|| "Message not found".to_string())?;
    if let Some(expected) = &req.expected_identity {
        let current = msg
            .media()
            .and_then(|media| download_identity(msg.id(), &media));
        if current.as_ref() != Some(expected) {
            return Err(
                "[WRONG_KEY_OR_CORRUPT] The selected Telegram document changed before download"
                    .into(),
            );
        }
    }
    #[cfg(desktop)]
    if crate::multipart::kind(&msg) == crate::multipart::Kind::Manifest {
        let scope = crate::multipart::Scope {
            account: &transfer_account,
            telegram: state.inner(),
            lookup: crate::commands::flood::Operation::Download,
            client: &client,
            peer: &peer,
            folder: folder_id,
        };
        let outcome = Box::pin(crate::multipart::download::download(
            app_handle,
            &scope,
            &msg,
            std::path::Path::new(&actual_save_path),
            &req,
        ))
        .await;
        if outcome.is_err() && state.cancelled_transfers.write().await.remove(&tid) {
            return Err("Transfer cancelled".into());
        }
        return outcome;
    }
    if crate::multipart::kind(&msg) != crate::multipart::Kind::Ordinary {
        return Err(
            "MULTIPART_DOWNLOAD_UNAVAILABLE: Cannot download individual multipart objects".into(),
        );
    }
    let media = msg
        .media()
        .ok_or_else(|| "No media in message".to_string())?;
    let envelope = resolve_remote_envelope(
        &transfer_account,
        &client,
        folder_id,
        message_id,
        &media,
        msg.text(),
    )
    .await?;

    req.verify_protection(
        envelope
            .as_ref()
            .map(|record| record.protection_mode.as_str()),
    )?;
    if let Some(envelope) = envelope {
        access.check()?;
        if !crypto_state.get_features().read_enabled {
            return Err(
                "[ENCRYPTION_EXPERIMENTAL_UNSUPPORTED] This file uses the quarantined experimental encryption format. Its ciphertext has been preserved, but this build will not attempt unsafe decryption."
                    .to_string(),
            );
        }
        if envelope.protection_mode == "vault" && crypto_state.is_locked() {
            return Err(crate::error_codes::tagged(
                crate::error_codes::VAULT_LOCKED,
                "Unlock the vault before downloading this file",
            ));
        }
        transfer_account.validate()?;
        return cmd_download_encrypted_file(
            EncryptedDownload {
                transfer_account,
                access,
                media,
                envelope,
                save_path: actual_save_path,
                transfer_id: tid,
                prompt_token,
                public_name,
                collision_policy,
            },
            context,
            client,
        )
        .await;
    }
    let declared_size = media_size(&media);
    let mut digest = crate::workspace::content_hash::plaintext_document_id(&media, msg.text())
        .map(|_| crate::workspace::content_hash::PlaintextDigest::default());
    let expected_file_size = (declared_size > 0).then_some(declared_size);
    let total_size = declared_size;

    let mut bandwidth_reservation =
        BandwidthReservation::download(bw_state.inner().clone(), total_size)?;

    // Emit start
    if !tid.is_empty() {
        let _ = app_handle.emit(
            "download-progress",
            ProgressPayload {
                id: tid.clone(),
                percent: 0,
                uploaded_bytes: 0,
                total_bytes: total_size,
                speed_bytes_per_sec: 0,
            },
        );
    }

    // Stream into a private sibling file. The destination remains untouched
    // until the complete payload has been flushed, synced, and verified.
    let mut download_iter = client.iter_download(&media);
    #[cfg(feature = "native-e2e")]
    let mut replacement = crate::native_e2e::encrypted_moves::replacement_body(&media);
    let destination = std::path::PathBuf::from(&actual_save_path);
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|error| format!("Failed to create download directory: {error}"))?;
    let partial_path = download_partial_path(&destination)?;
    let private_file = create_private_partial_file(&partial_path)
        .map_err(|error| format!("Failed to create secure download staging file: {error}"))?;
    let mut partial_guard = PartialFileGuard::new(partial_path.clone());
    let mut file = tokio::fs::File::from_std(private_file);
    let mut downloaded: u64 = 0;
    let mut last_emit_time = std::time::Instant::now();
    let mut last_emit_bytes: u64 = 0;
    let mut chunk_retry_budget = net_config.retry_attempts();
    let mut chunks_received: i32 = 0;

    loop {
        state
            .wait_for_operation(
                &transfer_account,
                crate::commands::flood::Operation::Download,
                &tid,
                respect,
            )
            .await?;
        #[cfg(feature = "native-e2e")]
        let next = if let Some(remote) = replacement.as_mut() {
            remote.next().map(Ok)
        } else {
            download_iter.next().await.transpose()
        };
        #[cfg(not(feature = "native-e2e"))]
        let next = download_iter.next().await.transpose();
        let Some(chunk) = next else {
            break;
        };
        // Check cancellation
        if state.cancelled_transfers.read().await.contains(&tid) {
            state.cancelled_transfers.write().await.remove(&tid);
            return Err("Transfer cancelled".to_string());
        }

        let bytes = match chunk {
            Ok(b) => {
                chunk_retry_budget = net_config.retry_attempts(); // reset on success
                chunks_received += 1;
                b
            }
            Err(e) => {
                let err = map_error(e);
                if crate::commands::flood::Wait::parse(&err).is_some() {
                    return Err(err);
                }
                if chunk_retry_budget > 0 {
                    chunk_retry_budget -= 1;
                    log::warn!(
                        "Download chunk error (retries left: {}): {}",
                        chunk_retry_budget,
                        err
                    );
                    let delay = backoff_ms(
                        0,
                        net_config.retry_base_backoff_ms(),
                        net_config.retry_max_backoff_ms(),
                    );
                    tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                    // The iterator is spent after an error and would report
                    // end of stream. Resume after the chunks already written.
                    download_iter = client.iter_download(&media).skip_chunks(chunks_received);
                    continue;
                }
                return Err(format!("Download chunk error: {}", err));
            }
        };
        pace_download(net_config, &transfer_account, state, &tid, bytes.len()).await?;
        tokio::io::AsyncWriteExt::write_all(&mut file, &bytes)
            .await
            .map_err(|error| format!("Failed to write download staging file: {error}"))?;
        if let Some(hash) = &mut digest {
            hash.update(&bytes);
        }
        downloaded += bytes.len() as u64;

        // Time-based progress emission (every 250ms)
        if !tid.is_empty() {
            let now = std::time::Instant::now();
            let dt = now.duration_since(last_emit_time).as_secs_f64();
            if dt >= 0.25 || downloaded >= total_size {
                let speed = if dt > 0.0 {
                    ((downloaded - last_emit_bytes) as f64 / dt) as u64
                } else {
                    0
                };
                let percent = if total_size > 0 {
                    ((downloaded as f64 / total_size as f64) * 100.0).min(100.0) as u8
                } else {
                    0
                };
                let _ = app_handle.emit(
                    "download-progress",
                    ProgressPayload {
                        id: tid.clone(),
                        percent,
                        uploaded_bytes: downloaded,
                        total_bytes: total_size,
                        speed_bytes_per_sec: speed,
                    },
                );
                last_emit_time = now;
                last_emit_bytes = downloaded;
            }
        }
    }

    // Explicitly flush, sync, and close the file before JNI/MediaStore copies it.
    if let Err(e) = tokio::io::AsyncWriteExt::flush(&mut file).await {
        return Err(format!("Failed to flush downloaded file: {}", e));
    }
    if let Err(e) = file.sync_all().await {
        return Err(format!("Failed to sync downloaded file: {}", e));
    }
    drop(file);

    let actual_written = tokio::fs::metadata(&partial_path)
        .await
        .map_err(|e| format!("Downloaded file missing before save: {}", e))?
        .len();
    if actual_written == 0 {
        return Err("Downloaded file was empty before saving".to_string());
    }
    if actual_written != downloaded {
        return Err(format!(
            "Downloaded file size mismatch before saving: streamed {} bytes, file has {} bytes",
            downloaded, actual_written
        ));
    }
    if let Some(expected) = expected_file_size {
        if expected > 0 && downloaded != expected {
            return Err(format!(
                "Incomplete download before saving: expected {} bytes, received {} bytes",
                expected, downloaded
            ));
        }
    }
    transfer_account.validate()?;
    let publication = publish_download_file(
        partial_path.clone(),
        destination.clone(),
        collision_policy,
        publish_account,
    )
    .await?;
    if publication.outcome == DownloadOutcome::Saved {
        partial_guard.disarm();
    }
    log::info!(
        "Download verified and published to {} ({} bytes)",
        actual_save_path,
        actual_written
    );

    publish_cached_download(
        &transfer_account,
        actual_save_path,
        public_name,
        app_handle,
        tid,
        downloaded,
        total_size,
    )
    .await?;

    bandwidth_reservation.commit();
    if publication.outcome == DownloadOutcome::Saved {
        if let Some(sha256) = digest.and_then(|hash| hash.finish(declared_size)) {
            if let Err(error) = crate::workspace::content_hash::record_document(
                &transfer_account,
                folder_id,
                &msg,
                sha256,
                declared_size,
            )
            .await
            {
                // Index maintenance cannot turn a published file into a failed transfer.
                log::warn!("Could not index downloaded document: {error}");
            }
        }
    }
    publication.response()
}

struct EncryptedDownload {
    transfer_account: crate::workspace::AccountGuard,
    access: ProtectedDownload,
    media: Media,
    envelope: crate::crypto::registry::EncryptedFileRecord,
    save_path: String,
    transfer_id: String,
    prompt_token: Option<u64>,
    public_name: Option<String>,
    collision_policy: DownloadCollisionPolicy,
}

/// Download a TDENC2 file with bounded memory. Each record is authenticated
/// before its plaintext is written to an owner-only partial file.
async fn cmd_download_encrypted_file(
    request: EncryptedDownload,
    context: TransferContext<'_>,
    client: grammers_client::Client,
) -> Result<String, String> {
    let EncryptedDownload {
        transfer_account,
        access,
        media,
        envelope,
        save_path,
        transfer_id: tid,
        prompt_token,
        public_name,
        collision_policy,
    } = request;
    let TransferContext {
        app_handle,
        state,
        bw_state,
        net_config,
        crypto_state,
        db_pool,
    } = context;
    let respect = net_config.should_respect_flood_wait();
    access
        .watch(
            &transfer_account,
            state.wait_for_operation(
                &transfer_account,
                crate::commands::flood::Operation::Download,
                &tid,
                respect,
            ),
        )
        .await??;
    transfer_account.validate()?;
    // Keep the exact document and structurally validated header from preflight.
    // A second message lookup could resolve a different upload with the same ID.
    let ciphertext_size = envelope.ciphertext_size;
    let mut envelope = Some(envelope);

    let mut bandwidth_reservation =
        BandwidthReservation::download(bw_state.inner().clone(), ciphertext_size)?;

    // Emit decrypting phase
    if !tid.is_empty() {
        let _ = app_handle.emit(
            "download-progress",
            ProgressPayload {
                id: tid.clone(),
                percent: 0,
                uploaded_bytes: 0,
                total_bytes: ciphertext_size,
                speed_bytes_per_sec: 0,
            },
        );
    }

    let mut download_iter = client.iter_download(&media);
    let mut downloaded_ciphertext = 0u64;
    let mut header_bytes = Vec::with_capacity(policy::MAX_HEADER_LENGTH);
    let mut expected_header_length: Option<usize> = None;
    access.check()?;
    let credential = crypto_state.current_credential().ok();
    let vault_session = credential.as_ref().map(|(id, _)| *id);
    let vault_key = credential.map(|(_, key)| key);
    let prompt_passphrase = match prompt_token {
        Some(token) => Some(
            crypto_state
                .consume_prompt_secret(token)
                .map_err(|error| error.to_string())?,
        ),
        None => None,
    };
    let mut decryptor: Option<crate::crypto::envelope::decrypt_reader::DecryptReader> = None;
    let destination = std::path::PathBuf::from(&save_path);
    let parent = destination
        .parent()
        .ok_or_else(|| "Download destination has no parent directory".to_string())?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|error| format!("Failed to create download directory: {}", error))?;
    let destination_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("download");
    let part_path = parent.join(format!(
        ".{}.{}.tdpart",
        destination_name,
        random::random_u64()
    ));
    let mut partial_guard: Option<PartialFileGuard> = None;
    let mut output_file: Option<tokio::fs::File> = None;
    let mut plaintext_written = 0u64;
    let mut decoded_metadata: Option<DecodedProtectedFileMetadata> = None;
    let mut chunk_retry_budget = net_config.retry_attempts();
    let mut chunks_received: i32 = 0;
    #[cfg(feature = "native-e2e")]
    let mut fixture = crate::native_e2e::encrypted_moves::download(&media);

    loop {
        access
            .watch(
                &transfer_account,
                state.wait_for_operation(
                    &transfer_account,
                    crate::commands::flood::Operation::Download,
                    &tid,
                    respect,
                ),
            )
            .await??;
        let Some(chunk) = access
            .watch(&transfer_account, async {
                #[cfg(feature = "native-e2e")]
                if let Some(chunks) = &mut fixture {
                    if chunks_received == 1 {
                        crate::native_e2e::encrypted_moves::revoke(
                            "lock_after_header",
                            &crypto_state,
                        );
                    }
                    return chunks.next().map(Ok);
                }
                download_iter.next().await.transpose()
            })
            .await?
        else {
            break;
        };
        if state.cancelled_transfers.read().await.contains(&tid) {
            state.cancelled_transfers.write().await.remove(&tid);
            return Err("Transfer cancelled".to_string());
        }
        // A dropped connection retries the same chunk, as plain downloads do.
        // Nothing has been fed to the decryptor for a failed chunk, so the
        // authenticated stream continues from exactly where it stopped.
        let bytes = match chunk {
            Ok(bytes) => {
                chunk_retry_budget = net_config.retry_attempts();
                chunks_received += 1;
                bytes
            }
            Err(error) => {
                let error = map_error(error);
                if crate::commands::flood::Wait::parse(&error).is_some() {
                    return Err(error);
                }
                if chunk_retry_budget > 0 {
                    chunk_retry_budget -= 1;
                    log::warn!(
                        "Encrypted download chunk error (retries left: {}): {}",
                        chunk_retry_budget,
                        error
                    );
                    let delay = backoff_ms(
                        0,
                        net_config.retry_base_backoff_ms(),
                        net_config.retry_max_backoff_ms(),
                    );
                    access
                        .watch(
                            &transfer_account,
                            tokio::time::sleep(std::time::Duration::from_millis(delay)),
                        )
                        .await?;
                    // The iterator is spent after an error and would report
                    // end of stream. Resume after the chunks already decrypted.
                    download_iter = client.iter_download(&media).skip_chunks(chunks_received);
                    continue;
                }
                return Err(format!("Download chunk error: {}", error));
            }
        };
        access
            .watch(
                &transfer_account,
                pace_download(&net_config, &transfer_account, &state, &tid, bytes.len()),
            )
            .await??;
        downloaded_ciphertext = downloaded_ciphertext.saturating_add(bytes.len() as u64);
        if downloaded_ciphertext > ciphertext_size {
            return Err("Encrypted download exceeded its declared size".to_string());
        }
        let mut remaining = bytes.as_slice();

        if decryptor.is_none() {
            while !remaining.is_empty() && decryptor.is_none() {
                let target = expected_header_length.unwrap_or(policy::CORE_HEADER_SIZE);
                let needed = target.saturating_sub(header_bytes.len());
                let take = needed.min(remaining.len());
                header_bytes.extend_from_slice(&remaining[..take]);
                remaining = &remaining[take..];

                if expected_header_length.is_none()
                    && header_bytes.len() == policy::CORE_HEADER_SIZE
                {
                    let core = crate::crypto::envelope::header::CoreHeader::parse(&header_bytes)
                        .map_err(|error| {
                            format!("Failed to parse encrypted preamble: {}", error)
                        })?;
                    expected_header_length = Some(core.header_length as usize);
                }

                if let Some(expected) = expected_header_length {
                    if header_bytes.len() == expected {
                        let mut probed_record =
                            envelope.take().ok_or("Unexpected second header")?;
                        if probed_record.header_blob.as_deref() != Some(header_bytes.as_slice()) {
                            return Err("[ENCRYPTED_HEADER_INVALID] Document changed during download verification".into());
                        }
                        probed_record.reconciliation_state = "probed_unverified".into();
                        let account = transfer_account.clone();
                        let probed_record_for_db = probed_record.clone();
                        crate::db::with_connection(db_pool.inner().clone(), move |connection| {
                            account.validate()?;
                            upsert_encrypted_file(connection, &probed_record_for_db).map_err(
                                |error| format!("[ENCRYPTION_REGISTRY_UNAVAILABLE] {}", error),
                            )
                        })
                        .await?;
                        let (reader, uses_vault) = initialize_tdenc2_decryptor_off_worker(
                            &header_bytes,
                            vault_key.as_ref(),
                            prompt_passphrase.as_ref(),
                        )
                        .await?;
                        transfer_account.validate()?;
                        access.check()?;
                        if uses_vault {
                            let session = vault_session
                                .ok_or("[VAULT_LOCKED] Download credential changed")?;
                            crypto_state
                                .with_current_session(session, || ())
                                .map_err(|_| {
                                    crate::error_codes::tagged(
                                        crate::error_codes::VAULT_LOCKED,
                                        "Download credential changed during preparation",
                                    )
                                })?;
                        }
                        if state.cancelled_transfers.read().await.contains(&tid) {
                            return Err("Transfer cancelled".to_string());
                        }
                        let mut authenticated_record = probed_record;
                        authenticated_record.reconciliation_state =
                            "header_authenticated".to_string();
                        let account = transfer_account.clone();
                        let registry_update = crate::db::with_connection(
                            db_pool.inner().clone(),
                            move |connection| {
                                account.validate()?;
                                upsert_encrypted_file(connection, &authenticated_record)
                                    .map_err(|error| error.to_string())
                            },
                        )
                        .await;
                        if let Err(error) = registry_update {
                            log::error!("Authenticated encrypted header could not update registry state: {}", error);
                        }
                        if !reader.metadata_plaintext().is_empty() {
                            decoded_metadata = Some(DecodedProtectedFileMetadata::decode(
                                reader.metadata_plaintext(),
                            )?);
                        }
                        let std_file =
                            create_private_partial_file(&part_path).map_err(|error| {
                                format!("Failed to create secure partial file: {}", error)
                            })?;
                        partial_guard = Some(PartialFileGuard::new(part_path.clone()));
                        output_file = Some(tokio::fs::File::from_std(std_file));
                        decryptor = Some(reader);
                    }
                }
            }
        }

        if !remaining.is_empty() {
            access.check()?;
            let reader = decryptor
                .as_mut()
                .ok_or_else(|| "Encrypted header was not initialized".to_string())?;
            let mut plaintext = reader
                .feed(remaining)
                .map_err(|error| format!("Encrypted record authentication failed: {}", error))?;
            if !plaintext.is_empty() {
                use tokio::io::AsyncWriteExt;
                output_file
                    .as_mut()
                    .ok_or_else(|| "Secure partial file is unavailable".to_string())?
                    .write_all(&plaintext)
                    .await
                    .map_err(|error| format!("Failed to write verified plaintext: {}", error))?;
                plaintext_written = plaintext_written.saturating_add(plaintext.len() as u64);
                zeroize::Zeroize::zeroize(&mut plaintext);
            }
        }

        if !tid.is_empty() {
            let total_plaintext = decryptor
                .as_ref()
                .map(|reader| reader.plaintext_length())
                .unwrap_or(0);
            let percent = if total_plaintext == 0 {
                0
            } else {
                ((plaintext_written as f64 / total_plaintext as f64) * 100.0).min(99.0) as u8
            };
            let _ = app_handle.emit(
                "download-progress",
                ProgressPayload {
                    id: tid.clone(),
                    percent,
                    uploaded_bytes: plaintext_written,
                    total_bytes: total_plaintext,
                    speed_bytes_per_sec: 0,
                },
            );
        }
    }

    if downloaded_ciphertext != ciphertext_size {
        return Err("Encrypted download ended before its declared size".to_string());
    }
    let reader = decryptor
        .as_ref()
        .ok_or_else(|| "Encrypted file ended before a complete header was received".to_string())?;
    reader
        .finish()
        .map_err(|error| format!("Encrypted final record is missing or invalid: {}", error))?;
    if plaintext_written != reader.plaintext_length() {
        return Err("Verified plaintext length mismatch".to_string());
    }

    use tokio::io::AsyncWriteExt;
    let mut file = output_file
        .take()
        .ok_or_else(|| "Secure partial file is unavailable".to_string())?;
    file.flush()
        .await
        .map_err(|error| format!("Failed to flush verified file: {}", error))?;
    file.sync_all()
        .await
        .map_err(|error| format!("Failed to sync verified file: {}", error))?;
    drop(file);
    transfer_account.validate()?;
    #[cfg(feature = "native-e2e")]
    crate::native_e2e::encrypted_moves::revoke("lock_at_publish", &crypto_state);
    let publication = access
        .clone()
        .publish(
            part_path.clone(),
            destination,
            collision_policy,
            transfer_account.clone(),
        )
        .await?;
    if publication.outcome == DownloadOutcome::Saved {
        if let Some(guard) = partial_guard.as_mut() {
            guard.disarm();
        }
    }
    bandwidth_reservation.commit();
    if crypto_state.record_activity() {
        let _ = app_handle.emit("vault-locked", "auto_lock");
    }

    if !tid.is_empty() {
        let _ = app_handle.emit(
            "download-progress",
            ProgressPayload {
                id: tid,
                percent: 100,
                uploaded_bytes: plaintext_written,
                total_bytes: plaintext_written,
                speed_bytes_per_sec: 0,
            },
        );
    }

    let protected_mime = decoded_metadata
        .as_ref()
        .map(|metadata| metadata.mime_type.as_str())
        .unwrap_or("application/octet-stream");

    publish_cached_verified_download(
        &transfer_account,
        &save_path,
        public_name,
        decoded_metadata.as_ref(),
        protected_mime,
    )
    .await?;
    log::info!("Encrypted download complete and authenticated");
    publication.response()
}
