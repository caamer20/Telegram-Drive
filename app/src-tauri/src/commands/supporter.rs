// Other supported keyring targets retain the non-receipt fallback.
#[cfg(not(target_os = "android"))]
#[path = "supporter_desktop.rs"]
mod platform;

const TERMS_VERSION: &str = "2026-08-11";
pub(super) const CURRENT_TERMS: &str = TERMS_VERSION;

#[cfg(target_os = "android")]
fn android_main_class() -> Result<jni::objects::JClass<'static>, String> {
    crate::jni_cache::get_main_activity_jclass().ok_or_else(|| {
        "Android secure credential storage is still starting; try again in a moment".to_string()
    })
}

#[cfg(target_os = "android")]
fn android_storage_error(env: &mut jni::JNIEnv<'_>, action: &str) -> String {
    // Kotlin deliberately throws instead of reporting an unreadable credential as absent.
    // Clear that pending exception so the attached thread can retry the original entry.
    let _ = env.exception_clear();
    format!("Unable to {action} Android secure supporter credentials. Try again; do not pay again.")
}

#[cfg(target_os = "android")]
fn load_android_secret(account: &str) -> Result<Option<String>, String> {
    let main_class = android_main_class()?;
    let context = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(context.vm().cast()) }
        .map_err(|error| format!("Unable to access Android secure storage: {error}"))?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|error| format!("Unable to attach Android secure storage: {error}"))?;
    let account = env
        .new_string(account)
        .map_err(|_| android_storage_error(&mut env, "read"))?;
    let value = env
        .call_static_method(
            &main_class,
            "getSupporterSecret",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[jni::objects::JValue::from(&account)],
        )
        .map_err(|_| android_storage_error(&mut env, "read"))?
        .l()
        .map_err(|_| android_storage_error(&mut env, "read"))?;
    if value.is_null() {
        return Err(android_storage_error(&mut env, "read"));
    }
    let value = jni::objects::JString::from(value);
    let value: String = env
        .get_string(&value)
        .map_err(|_| android_storage_error(&mut env, "read"))?
        .into();
    Ok((!value.is_empty()).then_some(value))
}

#[cfg(target_os = "android")]
fn save_android_secret(account: &str, secret: &str) -> Result<(), String> {
    let main_class = android_main_class()?;
    let context = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(context.vm().cast()) }
        .map_err(|error| format!("Unable to access Android secure storage: {error}"))?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|error| format!("Unable to attach Android secure storage: {error}"))?;
    let account = env
        .new_string(account)
        .map_err(|_| android_storage_error(&mut env, "save"))?;
    let secret = env
        .new_string(secret)
        .map_err(|_| android_storage_error(&mut env, "save"))?;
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
        .map_err(|_| android_storage_error(&mut env, "save"))?
        .z()
        .map_err(|_| android_storage_error(&mut env, "save"))?;
    if saved {
        Ok(())
    } else {
        Err("Android Keystore could not save the supporter credential".to_string())
    }
}

#[cfg(target_os = "android")]
fn delete_android_secret(account: &str) -> Result<(), String> {
    let main_class = android_main_class()?;
    let context = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(context.vm().cast()) }
        .map_err(|error| format!("Unable to access Android secure storage: {error}"))?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|error| format!("Unable to attach Android secure storage: {error}"))?;
    let account = env
        .new_string(account)
        .map_err(|_| android_storage_error(&mut env, "clear"))?;
    let deleted = env
        .call_static_method(
            &main_class,
            "deleteSupporterSecret",
            "(Ljava/lang/String;)Z",
            &[jni::objects::JValue::from(&account)],
        )
        .map_err(|_| android_storage_error(&mut env, "clear"))?
        .z()
        .map_err(|_| android_storage_error(&mut env, "clear"))?;
    if deleted {
        Ok(())
    } else {
        Err("Android Keystore could not clear the supporter credential".to_string())
    }
}

#[cfg(target_os = "android")]
mod platform {
    use crate::commands::supporter_core::{self as core, CredentialStore};
    pub(crate) use core::sponsor_requests_suppressed;
    #[cfg(feature = "native-e2e")]
    pub(crate) use core::{load_sponsor_fixture, verify_issued_token};
    pub use core::{CheckoutPollResult, CheckoutStarted, SupporterStatus};
    use tauri::AppHandle;

    struct BridgeCredentialStore;

    impl CredentialStore for BridgeCredentialStore {
        const PENDING_RECEIPTS: bool = false;
        const DEVICE_IDENTITY_ERRORS: Option<(&'static str, &'static str)> = Some((
            "The Android secure device credential is missing; restore with your recovery code.",
            "The Android secure device credential does not match this activation; restore with your recovery code.",
        ));

        fn read_secret(account: &str) -> Result<Option<String>, String> {
            super::load_android_secret(account)
        }

        fn write_secret(account: &str, value: &str) -> Result<(), String> {
            super::save_android_secret(account, value)
        }

        fn delete_secret(account: &str) -> Result<(), String> {
            super::delete_android_secret(account)
        }
    }

    #[tauri::command]
    pub async fn cmd_get_supporter_status(app: AppHandle) -> Result<SupporterStatus, String> {
        core::get_supporter_status::<BridgeCredentialStore>(app).await
    }

    #[tauri::command]
    pub async fn cmd_begin_supporter_checkout(
        app: AppHandle,
        accepted_terms_version: String,
    ) -> Result<CheckoutStarted, String> {
        core::begin_supporter_checkout::<BridgeCredentialStore>(app, accepted_terms_version).await
    }

    #[tauri::command]
    pub async fn cmd_poll_supporter_checkout(app: AppHandle) -> Result<CheckoutPollResult, String> {
        core::poll_supporter_checkout::<BridgeCredentialStore>(app).await
    }

    #[tauri::command]
    pub async fn cmd_activate_supporter(
        app: AppHandle,
        recovery_code: String,
        accepted_terms_version: String,
    ) -> Result<SupporterStatus, String> {
        core::activate_supporter::<BridgeCredentialStore>(
            app,
            recovery_code,
            accepted_terms_version,
        )
        .await
    }

    #[tauri::command]
    pub async fn cmd_refresh_supporter(app: AppHandle) -> Result<SupporterStatus, String> {
        core::refresh_supporter::<BridgeCredentialStore>(app).await
    }
}

pub use platform::*;
