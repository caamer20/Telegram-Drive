//! Secure persistence for the Telegram API hash.
//!
//! The API ID is public configuration, but the API hash is a credential. New
//! values live in the platform credential manager and are never serialized to
//! the ordinary Tauri plugin-store JSON file.

#[cfg(not(target_os = "android"))]
use keyring::Entry;

#[cfg(not(target_os = "android"))]
const KEYRING_SERVICE: &str = "com.cameronamer.telegramdrive.telegram-api";
const API_HASH_ACCOUNT: &str = "api-hash-v1";

#[cfg(not(target_os = "android"))]
fn entry() -> Result<Entry, String> {
    Entry::new(KEYRING_SERVICE, API_HASH_ACCOUNT)
        .map_err(|error| format!("Secure Telegram credential storage is unavailable: {error}"))
}

#[cfg(not(target_os = "android"))]
pub fn load_api_hash() -> Result<Option<String>, String> {
    match entry()?.get_password() {
        Ok(value) if !value.is_empty() => Ok(Some(value)),
        Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(format!(
            "Unable to read the saved Telegram credential: {error}"
        )),
    }
}

#[cfg(not(target_os = "android"))]
pub fn store_api_hash(value: &str) -> Result<(), String> {
    validate_api_hash(value)?;
    entry()?
        .set_password(value)
        .map_err(|error| format!("Unable to save the Telegram credential securely: {error}"))
}

#[cfg(not(target_os = "android"))]
pub fn delete_api_hash() -> Result<(), String> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(format!(
            "Unable to remove the saved Telegram credential: {error}"
        )),
    }
}

#[cfg(target_os = "android")]
fn android_secret(operation: &str, value: Option<&str>) -> Result<Option<String>, String> {
    let main_class = crate::jni_cache::get_main_activity_jclass().ok_or_else(|| {
        "Android secure credential storage is still starting; try again in a moment".to_string()
    })?;
    let context = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(context.vm().cast()) }
        .map_err(|error| format!("Unable to access Android secure storage: {error}"))?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|error| format!("Unable to attach Android secure storage: {error}"))?;
    let account = env
        .new_string(API_HASH_ACCOUNT)
        .map_err(|error| format!("Unable to prepare Android credential name: {error}"))?;

    match operation {
        "get" => {
            let result = env
                .call_static_method(
                    &main_class,
                    "getSupporterSecret",
                    "(Ljava/lang/String;)Ljava/lang/String;",
                    &[jni::objects::JValue::from(&account)],
                )
                .map_err(|error| format!("Unable to read Android secure credential: {error}"))?
                .l()
                .map_err(|error| {
                    format!("Android secure credential returned an invalid value: {error}")
                })?;
            if result.is_null() {
                return Ok(None);
            }
            let result = jni::objects::JString::from(result);
            let decoded: String = env
                .get_string(&result)
                .map_err(|error| format!("Unable to decode Android secure credential: {error}"))?
                .into();
            Ok((!decoded.is_empty()).then_some(decoded))
        }
        "put" => {
            let secret = env
                .new_string(value.unwrap_or_default())
                .map_err(|error| format!("Unable to prepare Android secure credential: {error}"))?;
            let saved = env
                .call_static_method(
                    &main_class,
                    "putSupporterSecret",
                    "(Ljava/lang/String;Ljava/lang/String;)Z",
                    &[
                        jni::objects::JValue::from(&account),
                        jni::objects::JValue::from(&secret),
                    ],
                )
                .map_err(|error| format!("Unable to save Android secure credential: {error}"))?
                .z()
                .map_err(|error| {
                    format!("Android secure storage returned an invalid result: {error}")
                })?;
            saved.then_some(None).ok_or_else(|| {
                "Android Keystore could not save the Telegram credential".to_string()
            })
        }
        "delete" => {
            let deleted = env
                .call_static_method(
                    &main_class,
                    "deleteSupporterSecret",
                    "(Ljava/lang/String;)Z",
                    &[jni::objects::JValue::from(&account)],
                )
                .map_err(|error| format!("Unable to clear Android secure credential: {error}"))?
                .z()
                .map_err(|error| {
                    format!("Android secure storage returned an invalid result: {error}")
                })?;
            deleted.then_some(None).ok_or_else(|| {
                "Android Keystore could not clear the Telegram credential".to_string()
            })
        }
        _ => Err("Unknown secure credential operation".to_string()),
    }
}

#[cfg(target_os = "android")]
pub fn load_api_hash() -> Result<Option<String>, String> {
    android_secret("get", None)
}

#[cfg(target_os = "android")]
pub fn store_api_hash(value: &str) -> Result<(), String> {
    validate_api_hash(value)?;
    android_secret("put", Some(value)).map(|_| ())
}

#[cfg(target_os = "android")]
pub fn delete_api_hash() -> Result<(), String> {
    android_secret("delete", None).map(|_| ())
}

fn validate_api_hash(value: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_whitespace) {
        return Err("The Telegram API hash is invalid".to_string());
    }
    Ok(())
}

#[cfg(desktop)]
mod profile_credentials {
    use super::*;
    use crate::profiles::{self, ProfileStore};
    use std::{
        collections::HashMap,
        path::{Path, PathBuf},
        sync::{LazyLock, Mutex},
    };
    use zeroize::Zeroizing;

    // A cancelled login has no persistent keyring entry.
    static DRAFT_HASHES: LazyLock<Mutex<HashMap<PathBuf, Zeroizing<String>>>> =
        LazyLock::new(Mutex::default);
    #[cfg(feature = "native-e2e")]
    static FIXTURE: std::sync::OnceLock<Mutex<HashMap<String, String>>> =
        std::sync::OnceLock::new();
    #[cfg(feature = "native-e2e")]
    pub fn fixture_credentials() {
        FIXTURE.get_or_init(|| {
            Mutex::new(HashMap::from([(
                API_HASH_ACCOUNT.into(),
                "legacy-api-hash".into(),
            )]))
        });
    }

    pub(super) enum Action<'a> {
        Load,
        Store(&'a str),
        Delete,
    }
    fn credential(owner: Option<i64>, action: Action<'_>) -> Result<Option<String>, String> {
        let account = owner
            .map(|id| format!("api-hash-v2-{id}"))
            .unwrap_or_else(|| API_HASH_ACCOUNT.into());
        #[cfg(feature = "native-e2e")]
        if let Some(fixture) = FIXTURE.get() {
            let mut map = fixture.lock().unwrap_or_else(|e| e.into_inner());
            return match action {
                Action::Load => Ok(map.get(&account).cloned()),
                Action::Store(v) => {
                    map.insert(account, v.into());
                    Ok(None)
                }
                Action::Delete => {
                    map.remove(&account);
                    Ok(None)
                }
            };
        }
        if owner.is_none() {
            return match action {
                Action::Load => load_api_hash(),
                Action::Store(v) => store_api_hash(v).map(|()| None),
                Action::Delete => delete_api_hash().map(|()| None),
            };
        }
        let entry = Entry::new(KEYRING_SERVICE, &account).map_err(|e| e.to_string())?;
        let result = match action {
            Action::Load => entry.get_password().map(|s| (!s.is_empty()).then_some(s)),
            Action::Store(v) => {
                return entry
                    .set_password(v)
                    .map(|()| None)
                    .map_err(|e| e.to_string())
            }
            Action::Delete => entry.delete_credential().map(|()| None),
        };
        match result {
            Ok(v) => Ok(v),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub(super) fn active(
        app: &tauri::AppHandle,
        action: Action<'_>,
    ) -> Result<Option<String>, String> {
        use tauri::Manager;
        let _action = crate::commands::auth::try_profile_action()?;
        let root = app.path().app_data_dir().map_err(|e| e.to_string())?;
        if let Action::Store(v) = action {
            validate_api_hash(v)?;
        }
        if let Some(draft) = profiles::draft(&root) {
            let mut map = DRAFT_HASHES.lock().unwrap_or_else(|e| e.into_inner());
            match action {
                Action::Load => Ok(map.get(&draft).map(|v| v.to_string())),
                Action::Store(v) => {
                    map.insert(draft, Zeroizing::new(v.into()));
                    Ok(None)
                }
                Action::Delete => {
                    map.remove(&draft);
                    Ok(None)
                }
            }
        } else {
            let store = ProfileStore::load(&root)?;
            let key = store
                .active_owner
                .filter(|id| Some(*id) != store.primary_owner);
            if let Action::Store(value) = action {
                if store.active_owner.is_some() {
                    if let Some(saved) = credential(key, Action::Load)? {
                        if saved != value {
                            return Err("Sign out before replacing the saved API credential".into());
                        }
                        return Ok(None);
                    }
                }
            }
            credential(key, action)
        }
    }
    pub(crate) fn delete_for_profile(root: &Path, owner: i64) -> Result<(), String> {
        let store = ProfileStore::load(root)?;
        store.get(owner)?;
        credential(
            (Some(owner) != store.primary_owner).then_some(owner),
            Action::Delete,
        )
        .map(|_| ())
    }
    pub(crate) fn promote(draft: &Path, owner: Option<i64>) -> Result<(), String> {
        let map = DRAFT_HASHES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hash) = map.get(draft) {
            credential(owner, Action::Store(hash))?;
        }
        Ok(())
    }
    pub(crate) fn clear_draft(draft: &Path) {
        DRAFT_HASHES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(draft);
    }
}
#[cfg(all(desktop, feature = "native-e2e"))]
pub use profile_credentials::fixture_credentials;
#[cfg(desktop)]
pub(crate) use profile_credentials::{clear_draft, delete_for_profile, promote};

#[tauri::command]
pub fn cmd_load_api_hash(app: tauri::AppHandle) -> Result<Option<String>, String> {
    #[cfg(desktop)]
    {
        profile_credentials::active(&app, profile_credentials::Action::Load)
    }
    #[cfg(not(desktop))]
    {
        let _ = app;
        load_api_hash()
    }
}

#[tauri::command]
pub fn cmd_store_api_hash(app: tauri::AppHandle, api_hash: String) -> Result<(), String> {
    #[cfg(desktop)]
    {
        profile_credentials::active(&app, profile_credentials::Action::Store(api_hash.trim()))
            .map(|_| ())
    }
    #[cfg(not(desktop))]
    {
        let _ = app;
        store_api_hash(api_hash.trim())
    }
}

#[tauri::command]
pub fn cmd_clear_api_hash(app: tauri::AppHandle) -> Result<(), String> {
    #[cfg(desktop)]
    {
        profile_credentials::active(&app, profile_credentials::Action::Delete).map(|_| ())
    }
    #[cfg(not(desktop))]
    {
        let _ = app;
        delete_api_hash()
    }
}
