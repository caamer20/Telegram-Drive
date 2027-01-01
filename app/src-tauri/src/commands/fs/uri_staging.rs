//! Local transfer sources, temporary files and protected stream preparation.

use crate::bandwidth::BandwidthManager;
use crate::commands::utils::map_error;
use crate::crypto::envelope::encrypt_reader::{EncryptingReader, EncryptionSession};
use crate::crypto::envelope::header::{EnvelopeHeader, KeySlotEntry};
use crate::crypto::envelope::key_slot::{wrap_dek, KeySlotContext, SlotParameters};
use crate::crypto::registry::EncryptedFileRecord;
use crate::crypto::secret::{SecretBytes, SecretKey};
use crate::crypto::{kdf, policy, random};
use crate::db::DbConnection;
use crate::resumable_upload::{
    ProtectedCheckpoint, ResumableUpload, SourceProof, TelegramSink, UploadError,
};
use crate::vpn_optimizer::NetworkConfig;
use crate::TelegramState;
use base64::Engine;
use grammers_client::types::Peer;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{Emitter, Manager, State};
use tokio::sync::oneshot;

use super::{
    cmd_upload_file_inner, protection_mode_from_header, resolve_remote_envelope,
    stage_local_source, unwrap_slot_dek, LocalUpload, ProgressPayload, SentParts,
    UploadProtectionMode, VideoUploadMode,
};

/// State injected at the command boundary or obtained from the running app by a transfer worker.
pub(crate) struct TransferContext<'a> {
    pub(super) app_handle: tauri::AppHandle,
    pub(super) state: State<'a, TelegramState>,
    pub(super) bw_state: State<'a, Arc<BandwidthManager>>,
    pub(super) net_config: State<'a, Arc<NetworkConfig>>,
    pub(super) crypto_state: State<'a, crate::crypto::state::CryptoState>,
    pub(super) db_pool: State<'a, DbConnection>,
}

impl<'a> TransferContext<'a> {
    pub(crate) fn from_app(app: &'a tauri::AppHandle) -> Self {
        Self {
            app_handle: app.clone(),
            state: app.state(),
            bw_state: app.state(),
            net_config: app.state(),
            crypto_state: app.state(),
            db_pool: app.state(),
        }
    }
}

// Local source normalization and temporary file ownership.
pub(super) enum SourceKind {
    File,
    Folder,
}

pub(super) async fn cmd_upload_file_owned(
    mut request: LocalUpload,
    context: TransferContext<'_>,
) -> Result<String, String> {
    let (path, temp_cache_path) = stage_local_source(request.path, SourceKind::File)?;
    request.path = path;
    let result = cmd_upload_file_inner(request, context, None).await;

    if let Some(ref cache_path) = temp_cache_path {
        let _ = tokio::fs::remove_file(cache_path).await;
        log::info!("Removed temporary upload cache file: {}", cache_path);
    }

    result
}

pub(super) fn url_decode(s: &str) -> String {
    let mut result = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    result.push(byte);
                    i += 3;
                    continue;
                }
            }
        }
        result.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&result).into_owned()
}

pub(super) fn normalize_uri_path(raw_path: &str) -> String {
    let decoded = url_decode(raw_path);
    log::info!("URL Decoded path: {}", decoded);
    let mut cleaned = decoded;
    if cleaned.starts_with("raw%3/") {
        cleaned = cleaned.replace("raw%3/", "/");
    }
    if cleaned.starts_with("raw://") {
        cleaned = cleaned.replace("raw://", "/");
    } else if cleaned.starts_with("file://") {
        cleaned = cleaned.replace("file://", "");
    } else if cleaned.starts_with("raw:") {
        cleaned = cleaned.replace("raw:", "");
    }
    if !cleaned.starts_with("content://") {
        cleaned = cleaned.replace("//", "/");
    }
    log::info!("Cleaned absolute path: {}", cleaned);
    cleaned
}

pub(crate) struct PartialFileGuard {
    path: std::path::PathBuf,
    armed: bool,
}

impl PartialFileGuard {
    pub(crate) fn new(path: std::path::PathBuf) -> Self {
        Self { path, armed: true }
    }

    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PartialFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub(crate) fn create_private_partial_file(path: &std::path::Path) -> Result<std::fs::File, String> {
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map_err(|error| error.to_string())
}

pub(crate) fn emit_upload_event(
    app: &tauri::AppHandle,
    tid: &str,
    percent: u8,
    uploaded_bytes: u64,
    total_bytes: u64,
) {
    if !tid.is_empty() {
        let _ = app.emit(
            "upload-progress",
            ProgressPayload {
                id: tid.to_owned(),
                percent,
                uploaded_bytes,
                total_bytes,
                speed_bytes_per_sec: 0,
            },
        );
    }
}

#[cfg(desktop)]
pub(crate) fn emit_download_progress(
    app: &tauri::AppHandle,
    tid: &str,
    count: u64,
    total: u64,
    speed: u64,
    finished: bool,
) {
    if !tid.is_empty() {
        let _ = app.emit(
            "download-progress",
            ProgressPayload {
                id: tid.into(),
                uploaded_bytes: count,
                total_bytes: total,
                speed_bytes_per_sec: speed,
                percent: if finished {
                    100
                } else {
                    (count * 100 / total).min(99) as u8
                },
            },
        );
    }
}

pub(crate) fn download_partial_path(
    destination: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let destination_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("download");
    Ok(parent.join(format!(
        ".{}.{}.tdpart",
        destination_name,
        uuid::Uuid::new_v4()
    )))
}

// Video inspection and captions.
pub(crate) fn inferred_mime_type(path: &str) -> &'static str {
    match std::path::Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "txt" => "text/plain",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

#[cfg(desktop)]
pub(super) async fn prepare_video_upload_metadata(
    source: &str,
    name: &str,
    mode: VideoUploadMode,
    account: &crate::workspace::AccountGuard,
    cancel: &mut oneshot::Receiver<()>,
    resource: Option<std::path::PathBuf>,
    bandwidth: Arc<BandwidthManager>,
) -> Result<Option<crate::desktop_video_upload::VideoUploadMetadata>, String> {
    crate::desktop_video_upload::prepare_for_account(
        crate::desktop_video_upload::VideoSource {
            path: source,
            upload_name: name,
            media_mode: mode == VideoUploadMode::Media,
            mime_type: inferred_mime_type(name),
        },
        resource,
        crate::desktop_video_upload::VideoUploadContext {
            account,
            bandwidth,
            cancel,
        },
    )
    .await
}

#[cfg(not(desktop))]
pub(super) fn is_mp4_family_video(path: &str) -> bool {
    matches!(
        std::path::Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str(),
        "mp4" | "m4v" | "mov"
    )
}

#[cfg(not(desktop))]
#[derive(Clone, Copy)]
pub(super) struct VideoUploadMetadata {
    pub(super) duration: std::time::Duration,
    pub(super) width: i32,
    pub(super) height: i32,
    pub(super) mime_type: &'static str,
}

#[cfg(not(desktop))]
pub(super) async fn inspect_mp4_video(
    source_path: &str,
    upload_name: &str,
) -> Result<VideoUploadMetadata, String> {
    let source_path = source_path.to_string();
    let parsed = tokio::task::spawn_blocking(move || {
        let mut source = std::fs::File::open(&source_path).map_err(|error| {
            format!("Could not open the video for metadata inspection: {error}")
        })?;
        let context = mp4parse::read_mp4(&mut source)
            .map_err(|error| format!("Could not read MP4 video metadata: {error}"))?;
        let track = context
            .tracks
            .iter()
            .find(|track| track.track_type == mp4parse::TrackType::Video)
            .ok_or_else(|| "The selected file does not contain a video track".to_string())?;

        let duration_secs = match (track.duration.as_ref(), track.timescale.as_ref()) {
            (Some(duration), Some(timescale)) if timescale.0 > 0 => {
                duration.0 as f64 / timescale.0 as f64
            }
            _ => 0.0,
        };
        let track_header = track
            .tkhd
            .as_ref()
            .ok_or_else(|| "The video does not contain display dimensions".to_string())?;
        let mut width = track_header.width >> 16;
        let mut height = track_header.height >> 16;
        if track_header.matrix.b != 0 || track_header.matrix.c != 0 {
            std::mem::swap(&mut width, &mut height);
        }
        if width == 0 || height == 0 {
            return Err("The video has invalid display dimensions".to_string());
        }
        Ok::<_, String>((duration_secs, width, height))
    })
    .await
    .map_err(|error| format!("Video metadata inspection failed: {error}"))?
    .map_err(|error| {
        format!(
            "[VIDEO_METADATA_UNAVAILABLE] {error}. Choose File mode to upload this video without an inline preview"
        )
    })?;
    Ok(VideoUploadMetadata {
        duration: if parsed.0.is_finite() && parsed.0 >= 0.0 {
            std::time::Duration::from_secs_f64(parsed.0)
        } else {
            std::time::Duration::ZERO
        },
        width: i32::try_from(parsed.1).unwrap_or(i32::MAX),
        height: i32::try_from(parsed.2).unwrap_or(i32::MAX),
        mime_type: inferred_mime_type(upload_name),
    })
}

/// Telegram's regular-account media caption limit is 1024 characters.
/// Keep Unicode scalars intact and count UTF-16 units conservatively, without
/// applying Markdown/HTML parsing to literal filenames. Encrypted uploads never
/// use this caption path: their metadata stays inside the encrypted envelope.
#[cfg(desktop)]
pub(super) fn video_filename_caption_text(filename: &str, enabled: Option<bool>) -> String {
    crate::desktop_video_upload::caption(filename, enabled)
}

// Progress, cancellation and resumable transfer streams.
pub(super) use crate::commands::flood::wait_for_telegram_cooldown;

/// Async reader wrapper that tracks bytes read for progress reporting.
/// Wraps a tokio File and counts how many bytes have been consumed.
pub(crate) struct ProgressReader {
    inner: Box<dyn tokio::io::AsyncRead + Send + Unpin>,
    bytes_read: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl ProgressReader {
    pub(super) async fn from_source(
        path: &str,
        counter: Arc<std::sync::atomic::AtomicU64>,
        size: u64,
        captured: Option<Box<dyn tokio::io::AsyncRead + Send + Unpin>>,
    ) -> Result<(Self, u64), String> {
        if let Some(inner) = captured {
            Ok((
                Self {
                    inner,
                    bytes_read: counter,
                },
                size,
            ))
        } else {
            Self::with_counter(path, counter).await
        }
    }

    /// Open `path` counting into this upload attempt's progress counter.
    pub(crate) async fn with_counter(
        path: &str,
        counter: std::sync::Arc<std::sync::atomic::AtomicU64>,
    ) -> Result<(Self, u64), String> {
        let file = tokio::fs::File::open(path)
            .await
            .map_err(|e| e.to_string())?;
        let size = file.metadata().await.map_err(|e| e.to_string())?.len();
        Ok((
            Self {
                inner: Box::new(tokio::io::BufReader::new(file)),
                bytes_read: counter,
            },
            size,
        ))
    }
}

impl tokio::io::AsyncRead for ProgressReader {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let result = std::pin::Pin::new(&mut self.inner).poll_read(cx, buf);
        if let std::task::Poll::Ready(Ok(())) = &result {
            let after = buf.filled().len();
            let delta = (after - before) as u64;
            self.bytes_read
                .fetch_add(delta, std::sync::atomic::Ordering::Relaxed);
        }
        result
    }
}

/// Stops a background task when the operation that started it ends.
pub(crate) struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Report an upload's progress from the bytes its reader has consumed.
pub(crate) fn spawn_upload_progress(
    app: &tauri::AppHandle,
    cancelled: Arc<tokio::sync::RwLock<HashSet<String>>>,
    transfer_id: &str,
    total_bytes: u64,
    counter: std::sync::Arc<std::sync::atomic::AtomicU64>,
) -> Option<AbortOnDrop> {
    if transfer_id.is_empty() {
        return None;
    }
    let app = app.clone();
    Some(watch_upload_progress(
        cancelled,
        transfer_id,
        total_bytes,
        counter,
        move |payload| {
            let _ = app.emit("upload-progress", payload);
        },
    ))
}

/// Telegram accepts several parts in flight. A reader can fill those slots in
/// one tick, then wait for replies. Keep byte updates responsive and measure
/// speed separately, including the quiet time between batches.
pub(super) fn watch_upload_progress(
    cancelled: Arc<tokio::sync::RwLock<HashSet<String>>>,
    transfer_id: &str,
    total_bytes: u64,
    counter: Arc<std::sync::atomic::AtomicU64>,
    emit: impl Fn(ProgressPayload) + Send + 'static,
) -> AbortOnDrop {
    use std::time::{Duration, Instant};

    let transfer_id = transfer_id.to_owned();
    AbortOnDrop(tokio::spawn(async move {
        let mut window_start = Instant::now();
        let mut window_bytes = 0;
        let mut last_advance = window_start;
        let mut last_report = None;
        let mut speed = 0;

        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if cancelled.read().await.contains(&transfer_id) {
                break;
            }
            let current = counter.load(std::sync::atomic::Ordering::Relaxed);
            let now = Instant::now();
            if last_report.is_none_or(|(bytes, _)| current != bytes) {
                last_advance = now;
            }
            // Count an empty window towards the next burst's elapsed time.
            // A longer stall clears the rate even without another byte update.
            let elapsed = now.duration_since(window_start);
            let stalled = now.duration_since(last_advance) >= Duration::from_secs(2);
            if stalled || (elapsed >= Duration::from_secs(1) && current > window_bytes) {
                speed = if stalled {
                    0
                } else {
                    ((current - window_bytes) as f64 / elapsed.as_secs_f64()) as u64
                };
                window_start = now;
                window_bytes = current;
            }
            if last_report != Some((current, speed)) {
                let percent = if total_bytes == 0 {
                    0
                } else {
                    ((current as f64 / total_bytes as f64) * 100.0).min(99.0) as u8
                };
                emit(ProgressPayload {
                    id: transfer_id.clone(),
                    percent,
                    uploaded_bytes: current.min(total_bytes),
                    total_bytes,
                    speed_bytes_per_sec: speed,
                });
                last_report = Some((current, speed));
            }
            if stalled && current >= total_bytes {
                break;
            }
        }
    }))
}

static UPLOAD_CANCELLATIONS: OnceLock<Mutex<HashMap<String, oneshot::Sender<()>>>> =
    OnceLock::new();

pub(super) fn get_upload_cancellations() -> &'static Mutex<HashMap<String, oneshot::Sender<()>>> {
    UPLOAD_CANCELLATIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) async fn cancel_running_transfer(
    transfer_id: String,
    state: State<'_, TelegramState>,
) -> Result<bool, String> {
    log::info!("Cancelling transfer: {}", transfer_id);
    state
        .cancelled_transfers
        .write()
        .await
        .insert(transfer_id.clone());
    state.flood_notify.notify_waiters();
    if let Some(tx) = get_upload_cancellations()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&transfer_id)
    {
        let _ = tx.send(());
    }
    Ok(true)
}

/// Lets `cmd_cancel_transfer` stop an upload for as long as it is running.
pub(crate) struct UploadCancellation {
    transfer_id: String,
    /// Keeps the channel open for an upload nobody can address.
    _unaddressed: Option<oneshot::Sender<()>>,
}

impl UploadCancellation {
    pub(crate) fn register(transfer_id: &str) -> (Self, oneshot::Receiver<()>) {
        let (sender, receiver) = oneshot::channel();
        let unaddressed = if transfer_id.is_empty() {
            Some(sender)
        } else {
            get_upload_cancellations()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(transfer_id.to_string(), sender);
            None
        };
        (
            Self {
                transfer_id: transfer_id.to_string(),
                _unaddressed: unaddressed,
            },
            receiver,
        )
    }
}

impl Drop for UploadCancellation {
    fn drop(&mut self) {
        if !self.transfer_id.is_empty() {
            get_upload_cancellations()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&self.transfer_id);
        }
    }
}

pub(super) struct UploadStreamSpec<'a> {
    pub state: &'a crate::TelegramState,
    pub folder: Option<i64>,
    pub total_bytes: u64,
    pub remote_name: String,
    pub checkpoint: Option<&'a ProtectedCheckpoint>,
}

/// Send `reader`, positioned at the first byte, to Telegram. A resumable
/// upload skips the parts an earlier attempt delivered.
pub(super) async fn send_upload_stream<R: tokio::io::AsyncRead + Unpin + Send>(
    client: &grammers_client::Client,
    resumable: Option<&ResumableUpload>,
    reader: &mut R,
    spec: UploadStreamSpec<'_>,
    cancel: &mut oneshot::Receiver<()>,
    traffic: crate::traffic::Traffic,
) -> Result<SentParts, String> {
    let UploadStreamSpec {
        state,
        folder,
        total_bytes,
        remote_name,
        checkpoint,
    } = spec;
    let upload = async {
        match resumable {
            Some(resumable) => {
                let sink = crate::resumable_upload::PacedSink {
                    sink: TelegramSink {
                        client,
                        state,
                        account: &traffic.account,
                        folder,
                    },
                    traffic: traffic.clone(),
                };
                match resumable
                    .upload(&sink, reader, total_bytes, &remote_name, checkpoint)
                    .await
                {
                    Ok(parts) => {
                        let resumed = parts.resumed_parts > 0;
                        if resumed {
                            log::info!(
                                "Upload continued after {} of {} parts",
                                parts.resumed_parts,
                                parts.total_parts
                            );
                        }
                        Ok(SentParts::Done {
                            file: parts.into_uploaded(),
                            resumed,
                        })
                    }
                    Err(UploadError::Stale(reason)) => {
                        log::info!("Upload starts over: {reason}");
                        Ok(SentParts::Restart)
                    }
                    Err(UploadError::Failed(error)) => Err(error),
                }
            }
            None => {
                let mut reader =
                    crate::traffic::Reader::new(reader, traffic.clone()).for_upload(state, folder);
                #[cfg(feature = "native-e2e")]
                if crate::native_e2e::upload_dedup::me().is_some() {
                    let file = crate::native_e2e::upload_dedup::transmit(
                        &mut reader,
                        total_bytes,
                        remote_name,
                    )
                    .await?;
                    return Ok(SentParts::Done {
                        file,
                        resumed: false,
                    });
                }
                TelegramSink {
                    client,
                    state,
                    account: &traffic.account,
                    folder,
                }
                .upload_stream(&mut reader, total_bytes as usize, remote_name)
                .await
                .map(|file| SentParts::Done {
                    file,
                    resumed: false,
                })
                .map_err(map_error)
            }
        }
    };
    tokio::select! {
        result = upload => result,
        _ = cancel => Ok(SentParts::Cancelled),
    }
}

// TDENC2 stream preparation and resumed publication.
#[derive(Serialize)]
struct ProtectedFileMetadata<'a> {
    schema_version: u16,
    original_name: &'a str,
    mime_type: &'a str,
    /// Where Folder Sync keeps this file, relative to its mapped folder. A
    /// protected file's caption and remote name say nothing about it, so the
    /// path travels inside the encrypted metadata. Earlier releases ignore
    /// the field.
    #[serde(skip_serializing_if = "Option::is_none")]
    sync_path: Option<&'a str>,
}

/// Build the production vault slot for a TDENC2 upload.
pub(crate) fn vault_encryption_slot(
    wrapping_key: &SecretKey,
    file_uuid: &[u8; 16],
    dek: &SecretKey,
) -> Result<KeySlotEntry, String> {
    let ctx = KeySlotContext {
        file_uuid,
        format_version: policy::FORMAT_VERSION,
    };
    let salt = random::random_salt();
    let slot_kind = policy::SlotKind::Vault as u8;
    let slot_id = 0;
    let file_wrapping_key =
        kdf::derive_file_wrapping_key(wrapping_key, file_uuid, &salt, slot_kind, slot_id)
            .map_err(|e| format!("Failed to derive file wrapping key: {}", e))?;
    wrap_dek(
        &ctx,
        dek,
        &file_wrapping_key,
        SlotParameters {
            kind: slot_kind,
            slot_id,
            kdf_algorithm: policy::KdfAlgorithm::HkdfSha256 as u16,
            argon2_memory_kib: 0,
            argon2_iterations: 0,
            argon2_parallelism: 0,
            salt,
        },
    )
    .map_err(|e| format!("Failed to wrap DEK: {}", e))
}

/// Continue the envelope an interrupted upload began, but only if it is the
/// envelope this upload would create: the same size, protection and protected
/// metadata, with every key slot opened by the credentials supplied now.
/// Otherwise the upload gets a new envelope with new keys.
fn resumed_envelope_session(
    proof: &SourceProof,
    plaintext_size: u64,
    protection_mode: UploadProtectionMode,
    vault_key: Option<&SecretKey>,
    prompt_passphrase: Option<&SecretBytes>,
    metadata_plaintext: &[u8],
) -> Option<EncryptionSession> {
    let header_bytes = &proof.recorded.as_ref()?.header;
    let header = EnvelopeHeader::parse(header_bytes).ok()?;
    if header.core.total_plaintext_length != plaintext_size
        || header.core.chunk_size != policy::DEFAULT_CHUNK_SIZE
        || protection_mode_from_header(&header).ok()? != protection_mode.registry_name()
    {
        return None;
    }
    let mut dek: Option<SecretKey> = None;
    for slot in &header.key_slots {
        let unwrapped = unwrap_slot_dek(&header, slot, vault_key, prompt_passphrase)?;
        if dek
            .as_ref()
            .is_some_and(|dek| dek.expose() != unwrapped.expose())
        {
            return None;
        }
        dek = Some(unwrapped);
    }
    let dek = dek?;
    if !proof.matches(&dek)
        || header.verify_and_decrypt_metadata(&dek).ok()?.as_slice() != metadata_plaintext
    {
        return None;
    }
    EncryptionSession::from_header(header_bytes.to_vec(), dek).ok()
}

/// A new envelope: fresh keys, wrapped for the vault and/or a file passphrase.
fn new_envelope_session(
    plaintext_size: u64,
    protection_mode: UploadProtectionMode,
    vault_key: Option<&SecretKey>,
    prompt_passphrase: Option<&SecretBytes>,
    metadata_plaintext: zeroize::Zeroizing<Vec<u8>>,
) -> Result<EncryptionSession, String> {
    let dek = SecretKey::new(random::random_key());
    let file_uuid = random::random_uuid();
    let nonce_prefix = random::random_nonce_prefix();
    let ctx = KeySlotContext {
        file_uuid: &file_uuid,
        format_version: policy::FORMAT_VERSION,
    };
    let mut key_slots = Vec::with_capacity(
        if protection_mode == UploadProtectionMode::VaultAndPassphrase {
            2
        } else {
            1
        },
    );

    if let Some(wrapping_key) = vault_key {
        key_slots.push(vault_encryption_slot(wrapping_key, &file_uuid, &dek)?);
    }

    if let Some(passphrase) = prompt_passphrase {
        let salt = random::random_salt();
        let slot_kind = policy::SlotKind::Passphrase as u8;
        let slot_id = if key_slots.is_empty() { 0 } else { 1 };
        let memory_kib = policy::ARGON2_MEMORY_FLOOR_KIB;
        let iterations = policy::ARGON2_ITERATIONS_FLOOR;
        let parallelism = policy::ARGON2_PARALLELISM_FLOOR;
        let file_wrapping_key = kdf::derive_passphrase_key(
            passphrase.expose(),
            &salt,
            memory_kib,
            iterations,
            parallelism,
        )
        .map_err(|e| format!("Failed to derive passphrase key: {}", e))?;
        let slot = wrap_dek(
            &ctx,
            &dek,
            &file_wrapping_key,
            SlotParameters {
                kind: slot_kind,
                slot_id,
                kdf_algorithm: policy::KdfAlgorithm::Argon2id as u16,
                argon2_memory_kib: memory_kib,
                argon2_iterations: iterations,
                argon2_parallelism: parallelism,
                salt,
            },
        )
        .map_err(|e| format!("Failed to wrap DEK: {}", e))?;
        key_slots.push(slot);
    }

    EncryptionSession::new_with_keys(
        plaintext_size,
        key_slots,
        metadata_plaintext,
        dek,
        file_uuid,
        nonce_prefix,
    )
    .map_err(|e| format!("Failed to create encryption session: {}", e))
}

/// The readable stream of one protected upload, with what identifies it.
pub(crate) struct ProtectedUploadStream<R: tokio::io::AsyncRead + Unpin> {
    pub reader: EncryptingReader<R>,
    pub header: Vec<u8>,
    pub file_uuid: [u8; 16],
    pub remote_name: String,
    pub ciphertext_size: u64,
    pub checkpoint: Option<ProtectedCheckpoint>,
    #[cfg(feature = "native-e2e")]
    pub continued: bool,
}

/// Encode what a protected file keeps inside its envelope about itself.
pub(crate) fn protected_metadata_bytes(
    path: &str,
    protect_metadata: bool,
    sync_path: Option<&str>,
) -> Result<zeroize::Zeroizing<Vec<u8>>, String> {
    if !protect_metadata {
        return Ok(zeroize::Zeroizing::new(Vec::new()));
    }
    let original_name = std::path::Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Encrypted file");
    serde_json::to_vec(&ProtectedFileMetadata {
        schema_version: 1,
        original_name,
        mime_type: inferred_mime_type(path),
        sync_path,
    })
    .map(zeroize::Zeroizing::new)
    .map_err(|e| format!("Failed to encode protected metadata: {}", e))
}

fn prepare_protected_envelope(
    plaintext_size: u64,
    protection_mode_name: &str,
    vault_key: Option<&SecretKey>,
    prompt_passphrase: Option<&SecretBytes>,
    metadata_plaintext: zeroize::Zeroizing<Vec<u8>>,
    proof: Option<&SourceProof>,
) -> Result<(EncryptionSession, bool), String> {
    let protection_mode = UploadProtectionMode::parse(Some(protection_mode_name))?;
    let continued_session = proof.and_then(|proof| {
        resumed_envelope_session(
            proof,
            plaintext_size,
            protection_mode,
            vault_key,
            prompt_passphrase,
            &metadata_plaintext,
        )
    });
    let continued = continued_session.is_some();
    let session = match continued_session {
        Some(session) => session,
        None => new_envelope_session(
            plaintext_size,
            protection_mode,
            vault_key,
            prompt_passphrase,
            metadata_plaintext,
        )?,
    };
    Ok((session, continued))
}

fn attach_protected_envelope<R: tokio::io::AsyncRead + Unpin>(
    plaintext: R,
    session: EncryptionSession,
    continued: bool,
    proof: Option<SourceProof>,
) -> Result<ProtectedUploadStream<R>, String> {
    let file_uuid = session.file_uuid;
    let header = session.header_bytes.clone();
    let ciphertext_size = session.total_ciphertext_length;
    let b32_name = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(file_uuid);
    let remote_name = format!("tdrive_{}.tdenc", &b32_name[..b32_name.len().min(32)]);
    let mut reader = EncryptingReader::new(plaintext, session);
    let checkpoint = if let Some(source) = proof {
        let saved = if continued {
            source
                .recorded
                .ok_or("Missing protected upload checkpoint")?
        } else {
            source.seal(&reader.session)?
        };
        reader.verify_source(source.prefixes);
        Some(saved)
    } else {
        None
    };
    Ok(ProtectedUploadStream {
        reader,
        checkpoint,
        header,
        file_uuid,
        remote_name,
        ciphertext_size,
        #[cfg(feature = "native-e2e")]
        continued,
    })
}

/// Prepare fresh/resumed passphrase slots on the bounded blocking pool, then
/// attach the application's async reader without moving file I/O to that pool.
pub(crate) async fn protected_upload_stream_off_worker<R: tokio::io::AsyncRead + Unpin>(
    plaintext: R,
    plaintext_size: u64,
    protection_mode_name: &str,
    vault_key: Option<&SecretKey>,
    prompt_passphrase: Option<&SecretBytes>,
    metadata_plaintext: zeroize::Zeroizing<Vec<u8>>,
    proof: Option<SourceProof>,
) -> Result<ProtectedUploadStream<R>, String> {
    let mode = protection_mode_name.to_string();
    let vault_key = vault_key.cloned();
    let passphrase = prompt_passphrase.cloned();
    let (prepared, proof) = kdf::blocking(move || {
        let prepared = prepare_protected_envelope(
            plaintext_size,
            &mode,
            vault_key.as_ref(),
            passphrase.as_ref(),
            metadata_plaintext,
            proof.as_ref(),
        );
        (prepared, proof)
    })
    .await?;
    let (session, continued) = prepared?;
    attach_protected_envelope(plaintext, session, continued, proof)
}

/// A retry can have produced a fresh encryption session even when Telegram
/// acknowledges the original post. Populate its registry entry from the
/// accepted message's bounded header, never from the replacement ciphertext.
pub(super) async fn recovered_upload_envelope(
    account: &crate::workspace::AccountGuard,
    client: &grammers_client::Client,
    peer: &Peer,
    folder_id: Option<i64>,
    message_id: i32,
) -> Result<EncryptedFileRecord, String> {
    account.validate()?;
    let messages = client
        .get_messages_by_id(peer, &[message_id])
        .await
        .map_err(map_error)?;
    account.validate()?;
    let message = messages
        .into_iter()
        .flatten()
        .find(|m| m.id() == message_id && m.peer_ref().id == peer.id())
        .ok_or("The previously accepted encrypted message is unavailable")?;
    let media = message
        .media()
        .ok_or("The previously accepted upload has no media")?;
    resolve_remote_envelope(
        account,
        client,
        folder_id,
        message_id,
        &media,
        message.text(),
    )
    .await?
    .ok_or("The previously accepted upload has no encrypted envelope".into())
}
