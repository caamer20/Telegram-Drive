use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use grammers_client::{types::User, Client, SignInError};
use grammers_mtsender::SenderPool;
use grammers_session::storages::SqliteSession;
#[cfg(any(target_os = "android", target_os = "ios"))]
use grammers_session::types::UpdateState;
use grammers_session::types::{PeerAuth, PeerInfo, UpdatesState};
use grammers_session::Session;
use grammers_tl_types as tl;
use std::ops::AsyncFnOnce;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;
use tauri::Manager;
use tauri::State;
use tokio::sync::oneshot;
use tokio::time::{timeout, Duration};

use crate::commands::utils::map_error;
use crate::commands::PhoneLoginState;
use crate::models::{AuthCodeDelivery, AuthCodeRequestResult, AuthCodeRequestStatus, AuthResult};
use crate::TelegramState;
use grammers_client::types::PasswordToken;
use grammers_mtsender::InvocationError;

#[cfg(desktop)]
mod profile_switch;
#[cfg(desktop)]
pub use profile_switch::*;

async fn stop_runner(state: &TelegramState) {
    let shutdown = state
        .runner_shutdown
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    if let Some(signal) = shutdown {
        let _ = signal.send(());
    }
    let finished = state.runner_done.lock().await.take();
    if let Some(finished) = finished {
        let _ = finished.await;
    }
}

fn open_client_session(root: &std::path::Path) -> sqlite::Result<Arc<SqliteSession>> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        crate::workspace::open_session(root)
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let path = crate::profiles::active_session_path(root).map_err(|message| sqlite::Error {
            code: None,
            message: Some(message),
        })?;
        SqliteSession::open(path).map(Arc::new)
    }
}

fn session_sidecar_path(session_path: &Path, suffix: &str) -> PathBuf {
    let mut value = session_path.as_os_str().to_os_string();
    value.push(suffix);
    PathBuf::from(value)
}

/// Moves an unreadable session and its SQLite sidecars to a recoverable,
/// permission-restricted quarantine directory before a fresh session is made.
fn quarantine_session_files(session_path: &Path) -> Result<String, String> {
    let app_data_dir = session_path
        .parent()
        .ok_or_else(|| "Session path has no parent directory".to_string())?;
    let quarantine_id = format!(
        "{}-{}",
        crate::app_time::utc_compact_stamp(),
        uuid::Uuid::new_v4()
    );
    let quarantine_dir = app_data_dir.join("session-quarantine").join(&quarantine_id);
    std::fs::create_dir_all(&quarantine_dir)
        .map_err(|error| format!("Unable to create session quarantine: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&quarantine_dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("Unable to secure session quarantine: {error}"))?;
    }

    let candidates = [
        session_path.to_path_buf(),
        session_sidecar_path(session_path, "-wal"),
        session_sidecar_path(session_path, "-shm"),
    ];
    let mut moved = 0;
    for source in candidates.iter().filter(|path| path.exists()) {
        let file_name = source
            .file_name()
            .ok_or_else(|| "Session file has no filename".to_string())?;
        std::fs::rename(source, quarantine_dir.join(file_name))
            .map_err(|error| format!("Unable to preserve an unreadable session file: {error}"))?;
        moved += 1;
    }
    if moved == 0 {
        return Err("No session files were available to quarantine".to_string());
    }
    Ok(quarantine_id)
}

/// Ensures the Telegram client is initialized.
///
/// IMPORTANT: This function properly manages runner lifecycle to prevent stack overflow.
/// Before spawning a new runner, it signals the old runner to shutdown.
pub async fn ensure_client_initialized(
    app_handle: &tauri::AppHandle,
    state: &State<'_, TelegramState>,
    api_id: i32,
) -> Result<Client, String> {
    #[cfg(target_os = "android")]
    {
        let mut count = 0;
        while ndk_context::android_context().vm().is_null()
            || ndk_context::android_context().context().is_null()
        {
            if count >= 200 {
                // 10 seconds timeout
                return Err("Timeout waiting for Android JNI context initialization.".to_string());
            }
            log::info!(
                "Waiting for Android JNI context to initialize ({}ms)...",
                count * 50
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
            count += 1;
        }
        log::info!("Android JNI context is ready!");
    }

    let mut client_guard = state.client.lock().await;

    if let Some(client) = client_guard.as_ref() {
        return Ok(client.clone());
    }

    // A client object is available before authentication. Keep sync waiting
    // until a response from this exact connection verifies its account.
    let connection_generation = state.sync_readiness.invalidate();

    stop_runner(state).await;

    let runner_num = state.runner_count.fetch_add(1, Ordering::SeqCst) + 1;
    log::info!(
        "Initializing Telegram Client #{} with API ID: {}",
        runner_num,
        api_id
    );

    // Resolve session path safely
    let app_data_dir = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to get app data dir: {}", e))?;

    if !app_data_dir.exists() {
        std::fs::create_dir_all(&app_data_dir)
            .map_err(|e| format!("Failed to create app data dir: {}", e))?;
    }

    let session_path = crate::profiles::active_session_path(&app_data_dir)?;
    #[cfg(desktop)]
    profile_switch::verify_saved_session(&app_data_dir)?;
    log::info!("Opening the local Telegram session database");

    let mut session_open_result = open_client_session(&app_data_dir);

    // Retry opening the session database up to 5 times (every 100ms)
    // in case the database is temporarily locked by the old shutting down runner.
    if session_open_result.is_err() {
        for attempt in 1..=5 {
            log::warn!("Failed to open session on attempt {} (database may be locked). Retrying in 100ms...", attempt);
            tokio::time::sleep(Duration::from_millis(100)).await;
            session_open_result = open_client_session(&app_data_dir);
            if session_open_result.is_ok() {
                break;
            }
        }
    }

    let session = match session_open_result.map_err(|e| e.to_string()) {
        Ok(s) => s,
        Err(e) => {
            // An indexed session must never be moved or silently replaced.
            if app_data_dir.join("profiles.json").exists() {
                return Err(e);
            }
            let quarantine_id = quarantine_session_files(&session_path).map_err(|error| {
                format!("Session could not be opened after retries ({e}) and could not be preserved: {error}")
            })?;
            log::warn!(
                "Unreadable Telegram session preserved before recreation. Quarantine id: {}",
                quarantine_id
            );

            open_client_session(&app_data_dir)
                .map_err(|err| format!("Failed to open session after recreation: {}", err))?
        }
    };

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    crate::workspace::register_session(&app_data_dir, &session)?;

    let net_config = app_handle.state::<Arc<crate::vpn_optimizer::NetworkConfig>>();
    let preferred_dc = {
        let vpn = net_config.vpn.read().unwrap_or_else(|e| e.into_inner());
        if vpn.enabled {
            vpn.preferred_dc.clone()
        } else {
            "auto".to_string()
        }
    };
    if preferred_dc.starts_with("dc") && preferred_dc.len() > 2 {
        if let Ok(dc_id) = preferred_dc[2..].parse::<i32>() {
            log::info!("Setting preferred home DC ID: {}", dc_id);
            session.set_home_dc_id(dc_id);
        }
    }

    let mut connection_params = grammers_mtsender::ConnectionParams::default();
    if let Some(proxy_url) = net_config.effective_proxy_url() {
        let proxy = net_config.proxy.read().map_err(|error| error.to_string())?;
        log::info!(
            "Using configured {} proxy at {}:{} (credentials redacted)",
            proxy.proxy_type,
            proxy.host,
            proxy.port
        );
        drop(proxy);
        connection_params.proxy_url = Some(proxy_url);
    }

    *state.session.lock().await = Some(session.clone());
    let pool = SenderPool::with_configuration(session, api_id, connection_params);
    let client = Client::new(&pool);

    #[cfg(all(desktop, feature = "native-e2e"))]
    if app_handle.try_state::<FixtureProfileConnection>().is_some() {
        // Exercise the real session, registration, client and stores with
        // the outgoing Telegram network connection disabled.
        *client_guard = Some(client.clone());
        return Ok(client);
    }
    let (finished_tx, finished_rx) = oneshot::channel();
    *state.runner_done.lock().await = Some(finished_rx);
    // Create shutdown channel for this runner
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    *state
        .runner_shutdown
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(shutdown_tx);

    // Spawn the network runner with shutdown support
    let SenderPool { runner, .. } = pool;
    let run = runner.run();
    #[cfg(desktop)]
    let run = state.scheduled_receipts.connect().drive(run, pool.updates);
    let sync_readiness = state.sync_readiness.clone();
    tauri::async_runtime::spawn(async move {
        tokio::select! {
            // Normal runner operation
            _ = run => {
                log::info!("Runner #{} exited normally", runner_num);
            }
            // Shutdown requested
            _ = shutdown_rx => {
                log::info!("Runner #{} shutdown requested, exiting", runner_num);
            }
        }
        // A replaced runner may finish after its successor is already ready.
        sync_readiness.invalidate_if_generation(connection_generation);
        let _ = finished_tx.send(());
    });

    *client_guard = Some(client.clone());
    Ok(client)
}

#[tauri::command]
pub async fn cmd_connect(
    app_handle: tauri::AppHandle,
    state: State<'_, TelegramState>,
    api_id: i32,
) -> Result<bool, String> {
    #[cfg(desktop)]
    let _action = profile_action().await?;
    #[cfg(desktop)]
    let api_id = profile_switch::connection_api_id(&app_handle, api_id)?;
    let root = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?;
    if crate::profiles::draft(&root).is_none() {
        crate::workspace::resume();
    }
    // Store API ID for auto-reconnect
    *state.api_id.lock().await = Some(api_id);
    ensure_client_initialized(&app_handle, &state, api_id).await?;
    Ok(true)
}

#[tauri::command]
pub async fn cmd_check_connection(
    app_handle: tauri::AppHandle,
    state: State<'_, TelegramState>,
) -> Result<bool, String> {
    #[cfg(desktop)]
    let _action = profile_action().await?;
    // A health check is never an authorization to promote a pending login.
    let root = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?;
    if crate::profiles::draft(&root).is_some() {
        return Ok(false);
    }
    // 1. Check if client exists and is responsive
    let (client_msg_opt, checked_generation) = {
        let guard = state.client.lock().await;
        (guard.as_ref().cloned(), state.sync_readiness.generation())
    };

    if let Some(client) = client_msg_opt {
        // Ping (e.g., get_me)
        if let Ok(Ok(user)) = timeout(Duration::from_secs(15), client.get_me()).await {
            publish_connection_ready(&app_handle, &state, checked_generation, &user).await?;
            return Ok(true);
        }
        state.sync_readiness.mark_waiting(checked_generation);
        log::warn!("Connection check failed (get_me). Attempting reconnect...");
    } else {
        log::warn!("Connection check: No client found. Checking for saved API ID...");
    }

    // 2. Reconnect Logic
    let api_id_opt = *state.api_id.lock().await;
    if let Some(api_id) = api_id_opt {
        // Do not let an older failed check discard a replacement connection.
        {
            let mut clients = state.client.lock().await;
            if state.sync_readiness.generation() == checked_generation {
                state.sync_readiness.invalidate();
                *clients = None;
            } else if clients.is_none() {
                return Ok(false);
            }
        }

        match ensure_client_initialized(&app_handle, &state, api_id).await {
            Ok(_) => {
                let (client, generation) = current_connection(&state).await?;
                // Double check
                if let Ok(Ok(user)) = timeout(Duration::from_secs(15), client.get_me()).await {
                    publish_connection_ready(&app_handle, &state, generation, &user).await?;
                    log::info!("Auto-reconnect successful.");
                    return Ok(true);
                } else {
                    return Err("Reconnect succeeded but ping failed.".to_string());
                }
            }
            Err(e) => return Err(format!("Auto-reconnect failed: {}", e)),
        }
    }

    Ok(false) // Not connected and no credentials to reconnect
}

#[tauri::command]
pub async fn cmd_reconnect_with_network_settings(
    app_handle: tauri::AppHandle,
    state: State<'_, TelegramState>,
) -> Result<bool, String> {
    #[cfg(desktop)]
    let _action = profile_action().await?;
    let root = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?;
    if crate::profiles::draft(&root).is_some() {
        return Ok(false);
    }
    let api_id = *state.api_id.lock().await;
    let api_id = match api_id {
        Some(id) => id,
        None => return Err("Not authenticated — no API ID saved.".into()),
    };

    log::info!("Reconnecting with updated network settings...");

    // Invalidate before waiting for the old runner, so in-flight verification
    // cannot wake sync for a connection that is being replaced.
    {
        let mut clients = state.client.lock().await;
        state.sync_readiness.invalidate();
        *clients = None;
    }

    // 2. Reinitialize with current network config (reads from NetworkConfig state)
    ensure_client_initialized(&app_handle, &state, api_id).await?;
    let (client, generation) = current_connection(&state).await?;

    // 3. Verify the new connection works
    match timeout(Duration::from_secs(15), client.get_me())
        .await
        .map_err(|_| "Telegram verification timed out")?
    {
        Ok(user) => {
            publish_connection_ready(&app_handle, &state, generation, &user).await?;
            log::info!("Reconnect successful — verified via get_me().");
            Ok(true)
        }
        Err(e) => {
            log::error!("Reconnect init succeeded but get_me failed: {}", e);
            Err(format!("Reconnected but ping failed: {}", e))
        }
    }
}

/// How long sign-out waits for Telegram to revoke the authorization before the
/// local session is discarded anyway.
const REMOTE_SIGN_OUT_TIMEOUT: Duration = Duration::from_secs(10);

/// Result of a sign-out. Local state is always cleared; the Telegram-side
/// authorization is revoked only when Telegram confirmed it in time.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct LogoutOutcome {
    pub signed_out: bool,
    pub remote_session_revoked: bool,
}

#[tauri::command]
pub async fn cmd_logout(
    app_handle: tauri::AppHandle,
    state: State<'_, TelegramState>,
    crypto_state: State<'_, crate::crypto::state::CryptoState>,
) -> Result<LogoutOutcome, String> {
    #[cfg(desktop)]
    let _action = profile_action().await?;
    log::info!("Logging out...");
    let app_data_dir = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?;
    let session_path = crate::profiles::active_session_path(&app_data_dir)?;
    let signing_out = crate::workspace::current_owner(&app_data_dir).ok();
    #[cfg(desktop)]
    let signing_out = profile_switch::outgoing_owner(&app_data_dir)?.or(signing_out);
    #[cfg(desktop)]
    profile_switch::pause(&app_handle).await?;
    crate::workspace::suspend();
    state.sync_readiness.invalidate();
    if let (Some(owner), Ok(root)) = (signing_out, app_handle.path().app_data_dir()) {
        if let Err(error) = crate::external_files::invalidate_account(&root, owner) {
            log::warn!("External hash reuse disabled at sign-out: {error}");
        }
    }
    crypto_state.lock();
    #[cfg(desktop)]
    if let Some(config) = app_handle.try_state::<crate::commands::streaming::StreamConfig>() {
        config.token.rotate();
    }

    // 1. Revoke the Telegram authorization while the network runner is still
    //    alive. The runner drives every request, so stopping it first would
    //    leave this device listed under Telegram's active sessions.
    let client_opt = { state.client.lock().await.clone() };
    #[cfg(all(desktop, feature = "native-e2e"))]
    let client_opt =
        client_opt.filter(|_| app_handle.try_state::<FixtureProfileConnection>().is_none());
    let remote_session_revoked = match client_opt {
        Some(client) => match timeout(REMOTE_SIGN_OUT_TIMEOUT, client.sign_out()).await {
            Ok(Ok(_)) => true,
            Ok(Err(error)) => {
                log::warn!("Telegram did not confirm sign-out: {}", error);
                false
            }
            Err(_) => {
                log::warn!("Telegram sign-out timed out; clearing the local session only");
                false
            }
        },
        // Nothing was connected, so there is no live authorization this
        // process could have revoked.
        None => false,
    };

    stop_runner(&state).await;

    // 3. Clear State
    {
        let mut clients = state.client.lock().await;
        state.sync_readiness.invalidate();
        *clients = None;
    }
    replace_auth_attempt(&state).await;
    *state.api_id.lock().await = None;
    *state.session.lock().await = None;
    crate::commands::utils::clear_peer_cache(&state.peer_cache).await;
    state.active_file_loads.write().await.clear();
    state.cancelled_transfers.write().await.clear();

    // Save this account's folder groups and ordering to its own store and
    // empty the shared tables, so the next account neither sees nor prunes them.
    if let Some(db) = app_handle.try_state::<crate::db::DbConnection>() {
        let conn = db.lock().map_err(|e| e.to_string())?;
        crate::folder_layout::deactivate(&conn, &app_data_dir, signing_out)?;
    }
    #[cfg(desktop)]
    if let Some(owner) = signing_out {
        crate::workspace::remote_changes::invalidate_owner(owner);
    }
    for suffix in ["", "-wal", "-shm", "-journal"] {
        match std::fs::remove_file(session_sidecar_path(&session_path, suffix)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
    }

    #[cfg(desktop)]
    profile_switch::signed_out(&app_handle, &app_data_dir).await?;
    log::info!(
        "Logout complete. Vault locked. Remote session revoked: {}. Runner count: {}",
        remote_session_revoked,
        state.runner_count.load(Ordering::SeqCst)
    );
    Ok(LogoutOutcome {
        signed_out: true,
        remote_session_revoked,
    })
}

fn normalize_phone_number(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    let mut normalized = String::with_capacity(trimmed.len());

    for (index, character) in trimmed.chars().enumerate() {
        if character.is_ascii_digit() || (character == '+' && index == 0) {
            normalized.push(character);
        } else if character.is_whitespace() || matches!(character, '-' | '(' | ')' | '.') {
            continue;
        } else {
            return Err(
                "Enter the phone number in international format, for example +15551234567."
                    .to_string(),
            );
        }
    }

    let digits = normalized.strip_prefix('+').ok_or_else(|| {
        "Enter the phone number in international format, starting with + and the country code."
            .to_string()
    })?;

    if !(7..=15).contains(&digits.len())
        || digits.starts_with('0')
        || !digits.chars().all(|character| character.is_ascii_digit())
    {
        return Err(
            "Enter a valid international phone number, for example +15551234567.".to_string(),
        );
    }

    Ok(normalized)
}

fn redact_phone_number(phone: &str) -> String {
    let visible_start = phone.chars().take(2).collect::<String>();
    let visible_end = phone
        .chars()
        .rev()
        .take(2)
        .collect::<String>()
        .chars()
        .rev()
        .collect::<String>();
    format!("{}••••{}", visible_start, visible_end)
}

fn map_next_delivery(delivery: &tl::enums::auth::CodeType) -> AuthCodeDelivery {
    match delivery {
        tl::enums::auth::CodeType::Sms => AuthCodeDelivery::Sms,
        tl::enums::auth::CodeType::Call => AuthCodeDelivery::Call,
        tl::enums::auth::CodeType::FlashCall => AuthCodeDelivery::FlashCall,
        tl::enums::auth::CodeType::MissedCall => AuthCodeDelivery::MissedCall,
        tl::enums::auth::CodeType::FragmentSms => AuthCodeDelivery::Fragment,
    }
}

fn describe_sent_code(code: &tl::types::auth::SentCode) -> AuthCodeRequestResult {
    let (delivery, code_length, destination_hint, fragment_url, numeric_code) = match &code.r#type {
        tl::enums::auth::SentCodeType::App(value) => (
            AuthCodeDelivery::TelegramApp,
            Some(value.length),
            None,
            None,
            true,
        ),
        tl::enums::auth::SentCodeType::Sms(value) => {
            (AuthCodeDelivery::Sms, Some(value.length), None, None, true)
        }
        tl::enums::auth::SentCodeType::Call(value) => {
            (AuthCodeDelivery::Call, Some(value.length), None, None, true)
        }
        tl::enums::auth::SentCodeType::FlashCall(value) => (
            AuthCodeDelivery::FlashCall,
            None,
            Some(value.pattern.clone()),
            None,
            true,
        ),
        tl::enums::auth::SentCodeType::MissedCall(value) => (
            AuthCodeDelivery::MissedCall,
            Some(value.length),
            Some(value.prefix.clone()),
            None,
            true,
        ),
        tl::enums::auth::SentCodeType::EmailCode(value) => (
            AuthCodeDelivery::Email,
            Some(value.length),
            Some(value.email_pattern.clone()),
            None,
            true,
        ),
        tl::enums::auth::SentCodeType::SetUpEmailRequired(_) => {
            (AuthCodeDelivery::EmailSetup, None, None, None, false)
        }
        tl::enums::auth::SentCodeType::FragmentSms(value) => (
            AuthCodeDelivery::Fragment,
            Some(value.length),
            None,
            Some(value.url.clone()),
            true,
        ),
        tl::enums::auth::SentCodeType::FirebaseSms(value) => (
            AuthCodeDelivery::Firebase,
            Some(value.length),
            None,
            None,
            true,
        ),
        tl::enums::auth::SentCodeType::SmsWord(value) => (
            AuthCodeDelivery::SmsWord,
            None,
            value.beginning.clone(),
            None,
            false,
        ),
        tl::enums::auth::SentCodeType::SmsPhrase(value) => (
            AuthCodeDelivery::SmsPhrase,
            None,
            value.beginning.clone(),
            None,
            false,
        ),
    };

    let status = if matches!(
        delivery,
        AuthCodeDelivery::EmailSetup | AuthCodeDelivery::Firebase | AuthCodeDelivery::Unsupported
    ) {
        AuthCodeRequestStatus::QrRecommended
    } else {
        AuthCodeRequestStatus::CodeRequired
    };

    AuthCodeRequestResult {
        status,
        delivery,
        code_length,
        destination_hint,
        fragment_url,
        resend_after_seconds: Some(code.timeout.unwrap_or(60).max(0)),
        next_delivery: code.next_type.as_ref().map(map_next_delivery),
        numeric_code,
    }
}

fn map_auth_error(error: InvocationError) -> String {
    let raw = error.to_string();
    let mappings = [
        ("API_ID_INVALID", "The API ID or API Hash is invalid."),
        (
            "API_ID_PUBLISHED_FLOOD",
            "Telegram has disabled this API ID because it was published. Create new API credentials.",
        ),
        ("PHONE_NUMBER_INVALID", "Telegram rejected that phone number. Check the country code and try again."),
        ("PHONE_NUMBER_BANNED", "Telegram has banned this phone number."),
        ("PHONE_NUMBER_FLOOD", "Too many login codes were requested for this phone number. Please wait before trying again."),
        ("PHONE_PASSWORD_FLOOD", "Too many login attempts were made. Please wait before trying again."),
        ("SMS_CODE_CREATE_FAILED", "Telegram could not create a login code. Use QR login or try again later."),
        ("SEND_CODE_UNAVAILABLE", "Telegram has no additional code-delivery method available. Use QR login instead."),
        ("UPDATE_APP_TO_LOGIN", "Telegram requires a newer authentication protocol. Please update Telegram Drive."),
    ];

    for (needle, message) in mappings {
        if raw.contains(needle) {
            return message.to_string();
        }
    }

    map_error(error)
}

async fn current_client(state: &TelegramState) -> Result<Client, String> {
    current_connection(state).await.map(|(client, _)| client)
}

/// Capture the connection and its generation together, before any network await.
async fn current_connection(state: &TelegramState) -> Result<(Client, u64), String> {
    let clients = state.client.lock().await;
    let client = clients
        .as_ref()
        .cloned()
        .ok_or_else(|| "Telegram client is not initialized.".to_string())?;
    Ok((client, state.sync_readiness.generation()))
}

/// Only a verified response for the same connection may activate a profile.
async fn publish_connection_ready(
    app: &tauri::AppHandle,
    state: &TelegramState,
    generation: u64,
    user: &User,
) -> Result<(), String> {
    if state.sync_readiness.generation() != generation {
        return Err("ACCOUNT_CHANGED: Connection changed during verification".into());
    }
    #[cfg(desktop)]
    finish_profile_login(app, user).await?;
    let root = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let owner = user.bare_id();
    crate::workspace::AccountGuard::open(&root, Some(&owner.to_string()))?.validate()?;
    state.sync_readiness.mark_ready(generation, owner);
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct CapturedAuthentication {
    generation: u64,
    session: crate::workspace::AuthenticationSession,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl CapturedAuthentication {
    fn capture(session: &Arc<SqliteSession>, generation: u64) -> Result<Self, String> {
        Ok(Self {
            generation,
            session: crate::workspace::AuthenticationSession::capture(session)?,
        })
    }

    fn complete_verified(
        &self,
        peer: &PeerInfo,
        updates: Option<UpdatesState>,
    ) -> Result<(), String> {
        self.session.complete_verified(peer, updates)
    }
}
#[cfg(any(target_os = "android", target_os = "ios"))]
struct CapturedAuthentication;

async fn authentication_client(
    state: &TelegramState,
) -> Result<(Client, CapturedAuthentication), String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        // Client initialization holds this lock while installing its session.
        // Capture the matching pair before sending any authentication request.
        let clients = state.client.lock().await;
        let client = clients
            .as_ref()
            .cloned()
            .ok_or("Telegram client is not initialized.")?;
        let sessions = state.session.lock().await;
        let session = sessions
            .as_ref()
            .ok_or("Telegram session is not initialized.")?;
        Ok((
            client,
            CapturedAuthentication::capture(session, state.sync_readiness.generation())?,
        ))
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        Ok((current_client(state).await?, CapturedAuthentication))
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn authenticated_peer(user: &grammers_client::types::User) -> PeerInfo {
    let mut peer = PeerInfo::from(user);
    if let PeerInfo::User { is_self, .. } = &mut peer {
        *is_self = Some(true);
    }
    peer
}

async fn invoke_send_code(
    client: &Client,
    state: &TelegramState,
    request: &tl::functions::auth::SendCode,
) -> Result<tl::enums::auth::SentCode, String> {
    let mut transient_attempts = 0u8;
    let mut migrated = false;

    loop {
        let response = timeout(Duration::from_secs(30), client.invoke(request))
            .await
            .map_err(|_| "Telegram did not respond while requesting a code. Check your connection or proxy settings.".to_string())?;

        match response {
            Ok(sent_code) => return Ok(sent_code),
            Err(InvocationError::Rpc(error)) if error.code == 303 && !migrated => {
                let dc_id = error
                    .value
                    .and_then(|value| i32::try_from(value).ok())
                    .ok_or_else(|| {
                        "Telegram requested an invalid data-center migration.".to_string()
                    })?;
                let session = state
                    .session
                    .lock()
                    .await
                    .as_ref()
                    .cloned()
                    .ok_or_else(|| "Telegram session is not initialized.".to_string())?;
                session.set_home_dc_id(dc_id);
                migrated = true;
                log::info!("Telegram login moved to data center {}", dc_id);
            }
            Err(error)
                if transient_attempts < 1
                    && (error.to_string().contains("AUTH_RESTART")
                        || matches!(&error, InvocationError::Rpc(rpc) if rpc.code == 500)) =>
            {
                transient_attempts += 1;
                log::warn!("Telegram requested an authentication restart; retrying once");
            }
            Err(error) => return Err(map_auth_error(error)),
        }
    }
}

async fn complete_raw_login(
    app: Option<&tauri::AppHandle>,
    client: &Client,
    state: &TelegramState,
    authorization: tl::types::auth::Authorization,
    captured: &CapturedAuthentication,
    attempt: u64,
) -> Result<(), String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = captured;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let session = state
        .session
        .lock()
        .await
        .as_ref()
        .cloned()
        .ok_or_else(|| "Telegram session is not initialized.".to_string())?;

    if !captured.is_current(state, attempt) {
        return Err("This sign-in was replaced by a newer attempt.".into());
    }
    let peer = match &authorization.user {
        tl::enums::User::User(user) => PeerInfo::User {
            id: user.id,
            auth: Some(
                user.access_hash
                    .map(PeerAuth::from_hash)
                    .unwrap_or_default(),
            ),
            bot: Some(user.bot),
            is_self: Some(true),
        },
        tl::enums::User::Empty(user) => PeerInfo::User {
            id: user.id,
            auth: Some(PeerAuth::default()),
            bot: Some(false),
            is_self: Some(true),
        },
    };
    #[cfg(any(target_os = "android", target_os = "ios"))]
    session.cache_peer(&peer);

    let updates = if let Ok(Ok(tl::enums::updates::State::State(update))) = timeout(
        Duration::from_secs(15),
        client.invoke(&tl::functions::updates::GetState {}),
    )
    .await
    {
        Some(UpdatesState {
            pts: update.pts,
            qts: update.qts,
            date: update.date,
            seq: update.seq,
            channels: Vec::new(),
        })
    } else {
        None
    };
    let _auth = state.password_token.lock().await;
    if !captured.is_current(state, attempt) {
        return Err("This sign-in was replaced by a newer attempt.".into());
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    captured.complete_verified(&peer, updates)?;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    if let Some(updates) = updates {
        session.set_update_state(UpdateState::All(updates));
    }

    drop(_auth);
    if let Some(app) = app {
        #[cfg(desktop)]
        finish_profile_login(app, &User::from_raw(authorization.user)).await?;
        let _ = app;
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let PeerInfo::User { id, .. } = &peer {
        state.sync_readiness.mark_ready(captured.generation, *id);
    }

    Ok(())
}

async fn store_sent_code(
    app: &tauri::AppHandle,
    client: &Client,
    state: &TelegramState,
    attempt_id: u64,
    phone: String,
    sent_code: tl::enums::auth::SentCode,
    captured: &CapturedAuthentication,
) -> Result<AuthCodeRequestResult, String> {
    if state.auth_attempt_counter.load(Ordering::SeqCst) != attempt_id {
        return Err("This login request was replaced by a newer attempt.".to_string());
    }

    match sent_code {
        tl::enums::auth::SentCode::Code(code) => {
            let delivery = describe_sent_code(&code);
            let resend_after = delivery.resend_after_seconds.unwrap_or(60).max(0) as u64;
            *state.phone_login.lock().await = Some(PhoneLoginState {
                attempt_id,
                phone,
                phone_code_hash: code.phone_code_hash,
                delivery: delivery.clone(),
                resend_available_at: Instant::now() + Duration::from_secs(resend_after),
                request_in_flight: false,
            });
            Ok(delivery)
        }
        tl::enums::auth::SentCode::Success(success) => match success.authorization {
            tl::enums::auth::Authorization::Authorization(authorization) => {
                *state.phone_login.lock().await = None;
                complete_raw_login(Some(app),client, state, authorization, captured, attempt_id).await?;
                Ok(AuthCodeRequestResult {
                    status: AuthCodeRequestStatus::Authorized,
                    delivery: AuthCodeDelivery::TelegramApp,
                    code_length: None,
                    destination_hint: None,
                    fragment_url: None,
                    resend_after_seconds: None,
                    next_delivery: None,
                    numeric_code: true,
                })
            }
            tl::enums::auth::Authorization::SignUpRequired(_) => Err(
                "This phone number must be registered in an official Telegram app before it can be used here."
                    .to_string(),
            ),
        },
        tl::enums::auth::SentCode::PaymentRequired(_) => {
            *state.phone_login.lock().await = None;
            Ok(AuthCodeRequestResult {
                status: AuthCodeRequestStatus::QrRecommended,
                delivery: AuthCodeDelivery::Unsupported,
                code_length: None,
                destination_hint: None,
                fragment_url: None,
                resend_after_seconds: None,
                next_delivery: None,
                numeric_code: false,
            })
        }
    }
}

#[tauri::command]
pub async fn cmd_auth_request_code(
    app_handle: tauri::AppHandle,
    phone: String,
    api_id: i32,
    api_hash: String,
    state: State<'_, TelegramState>,
) -> Result<AuthCodeRequestResult, String> {
    #[cfg(desktop)]
    let _action = profile_action().await?;
    #[cfg(desktop)]
    profile_switch::prepare_login(&app_handle).await?;
    if api_hash.trim().is_empty() {
        return Err("API Hash cannot be empty.".to_string());
    }

    let phone = normalize_phone_number(&phone)?;
    let (attempt_id, _) = replace_auth_attempt(&state).await;

    // Store API ID
    *state.api_id.lock().await = Some(api_id);

    ensure_client_initialized(&app_handle, &state, api_id).await?;
    let (client_handle, captured) = authentication_client(&state).await?;

    log::info!("Requesting login code for {}", redact_phone_number(&phone));

    let request = tl::functions::auth::SendCode {
        phone_number: phone.clone(),
        api_id,
        api_hash,
        settings: tl::types::CodeSettings {
            allow_flashcall: false,
            current_number: false,
            allow_app_hash: false,
            allow_missed_call: true,
            allow_firebase: false,
            unknown_number: false,
            logout_tokens: None,
            token: None,
            app_sandbox: None,
        }
        .into(),
    };

    let sent_code = invoke_send_code(&client_handle, &state, &request).await?;
    store_sent_code(
        &app_handle,
        &client_handle,
        &state,
        attempt_id,
        phone,
        sent_code,
        &captured,
    )
    .await
}

#[tauri::command]
pub async fn cmd_auth_resend_code(
    app_handle: tauri::AppHandle,
    state: State<'_, TelegramState>,
) -> Result<AuthCodeRequestResult, String> {
    #[cfg(desktop)]
    let _action = profile_action().await?;
    let (client, captured) = authentication_client(&state).await?;
    let login = {
        let mut guard = state.phone_login.lock().await;
        let login = guard
            .as_mut()
            .ok_or("No active phone login. Start again with your phone number.")?;

        if login.request_in_flight {
            return Err("A login request is already in progress.".to_string());
        }

        let now = Instant::now();
        if now < login.resend_available_at {
            let remaining = login
                .resend_available_at
                .duration_since(now)
                .as_secs()
                .max(1);
            return Err(format!("The code can be resent in {} seconds.", remaining));
        }

        login.request_in_flight = true;
        login.clone()
    };

    let request = tl::functions::auth::ResendCode {
        phone_number: login.phone.clone(),
        phone_code_hash: login.phone_code_hash,
        reason: None,
    };

    let sent_code = match timeout(Duration::from_secs(30), client.invoke(&request)).await {
        Ok(Ok(sent_code)) => sent_code,
        Ok(Err(error)) => {
            if let Some(active) = state.phone_login.lock().await.as_mut() {
                if active.attempt_id == login.attempt_id {
                    active.request_in_flight = false;
                }
            }
            return Err(map_auth_error(error));
        }
        Err(_) => {
            if let Some(active) = state.phone_login.lock().await.as_mut() {
                if active.attempt_id == login.attempt_id {
                    active.request_in_flight = false;
                }
            }
            return Err(
                "Telegram did not respond while resending the code. Please try again.".to_string(),
            );
        }
    };

    store_sent_code(
        &app_handle,
        &client,
        &state,
        login.attempt_id,
        login.phone,
        sent_code,
        &captured,
    )
    .await
}

#[tauri::command]
pub async fn cmd_auth_cancel_code(state: State<'_, TelegramState>) -> Result<bool, String> {
    // Local cancellation remains available while another command awaits
    // Telegram. A best-effort RPC must still use that same connection.
    let generation = state.sync_readiness.generation();
    let (_, login) = replace_auth_attempt(&state).await;

    let Some(login) = login else {
        return Ok(true);
    };

    let client = current_client(&state).await?;
    if state.sync_readiness.generation() != generation {
        return Ok(true);
    }
    let request = tl::functions::auth::CancelCode {
        phone_number: login.phone,
        phone_code_hash: login.phone_code_hash,
    };

    match timeout(Duration::from_secs(10), client.invoke(&request)).await {
        Ok(Ok(_)) => Ok(true),
        Ok(Err(error)) => {
            log::warn!("Telegram rejected login-code cancellation: {}", error);
            Ok(true)
        }
        Err(_) => {
            log::warn!("Telegram login-code cancellation timed out");
            Ok(true)
        }
    }
}

#[tauri::command]
pub async fn cmd_auth_sign_in(
    app_handle: tauri::AppHandle,
    code: String,
    state: State<'_, TelegramState>,
) -> Result<AuthResult, String> {
    #[cfg(desktop)]
    let _action = profile_action().await?;
    log::info!("Signing in with code...");

    let code = code.trim();
    if code.is_empty() {
        return Err("Enter the authentication code you received.".to_string());
    }

    let (client, captured) = authentication_client(&state).await?;
    let login = state
        .phone_login
        .lock()
        .await
        .clone()
        .ok_or("No active phone login. Start again with your phone number.")?;

    let request = tl::functions::auth::SignIn {
        phone_number: login.phone,
        phone_code_hash: login.phone_code_hash,
        phone_code: Some(code.to_string()),
        email_verification: None,
    };

    match timeout(Duration::from_secs(30), client.invoke(&request)).await {
        Err(_) => Err("Telegram did not respond while verifying the code. Please try again.".to_string()),
        Ok(Ok(tl::enums::auth::Authorization::Authorization(auth))) => {
            *state.phone_login.lock().await = None;
            complete_raw_login(Some(&app_handle),&client, &state, auth, &captured, login.attempt_id).await?;
            log::info!("Successfully logged in with a phone code.");
            Ok(AuthResult {
                success: true,
                next_step: Some("dashboard".to_string()),
                error: None,
            })
        }
        Ok(Ok(tl::enums::auth::Authorization::SignUpRequired(_))) => {
            Err("This phone number must be registered in an official Telegram app before it can be used here.".to_string())
        }
        Ok(Err(error)) if error.is("SESSION_PASSWORD_NEEDED") => {
            let password = request_password_challenge(&client).await?;
            let mut token = state.password_token.lock().await;
            let generation = state.sync_readiness.generation();
            if !captured.is_current(&state, login.attempt_id) {
                return Err("This sign-in was replaced by a newer attempt.".into());
            }
            *token = Some(PasswordChallenge::new(generation, login.attempt_id, password));

            Ok(AuthResult {
                success: false,
                next_step: Some("password".to_string()),
                error: None,
            })
        }
        Ok(Err(error)) if error.is("PHONE_CODE_EMPTY") => {
            Err("Enter the authentication code you received.".to_string())
        }
        Ok(Err(error)) if error.is("PHONE_CODE_INVALID") => {
            Err("That authentication code is invalid. Check it and try again.".to_string())
        }
        Ok(Err(error)) if error.is("PHONE_CODE_EXPIRED") => {
            Err("That authentication code has expired. Request a new code.".to_string())
        }
        Ok(Err(error)) => Err(map_auth_error(error)),
    }
}

impl CapturedAuthentication {
    fn is_current(&self, state: &TelegramState, attempt: u64) -> bool {
        #[cfg(desktop)]
        if self.generation != state.sync_readiness.generation() || !self.session.is_current() {
            return false;
        }
        state.auth_attempt_counter.load(Ordering::SeqCst) == attempt
    }
}

pub(crate) struct PasswordChallenge {
    attempt: u64,
    generation: u64,
    token: PasswordToken,
}

impl PasswordChallenge {
    pub(crate) fn new(generation: u64, attempt: u64, token: PasswordToken) -> Self {
        Self {
            attempt,
            generation,
            token,
        }
    }
}

// Invalidation and publication share the password lock. Never hold these
// guards across Telegram calls, including best-effort cancellation.
pub(crate) async fn replace_auth_attempt(state: &TelegramState) -> (u64, Option<PhoneLoginState>) {
    let mut phone = state.phone_login.lock().await;
    let mut password = state.password_token.lock().await;
    let mut pending = state.qr_pending.lock().await;
    let attempt = state.auth_attempt_counter.fetch_add(1, Ordering::SeqCst) + 1;
    *password = None;
    *pending = None;
    (attempt, phone.take())
}

async fn request_password_challenge(client: &Client) -> Result<PasswordToken, String> {
    let password = timeout(
        Duration::from_secs(30),
        client.invoke(&tl::functions::account::GetPassword {}),
    )
    .await
    .map_err(|_| "Telegram did not respond while requesting two-step verification.".to_string())?
    .map_err(map_auth_error)?;
    Ok(PasswordToken::new(password.into()))
}

#[tauri::command]
pub async fn cmd_auth_check_password(
    app_handle: tauri::AppHandle,
    password: String,
    state: State<'_, TelegramState>,
) -> Result<AuthResult, String> {
    #[cfg(desktop)]
    let _action = profile_action().await?;
    submit_two_step_password(
        Some(&app_handle),
        &state,
        async |client, token| {
            timeout(
                Duration::from_secs(30),
                client.check_password(token, password.as_str()),
            )
            .await
            .unwrap_or_else(|_| {
                Err(SignInError::Other(InvocationError::Io(
                    std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "Telegram verification timed out",
                    ),
                )))
            })
        },
        request_password_challenge,
    )
    .await
}

pub(crate) async fn submit_two_step_password(
    app: Option<&tauri::AppHandle>,
    state: &TelegramState,
    check: impl AsyncFnOnce(&Client, PasswordToken) -> Result<User, SignInError>,
    renew: impl AsyncFnOnce(&Client) -> Result<PasswordToken, String>,
) -> Result<AuthResult, String> {
    let attempt = state.auth_attempt_counter.load(Ordering::SeqCst);
    let (client, captured) = authentication_client(state).await?;
    let generation = state.sync_readiness.generation();
    let is_current = || captured.is_current(state, attempt);
    let replaced = "This sign-in was replaced by a newer attempt.";
    let pw_token = {
        let mut slot = state.password_token.lock().await;
        if !is_current() {
            return Err(replaced.into());
        }
        let challenge = slot.take().ok_or("No password session found")?;
        if challenge.attempt != attempt || challenge.generation != state.sync_readiness.generation()
        {
            return Err(replaced.into());
        }
        challenge.token
    };

    match check(&client, pw_token).await {
        Ok(user) => {
            let mut phone = state.phone_login.lock().await;
            if !is_current() {
                return Err(replaced.into());
            }
            log::info!("2FA Success.");
            *phone = None;
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            captured.complete_verified(&authenticated_peer(&user), None)?;
            drop(phone);
            if let Some(app) = app {
                #[cfg(desktop)]
                finish_profile_login(app, &user).await?;
                let _ = app;
            }
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            state
                .sync_readiness
                .mark_ready(captured.generation, user.bare_id());
            #[cfg(any(target_os = "android", target_os = "ios"))]
            let _ = (&captured, user);
            Ok(AuthResult {
                success: true,
                next_step: Some("dashboard".to_string()),
                error: None,
            })
        }
        Err(error) => {
            // Telegram consumes the challenge even on rejection. Only the same
            // live sign-in attempt may publish its replacement.
            let renewed = renew(&client).await;
            let mut slot = state.password_token.lock().await;
            if !is_current() || slot.is_some() {
                return Err(replaced.into());
            }
            *slot = Some(PasswordChallenge::new(
                generation,
                attempt,
                renewed.map_err(|_| "No password session found")?,
            ));
            match error {
                SignInError::InvalidPassword => Err(
                    "That two-step verification password is incorrect. Check it and try again."
                        .into(),
                ),
                other => Err(format!("2FA Failed: {other}")),
            }
        }
    }
}

#[derive(serde::Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum QrPollResult {
    Pending {
        attempt: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    Authorized,
    PasswordRequired {
        hint: Option<String>,
    },
    Expired,
}

pub(crate) struct QrPending {
    attempt: u64,
    generation: u64,
    login_updates: u64,
    expires: i32,
}

type TokenReply = Result<tl::enums::auth::LoginToken, InvocationError>;

/// The runner observes updateLoginToken. Export once at startup, after a
/// scan, or to refresh an expired code. Polling must not rotate a live code.
pub(crate) async fn handle_qr_login_token(
    app: Option<&tauri::AppHandle>,
    state: &TelegramState,
    attempt: u64,
    starting: bool,
    export: impl AsyncFnOnce(&Client) -> TokenReply,
    import: impl AsyncFnOnce(&Client, i32, Vec<u8>) -> TokenReply,
    challenge: impl AsyncFnOnce(&Client) -> Result<PasswordToken, String>,
) -> Result<QrPollResult, String> {
    use tl::enums::auth::LoginToken;

    let (client, captured) = authentication_client(state).await?;
    let current = || captured.is_current(state, attempt);
    let replaced = "This sign-in was replaced by a newer attempt.";
    #[cfg(desktop)]
    let login_updates = state.scheduled_receipts.login_updates();
    #[cfg(not(desktop))]
    let login_updates = 0;
    let generation = state.sync_readiness.generation();
    {
        let mut pending = state.qr_pending.lock().await;
        if !current() {
            return Err(replaced.into());
        }
        if !starting {
            let Some(active) = pending.as_ref() else {
                return Err(replaced.into());
            };
            if active.attempt != attempt || active.generation != generation {
                return Err(replaced.into());
            }
            if login_updates == active.login_updates
                && crate::app_time::unix_seconds() < i64::from(active.expires)
            {
                return Ok(QrPollResult::Pending { attempt, url: None });
            }
            // Consume the notification once, including for overlapping polls.
            *pending = None;
        }
    }
    let timeout_message = "Telegram did not respond to the QR login request.";
    let mut reply = timeout(Duration::from_secs(30), export(&client))
        .await
        .map_err(|_| timeout_message)?;
    if !current() {
        return Err(replaced.into());
    }
    if let Ok(LoginToken::MigrateTo(migration)) = reply {
        let dc = migration.dc_id;
        if dc <= 0 || migration.token.is_empty() {
            return Err("Telegram requested an invalid login migration.".into());
        }
        reply = timeout(
            Duration::from_secs(30),
            import(&client, dc, migration.token),
        )
        .await
        .map_err(|_| timeout_message)?;
        let _auth = state.password_token.lock().await;
        if !current() {
            return Err(replaced.into());
        }
        // A failed import must leave the original DC untouched. GetPassword
        // and GetState use the session home DC, so commit before either call.
        if matches!(&reply, Ok(LoginToken::Success(_)))
            || matches!(&reply, Err(error) if error.is("SESSION_PASSWORD_NEEDED"))
        {
            #[cfg(desktop)]
            captured.session.set_home_dc(dc)?;
        } else if reply.is_ok() {
            return Err("Telegram did not confirm the login migration.".into());
        }
    }
    match reply {
        Ok(LoginToken::Token(token)) => {
            let mut pending = state.qr_pending.lock().await;
            if !current() {
                return Err(replaced.into());
            }
            *pending = Some(QrPending {
                attempt,
                generation,
                login_updates,
                expires: token.expires,
            });
            Ok(QrPollResult::Pending {
                attempt,
                url: Some(format!(
                    "tg://login?token={}",
                    URL_SAFE_NO_PAD.encode(token.token)
                )),
            })
        }
        Ok(LoginToken::Success(success)) => {
            let tl::enums::auth::Authorization::Authorization(auth) = success.authorization else {
                return Err("Telegram did not confirm an existing account".into());
            };
            complete_raw_login(app, &client, state, auth, &captured, attempt).await?;
            Ok(QrPollResult::Authorized)
        }
        Ok(LoginToken::MigrateTo(_)) => Err("Unexpected repeated login migration.".into()),
        Err(error) if error.is("SESSION_PASSWORD_NEEDED") => {
            let token = challenge(&client).await?;
            let hint = token.hint().map(str::to_owned);
            let mut slot = state.password_token.lock().await;
            if !current() {
                return Err(replaced.into());
            }
            *slot = Some(PasswordChallenge::new(generation, attempt, token));
            Ok(QrPollResult::PasswordRequired { hint })
        }
        Err(error) if error.is("AUTH_TOKEN_EXPIRED") => Ok(QrPollResult::Expired),
        Err(error) => Err(map_auth_error(error)),
    }
}

async fn qr_exchange(
    app: &tauri::AppHandle,
    state: &TelegramState,
    api_id: i32,
    api_hash: String,
    attempt: u64,
    starting: bool,
) -> Result<QrPollResult, String> {
    handle_qr_login_token(
        Some(app),
        state,
        attempt,
        starting,
        async |client| {
            #[cfg(feature = "native-e2e")]
            if let Some(transport) = app.try_state::<crate::native_e2e::QrWebviewTransport>() {
                return Ok(transport.pending(attempt));
            }
            client
                .invoke(&tl::functions::auth::ExportLoginToken {
                    api_id,
                    api_hash,
                    except_ids: vec![],
                })
                .await
        },
        async |client, dc, token| {
            client
                .invoke_in_dc(dc, &tl::functions::auth::ImportLoginToken { token })
                .await
        },
        request_password_challenge,
    )
    .await
}

#[tauri::command]
pub async fn cmd_auth_qr_login(
    app_handle: tauri::AppHandle,
    api_id: i32,
    api_hash: String,
    state: State<'_, TelegramState>,
) -> Result<QrPollResult, String> {
    #[cfg(desktop)]
    let _action = profile_action().await?;
    #[cfg(desktop)]
    profile_switch::prepare_login(&app_handle).await?;
    if api_hash.trim().is_empty() {
        return Err("API Hash cannot be empty.".to_string());
    }
    let (attempt, previous) = replace_auth_attempt(&state).await;
    *state.api_id.lock().await = Some(api_id);
    let client = ensure_client_initialized(&app_handle, &state, api_id).await?;
    if let Some(login) = previous {
        let cancel = tl::functions::auth::CancelCode {
            phone_number: login.phone,
            phone_code_hash: login.phone_code_hash,
        };
        let _ = timeout(Duration::from_secs(10), client.invoke(&cancel)).await;
    }
    // The generated WebView dispatcher allocates the command future on its
    // calling thread. Keep the larger exchange off that stack, in this task.
    Box::pin(qr_exchange(
        &app_handle,
        &state,
        api_id,
        api_hash,
        attempt,
        true,
    ))
    .await
}

#[tauri::command]
pub async fn cmd_auth_qr_poll(
    app_handle: tauri::AppHandle,
    api_id: i32,
    api_hash: String,
    attempt: u64,
    state: State<'_, TelegramState>,
) -> Result<QrPollResult, String> {
    #[cfg(desktop)]
    let _action = profile_action().await?;
    Box::pin(qr_exchange(
        &app_handle,
        &state,
        api_id,
        api_hash,
        attempt,
        false,
    ))
    .await
}
