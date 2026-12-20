//! Full TDMP1 downloads. Desktop transfers and personal copies share the
//! same verification stream and revocable authorization for publication.
use super::{read::Resolved, stream_reassembled, Object, Scope, StreamOptions};
use crate::{
    bandwidth::BandwidthManager,
    commands::{
        download_destination::{self, DownloadOutcome},
        fs,
    },
    crypto::{
        secret::{SecretBytes, SecretKey},
        state::CryptoState,
    },
    vpn_optimizer::NetworkConfig,
    workspace::AccountGuard,
    TelegramState,
};
use futures::StreamExt;
use grammers_client::types::Message;
use std::{fs::File, path::Path, sync::Arc, time::Instant};
use tauri::{AppHandle, Manager};
use tokio::io::AsyncWriteExt;

#[derive(Clone)]
pub(crate) struct Authorization {
    fence: Option<(CryptoState, u64)>,
    key: Option<SecretKey>,
    prompt: Option<SecretBytes>,
    cancel: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
}
impl Authorization {
    pub fn new(
        app: &AppHandle,
        protected: bool,
        prompt_token: Option<u64>,
        cancel: impl Fn() -> Result<(), String> + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let mut access = Self {
            fence: None,
            key: None,
            prompt: None,
            cancel: Arc::new(cancel),
        };
        if protected {
            let crypto = app.state::<CryptoState>().inner().clone();
            if !crypto.get_features().read_enabled {
                return Err("Encrypted multipart reads are unavailable".into());
            }
            let generation = crypto.vault_generation();
            access.key = crypto.get_current_wrapping_key().ok();
            access.prompt = prompt_token
                .map(|token| {
                    crypto
                        .consume_prompt_secret(token)
                        .map_err(|e| e.to_string())
                })
                .transpose()?;
            if access.key.is_none() && access.prompt.is_none() {
                return Err("VAULT_LOCKED: Unlock the vault or enter a file passphrase".into());
            }
            access.fence = Some((crypto, generation));
        }
        access.check()?;
        Ok(access)
    }
    pub fn check(&self) -> Result<(), String> {
        (self.cancel)()?;
        if self
            .fence
            .as_ref()
            .is_some_and(|(crypto, generation)| crypto.vault_generation() != *generation)
        {
            return Err("VAULT_LOCKED: Multipart credentials changed".into());
        }
        Ok(())
    }
    // Only the final synchronous rename belongs under this mutex. Callers
    // acquire the account fence first and hash/verify files beforehand.
    pub fn publish<T>(&self, rename: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        self.check()?;
        if let Some((crypto, generation)) = &self.fence {
            crypto
                .with_vault_generation(*generation, rename)
                .map_err(|e| e.to_string())?
        } else {
            rename()
        }
    }
    fn options(&self, app: &AppHandle) -> StreamOptions {
        let check = self.clone();
        StreamOptions {
            crypto: self.fence.as_ref().map(|(state, _)| state.clone()),
            key: self.key.clone(),
            prompt: self.prompt.clone(),
            range: None,
            network: app.state::<Arc<NetworkConfig>>().inner().clone(),
            bandwidth: app.state::<Arc<BandwidthManager>>().inner().clone(),
            validate: Arc::new(move || check.check()),
        }
    }
    /// Drop stalled I/O without waiting for the remote peer to answer. A
    /// queued file must never outlive the vault or its initiating account.
    pub async fn watch<T>(
        &self,
        account: &AccountGuard,
        app: &AppHandle,
        work: impl std::future::Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        self.options(app).until_revoked(account, work).await
    }
    pub async fn resolve(
        &self,
        scope: &Scope<'_>,
        message: &Message,
        app: &AppHandle,
    ) -> Result<Resolved, String> {
        self.check()?;
        let resolved = scope.resolve_read(message, &self.options(app)).await?;
        self.check()?;
        Ok(resolved)
    }
}

use fs::emit_download_progress as progress;
pub(crate) async fn receive(
    app: &AppHandle,
    scope: &Scope<'_>,
    input: Resolved,
    auth: &Authorization,
    target: File,
    tid: &str,
) -> Result<(), String> {
    let length = input.manifest.total_plaintext_size;
    let mut file = tokio::fs::File::from_std(target);
    let options = auth.options(app);
    let mut bytes = stream_reassembled(scope, input, options).await?;
    let mut count = 0u64;
    let mut previous = 0;
    let mut reported = Instant::now();
    progress(app, tid, count, length, 0, false);
    while let Some(chunk) = bytes.next().await {
        let chunk = chunk?;
        auth.check()?;
        count = count
            .checked_add(chunk.len() as u64)
            .filter(|n| *n <= length)
            .ok_or("Multipart length exceeded")?;
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("LOCAL_IO: {e}"))?;
        if reported.elapsed().as_millis() >= 250 {
            progress(
                app,
                tid,
                count,
                length,
                ((count - previous) as f64 / reported.elapsed().as_secs_f64()) as u64,
                false,
            );
            previous = count;
            reported = Instant::now();
        }
    }
    if count != length {
        return Err("Multipart file is incomplete".into());
    }
    file.flush().await.map_err(|e| e.to_string())?;
    file.sync_all().await.map_err(|e| e.to_string())?;
    scope.account.validate()?;
    auth.check()
}

pub(crate) async fn register(account: &AccountGuard, path: &Path, digest: String) {
    if crate::external_files::register_verified(account.clone(), path.to_owned(), digest)
        .await
        .is_err()
    {
        log::warn!("Could not register a verified multipart file for external opening");
    }
}

pub(crate) async fn download(
    app: &AppHandle,
    scope: &Scope<'_>,
    message: &Message,
    destination: &Path,
    request: &fs::DownloadFileRequest,
) -> Result<String, String> {
    let tid = request.transfer_id.as_deref().unwrap_or_default();
    let policy = request.collision_policy;
    let prompt = request.prompt_token;
    let object = Object::of(message, scope)?;
    if !object.name.ends_with(".tdenc") {
        request.verify_protection(None)?;
    }
    let flags = app.state::<TelegramState>().cancelled_transfers.clone();
    let token = tid.to_owned();
    let auth = Authorization::new(app, object.name.ends_with(".tdenc"), prompt, move || {
        if !token.is_empty() && flags.try_read().is_ok_and(|set| set.contains(&token)) {
            return Err("Transfer cancelled".into());
        }
        Ok(())
    })?;
    let input = auth.resolve(scope, message, app).await?;
    request.verify_protection(match (input.needs_vault, input.needs_prompt) {
        (true, true) => Some("vault_and_passphrase"),
        (true, false) => Some("vault"),
        (false, true) => Some("passphrase"),
        _ => None,
    })?;
    let digest = input.manifest.full_sha256.clone();
    let length = input.manifest.total_plaintext_size;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|e| e.to_string())?;
    crate::workspace::device_cache::ensure_free_space(parent, length)?;
    let partial = fs::download_partial_path(destination)?;
    let file = fs::create_private_partial_file(&partial)?;
    let mut cleanup = fs::PartialFileGuard::new(partial.clone());
    auth.watch(
        scope.account,
        app,
        receive(app, scope, input, &auth, file, tid),
    )
    .await?;
    let account = scope.account.clone();
    let destination = destination.to_owned();
    let (saved, digest) = tokio::task::spawn_blocking(move || {
        crate::file_export::check_staged_copy(&partial, length, &digest, || {
            account.validate()?;
            auth.check()
        })?;
        let saved = download_destination::publish_multipart(
            &partial,
            &destination,
            policy,
            &account,
            &auth,
        )?;
        if saved.outcome == DownloadOutcome::Saved {
            cleanup.disarm();
        }
        Ok::<_, String>((saved, digest))
    })
    .await
    .map_err(|e| e.to_string())??;
    if saved.outcome == DownloadOutcome::Saved {
        register(scope.account, Path::new(&saved.save_path), digest).await;
    }
    progress(app, tid, length, length, 0, true);
    saved.response()
}
