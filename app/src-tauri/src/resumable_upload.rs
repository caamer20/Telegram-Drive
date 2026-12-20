//! Uploads that continue where they stopped.
//!
//! Telegram stores a large file as numbered parts under an identifier chosen
//! by the client, and keeps the parts of an unfinished upload for a while. An
//! upload records which parts Telegram has confirmed; a later attempt for the
//! same unchanged source sends only the rest. The record lives in the
//! account's own store, so it never crosses accounts.
//!
//! Nothing is taken on trust when resuming. The bytes that would have been
//! sent for the confirmed parts are produced again and compared with a digest
//! taken when they were sent. If they differ, or if Telegram no longer has the
//! parts, the upload starts again from the beginning.
use crate::workspace::{store::Store, AccountGuard};
use base64::{engine::general_purpose::STANDARD, Engine};
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    XChaCha20Poly1305, XNonce,
};
use futures::stream::{FuturesUnordered, StreamExt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    path::Path,
    time::{Duration, Instant},
};
use tokio::io::{AsyncRead, AsyncReadExt};

/// Telegram's largest part, and the size of every part but the last.
pub const PART_BYTES: usize = 512 * 1024;
/// Smaller files finish in seconds and use Telegram's single-request form,
/// which needs a checksum of the whole file. They are simply sent again.
pub const RESUMABLE_FROM_BYTES: u64 = 10 * 1024 * 1024;
/// Parts sent at once, as the Telegram client library does.
const WORKERS: usize = 4;
/// Telegram discards the parts of an unfinished upload after some hours. An
/// older record is not worth verifying; if a younger one has expired on
/// Telegram's side anyway, publishing fails and the upload starts over.
const SESSION_MAX_AGE_SECS: i64 = 12 * 60 * 60;
/// Confirmed progress is written to disk at most this often while parts are
/// flowing, and always when an attempt ends.
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(1);
/// A source modified this close to when its upload began may have been
/// modified again without its timestamp changing. It is never resumed.
const RACY_SOURCE_WINDOW_SECS: i64 = 2;
const RECORD_KIND: &str = "upload-session-v1";

/// Where confirmed parts go. Telegram in the application; a recording stand-in
/// in native journeys, so interruption and resumption can be exercised.
pub trait PartSink: Sync {
    fn save_part(
        &self,
        file_id: i64,
        part: i32,
        total_parts: i32,
        bytes: Vec<u8>,
    ) -> impl Future<Output = Result<(), String>> + Send;
}

pub struct PacedSink<S> {
    pub sink: S,
    pub traffic: crate::traffic::Traffic,
}
impl<S: PartSink> PartSink for PacedSink<S> {
    async fn save_part(
        &self,
        file_id: i64,
        part: i32,
        total_parts: i32,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        self.traffic.wait(bytes.len()).await?;
        self.sink.save_part(file_id, part, total_parts, bytes).await
    }
}

pub struct TelegramSink<'a> {
    pub client: &'a grammers_client::Client,
    pub state: &'a crate::TelegramState,
    pub account: &'a AccountGuard,
    pub folder: Option<i64>,
}

impl PartSink for TelegramSink<'_> {
    async fn save_part(
        &self,
        file_id: i64,
        part: i32,
        total_parts: i32,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        use crate::commands::flood::{Operation, Wait, DEFERRED};
        // Check *after* pacing. A sibling may have received a wait while
        // this worker held a ticket. Let the caller drain outstanding parts.
        let operation = Operation::Upload(self.folder);
        self.state
            .wait_for_operation(self.account, operation, "", false)
            .await?;
        let reply = async {
            #[cfg(feature = "native-e2e")]
            if let Some(result) =
                crate::native_e2e::flood_wait::save_part(file_id, part, &bytes).await
            {
                return result;
            }
            self.client
                .invoke(&grammers_tl_types::functions::upload::SaveBigFilePart {
                    file_id,
                    file_part: part,
                    file_total_parts: total_parts,
                    bytes,
                })
                .await
        }
        .await;
        match reply {
            Ok(true) => Ok(()),
            Ok(false) => Err("Telegram did not store an uploaded file part".into()),
            Err(error) => {
                // Every response counts, even after another part has failed.
                if let Some(wait) = Wait::from_error(&error) {
                    self.state
                        .record_wait(self.account, operation, wait)
                        .await?;
                    return Err(DEFERRED.into());
                }
                Err(crate::commands::utils::map_error(error))
            }
        }
    }
}

/// Identifies one version of a source file without reading it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFingerprint {
    pub bytes: u64,
    /// Nanoseconds since the Unix epoch, where the filesystem reports it.
    pub modified_ns: Option<i64>,
}

impl SourceFingerprint {
    pub async fn of(path: &Path) -> Result<Self, String> {
        let metadata = tokio::fs::metadata(path)
            .await
            .map_err(|error| error.to_string())?;
        Ok(Self {
            bytes: metadata.len(),
            modified_ns: metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|elapsed| i64::try_from(elapsed.as_nanos()).ok()),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadSession {
    pub file_id: i64,
    /// Bytes sent to Telegram: the envelope's length for a protected upload.
    pub total_bytes: u64,
    pub total_parts: i32,
    /// Parts `0..completed_parts` are confirmed by Telegram.
    pub completed_parts: i32,
    /// SHA-256 of those parts' bytes, in order, as they were sent.
    pub prefix_sha256: String,
    pub source: SourceFingerprint,
    pub remote_name: String,
    /// Header of a protected upload's envelope, base64. Resuming must continue
    /// the same envelope; the header carries its keys only in wrapped form,
    /// exactly as it is stored on Telegram.
    #[serde(default)]
    pub envelope_header: Option<String>,
    /// SHA-256 of the entire protected source, sealed under a separate
    /// DEK-derived key and authenticated against the exact TDENC2 header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_full_sha256: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Only the encrypted digest reaches the account's checkpoint. In particular
/// it cannot be used as a plaintext fingerprint by Cleanup or another upload.
pub(crate) struct ProtectedCheckpoint {
    pub header: Vec<u8>,
    pub sealed_digest: String,
}

pub(crate) struct SourceProof {
    pub recorded: Option<ProtectedCheckpoint>,
    pub prefixes: zeroize::Zeroizing<Vec<[u8; 32]>>,
    digest: zeroize::Zeroizing<[u8; 32]>,
}

impl SourceProof {
    fn cipher(dek: &crate::crypto::secret::SecretKey) -> Result<XChaCha20Poly1305, String> {
        let key = crate::crypto::kdf::derive_domain_key_32(
            dek.expose(),
            b"telegram-drive:upload-source-proof:v1",
        )
        .map_err(|e| e.to_string())?;
        Ok(XChaCha20Poly1305::new(key.expose().into()))
    }

    /// Authenticate the entire checkpoint binding before continuing an
    /// envelope, including when not a single upload part was acknowledged.
    pub fn matches(&self, dek: &crate::crypto::secret::SecretKey) -> bool {
        let Some(saved) = &self.recorded else {
            return false;
        };
        // Nonce (24) + digest (32) + tag (16). No unbounded decoding.
        let mut bytes = [0u8; 72];
        if STANDARD.decode_slice(&saved.sealed_digest, &mut bytes) != Ok(bytes.len()) {
            return false;
        }
        let Ok(cipher) = Self::cipher(dek) else {
            return false;
        };
        cipher
            .decrypt(
                XNonce::from_slice(&bytes[..24]),
                Payload {
                    msg: &bytes[24..],
                    aad: &saved.header,
                },
            )
            .is_ok_and(|plaintext| {
                zeroize::Zeroizing::new(plaintext).as_slice() == self.digest.as_slice()
            })
    }

    pub fn seal(
        &self,
        session: &crate::crypto::envelope::encrypt_reader::EncryptionSession,
    ) -> Result<ProtectedCheckpoint, String> {
        let nonce = crate::crypto::random::random_wrap_nonce();
        let encrypted = Self::cipher(&session.dek)?
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: self.digest.as_slice(),
                    aad: &session.header_bytes,
                },
            )
            .map_err(|_| "Could not protect upload checkpoint")?;
        let mut bytes = nonce.to_vec();
        bytes.extend_from_slice(&encrypted);
        Ok(ProtectedCheckpoint {
            header: session.header_bytes.clone(),
            sealed_digest: STANDARD.encode(bytes),
        })
    }
}

impl UploadSession {
    pub fn envelope_header_bytes(&self) -> Option<Vec<u8>> {
        self.envelope_header.as_deref().and_then(|header| {
            base64::engine::general_purpose::STANDARD
                .decode(header)
                .ok()
        })
    }
}

#[derive(Debug)]
pub enum UploadError {
    /// The recorded progress does not belong to what is being uploaded now.
    /// It has been discarded; start again, with new keys if protected.
    Stale(String),
    Failed(String),
}

/// Parts Telegram confirmed for one file, ready to be attached to a message.
#[derive(Debug, Clone)]
pub struct UploadedParts {
    pub file_id: i64,
    pub total_parts: i32,
    pub name: String,
    /// Parts that an earlier attempt had already sent.
    pub resumed_parts: i32,
}

impl UploadedParts {
    pub fn into_uploaded(self) -> grammers_client::types::media::Uploaded {
        grammers_client::types::media::Uploaded::from_raw(
            grammers_tl_types::types::InputFileBig {
                id: self.file_id,
                parts: self.total_parts,
                name: self.name,
            }
            .into(),
        )
    }
}

/// Telegram refused to build a file from the recorded parts: they expired or
/// were never complete. The record is useless and the upload must start over.
pub fn parts_unusable(error: &str) -> bool {
    let error = error.to_ascii_uppercase();
    error.contains("FILE_PART") || error.contains("FILE_ID_INVALID")
}

/// The record key for one destination, source and form of upload. `variant`
/// separates uploads of the same file that send different bytes.
pub fn session_key(folder: Option<i64>, path: &Path, variant: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(RECORD_KIND.as_bytes());
    digest.update([0]);
    digest.update(folder.map(|id| id.to_string()).unwrap_or_default());
    digest.update([0]);
    digest.update(path.to_string_lossy().as_bytes());
    digest.update([0]);
    digest.update(variant.as_bytes());
    format!("{:x}", digest.finalize())
}

fn hex(digest: &Sha256) -> String {
    format!("{:x}", digest.clone().finalize())
}

fn part_length(part: i32, total_parts: i32, total_bytes: u64) -> usize {
    if part + 1 < total_parts {
        PART_BYTES
    } else {
        (total_bytes - (total_parts as u64 - 1) * PART_BYTES as u64) as usize
    }
}

async fn read_part<R: AsyncRead + Unpin>(
    stream: &mut R,
    part: i32,
    total_parts: i32,
    total_bytes: u64,
) -> Result<Vec<u8>, String> {
    let mut bytes = vec![0; part_length(part, total_parts, total_bytes)];
    stream.read_exact(&mut bytes).await.map_err(|error| {
        if error.kind() == std::io::ErrorKind::UnexpectedEof {
            "The source ended before the upload was complete".to_string()
        } else {
            error.to_string()
        }
    })?;
    Ok(bytes)
}

pub struct ResumableUpload {
    account: AccountGuard,
    key: String,
    source: SourceFingerprint,
}

impl ResumableUpload {
    pub fn new(account: &AccountGuard, key: String, source: SourceFingerprint) -> Self {
        Self {
            account: account.clone(),
            key,
            source,
        }
    }

    async fn with_store<T: Send + 'static>(
        &self,
        action: impl FnOnce(&Store, &str) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let account = self.account.clone();
        let key = self.key.clone();
        tokio::task::spawn_blocking(move || {
            account.validate()?;
            let store = Store::open(&account.root, account.owner)?;
            let value = action(&store, &key)?;
            account.validate()?;
            Ok(value)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    /// One pass produces the full digest and a commitment at every TDENC2
    /// record boundary. Checking those commitments *before* encryption closes
    /// the race with an editor writing to the file after this pass.
    pub(crate) async fn source_proof(&self, path: &Path) -> Result<SourceProof, String> {
        let recorded = self.session().await?.and_then(|saved| {
            Some(ProtectedCheckpoint {
                header: saved.envelope_header_bytes()?,
                sealed_digest: saved.source_full_sha256?,
            })
        });
        let expected = self.source.bytes;
        if expected > crate::crypto::policy::TELEGRAM_MAX_FILE_SIZE {
            return Err("Protected source exceeds the single-file size limit".into());
        }
        let path = path.to_owned();
        let account = self.account.clone();
        // Dropping this future (including explicit cancellation) closes the
        // receiver and stops the blocking worker at the next chunk boundary.
        let (cancel, _alive) = tokio::sync::oneshot::channel::<()>();
        tokio::task::spawn_blocking(move || {
            use std::io::Read;
            use zeroize::Zeroizing;
            account.validate()?;
            let mut input = std::fs::File::open(path).map_err(|e| e.to_string())?;
            let chunk = crate::crypto::policy::DEFAULT_CHUNK_SIZE as usize;
            let mut buffer = Zeroizing::new(vec![0; chunk]);
            let count = expected.div_ceil(chunk as u64);
            let mut prefixes = Zeroizing::new(Vec::with_capacity(count as usize));
            let mut hash = Sha256::new();
            let mut left = expected;
            while left > 0 {
                if cancel.is_closed() {
                    return Err("Transfer cancelled".into());
                }
                let length = left.min(chunk as u64) as usize;
                input
                    .read_exact(&mut buffer[..length])
                    .map_err(|e| e.to_string())?;
                hash.update(&buffer[..length]);
                prefixes.push(hash.clone().finalize().into());
                left -= length as u64;
            }
            if input.read(&mut buffer[..1]).map_err(|e| e.to_string())? != 0 {
                return Err("Source size changed during upload preparation".into());
            }
            account.validate()?;
            Ok(SourceProof {
                recorded,
                prefixes,
                digest: Zeroizing::new(hash.finalize().into()),
            })
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Progress recorded for this exact source that is still worth continuing.
    /// Anything else recorded under the same key is removed.
    pub async fn session(&self) -> Result<Option<UploadSession>, String> {
        let source = self.source.clone();
        let now = crate::app_time::unix_seconds();
        self.with_store(move |store, key| {
            // An unreadable record is not an error: the upload starts over.
            let Some(session) = store
                .record::<UploadSession>(RECORD_KIND, key)
                .ok()
                .flatten()
            else {
                return Ok(None);
            };
            let settled = session.source.modified_ns.is_some_and(|modified_ns| {
                session.created_at - modified_ns / 1_000_000_000 >= RACY_SOURCE_WINDOW_SECS
            });
            let usable = session.source == source
                && settled
                && (0..=SESSION_MAX_AGE_SECS).contains(&(now - session.created_at))
                && session.total_parts > 0
                && (0..=session.total_parts).contains(&session.completed_parts);
            if usable {
                Ok(Some(session))
            } else {
                store.remove_record(RECORD_KIND, key)?;
                Ok(None)
            }
        })
        .await
    }

    /// Forget recorded progress: after the file is published, or when the
    /// progress turned out to be unusable.
    pub async fn discard(&self) -> Result<(), String> {
        self.with_store(|store, key| store.remove_record(RECORD_KIND, key))
            .await
    }

    async fn save(&self, session: &UploadSession) -> Result<(), String> {
        let mut session = session.clone();
        session.updated_at = crate::app_time::unix_seconds();
        self.with_store(move |store, key| store.put_record(RECORD_KIND, key, &session))
            .await
    }

    /// Send `stream`, which must start at the first byte of the upload, as the
    /// parts of one file. Parts an earlier attempt already delivered are read
    /// and checked but not sent again.
    pub(crate) async fn upload<S, R>(
        &self,
        sink: &S,
        stream: &mut R,
        total_bytes: u64,
        remote_name: &str,
        checkpoint: Option<&ProtectedCheckpoint>,
    ) -> Result<UploadedParts, UploadError>
    where
        S: PartSink,
        R: AsyncRead + Unpin,
    {
        if total_bytes == 0 {
            return Err(UploadError::Failed("An empty file has no parts".into()));
        }
        let total_parts = i32::try_from(total_bytes.div_ceil(PART_BYTES as u64))
            .map_err(|_| UploadError::Failed("The file has too many parts".into()))?;
        let envelope_header = checkpoint.map(|c| STANDARD.encode(&c.header));
        let source_full_sha256 = checkpoint.map(|c| c.sealed_digest.clone());
        let recorded = self.session().await.map_err(UploadError::Failed)?;
        let now = crate::app_time::unix_seconds();
        let session = match recorded {
            Some(session)
                if session.total_bytes == total_bytes
                    && session.total_parts == total_parts
                    && session.remote_name == remote_name
                    && session.envelope_header == envelope_header
                    && session.source_full_sha256 == source_full_sha256 =>
            {
                session
            }
            other => {
                if other.is_some() {
                    self.discard().await.map_err(UploadError::Failed)?;
                }
                UploadSession {
                    file_id: rand::random(),
                    total_bytes,
                    total_parts,
                    completed_parts: 0,
                    prefix_sha256: hex(&Sha256::new()),
                    source: self.source.clone(),
                    remote_name: remote_name.to_string(),
                    envelope_header,
                    source_full_sha256,
                    created_at: now,
                    updated_at: now,
                }
            }
        };
        let resumed_parts = session.completed_parts;

        // What was sent before must be exactly what would be sent now.
        let mut sent = Sha256::new();
        for part in 0..resumed_parts {
            let bytes = read_part(stream, part, total_parts, total_bytes)
                .await
                .map_err(UploadError::Failed)?;
            sent.update(&bytes);
        }
        if resumed_parts > 0 && hex(&sent) != session.prefix_sha256 {
            self.discard().await.map_err(UploadError::Failed)?;
            return Err(UploadError::Stale(
                "The source no longer matches the part of it that was already uploaded".into(),
            ));
        }
        // Recorded before the first part is sent, so an interruption at any
        // point finds the identifier the parts were stored under.
        self.save(&session).await.map_err(UploadError::Failed)?;

        let parts = UploadedParts {
            file_id: session.file_id,
            total_parts,
            resumed_parts,
            name: if remote_name.is_empty() {
                "a".into()
            } else {
                remote_name.into()
            },
        };
        send_parts(
            sink,
            stream,
            total_bytes,
            parts,
            Some(Checkpoint {
                upload: self,
                session,
                digest: sent,
            }),
        )
        .await
        .map_err(UploadError::Failed)
    }
}

struct Checkpoint<'a> {
    upload: &'a ResumableUpload,
    session: UploadSession,
    digest: Sha256,
}

impl TelegramSink<'_> {
    /// Non-checkpointed URL, multipart and HTTP uploads use the same four
    /// workers for large files. The SDK drops unfinished workers on its first
    /// error, losing any longer waits in their replies. Keep its small-file
    /// checksum and publication path intact.
    pub(crate) async fn upload_stream<R: AsyncRead + Unpin>(
        &self,
        reader: &mut R,
        size: usize,
        name: String,
    ) -> std::io::Result<grammers_client::types::media::Uploaded> {
        if size as u64 <= RESUMABLE_FROM_BYTES {
            return self.client.upload_stream(reader, size, name).await;
        }
        let parts = UploadedParts {
            file_id: rand::random(),
            total_parts: i32::try_from(size.div_ceil(PART_BYTES)).map_err(std::io::Error::other)?,
            resumed_parts: 0,
            name: if name.is_empty() { "a".into() } else { name },
        };
        send_parts(self, reader, size as u64, parts, None)
            .await
            .map(UploadedParts::into_uploaded)
            .map_err(std::io::Error::other)
    }
}

async fn send_parts<S: PartSink, R: AsyncRead + Unpin>(
    sink: &S,
    stream: &mut R,
    total_bytes: u64,
    parts: UploadedParts,
    mut checkpoint: Option<Checkpoint<'_>>,
) -> Result<UploadedParts, String> {
    let UploadedParts {
        file_id,
        total_parts,
        resumed_parts,
        ..
    } = parts;
    let mut in_flight = FuturesUnordered::new();
    let mut next_part = resumed_parts;
    // Digest of the stream up to and including each part that has been
    // read but is not yet part of the confirmed prefix.
    let mut digests = BTreeMap::new();
    let mut confirmed = BTreeSet::new();
    let mut last_checkpoint = Instant::now();
    let mut failure: Option<String> = None;
    loop {
        while failure.is_none() && in_flight.len() < WORKERS && next_part < total_parts {
            match read_part(stream, next_part, total_parts, total_bytes).await {
                Ok(bytes) => {
                    if let Some(progress) = &mut checkpoint {
                        progress.digest.update(&bytes);
                        digests.insert(next_part, hex(&progress.digest));
                    }
                    let part = next_part;
                    in_flight.push(async move {
                        sink.save_part(file_id, part, total_parts, bytes)
                            .await
                            .map(|()| part)
                    });
                    next_part += 1;
                }
                Err(error) => failure = Some(error),
            }
        }
        // After a failure the parts already on their way are still
        // awaited: whatever Telegram confirms does not need sending again.
        let Some(outcome) = in_flight.next().await else {
            break;
        };
        match outcome {
            Ok(part) => {
                let Some(progress) = &mut checkpoint else {
                    continue;
                };
                let session = &mut progress.session;
                confirmed.insert(part);
                while confirmed.remove(&session.completed_parts) {
                    if let Some(digest) = digests.remove(&session.completed_parts) {
                        session.prefix_sha256 = digest;
                    }
                    session.completed_parts += 1;
                }
                if last_checkpoint.elapsed() >= CHECKPOINT_INTERVAL {
                    if let Err(error) = progress.upload.save(session).await {
                        failure.get_or_insert(error);
                    }
                    last_checkpoint = Instant::now();
                }
            }
            Err(error) => {
                failure.get_or_insert(error);
            }
        }
    }
    // The final state is kept even after the last part: if publishing the
    // message fails, the next attempt has nothing left to send.
    if let Some(progress) = checkpoint {
        progress.upload.save(&progress.session).await?;
    }
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(parts)
}
