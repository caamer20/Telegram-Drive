use crate::bandwidth::{BandwidthManager, BandwidthReservation};
use crate::commands::utils::preview_message;
use crate::crypto::policy::{ensure_plaintext_media, PlaintextUse};
use crate::mp4_utils;
use crate::workspace::AccountGuard;
use crate::TelegramState;
use grammers_client::types::Media;
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};

#[derive(serde::Serialize)]
pub struct VideoMetadata {
    pub duration_secs: Option<f64>,
    pub video_codec: Option<String>,
    pub has_audio: bool,
    pub track_count: usize,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[tauri::command]
pub async fn cmd_get_video_metadata(
    message_id: i32,
    folder_id: Option<i64>,
    state: State<'_, TelegramState>,
    app: AppHandle,
    bw_state: State<'_, Arc<BandwidthManager>>,
) -> Result<VideoMetadata, String> {
    let root = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let account = AccountGuard::open(&root, None)?;
    let (client, media) = plain_video(&state, &account, folder_id, message_id)
        .await?
        .ok_or("Not connected to Telegram")?;
    probe_plain_metadata(&account, &client, &media, &bw_state).await
}

/// Share the same checked remote identity across plain-video consumers.
/// Offline callers may reuse a cache only when no protection is registered.
pub(crate) async fn plain_video(
    state: &TelegramState,
    account: &AccountGuard,
    folder_id: Option<i64>,
    message_id: i32,
) -> Result<Option<(grammers_client::Client, Media)>, String> {
    let client = state.client.lock().await.clone();
    let Some(client) = client else {
        crate::workspace::envelope_cache::require_unregistered(
            account, folder_id, message_id, None,
        )
        .await?;
        return Ok(None);
    };
    let msg = preview_message(&client, state, account, folder_id, message_id).await?;
    let media = msg.media().ok_or("No media")?;
    ensure_plaintext_media(
        account,
        &client,
        folder_id,
        message_id,
        &media,
        msg.text(),
        PlaintextUse::Preview,
    )
    .await?;
    let Media::Document(doc) = &media else {
        return Err("Not a document".into());
    };
    crate::workspace::envelope_cache::require_unregistered(
        account,
        folder_id,
        message_id,
        Some(doc.id()),
    )
    .await?;
    Ok(Some((client, media)))
}

/// Probe only the document that passed the media policy. Resolving a message
/// a second time could return a replacement that was never checked.
pub(crate) async fn probe_plain_metadata(
    account: &AccountGuard,
    client: &grammers_client::Client,
    media: &Media,
    bandwidth: &Arc<BandwidthManager>,
) -> Result<VideoMetadata, String> {
    account.validate()?;
    let Media::Document(document) = media else {
        return Err("Not a document".into());
    };
    let size = u64::try_from(document.size()).map_err(|_| "Invalid video length")?;
    let limit = size.min(2 * 1024 * 1024);
    let mut quota = ProbeQuota {
        hold: BandwidthReservation::download(bandwidth.clone(), limit)?,
        read: 0,
    };
    let buffer = download_bytes(account, client, media, limit as usize, &mut quota).await?;
    drop(quota);
    account.validate()?;
    let meta = parse_mp4_metadata(&buffer)?;
    let (width, height) = mp4_utils::scan_video_tkhd_dimensions(&buffer);

    account.validate()?;
    Ok(VideoMetadata {
        duration_secs: meta.duration_secs,
        video_codec: meta.video_codec,
        has_audio: meta.has_audio,
        track_count: meta.track_count,
        width,
        height,
    })
}

// ── Internal helpers ─────────────────────────────────────────────────

struct ParsedMetadata {
    duration_secs: Option<f64>,
    video_codec: Option<String>,
    has_audio: bool,
    track_count: usize,
}

/// Even an interrupted probe consumed the bytes already delivered.
struct ProbeQuota {
    hold: BandwidthReservation,
    read: u64,
}
impl Drop for ProbeQuota {
    fn drop(&mut self) {
        if self.read > 0 {
            if self.hold.resize(self.read).is_err() {
                log::error!("Cannot resize the video probe bandwidth reservation");
            }
            self.hold.commit();
        }
    }
}

/// Download at most the first 2 MB from a Telegram document.
async fn download_bytes(
    account: &AccountGuard,
    client: &grammers_client::Client,
    media: &Media,
    max_bytes: usize,
    quota: &mut ProbeQuota,
) -> Result<Vec<u8>, String> {
    #[cfg(feature = "native-e2e")]
    if let Ok(bytes) = crate::native_e2e::PREVIEW_SOURCE.try_with(|source| {
        let length = max_bytes.min(source.bytes.len());
        source
            .downloaded
            .fetch_add(length as u64, std::sync::atomic::Ordering::SeqCst);
        source.bytes[..length].to_vec()
    }) {
        quota.read = bytes.len() as u64;
        return Ok(bytes);
    }
    let mut buffer: Vec<u8> = Vec::with_capacity(max_bytes);
    let mut download_iter = client.iter_download(media);
    download_iter = download_iter.chunk_size(65536);

    while buffer.len() < max_bytes {
        account.validate()?;
        match download_iter.next().await {
            Ok(Some(chunk)) => {
                let remaining = max_bytes.saturating_sub(buffer.len());
                let take = std::cmp::min(chunk.len(), remaining);
                buffer.extend_from_slice(&chunk[..take]);
                quota.read = buffer.len() as u64;
            }
            Ok(None) => break,
            Err(e) => return Err(format!("Download error: {e}")),
        }
    }
    if buffer.is_empty() {
        return Err("Downloaded zero bytes".to_string());
    }
    Ok(buffer)
}

fn parse_mp4_metadata(buffer: &[u8]) -> Result<ParsedMetadata, String> {
    let mut cursor = std::io::Cursor::new(buffer);
    let context = mp4parse::read_mp4(&mut cursor).map_err(|e| format!("MP4 parse error: {e}"))?;

    let video_track = context
        .tracks
        .iter()
        .find(|t| t.track_type == mp4parse::TrackType::Video);

    let has_audio = context
        .tracks
        .iter()
        .any(|t| t.track_type == mp4parse::TrackType::Audio);

    let duration_secs = video_track.and_then(|t| {
        let d = t.duration.as_ref()?;
        let ts = t.timescale.as_ref()?;
        Some((d.0 as f64) / (ts.0 as f64))
    });

    Ok(ParsedMetadata {
        duration_secs,
        video_codec: None,
        has_audio,
        track_count: context.tracks.len(),
    })
}
