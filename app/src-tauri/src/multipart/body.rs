//! Verified sequential reads and authenticated random access. Never cache
//! plaintext. A plain seek first validates all bytes of each covering object.
use super::{
    read::{Resolved, Source, ALIGN},
    Object, Part, Scope, TdmpManifest,
};
use crate::{
    bandwidth::{BandwidthManager, BandwidthReservation},
    crypto::{
        envelope::{range::chunk_ciphertext_offset, EnvelopeHeader},
        policy,
        secret::{SecretBytes, SecretKey},
    },
    vpn_optimizer::NetworkConfig,
    workspace::AccountGuard,
};
use bytes::{Bytes, BytesMut};
use futures::{stream::BoxStream, StreamExt};
use grammers_client::types::Message;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    ops::Range,
    sync::{Arc, Mutex},
};

const INVALID: &str = "MULTIPART_INVALID: Incorrect multipart content or size";
type DigestBytes = [u8; 32];
type Proof = Arc<Vec<DigestBytes>>;
type Chunks = BoxStream<'static, Result<Bytes, String>>;

pub(crate) struct StreamOptions {
    pub key: Option<SecretKey>,
    pub prompt: Option<SecretBytes>,
    pub network: Arc<NetworkConfig>,
    pub bandwidth: Arc<BandwidthManager>,
    pub range: Option<(u64, u64)>,
    pub crypto: Option<crate::crypto::state::CryptoState>,
    pub validate: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
}
impl StreamOptions {
    /// Drop an outstanding request even if Telegram never responds. Vault
    /// changes wake the wait immediately. The bounded fallback also observes
    /// cancellation, capability expiry and account changes without a signal.
    pub(crate) async fn until_revoked<T>(
        &self,
        account: &AccountGuard,
        work: impl std::future::Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        tokio::pin!(work);
        loop {
            self.check(account)?;
            tokio::select! {
                result = &mut work => {
                    self.check(account)?;
                    return result;
                }
                _ = async {
                    if let Some(crypto) = self.crypto.as_ref() {
                        crypto.vault_changed().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {}
                _ = tokio::time::sleep(std::time::Duration::from_millis(150)) => {}
            }
        }
    }

    pub(super) fn check(&self, account: &AccountGuard) -> Result<(), String> {
        account.validate()?;
        (self.validate)()
    }
}

struct PartSlice {
    index: usize,
    window: Range<u64>,
}
fn map_byte_range(manifest: &TdmpManifest, start: u64, end: u64) -> Result<Vec<PartSlice>, String> {
    let stop = end.checked_add(1).ok_or(INVALID)?;
    if stop > manifest.total_plaintext_size || start >= stop {
        return Err(INVALID.into());
    }
    let mut result = Vec::new();
    let mut offset = 0u64;
    for part in &manifest.parts {
        let next = offset.checked_add(part.plaintext_size).ok_or(INVALID)?;
        let from = start.max(offset);
        let to = stop.min(next);
        if from < to {
            result.push(PartSlice {
                index: part.index,
                window: from - offset..to - offset,
            });
        }
        offset = next;
    }
    if offset != manifest.total_plaintext_size || result.is_empty() {
        return Err(INVALID.into());
    }
    Ok(result)
}

struct Stored {
    source: Source,
    span: Range<u64>,
    position: u64,
    charged: u64,
    expected_prefix: Option<Vec<u8>>,
    reservation: BandwidthReservation,
}
impl Stored {
    fn new(
        scope: &Scope<'_>,
        message: &Message,
        span: Range<u64>,
        opts: &StreamOptions,
    ) -> Result<Self, String> {
        opts.check(scope.account)?;
        let object = Object::of(message, scope)?;
        if span.is_empty() || span.end > object.size {
            return Err(INVALID.into());
        }
        let position = span.start - span.start % ALIGN;
        let bound = span
            .end
            .div_ceil(ALIGN)
            .checked_mul(ALIGN)
            .ok_or(INVALID)?
            .min(object.size);
        let reservation = BandwidthReservation::download(opts.bandwidth.clone(), bound - position)?;
        let source = Source::open(scope, message, span.start, false)?;
        Ok(Self {
            source,
            span,
            position,
            charged: 0,
            expected_prefix: None,
            reservation,
        })
    }

    async fn next(
        &mut self,
        scope: &Scope<'_>,
        opts: &StreamOptions,
        proof: Option<&Proof>,
    ) -> Result<Option<Bytes>, String> {
        opts.check(scope.account)?;
        if self.position >= self.span.end {
            return Ok(None);
        }
        let bytes = self.source.next(scope).await?.ok_or(INVALID)?;
        self.charged = self
            .charged
            .checked_add(bytes.len() as u64)
            .ok_or(INVALID)?;
        if self
            .expected_prefix
            .take()
            .is_some_and(|prefix| !bytes.starts_with(&prefix))
        {
            return Err(INVALID.into());
        }
        let pos = self.position;
        self.position = pos.checked_add(bytes.len() as u64).ok_or(INVALID)?;
        if let Some(proof) = proof {
            let digest: DigestBytes = Sha256::digest(&bytes).into();
            if proof.get((pos / ALIGN) as usize) != Some(&digest) {
                return Err(INVALID.into());
            }
        }
        let net = &opts.network;
        net.pacer
            .wait(
                net,
                crate::traffic::Direction::Download,
                bytes.len(),
                || opts.check(scope.account),
            )
            .await?;
        opts.check(scope.account)?;
        let first = self.span.start.saturating_sub(pos) as usize;
        let last = (self.span.end.min(self.position) - pos) as usize;
        Ok(Some(Bytes::from(bytes).slice(first..last)))
    }
}
impl Drop for Stored {
    fn drop(&mut self) {
        // Interrupted clients still consumed bandwidth. Release the rest.
        if self.charged != 0 {
            // Fail closed on a persistence error. The manager keeps the
            // original charge until the next admission retries persistence.
            if self.reservation.resize(self.charged).is_err() {
                log::error!("Cannot resize a multipart bandwidth reservation");
            }
            self.reservation.commit();
        }
    }
}

// At most eight immutable plain documents. No names, payloads or keys
// survive in this cache. Check the block hashes again on every range.
struct Verified {
    account: AccountGuard,
    folder: Option<i64>,
    manifest: (i32, i64, String),
    slice: (i32, i64),
    blocks: Proof,
}
static VERIFIED: Mutex<VecDeque<Verified>> = Mutex::new(VecDeque::new());
async fn verify_plain(
    scope: &Scope<'_>,
    resolved: &Resolved,
    index: usize,
    message: &Message,
    opts: &StreamOptions,
) -> Result<Proof, String> {
    let parent = resolved.objects.last().ok_or(INVALID)?;
    let manifest = (parent.id, parent.document, resolved.remote_sha256.clone());
    let object = &resolved.objects[index];
    let slice = (object.id, object.document);
    {
        let mut cache = VERIFIED.lock().map_err(|_| INVALID)?;
        cache.retain(|p| p.account.same_session(scope.account));
        if let Some(p) = cache
            .iter()
            .find(|p| p.folder == scope.folder && p.manifest == manifest && p.slice == slice)
        {
            return Ok(p.blocks.clone());
        }
    }
    let mut source = Stored::new(scope, message, 0..object.size, opts)?;
    let mut blocks = Vec::new();
    let mut hash = Sha256::new();
    while let Some(bytes) = source.next(scope, opts, None).await? {
        hash.update(&bytes);
        blocks.push(Sha256::digest(&bytes).into());
    }
    if format!("{:x}", hash.finalize()) != resolved.manifest.parts[index].sha256 {
        return Err(INVALID.into());
    }
    scope.verify(std::slice::from_ref(object)).await?;
    opts.check(scope.account)?;
    let blocks = Arc::new(blocks);
    let mut cache = VERIFIED.lock().map_err(|_| INVALID)?;
    if cache.len() >= 8 {
        cache.pop_front();
    }
    cache.push_back(Verified {
        account: scope.account.clone(),
        folder: scope.folder,
        manifest,
        slice,
        blocks: blocks.clone(),
    });
    Ok(blocks)
}
struct Plan {
    span: PartSlice,
    message: Message,
    header: Option<Vec<u8>>,
    proof: Option<Proof>,
}

/// A complete slice is fed sequentially through TDENC2, including the
/// final record. A partial slice authenticates addressed records before
/// taking the requested intersections. No plaintext scratch files.
fn part_bytes<'a>(
    scope: &'a Scope<'_>,
    plan: &'a Plan,
    part: &'a Part,
    opts: &'a StreamOptions,
) -> BoxStream<'a, Result<Bytes, String>> {
    Box::pin(async_stream::try_stream! {
        let window = &plan.span.window;
        if let Some(encoded) = &plan.header {
            let header = EnvelopeHeader::parse(encoded).map_err(|_| INVALID)?;
            let (mut reader, _) = crate::commands::fs::initialize_tdenc2_decryptor_off_worker(
                encoded,
                opts.key.as_ref(),
                opts.prompt.as_ref(),
            )
            .await?;
            let complete = window.start == 0 && window.end == part.plaintext_size;
            let chunk = header.core.chunk_size;
            let (first, last) = crate::crypto::envelope::plaintext_range_to_ciphertext_records(
                window.start,
                window.end - 1,
                chunk,
                part.plaintext_size,
            )
            .map_err(|_| INVALID)?;
            let offset = |i| {
                chunk_ciphertext_offset(i, chunk, part.plaintext_size)
                    .ok()
                    .and_then(|n| n.checked_add(encoded.len() as u64))
                    .ok_or(INVALID)
            };
            let start = offset(first)?;
            let stop = if complete {
                part.ciphertext_size
            } else if last.checked_add(1).ok_or(INVALID)?
                == header.core.chunk_count().map_err(|_| INVALID)?
            {
                part.ciphertext_size
                    .checked_sub(policy::FINAL_RECORD_CIPHERTEXT_SIZE as u64)
                    .ok_or(INVALID)?
            } else {
                offset(last.checked_add(1).ok_or(INVALID)?)?
            };
            let mut wire = Stored::new(scope, &plan.message, start..stop, opts)?;
            if wire.position == 0 {
                wire.expected_prefix = Some(encoded.clone());
            }
            let mut pending = BytesMut::new();
            for i in first..=last {
                let pos = u64::from(chunk).checked_mul(u64::from(i)).ok_or(INVALID)?;
                let len = part
                    .plaintext_size
                    .checked_sub(pos)
                    .ok_or(INVALID)?
                    .min(u64::from(chunk)) as usize;
                let footer = if complete && i == last {
                    policy::FINAL_RECORD_CIPHERTEXT_SIZE
                } else {
                    0
                };
                let needed = len
                    .checked_add(policy::AEAD_TAG_LENGTH)
                    .and_then(|v| v.checked_add(footer))
                    .ok_or(INVALID)?;
                while pending.len() < needed {
                    let bytes = wire.next(scope, opts, None).await?.ok_or(INVALID)?;
                    pending.extend_from_slice(&bytes);
                }
                let record = pending.split_to(needed);
                let plaintext = if complete {
                    reader.feed(&record)
                } else {
                    reader.decrypt_chunk_at(i, &record)
                }
                .map_err(|_| INVALID)?;
                if plaintext.len() != len {
                    Err(INVALID)?;
                }
                if footer != 0 {
                    reader.finish().map_err(|_| INVALID)?;
                }
                let from = window.start.saturating_sub(pos) as usize;
                let to = (window.end - pos).min(len as u64) as usize;
                opts.check(scope.account)?;
                yield Bytes::from_owner(plaintext).slice(from..to);
            }
            if !pending.is_empty() {
                Err(INVALID)?;
            }
        } else {
            let mut wire = Stored::new(scope, &plan.message, window.clone(), opts)?;
            while let Some(bytes) = wire.next(scope, opts, plan.proof.as_ref()).await? {
                yield bytes;
            }
        }
    })
}

pub(crate) async fn stream_reassembled(
    scope: &Scope<'_>,
    resolved: Resolved,
    opts: StreamOptions,
) -> Result<Chunks, String> {
    let opts = Arc::new(opts);
    let mut chunks = opts
        .until_revoked(scope.account, prepare_stream(scope, resolved, opts.clone()))
        .await?;
    let account = scope.account.clone();
    Ok(Box::pin(async_stream::try_stream! {
        while let Some(bytes) = opts.until_revoked(&account, async {
            chunks.next().await.transpose()
        }).await? {
            yield bytes;
        }
    }))
}

async fn prepare_stream(
    scope: &Scope<'_>,
    mut resolved: Resolved,
    opts: Arc<StreamOptions>,
) -> Result<Chunks, String> {
    opts.check(scope.account)?;
    let size = resolved.manifest.total_plaintext_size;
    let (start, end) = opts
        .range
        .unwrap_or((0, size.checked_sub(1).ok_or(INVALID)?));
    let mapped = map_byte_range(&resolved.manifest, start, end)?;
    let ids = mapped
        .iter()
        .map(|p| resolved.objects[p.index].id)
        .collect::<Vec<_>>();
    let messages = scope.messages(&ids).await?;
    let mut plans = Vec::new();
    for (span, message) in mapped.into_iter().zip(messages) {
        let message = message.ok_or(INVALID)?;
        if Object::of(&message, scope)? != resolved.objects[span.index] {
            return Err(INVALID.into());
        }
        let mut header = None;
        let mut proof = None;
        if resolved.manifest.encrypted {
            header = Some(std::mem::take(
                resolved.headers.get_mut(span.index).ok_or(INVALID)?,
            ));
        } else if plans.is_empty() && opts.range.is_some() {
            proof = Some(verify_plain(scope, &resolved, span.index, &message, &opts).await?);
        }
        plans.push(Plan {
            span,
            message,
            header,
            proof,
        });
    }
    scope.verify(&resolved.objects).await?;
    opts.check(scope.account)?;
    let account = scope.account.clone();
    let telegram = scope.telegram.clone();
    let client = scope.client.clone();
    let peer = scope.peer.clone();
    let folder = scope.folder;
    let requested = end
        .checked_sub(start)
        .and_then(|n| n.checked_add(1))
        .ok_or(INVALID)?;
    let full = requested == size;
    Ok(Box::pin(async_stream::try_stream! {
        let scope = Scope {
            account: &account,
            telegram: &telegram,
            lookup: crate::commands::flood::Operation::Download,
            client: &client,
            peer: &peer,
            folder,
        };
        let mut total = Sha256::new();
        let mut delivered = 0u64;
        let mut tail = None;
        for mut plan in plans {
            // An open-ended seek can span the entire file. Verify each
            // covering document before delivering its first byte, without
            // waiting to download every remaining document in advance.
            if plan.proof.is_none() && plan.header.is_none() && opts.range.is_some() {
                plan.proof =
                    Some(verify_plain(&scope, &resolved, plan.span.index, &plan.message, &opts).await?);
            }
            let part = &resolved.manifest.parts[plan.span.index];
            let object = &resolved.objects[plan.span.index];
            let window = &plan.span.window;
            let length = window.end - window.start;
            let mut hash = Sha256::new();
            let mut count = 0u64;
            scope.verify(std::slice::from_ref(object)).await?;
            opts.check(&account)?;
            let mut stream = part_bytes(&scope, &plan, part, &opts);
            while let Some(bytes) = stream.next().await {
                let bytes = bytes?;
                count = count.checked_add(bytes.len() as u64).ok_or(INVALID)?;
                delivered = delivered.checked_add(bytes.len() as u64).ok_or(INVALID)?;
                if count > length {
                    Err(INVALID)?;
                }
                if full {
                    total.update(&bytes);
                }
                if length == part.plaintext_size {
                    hash.update(&bytes);
                }
                opts.check(&account)?;
                if count == length {
                    tail = Some(bytes);
                } else {
                    yield bytes;
                }
            }
            if count != length
                || (length == part.plaintext_size && format!("{:x}", hash.finalize()) != part.sha256)
            {
                Err(INVALID)?;
            }
            scope.verify(std::slice::from_ref(object)).await?;
            opts.check(&account)?;
            // Do not let a stream appear complete before part, aggregate,
            // session and document checks have all succeeded.
            if delivered < requested {
                yield tail.take().ok_or(INVALID)?;
            }
        }
        if delivered != requested
            || (full && format!("{:x}", total.finalize()) != resolved.manifest.full_sha256)
        {
            Err(INVALID)?;
        }
        scope.verify(&resolved.objects).await?;
        opts.check(&account)?;
        yield tail.ok_or(INVALID)?;
    }))
}
