//! Locations shared with the application settings store and local servers.

use std::path::PathBuf;
use tauri::{AppHandle, Manager};

pub(crate) const SETTINGS_FILE: &str = "settings.json";

pub(crate) fn app_data_file(app: &AppHandle, name: &'static str) -> Result<PathBuf, String> {
    let root = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(root.join(name))
}

pub(crate) fn app_cache_subdir(app: &AppHandle, name: &'static str) -> Result<PathBuf, String> {
    app.path()
        .app_cache_dir()
        .map(|root| root.join(name))
        .map_err(|error| error.to_string())
}
