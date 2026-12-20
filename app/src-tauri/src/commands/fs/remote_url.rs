//! Validated remote downloads and publication to Telegram.

use crate::bandwidth::{BandwidthManager, BandwidthReservation};
#[cfg(desktop)]
use crate::commands::content_upload::{Decision, Dedup, Source};
use crate::commands::utils::{map_error, resolve_peer};
use crate::db::DbConnection;
use crate::vpn_optimizer::{backoff_ms, NetworkConfig};
use crate::{upload_publication, TelegramState};
use std::sync::Arc;
use tauri::{Emitter, Manager, State};

#[cfg(not(desktop))]
use super::get_upload_cancellations;
#[cfg(not(desktop))]
use super::prepare_file_message;
#[cfg(desktop)]
use super::UploadCancellation;
use super::{
    capture_transfer_account, cmd_upload_file_inner, pace_download, prepare_video_upload_metadata,
    video_filename_caption_text, wait_for_telegram_cooldown, LocalUpload, PartialFileGuard,
    ProgressReader, TransferContext, UploadOptions, UploadProtectionMode, VideoUploadMode,
};

#[derive(Clone, serde::Serialize)]
struct RemoteProgressPayload {
    id: String,
    phase: &'static str,
    percent: u8,
    speed: u64,
    uploaded_bytes: u64,
    total_bytes: u64,
}

mod resume;
pub(crate) use resume::discard_interrupted_url;
const MAX_REMOTE_UPLOAD_BYTES: u64 = crate::crypto::policy::TELEGRAM_MAX_FILE_SIZE;
const MAX_REMOTE_REDIRECTS: usize = 10;

fn is_public_remote_ip(address: std::net::IpAddr) -> bool {
    match address {
        std::net::IpAddr::V4(ip) => {
            let octets = ip.octets();
            !(ip.is_unspecified()
                || ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_multicast()
                || ip.is_broadcast()
                || octets[0] == 0
                || (octets[0] == 100 && (64..=127).contains(&octets[1]))
                || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
                || (octets[0] == 192 && octets[1] == 0 && octets[2] == 2)
                || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19))
                || (octets[0] == 198 && octets[1] == 51 && octets[2] == 100)
                || (octets[0] == 203 && octets[1] == 0 && octets[2] == 113)
                || octets[0] >= 240)
        }
        std::net::IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return is_public_remote_ip(std::net::IpAddr::V4(mapped));
            }
            let segments = ip.segments();
            !(ip.is_unspecified()
                || ip.is_loopback()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.is_multicast()
                || (segments[0] == 0x2001 && segments[1] == 0x0db8))
        }
    }
}

fn validate_remote_url_syntax(url: &reqwest::Url) -> Result<(), String> {
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err("Only HTTP and HTTPS URLs can be uploaded".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Credentials embedded in upload URLs are not allowed".to_string());
    }
    let host = url
        .host_str()
        .ok_or_else(|| "The upload URL has no hostname".to_string())?;
    let normalized = host.trim_end_matches('.').to_ascii_lowercase();
    if normalized == "localhost"
        || normalized.ends_with(".localhost")
        || normalized.ends_with(".local")
        || normalized.ends_with(".internal")
        || normalized.ends_with(".lan")
        || normalized.ends_with(".home")
    {
        return Err("Upload URLs cannot target local or private hosts".to_string());
    }
    if let Ok(address) = normalized.parse::<std::net::IpAddr>() {
        if !is_public_remote_ip(address) {
            return Err("Upload URLs cannot target private or reserved IP addresses".to_string());
        }
    }
    Ok(())
}

async fn resolve_public_remote_addrs(
    url: &reqwest::Url,
) -> Result<Vec<std::net::SocketAddr>, String> {
    validate_remote_url_syntax(url)?;
    let host = url
        .host_str()
        .ok_or_else(|| "The upload URL has no hostname".to_string())?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| "The upload URL has no usable port".to_string())?;
    #[cfg(feature = "native-e2e")]
    if let Some(test) = crate::native_e2e::remote_upload::address(host, port) {
        return test;
    }
    let mut addresses = tokio::net::lookup_host((host, port))
        .await
        .map_err(|error| format!("Unable to resolve the upload URL hostname: {error}"))?
        .collect::<Vec<_>>();
    addresses.sort_unstable();
    addresses.dedup();
    if addresses.is_empty() {
        return Err("The upload URL hostname did not resolve".to_string());
    }
    if addresses
        .iter()
        .any(|address| !is_public_remote_ip(address.ip()))
    {
        return Err("The upload URL resolved to a private or reserved network address".to_string());
    }
    Ok(addresses)
}

fn redirect_target(current: &reqwest::Url, location: &str) -> Result<reqwest::Url, String> {
    let target = current
        .join(location)
        .map_err(|error| format!("The upload server returned an invalid redirect: {error}"))?;
    validate_remote_url_syntax(&target)?;
    Ok(target)
}

async fn validated_remote_get(
    initial_url: reqwest::Url,
    range: Option<&resume::Range<'_>>,
    net_config: &NetworkConfig,
) -> Result<(reqwest::Url, reqwest::Response), String> {
    let mut current = initial_url;
    for redirect_count in 0..=MAX_REMOTE_REDIRECTS {
        let addresses = resolve_public_remote_addrs(&current).await?;
        let host = current
            .host_str()
            .ok_or_else(|| "The upload URL has no hostname".to_string())?;
        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .no_gzip()
            .no_deflate()
            .no_brotli()
            .no_zstd()
            .connect_timeout(std::time::Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            // Pin the validated DNS result so a second resolver lookup cannot
            // rebind a public hostname to a private address.
            .resolve_to_addrs(host, &addresses);

        if net_config.is_proxy_active() {
            if let Some(proxy_url) = net_config.effective_proxy_url() {
                let proxy = reqwest::Proxy::all(&proxy_url)
                    .map_err(|error| format!("The configured proxy is invalid: {error}"))?;
                builder = builder.proxy(proxy);
            }
        }

        let client = builder.build().map_err(|error| error.to_string())?;
        let mut request = client
            .get(current.clone())
            .header(reqwest::header::ACCEPT_ENCODING, "identity");
        // Validators describe a single resource. Never forward them to
        // a different redirect target, even on the same host.
        if let Some(range) = range.filter(|r| r.url == current.as_str()) {
            request = request
                .header(reqwest::header::RANGE, format!("bytes={}-", range.start))
                .header(reqwest::header::IF_RANGE, range.validator);
        }
        let response = request
            .send()
            .await
            .map_err(|error| error.without_url().to_string())?;
        if response.status().is_redirection() {
            if redirect_count == MAX_REMOTE_REDIRECTS {
                return Err("The upload URL exceeded the redirect limit".to_string());
            }
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| {
                    "The upload server returned a redirect without a valid location".to_string()
                })?;
            current = redirect_target(&current, location)?;
            continue;
        }
        if range.is_some() && response.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            return Ok((current, response));
        }
        let response = response.error_for_status().map_err(|error| {
            format!(
                "The upload server returned an error: {}",
                error.without_url()
            )
        })?;
        return Ok((current, response));
    }
    Err("The upload URL exceeded the redirect limit".to_string())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri command dependency injection is intentionally explicit.
pub async fn cmd_upload_from_url(
    url: String,
    folder_id: Option<i64>,
    transfer_id: String,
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
    crate::temp_artifacts::validate_transfer_id(&transfer_id)?;
    let account = capture_transfer_account(&app_handle, &transfer_id, owner_id.as_deref()).await?;
    let limiter = state.inner();
    let result = crate::workspace::with_operation_account(
        &account,
        Box::pin(cmd_upload_from_url_owned(
            RemoteUpload {
                url,
                transfer_id,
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
        )),
    )
    .await;
    limiter
        .finish_operation(
            &account,
            crate::commands::flood::Operation::Upload(folder_id),
            result,
        )
        .await
}

struct RemoteUpload {
    url: String,
    transfer_id: String,
    options: UploadOptions,
}

async fn cmd_upload_from_url_owned(
    request: RemoteUpload,
    context: TransferContext<'_>,
) -> Result<String, String> {
    let RemoteUpload {
        url,
        transfer_id,
        options,
    } = request;
    let TransferContext {
        app_handle,
        state,
        bw_state,
        net_config,
        ..
    } = &context;
    let transfer_account = capture_transfer_account(app_handle, &transfer_id, None).await?;

    let initial_url =
        reqwest::Url::parse(&url).map_err(|error| format!("Invalid upload URL: {error}"))?;
    validate_remote_url_syntax(&initial_url)?;
    let parsed_protection = UploadProtectionMode::parse(options.protection_mode.as_deref())?;
    let limit = if parsed_protection == UploadProtectionMode::Standard {
        MAX_REMOTE_UPLOAD_BYTES
    } else {
        crate::crypto::policy::max_plaintext_size_for_telegram()
    };
    let temp_dir = crate::temp_artifacts::staging_root()
        .map_err(|error| format!("Could not prepare private staging storage: {error}"))?;
    let mut stage = resume::Stage::new(&temp_dir, &transfer_id, transfer_account.owner)?;
    let (final_url, res, mut downloaded, known_size) = resume::until_cancelled(
        &transfer_account,
        state,
        &transfer_id,
        stage.request(initial_url, net_config, limit),
    )
    .await??;
    transfer_account.validate()?;
    let headers = res.headers();

    // Reject HTML pages — they're download gateways, not actual files
    if let Some(ct) = headers.get(reqwest::header::CONTENT_TYPE) {
        let ct_str = ct.to_str().unwrap_or_default().to_lowercase();
        if ct_str.contains("text/html") {
            return Err("URL returned an HTML page, not a downloadable file. The server may require a direct download link or authentication.".to_string());
        }
    }

    // Prefer Content-Disposition filename over URL path extraction
    let server_filename: Option<String> = headers
        .get(reqwest::header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(|header_value| {
            // Parse RFC 6266/5987 Content-Disposition: attachment; filename="..." or filename*=UTF-8''...
            // Look for filename* first (RFC 5987), then filename
            if let Some(encoded) = header_value
                .split(';')
                .map(|p| p.trim())
                .find(|p| p.starts_with("filename*="))
                .and_then(|p| p.strip_prefix("filename*="))
            {
                // filename*=UTF-8''percent%20encoded
                if let Some((_charset, value)) = encoded.split_once('\'') {
                    let value = value.split('\'').next_back().unwrap_or(value);
                    urlencoding::decode(value)
                        .ok()
                        .filter(|s| !s.is_empty())
                        .map(|s| s.into_owned())
                } else {
                    None
                }
            } else {
                header_value
                    .split(';')
                    .map(|p| p.trim())
                    .find(|p| p.starts_with("filename="))
                    .and_then(|p| p.strip_prefix("filename="))
                    .map(|f| f.trim_matches('"').to_string())
                    .filter(|f| !f.is_empty())
            }
        });

    if let Some(sz) = known_size {
        if sz > limit {
            return Err(crate::error_codes::tagged(
                crate::error_codes::FILE_TOO_LARGE,
                "Remote upload exceeds the Telegram size limit",
            ));
        }
        let free_space = tokio::task::spawn_blocking({
            let temp_dir = temp_dir.clone();
            move || {
                let disks = sysinfo::Disks::new_with_refreshed_list();
                disks
                    .iter()
                    .filter(|d| temp_dir.starts_with(d.mount_point()))
                    .max_by_key(|d| d.mount_point().as_os_str().len())
                    .map(|d| d.available_space())
                    .unwrap_or(u64::MAX)
            }
        })
        .await
        .map_err(|e| format!("Disk check panicked: {}", e))?;
        if free_space < sz.saturating_sub(downloaded) + 52_428_800 {
            return Err("Insufficient disk space in temp directory.".to_string());
        }
    }

    let mut download_reservation =
        BandwidthReservation::download(bw_state.inner().clone(), known_size.unwrap_or(0))?;
    let parsed_video_upload = VideoUploadMode::parse(options.video_upload_mode.as_deref())?;
    let file_name = server_filename.unwrap_or_else(|| {
        final_url
            .path_segments()
            .and_then(|mut p| p.next_back())
            .filter(|name| !name.is_empty())
            .unwrap_or("remote_file")
            .to_owned()
    });
    if file_name.contains(['/', '\\', ':', '\0']) || matches!(file_name.as_str(), "." | "..") {
        return Err("Unsafe download filename".into());
    }
    if crate::multipart::classify(&file_name, &file_name) != crate::multipart::Kind::Ordinary {
        return Err("Reserved multipart filename".into());
    }
    #[cfg(desktop)]
    let mode = if parsed_protection == UploadProtectionMode::Standard {
        Dedup::parse(options.dedup_mode.as_deref(), &file_name)?
    } else {
        Dedup::Off
    };
    #[cfg(desktop)]
    let defer_upload = mode != Dedup::Off;
    #[cfg(not(desktop))]
    let defer_upload = false;
    let mut upload_reservation = BandwidthReservation::upload(
        bw_state.inner().clone(),
        if defer_upload {
            0
        } else {
            known_size.unwrap_or(0)
        },
    )?;

    let display_total = known_size.unwrap_or(0); // 0 = unknown size to frontend
    let _ = app_handle.emit(
        "remote-upload-progress",
        RemoteProgressPayload {
            id: transfer_id.clone(),
            phase: "downloading",
            percent: 0,
            speed: 0,
            uploaded_bytes: 0,
            total_bytes: display_total,
        },
    );

    let temp_file_path = stage.path.clone();
    let temp_file_str = temp_file_path.to_string_lossy().to_string();
    let mut file = stage.open(&final_url, &res, known_size, downloaded).await?;
    {
        let mut stream = res.bytes_stream();
        let mut last_emit_time = std::time::Instant::now();
        let mut last_emit_bytes = downloaded;

        while let Some(chunk_result) = resume::until_cancelled(
            &transfer_account,
            state,
            &transfer_id,
            futures::StreamExt::next(&mut stream),
        )
        .await?
        {
            let chunk = match chunk_result {
                Ok(bytes) => bytes,
                Err(e) => {
                    tokio::io::AsyncWriteExt::flush(&mut file)
                        .await
                        .map_err(|e| e.to_string())?;
                    file.sync_all().await.map_err(|e| e.to_string())?;
                    drop(file);
                    // Serialize releasing the path claim with cancellation.
                    let cancelled = state.cancelled_transfers.read().await;
                    if cancelled.contains(&transfer_id) {
                        return Err("Transfer cancelled".into());
                    }
                    transfer_account.validate()?;
                    stage.interrupted(downloaded);
                    drop(cancelled);
                    return Err(e.without_url().to_string());
                }
            };

            pace_download(
                net_config,
                &transfer_account,
                state,
                &transfer_id,
                chunk.len(),
            )
            .await?;
            let next_size = downloaded
                .checked_add(chunk.len() as u64)
                .ok_or("Remote file size overflowed")?;
            if next_size > limit {
                return Err(crate::error_codes::tagged(
                    crate::error_codes::FILE_TOO_LARGE,
                    "Remote upload exceeds the Telegram size limit",
                ));
            }
            if known_size.is_some_and(|size| next_size > size) {
                return Err("Remote file exceeded its declared size".into());
            }
            if known_size.is_none() {
                download_reservation.resize(next_size)?;
                if !defer_upload {
                    upload_reservation.resize(next_size)?;
                }
            }
            if let Err(e) = tokio::io::AsyncWriteExt::write_all(&mut file, &chunk).await {
                return Err(e.to_string());
            }
            downloaded = next_size;

            let now = std::time::Instant::now();
            let dt = now.duration_since(last_emit_time).as_secs_f64();
            let emit_total = known_size.unwrap_or(downloaded);
            let emit_done = known_size.is_some_and(|sz| downloaded >= sz);
            if dt >= 0.25 || emit_done {
                let speed = if dt > 0.0 {
                    ((downloaded - last_emit_bytes) as f64 / dt) as u64
                } else {
                    0
                };
                let percent = if let Some(sz) = known_size {
                    if sz > 0 {
                        ((downloaded as f64 / sz as f64) * 100.0).min(99.0) as u8
                    } else {
                        0
                    }
                } else {
                    0u8
                };

                let _ = app_handle.emit(
                    "remote-upload-progress",
                    RemoteProgressPayload {
                        id: transfer_id.clone(),
                        phase: "downloading",
                        percent,
                        speed,
                        uploaded_bytes: downloaded,
                        total_bytes: emit_total,
                    },
                );
                last_emit_time = now;
                last_emit_bytes = downloaded;
            }
        }

        if let Err(e) = tokio::io::AsyncWriteExt::flush(&mut file).await {
            return Err(e.to_string());
        }
        if let Err(e) = file.sync_all().await {
            return Err(e.to_string());
        }
    }

    drop(file);

    // Determine actual file size from disk (authoritative, works even without Content-Length)
    let actual_size = tokio::fs::metadata(&temp_file_path)
        .await
        .map_err(|e| format!("Failed to read downloaded file metadata: {}", e))?
        .len();

    if actual_size == 0 {
        let _ = tokio::fs::remove_file(&temp_file_path).await;
        return Err("Downloaded file is empty".to_string());
    }

    if actual_size > limit
        || actual_size != downloaded
        || known_size.is_some_and(|size| size != actual_size)
    {
        return Err("Downloaded file did not match its declared size".into());
    }
    download_reservation.resize(actual_size)?;
    if !defer_upload {
        upload_reservation.resize(actual_size)?;
    }

    #[cfg(feature = "native-e2e")]
    if let Some(result) = crate::native_e2e::remote_upload::consume(&temp_file_path) {
        transfer_account.validate()?;
        return result;
    }

    // Remote uploads must preserve the same protection intent as every other
    // upload origin. Stage the downloaded file under its logical server name so
    // protected metadata never records the randomized temporary filename.
    if parsed_protection != UploadProtectionMode::Standard {
        let named = resume::Named::create(&temp_file_path, &temp_dir, &transfer_id, &file_name)?;
        let result = cmd_upload_file_inner(
            LocalUpload {
                path: named.path.to_string_lossy().to_string(),
                transfer_id: Some(transfer_id),
                sync_path: None,
                options,
            },
            context,
            Some(upload_reservation),
        )
        .await;
        if result.is_ok() {
            download_reservation.commit();
        }
        return result;
    }

    let folder_id = options.folder_id;
    #[cfg(desktop)]
    let (_cancellation, mut cancel_rx) = UploadCancellation::register(&transfer_id);
    #[cfg(desktop)]
    if state
        .cancelled_transfers
        .read()
        .await
        .contains(&transfer_id)
    {
        let _ = tokio::fs::remove_file(&temp_file_path).await;
        return Err("Transfer cancelled".into());
    }
    let video_caption = video_filename_caption_text(&file_name, options.video_filename_caption);
    #[cfg(desktop)]
    let preparation = prepare_video_upload_metadata(
        &temp_file_str,
        &file_name,
        parsed_video_upload,
        &transfer_account,
        &mut cancel_rx,
        app_handle.path().resource_dir().ok(),
        bw_state.inner().clone(),
    )
    .await;
    #[cfg(not(desktop))]
    let preparation =
        prepare_video_upload_metadata(&temp_file_str, &file_name, parsed_video_upload).await;
    let video_metadata = preparation?;
    let client = state
        .client
        .lock()
        .await
        .clone()
        .ok_or("Client not connected")?;
    let ready = || {
        state.wait_for_operation(
            &transfer_account,
            crate::commands::flood::Operation::Upload(folder_id),
            &transfer_id,
            net_config.should_respect_flood_wait(),
        )
    };
    ready().await?;
    transfer_account.validate_client(&client).await?;
    #[cfg(desktop)]
    let source = Source {
        account: &transfer_account,
        client: &client,
        folder: folder_id,
        name: &file_name,
        size: actual_size,
    };
    #[cfg(desktop)]
    let captured = match Box::pin(source.check(
        if video_metadata.is_some() {
            Dedup::Off
        } else {
            mode
        },
        state,
        &temp_file_path,
        &mut cancel_rx,
    ))
    .await?
    {
        Decision::Finished(receipt) => {
            download_reservation.commit();
            return Ok(receipt);
        }
        Decision::Upload(bytes) => bytes,
    };
    #[cfg(not(desktop))]
    let captured = None;
    if defer_upload {
        upload_reservation.resize(actual_size)?;
    }

    let _ = app_handle.emit(
        "remote-upload-progress",
        RemoteProgressPayload {
            id: transfer_id.clone(),
            phase: "uploading",
            percent: 0,
            speed: 0,
            uploaded_bytes: 0,
            total_bytes: actual_size,
        },
    );

    let bytes_counter = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (reader, file_size) =
        ProgressReader::from_source(&temp_file_str, bytes_counter.clone(), actual_size, captured)
            .await?;
    if file_size != actual_size {
        return Err("The staged remote file changed size".into());
    }

    ready().await?;
    let cancelled = state.cancelled_transfers.clone();
    let progress_tid = transfer_id.clone();
    let progress_handle = app_handle.clone();
    let progress_counter = bytes_counter.clone();
    let progress_task = tokio::spawn(async move {
        let mut last_bytes: u64 = 0;
        let mut last_time = std::time::Instant::now();
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            let current = progress_counter.load(std::sync::atomic::Ordering::Relaxed);
            let now = std::time::Instant::now();
            let dt = now.duration_since(last_time).as_secs_f64();
            let speed = if dt > 0.0 {
                ((current - last_bytes) as f64 / dt) as u64
            } else {
                0
            };
            let percent = if file_size > 0 {
                ((current as f64 / file_size as f64) * 100.0).min(99.0) as u8
            } else {
                0
            };

            let _ = progress_handle.emit(
                "remote-upload-progress",
                RemoteProgressPayload {
                    id: progress_tid.clone(),
                    phase: "uploading",
                    percent,
                    speed,
                    uploaded_bytes: current,
                    total_bytes: file_size,
                },
            );

            last_bytes = current;
            last_time = now;

            if current >= file_size {
                break;
            }
            if cancelled.read().await.contains(&progress_tid) {
                break;
            }
        }
    });

    if state
        .cancelled_transfers
        .read()
        .await
        .contains(&transfer_id)
    {
        state.cancelled_transfers.write().await.remove(&transfer_id);
        progress_task.abort();
        let _ = tokio::fs::remove_file(&temp_file_path).await;
        return Err("Transfer cancelled".to_string());
    }

    #[cfg(not(desktop))]
    let (cancel_tx, mut cancel_rx) = tokio::sync::oneshot::channel::<()>();
    #[cfg(not(desktop))]
    get_upload_cancellations()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(transfer_id.clone(), cancel_tx);

    let client_clone = client.clone();
    let reader = crate::traffic::Reader::new(
        reader,
        crate::traffic::Traffic {
            network: net_config.inner().clone(),
            account: transfer_account.clone(),
            direction: crate::traffic::Direction::Upload,
        },
    )
    .for_upload(state, folder_id);
    let upload_name = file_name.clone();
    let upload_account = transfer_account.clone();
    let upload_state = state.inner().clone();
    let mut upload_task = tokio::spawn(async move {
        let mut reader =
            crate::workspace::content_hash::DigestReader::new(reader).exclude_name(&upload_name);
        crate::resumable_upload::TelegramSink {
            client: &client_clone,
            state: &upload_state,
            account: &upload_account,
            folder: folder_id,
        }
        .upload_stream(&mut reader, file_size as usize, upload_name)
        .await
        .map(|file| (file, reader.finish(file_size)))
    });

    let (uploaded_file, digest) = {
        tokio::select! {
            res = &mut upload_task => {
                #[cfg(not(desktop))]
                get_upload_cancellations().lock().unwrap_or_else(|e| e.into_inner()).remove(&transfer_id);
                match res {
                    Ok(Ok(file)) => file,
                    Ok(Err(e)) => {
                        progress_task.abort();
                        let _ = tokio::fs::remove_file(&temp_file_path).await;
                        return Err(map_error(e));
                    }
                    Err(e) => {
                        progress_task.abort();
                        let _ = tokio::fs::remove_file(&temp_file_path).await;
                        return Err(format!("Task join error: {}", e));
                    }
                }
            }
            _ = &mut cancel_rx => {
                log::info!("Aborting remote upload task for transfer ID: {}", transfer_id);
                upload_task.abort();
                state.cancelled_transfers.write().await.remove(&transfer_id);
                progress_task.abort();
                let _ = tokio::fs::remove_file(&temp_file_path).await;
                return Err("Transfer cancelled".to_string());
            }
        }
    };

    progress_task.abort();

    #[cfg(desktop)]
    let (media, caption) = (
        upload_publication::document(uploaded_file.clone(), None),
        String::new(),
    );
    #[cfg(not(desktop))]
    let message = prepare_file_message(video_metadata, video_caption, uploaded_file);

    let peer = resolve_peer(&client, folder_id, &state.peer_cache).await?;
    let max_retries = net_config.retry_attempts();
    let base_ms = net_config.retry_base_backoff_ms();
    let max_ms = net_config.retry_max_backoff_ms();
    let mut last_err = String::new();
    let mut sent_id = None;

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
                    state,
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
                #[cfg(desktop)]
                if video_metadata.is_none() {
                    Box::pin(source.index(&peer, posted_id, digest, state)).await;
                }
                #[cfg(not(desktop))]
                crate::workspace::content_hash::index_publication(
                    &transfer_account,
                    folder_id,
                    &sent,
                    digest,
                    actual_size,
                )
                .await;
                sent_id = Some(posted_id);
                break;
            }
            Err(err) => {
                #[cfg(desktop)]
                if err == crate::commands::flood::DEFERRED
                    || err.starts_with("PERSISTENCE_ERROR:")
                    || err == "Transfer cancelled"
                    || err.starts_with("ACCOUNT_CHANGED")
                    || err.starts_with("[VIDEO_SOURCE_CHANGED]")
                {
                    let _ = tokio::fs::remove_file(&temp_file_path).await;
                    return Err(err);
                }
                log::warn!(
                    "send_message attempt {}/{}: {}",
                    attempt + 1,
                    max_retries + 1,
                    err
                );

                if let Some(wait) = crate::commands::flood::Wait::parse(&err) {
                    wait_for_telegram_cooldown(
                        app_handle,
                        "Remote upload",
                        folder_id,
                        wait,
                        &transfer_account,
                        &transfer_id,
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

    let _ = tokio::fs::remove_file(&temp_file_path).await;

    if let Some(id) = sent_id {
        upload_reservation.commit();
        download_reservation.commit();
        let _ = app_handle.emit(
            "remote-upload-progress",
            RemoteProgressPayload {
                id: transfer_id,
                phase: "uploading",
                percent: 100,
                speed: 0,
                uploaded_bytes: actual_size,
                total_bytes: actual_size,
            },
        );
        Ok(if upload_publication::queued() {
            id.to_string()
        } else {
            "File uploaded successfully".to_string()
        })
    } else {
        Err(format!(
            "Upload failed after {} attempts: {}",
            max_retries + 1,
            last_err
        ))
    }
}
