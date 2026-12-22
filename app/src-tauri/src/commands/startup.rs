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
    #[serde(skip_serializing_if = "Option::is_none")]
    packaged_probe: Option<&'static str>,
}

/// Returns only after the core Rust-managed services required by the desktop UI
/// can be reached. The warm-up screen uses this response as real progress rather
/// than showing an indeterminate blank window.
#[tauri::command]
pub async fn cmd_get_startup_health(
    app: AppHandle,
    db_pool: State<'_, DbConnection>,
    stream_config: State<'_, StreamConfig>,
    packaged_probe_ready: Option<String>,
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

    // Other clients also poll health. Only a matching WebView reply can
    // complete the journey selected for this isolated process.
    #[cfg(desktop)]
    let requested = crate::startup_smoke::requested_probe(&app)?;
    #[cfg(not(desktop))]
    let requested = None;
    let packaged_probe = match (requested, packaged_probe_ready.as_deref()) {
        (Some(probe), Some(confirmed)) if probe == confirmed => {
            crate::startup_smoke::mark_ready(&app)?;
            None
        }
        (_, Some(_)) => return Err("Unexpected packaged startup acknowledgement".into()),
        (probe, None) => probe,
    };

    Ok(StartupHealth {
        database_ready,
        app_data_ready,
        streaming_runtime_ready,
        streaming_port: stream_config.port,
        sponsor_port: crate::server::sponsor_port(),
        streaming_port_is_fallback: stream_config.port != crate::STREAM_PORT,
        packaged_probe,
    })
}
