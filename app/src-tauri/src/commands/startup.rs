use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::commands::streaming::StreamConfig;
use crate::db::DbConnection;

#[derive(Debug, Serialize)]
pub struct StartupHealth {
    database_ready: bool,
    app_data_ready: bool,
    streaming_runtime_ready: bool,
    /// Loopback port the media server is listening on (0 when unavailable).
    streaming_port: u16,
    sponsor_port: u16,
    /// True when the preferred port was taken and another one was assigned.
    streaming_port_is_fallback: bool,
    #[cfg(desktop)]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    folder_ipc_required: bool,
}

/// Returns only after the core Rust-managed services required by the desktop UI
/// can be reached. The warm-up screen uses this response as real progress rather
/// than showing an indeterminate blank window.
#[tauri::command]
pub async fn cmd_get_startup_health(
    app: AppHandle,
    db_pool: State<'_, DbConnection>,
    stream_config: State<'_, StreamConfig>,
    folder_ipc_ready: Option<bool>,
) -> Result<StartupHealth, String> {
    let database_ready = crate::db::with_connection(db_pool.inner().clone(), |connection| {
        let mut statement = connection
            .prepare("SELECT 1")
            .map_err(|error| error.to_string())?;
        Ok(matches!(statement.next(), Ok(sqlite::State::Row)))
    })
    .await?;
    let app_data_ready = app
        .path()
        .app_data_dir()
        .map(|path| path.exists())
        .unwrap_or(false);
    let streaming_runtime_ready = stream_config.port > 0 && !stream_config.token.is_empty();

    if !database_ready || !app_data_ready || !streaming_runtime_ready {
        return Err("One or more local services did not initialize correctly".to_string());
    }

    // Health is also polled by other clients. Only the WebView's follow-up
    // after the folder commands can complete a disposable packaged launch.
    if folder_ipc_ready == Some(true) {
        crate::startup_smoke::mark_ready(&app)?;
    }

    Ok(StartupHealth {
        database_ready,
        app_data_ready,
        streaming_runtime_ready,
        streaming_port: stream_config.port,
        sponsor_port: crate::server::sponsor_port(),
        streaming_port_is_fallback: stream_config.port != crate::STREAM_PORT,
        #[cfg(desktop)]
        folder_ipc_required: folder_ipc_ready != Some(true)
            && crate::startup_smoke::needs_folder_probe(&app)?,
    })
}
