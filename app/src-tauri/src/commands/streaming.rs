use std::sync::{Arc, RwLock};
use tauri::State;

/// Every listener and IPC reply uses the same revocable credential. A request
/// must never substitute the credential of a newer session into its response.
#[derive(Clone)]
pub struct StreamToken(Arc<RwLock<String>>);

impl From<String> for StreamToken {
    fn from(token: String) -> Self {
        Self(Arc::new(RwLock::new(token)))
    }
}

impl StreamToken {
    #[cfg(desktop)]
    pub(crate) fn rotate(&self) {
        if let Ok(mut token) = self.0.write() {
            *token = crate::generate_stream_token();
        }
    }

    pub(crate) fn accepts(&self, candidate: &str) -> bool {
        self.0.read().is_ok_and(|token| {
            !token.is_empty()
                && constant_time_eq::constant_time_eq(candidate.as_bytes(), token.as_bytes())
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.read().map_or(true, |token| token.is_empty())
    }

    fn current(&self) -> String {
        self.0.read().map(|token| token.clone()).unwrap_or_default()
    }
}

/// Holds the per-session streaming config (token + port)
pub struct StreamConfig {
    pub token: StreamToken,
    pub port: u16,
}

/// Returned to the frontend so it can construct stream URLs dynamically
#[derive(serde::Serialize)]
pub struct StreamInfo {
    pub token: String,
    pub base_url: String,
    /// Decimal string preserves the full opaque u64 across JavaScript's
    /// 53-bit integer boundary.
    pub operation_token: Option<String>,
}

/// Returns the streaming server's session token and base URL to the frontend.
/// The frontend must use the returned base_url to construct stream URLs,
/// never hardcoding the port.
#[tauri::command]
pub fn cmd_get_stream_info(
    config: State<'_, StreamConfig>,
    crypto_state: State<'_, crate::crypto::state::CryptoState>,
) -> StreamInfo {
    // Always use "localhost" on all platforms.
    // "localhost" is treated as a secure context by all major browser
    // engines (Chromium/WebView2, WebKit) and is exempt from Mixed Content
    // blocking.  This is critical on Windows where Tauri v2 serves the
    // frontend from https://tauri.localhost — fetching http://127.0.0.1
    // from an HTTPS origin triggers a Mixed Content block in WebView2.
    // The server binds exclusively to 127.0.0.1, so name resolution
    // differences between platforms are not a concern.
    let host = "localhost";
    let token = config.token.current();
    let operation_token = crypto_state
        .current_session()
        .and_then(|session| {
            crypto_state
                .create_operation_handle(session, crate::crypto::state::OperationClass::MediaStream)
                .ok()
        })
        .map(|handle| handle.to_string());

    StreamInfo {
        operation_token: operation_token.filter(|_| config.token.accepts(&token)),
        token,
        base_url: format!("http://{}:{}", host, config.port),
    }
}
