//! Device-local desktop lifecycle and notification preferences.
//!
//! These values intentionally live outside Telegram settings sync: notification
//! permission, close behaviour, and lock-screen privacy are properties of one
//! operating-system installation.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use tauri::{AppHandle, Manager, State};

const PREFERENCES_FILE: &str = "desktop-preferences.v1.json";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CloseBehavior {
    Background,
    Quit,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct DesktopPreferences {
    pub schema_version: u8,
    pub background_mode_enabled: bool,
    pub close_behavior: CloseBehavior,
    pub notifications_enabled: bool,
    pub notify_completed: bool,
    pub notify_failed: bool,
    pub notify_paused: bool,
    pub notify_attention: bool,
    pub notify_while_visible: bool,
    pub show_filenames_in_notifications: bool,
    pub background_hint_seen: bool,
    pub lock_on_sleep: bool,
}

impl Default for DesktopPreferences {
    fn default() -> Self {
        Self {
            schema_version: 1,
            background_mode_enabled: true,
            close_behavior: CloseBehavior::Background,
            notifications_enabled: false,
            notify_completed: true,
            notify_failed: true,
            notify_paused: true,
            notify_attention: true,
            notify_while_visible: false,
            show_filenames_in_notifications: false,
            background_hint_seen: false,
            lock_on_sleep: true,
        }
    }
}

pub struct DesktopPreferencesState {
    path: PathBuf,
    value: RwLock<DesktopPreferences>,
}

impl DesktopPreferencesState {
    pub fn load(app: &AppHandle) -> Result<Self, String> {
        let path = app
            .path()
            .app_data_dir()
            .map_err(|error| error.to_string())?
            .join(PREFERENCES_FILE);
        let value = load_preferences(&path);
        Ok(Self {
            path,
            value: RwLock::new(value),
        })
    }

    pub fn get(&self) -> DesktopPreferences {
        self.value
            .read()
            .map(|value| value.clone())
            .unwrap_or_default()
    }

    pub fn update(&self, mut value: DesktopPreferences) -> Result<DesktopPreferences, String> {
        value.schema_version = 1;
        persist_preferences(&self.path, &value)?;
        *self
            .value
            .write()
            .map_err(|_| "Desktop preferences are unavailable".to_string())? = value.clone();
        Ok(value)
    }

    pub fn mark_background_hint_seen(&self) {
        let mut value = self.get();
        if value.background_hint_seen {
            return;
        }
        value.background_hint_seen = true;
        if let Err(error) = self.update(value) {
            log::warn!("Could not persist the background-mode education state: {error}");
        }
    }
}

fn load_preferences(path: &Path) -> DesktopPreferences {
    match fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<DesktopPreferences>(&bytes) {
            Ok(mut value) => {
                value.schema_version = 1;
                value
            }
            Err(error) => {
                log::warn!("Desktop preferences were invalid; safe defaults will be used: {error}");
                DesktopPreferences::default()
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => DesktopPreferences::default(),
        Err(error) => {
            log::warn!(
                "Desktop preferences could not be read; safe defaults will be used: {error}"
            );
            DesktopPreferences::default()
        }
    }
}

fn persist_preferences(path: &Path, value: &DesktopPreferences) -> Result<(), String> {
    persist_json_atomically(path, value)
}

pub(crate) fn persist_json_atomically<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "Desktop preferences path has no parent".to_string())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    crate::atomic_fs::write_private_atomic(path, &bytes).map_err(|error| error.to_string())
}

pub(crate) fn atomic_replace(source: &Path, destination: &Path) -> Result<(), String> {
    crate::atomic_fs::replace_file_atomic(source, destination).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn cmd_get_desktop_preferences(
    state: State<'_, DesktopPreferencesState>,
) -> DesktopPreferences {
    state.get()
}

#[tauri::command]
pub fn cmd_update_desktop_preferences(
    preferences: DesktopPreferences,
    state: State<'_, DesktopPreferencesState>,
) -> Result<DesktopPreferences, String> {
    state.update(preferences)
}

#[tauri::command]
pub fn cmd_set_desktop_lock_on_sleep(
    enabled: bool,
    state: State<'_, DesktopPreferencesState>,
) -> Result<(), String> {
    let mut preferences = state.get();
    preferences.lock_on_sleep = enabled;
    state.update(preferences).map(|_| ())
}
