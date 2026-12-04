use crate::commands::supporter_core::{self as core, CredentialStore};
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
#[cfg(feature = "native-e2e")]
pub(crate) use core::fixture_local_receipt;
pub(crate) use core::sponsor_requests_suppressed;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub use core::PendingSupporterReceipt;
#[cfg(feature = "native-e2e")]
pub(crate) use core::{load_sponsor_fixture, verify_issued_token};
pub use core::{CheckoutPollResult, CheckoutStarted, SupporterStatus};
use core::{CHECKOUT_SECRET_ACCOUNT, DEVICE_KEY_ACCOUNT};
use keyring::Entry;
use tauri::AppHandle;

const KEYRING_SERVICE: &str = "com.cameronamer.telegramdrive.supporter";
const TERMS_VERSION: &str = "2026-08-11";
pub(super) const CURRENT_TERMS: &str = TERMS_VERSION;

struct DesktopKeyringStore;

fn keyring_entry(account: &str) -> Result<Entry, String> {
    Entry::new(KEYRING_SERVICE, account)
        .map_err(|error| format!("Secure credential storage is unavailable: {error}"))
}

impl CredentialStore for DesktopKeyringStore {
    const PENDING_RECEIPTS: bool = cfg!(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux"
    ));

    fn read_secret(account: &str) -> Result<Option<String>, String> {
        match keyring_entry(account)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(error) if account == CHECKOUT_SECRET_ACCOUNT => Err(format!(
                "The secure checkout verification credential is unavailable: {error}"
            )),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) if account == DEVICE_KEY_ACCOUNT => Err(format!(
                "Unable to read secure supporter credential: {error}"
            )),
            Err(_) => Err("Secure supporter recovery storage is temporarily unavailable. Do not start another payment.".into()),
        }
    }

    fn write_secret(account: &str, value: &str) -> Result<(), String> {
        keyring_entry(account)?
            .set_password(value)
            .map_err(|error| match account {
                DEVICE_KEY_ACCOUNT => {
                    format!("Unable to save the device key in secure credential storage: {error}")
                }
                CHECKOUT_SECRET_ACCOUNT => {
                    format!("Unable to save the checkout verification credential: {error}")
                }
                _ => format!("Unable to save the recovery code securely: {error}"),
            })
    }

    fn delete_secret(account: &str) -> Result<(), String> {
        match keyring_entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) if !Self::PENDING_RECEIPTS => Err(format!(
                "Unable to clear the checkout verification credential: {error}"
            )),
            Err(error) => Err(format!(
                "Unable to clear the secure supporter credential: {error}"
            )),
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
#[tauri::command]
pub async fn cmd_pending_supporter_receipt() -> Result<Option<PendingSupporterReceipt>, String> {
    core::pending_supporter_receipt::<DesktopKeyringStore>().await
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
#[tauri::command]
pub async fn cmd_acknowledge_supporter_receipt(
    app: AppHandle,
    receipt_id: String,
) -> Result<(), String> {
    core::acknowledge_supporter_receipt::<DesktopKeyringStore>(app, receipt_id).await
}

#[tauri::command]
pub async fn cmd_get_supporter_status(app: AppHandle) -> Result<SupporterStatus, String> {
    core::get_supporter_status::<DesktopKeyringStore>(app).await
}

#[tauri::command]
pub async fn cmd_begin_supporter_checkout(
    app: AppHandle,
    accepted_terms_version: String,
) -> Result<CheckoutStarted, String> {
    core::begin_supporter_checkout::<DesktopKeyringStore>(app, accepted_terms_version).await
}

#[tauri::command]
pub async fn cmd_poll_supporter_checkout(app: AppHandle) -> Result<CheckoutPollResult, String> {
    core::poll_supporter_checkout::<DesktopKeyringStore>(app).await
}

#[tauri::command]
pub async fn cmd_activate_supporter(
    app: AppHandle,
    recovery_code: String,
    accepted_terms_version: String,
) -> Result<SupporterStatus, String> {
    core::activate_supporter::<DesktopKeyringStore>(app, recovery_code, accepted_terms_version)
        .await
}

#[tauri::command]
pub async fn cmd_refresh_supporter(app: AppHandle) -> Result<SupporterStatus, String> {
    core::refresh_supporter::<DesktopKeyringStore>(app).await
}
