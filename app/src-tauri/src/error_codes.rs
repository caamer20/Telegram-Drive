//! Stable error identifiers shared with the desktop UI and REST clients.
use std::fmt::Display;

pub const ACCOUNT_CHANGED: &str = "ACCOUNT_CHANGED";
pub const ENCRYPTED_PREVIEW_UNAVAILABLE: &str = "ENCRYPTED_PREVIEW_UNAVAILABLE";
pub const INVALID_TRANSFER_ID: &str = "INVALID_TRANSFER_ID";
pub const FILE_TOO_LARGE: &str = "FILE_TOO_LARGE";
pub const BANDWIDTH_LIMIT: &str = "BANDWIDTH_LIMIT";
pub const VAULT_LOCKED: &str = "VAULT_LOCKED";

/// Use only at boundaries that already expect a bracketed code. Legacy
/// bare and colon-prefixed responses must retain their original spelling.
pub fn tagged(code: &str, detail: impl Display) -> String {
    format!("[{code}] {detail}")
}
