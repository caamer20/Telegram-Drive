//! Pre-upload shortcuts use the identity of a live plaintext document. The
//! hash of a completed normal upload is taken from the transmitted stream.
use crate::commands::utils::{media_size, resolve_peer};
use crate::workspace::{
    content_hash::{self, PlaintextDigest},
    store::{parse_file_key, Store},
    AccountGuard,
};
use crate::{
    upload_publication::{self, CopyIntent},
    TelegramState,
};
use grammers_client::{
    types::{Media, Message, Peer},
    Client,
};
use std::{fs::File, path::Path};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

pub(crate) type CapturedBytes = Box<dyn AsyncRead + Send + Unpin>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dedup {
    Off,
    Skip,
    Copy,
}
impl Dedup {
    pub(crate) fn parse(mode: Option<&str>, name: &str) -> Result<Self, String> {
        if matches!(name, "TDENC1" | "TDENC2")
            || crate::workspace::envelope_cache::suspected_envelope(name, "")
        {
            return Ok(Self::Off);
        }
        match mode.unwrap_or("off") {
            "off" => Ok(Self::Off),
            "skip" => Ok(Self::Skip),
            "instant_copy" => Ok(Self::Copy),
            _ => Err("[POLICY_REJECTED] Unknown upload deduplication mode".into()),
        }
    }
}

pub(crate) enum Decision {
    Upload(Option<CapturedBytes>),
    Finished(String),
}

pub(crate) struct Source<'a> {
    pub(crate) account: &'a AccountGuard,
    pub(crate) client: &'a Client,
    pub(crate) folder: Option<i64>,
    pub(crate) name: &'a str,
    pub(crate) size: u64,
}

struct Snapshot {
    digest: Option<String>,
    bytes: CapturedBytes,
    identity: crate::external_files::Identity,
}

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn scratch() -> Result<tokio::fs::File, String> {
    let root = crate::temp_artifacts::staging_root().map_err(err)?;
    let path = root.join(format!("content-{}.tmp", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options
            .share_mode(0)
            .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE);
    }
    let file = options.open(&path).map_err(err)?;
    #[cfg(unix)]
    std::fs::remove_file(path).map_err(err)?;
    Ok(tokio::fs::File::from_std(file))
}

impl Snapshot {
    fn validate(&self, path: &Path) -> Result<(), String> {
        let current = File::open(path).map_err(err)?;
        if self.identity != crate::external_files::file_identity(&current)? {
            return Err("The upload source changed while checking for duplicates".into());
        }
        Ok(())
    }
    // Only run when the owner has indexed candidates of this size. Keep a
    // replayable snapshot for misses so we never open the source for a second
    // content pass. Bound RAM, and give larger snapshots no persistent path.
    async fn read(account: &AccountGuard, path: &Path, size: u64) -> Result<Self, String> {
        let original = File::open(path).map_err(err)?;
        let identity = crate::external_files::file_identity(&original)?;
        if original.metadata().map_err(err)?.len() != size {
            return Err("Source size changed before the duplicate check".into());
        }
        let mut input = tokio::fs::File::from_std(original);
        let mut disk = if size > 8 * 1024 * 1024 {
            Some(scratch()?)
        } else {
            None
        };
        let mut memory = Vec::new();
        let mut digest = PlaintextDigest::default();
        let mut block = vec![0; 256 * 1024];
        let mut remaining = size;
        while remaining > 0 {
            let count = remaining.min(block.len() as u64) as usize;
            input.read_exact(&mut block[..count]).await.map_err(err)?;
            account.validate()?;
            digest.update(&block[..count]);
            if let Some(file) = disk.as_mut() {
                file.write_all(&block[..count]).await.map_err(err)?;
            } else {
                memory.extend_from_slice(&block[..count]);
            }
            remaining -= count as u64;
        }
        let bytes: CapturedBytes = match disk {
            Some(mut file) => {
                file.rewind().await.map_err(err)?;
                Box::new(file)
            }
            None => Box::new(std::io::Cursor::new(memory)),
        };
        let snapshot = Self {
            digest: digest.finish(size),
            bytes,
            identity,
        };
        snapshot.validate(path)?;
        Ok(snapshot)
    }
}

async fn lookup(client: &Client, peer: &Peer, id: i32) -> Result<Option<Message>, String> {
    #[cfg(feature = "native-e2e")]
    if let Some(row) = crate::native_e2e::upload_dedup::lookup(client, id) {
        return Ok(row);
    }
    let mut rows = client
        .get_messages_by_id(peer, &[id])
        .await
        .map_err(crate::commands::utils::map_error)?;
    if rows.len() != 1 {
        return Err("Telegram did not confirm the requested document".into());
    }
    let row = rows.pop().flatten();
    if row
        .as_ref()
        .is_some_and(|m| m.id() != id || m.peer_ref().id != peer.id())
    {
        return Err("Telegram returned a different document".into());
    }
    Ok(row)
}

async fn caption(client: &Client, peer: &Peer, id: i32, name: &str) -> Result<(), String> {
    #[cfg(feature = "native-e2e")]
    if let Some(result) = crate::native_e2e::upload_dedup::caption(id, name) {
        return result;
    }
    client
        .edit_message(peer, id, grammers_client::InputMessage::new().text(name))
        .await
        .map_err(crate::commands::utils::map_error)
}

impl Source<'_> {
    fn matches(&self, row: &Message, document: i64) -> bool {
        row.media().is_some_and(|m| {
            media_size(&m) == self.size
                && content_hash::plaintext_document_id(&m, row.text()) == Some(document)
        })
    }

    fn can_skip(&self, key: &str, hash: &str, document: i64) -> Result<bool, String> {
        use crate::workspace::cleanup::Removal;
        self.account.commit(|| {
            let store = Store::open(&self.account.root, self.account.owner)?;
            store.transaction(|| {
                let current = store.content_hash(key)?.is_some_and(|record| {
                    record.document_id == document
                        && record.size == self.size
                        && record.sha256 == hash
                });
                Ok(current
                    && store
                        .record::<Removal>("removal", key)?
                        .is_none_or(|removal| removal.status == "restored"))
            })
        })
    }

    pub(crate) async fn check(
        &self,
        mode: Dedup,
        state: &TelegramState,
        path: &Path,
        cancel: &mut tokio::sync::oneshot::Receiver<()>,
    ) -> Result<Decision, String> {
        if let Some(intent) = upload_publication::copy_intent() {
            if mode != Dedup::Copy {
                return Err("Queued copy policy changed".into());
            }
            return self.recover_copy(state, intent, cancel).await;
        }
        if mode == Dedup::Off || !upload_publication::allow_dedup(self.account)? {
            upload_publication::allow_data_upload(self.account)?;
            return Ok(Decision::Upload(None));
        }
        let account = self.account.clone();
        let size = self.size;
        let found = tokio::task::spawn_blocking(move || {
            account.validate()?;
            Store::open(&account.root, account.owner)?.has_content_size(size)
        })
        .await
        .map_err(err)??;
        if !found {
            upload_publication::allow_data_upload(self.account)?;
            return Ok(Decision::Upload(None));
        }
        let snapshot = tokio::select! {
            _=&mut *cancel => return Err("Transfer cancelled".into()),
            result=Snapshot::read(self.account,path,size)=> result?,
        };
        if let Some(hash) = snapshot
            .digest
            .as_deref()
            .filter(|_| snapshot.identity.usable())
        {
            let account = self.account.clone();
            let sha = hash.to_string();
            let mut candidates = tokio::task::spawn_blocking(move || {
                account.validate()?;
                let store = Store::open(&account.root, account.owner)?;
                let mut candidates = vec![];
                for key in store.find_by_content_hash(&sha, size)? {
                    if let (Some((folder, id)), Some(record)) =
                        (parse_file_key(&key), store.content_hash(&key)?)
                    {
                        if record.sha256 == sha && record.size == size {
                            candidates.push((folder, id, key, record.document_id));
                        }
                    }
                }
                Ok::<_, String>(candidates)
            })
            .await
            .map_err(err)??;
            candidates.sort_by_key(|(folder, id, _, _)| (*folder != self.folder, *folder, *id));
            for (folder, id, key, document) in candidates {
                // Skip must never misreport a message from another folder as
                // present at the requested destination.
                if mode == Dedup::Skip && folder != self.folder {
                    continue;
                }
                self.account.validate()?;
                let peer = resolve_peer(self.client, folder, &state.peer_cache).await?;
                let row = lookup(self.client, &peer, id).await?;
                self.account.validate()?;
                if row.as_ref().is_none_or(|m| !self.matches(m, document)) {
                    self.account.commit(|| {
                        Store::open(&self.account.root, self.account.owner)?
                            .remove_content_hash_if(&key, document)
                    })?;
                    continue;
                }
                let target = resolve_peer(self.client, self.folder, &state.peer_cache).await?;
                snapshot.validate(path)?;
                if !matches!(
                    cancel.try_recv(),
                    Err(tokio::sync::oneshot::error::TryRecvError::Empty)
                ) {
                    return Err("Transfer cancelled".into());
                }
                self.account.validate()?;
                if mode == Dedup::Skip {
                    upload_publication::allow_data_upload(self.account)?;
                    // Cleanup may have hidden this message during the remote
                    // lookup. It cannot be the only copy of the new upload.
                    if self.can_skip(&key, hash, document)? {
                        return Ok(Decision::Finished(upload_publication::dedup_result(
                            folder, id, true,
                        )));
                    }
                    continue;
                }
                let intent = CopyIntent::new(&peer, &target, folder, id, document, size);
                let copied = upload_publication::forward(
                    self.account,
                    self.client,
                    &target,
                    &peer,
                    intent,
                    state,
                    self.folder,
                )
                .await?;
                return self
                    .finish_copy(&target, intent, copied, Some(hash.to_owned()))
                    .await;
            }
        }
        self.account.validate()?;
        snapshot.validate(path)?;
        upload_publication::allow_data_upload(self.account)?;
        Ok(Decision::Upload(Some(snapshot.bytes)))
    }

    /// Recover the original publication, irrespective of current candidate
    /// order, source path availability, or local inventory eviction.
    async fn recover_copy(
        &self,
        state: &TelegramState,
        intent: CopyIntent,
        cancel: &mut tokio::sync::oneshot::Receiver<()>,
    ) -> Result<Decision, String> {
        self.account.validate()?;
        let target = resolve_peer(self.client, self.folder, &state.peer_cache).await?;
        intent.verify_replay(self.account, &target)?;
        let copied = if let Some(posted) = intent.posted {
            posted
        } else {
            // A lost reply can only be retried with the same random ID,
            // source message, destination and live plaintext document.
            let peer = resolve_peer(self.client, intent.folder, &state.peer_cache).await?;
            let source = lookup(self.client, &peer, intent.message).await?;
            self.account.validate()?;
            if source
                .as_ref()
                .is_none_or(|row| !self.matches(row, intent.document))
            {
                return Err("The original copy source changed. Inspect the destination.".into());
            }
            if !matches!(
                cancel.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ) {
                return Err("Transfer cancelled".into());
            }
            upload_publication::forward(
                self.account,
                self.client,
                &target,
                &peer,
                intent,
                state,
                self.folder,
            )
            .await?
        };
        self.account.validate()?;
        let account = self.account.clone();
        let digest = tokio::task::spawn_blocking(move || {
            account.validate()?;
            let key = crate::workspace::store::file_key(intent.folder, intent.message.into());
            Store::open(&account.root, account.owner)?.content_hash(&key)
        })
        .await
        .ok()
        .and_then(Result::ok)
        .flatten()
        .filter(|entry| entry.size == intent.size && entry.document_id == intent.document)
        .map(|entry| entry.sha256);
        self.finish_copy(&target, intent, copied, digest).await
    }

    async fn finish_copy(
        &self,
        target: &Peer,
        intent: CopyIntent,
        copied: i32,
        digest: Option<String>,
    ) -> Result<Decision, String> {
        self.account.validate()?;
        crate::file_inventory::changed(self.account, self.folder, &[])?;
        intent.verify_posted(copied)?;
        let mut dest = lookup(self.client, target, copied)
            .await?
            .ok_or("Telegram did not confirm the copied message")?;
        if !self.matches(&dest, intent.document) {
            return Err("Telegram returned different media for the copy".into());
        }
        let name = crate::api_catalog::file_from_message(&dest, self.folder).map(|f| f.name);
        if name.as_deref() != Some(self.name) {
            if dest.edit_date().is_some() {
                return Err("The copied message was edited. Inspect the destination.".into());
            }
            self.account.validate()?;
            caption(self.client, target, copied, self.name).await?;
            dest = lookup(self.client, target, copied)
                .await?
                .ok_or("The copied message is no longer available")?;
            if !self.matches(&dest, intent.document) || dest.text() != self.name {
                return Err("Telegram did not confirm the copied filename".into());
            }
            crate::file_inventory::changed(self.account, self.folder, &[copied])?;
        }
        self.account.validate()?;
        if let Some(hash) = digest {
            if content_hash::record_document(self.account, self.folder, &dest, hash, self.size)
                .await
                .is_err()
            {
                log::warn!("The copied document could not be indexed");
            }
        }
        self.account.validate()?;
        Ok(Decision::Finished(upload_publication::dedup_result(
            self.folder,
            copied,
            false,
        )))
    }

    /// A replay can acknowledge earlier, different bytes. Index only a fresh
    /// unedited document confirmed by Telegram for this exact publication.
    pub(crate) async fn index(
        &self,
        peer: &Peer,
        id: i32,
        digest: Option<String>,
        state: &TelegramState,
    ) {
        if digest.is_none() || upload_publication::replaying() || self.account.validate().is_err() {
            return;
        }
        // The message has already been accepted. A metadata lookup can
        // impose a wait, but it must never turn success into another send.
        let op = crate::commands::flood::Operation::Upload(self.folder);
        if state
            .wait_for_operation(self.account, op, "", false)
            .await
            .is_err()
        {
            return;
        }
        let row = lookup(self.client, peer, id).await;
        if let Ok(Some(row)) = state.finish_operation(self.account, op, row).await {
            if matches!(row.media(),Some(Media::Document(doc)) if doc.name()==self.name) {
                content_hash::index_publication(self.account, self.folder, &row, digest, self.size)
                    .await;
            }
        }
    }
}
