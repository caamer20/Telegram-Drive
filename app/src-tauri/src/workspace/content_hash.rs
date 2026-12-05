//! Plaintext hashes are hints bound to one owner and one Telegram document.
//! A message may keep its ID, name and size after its document is replaced.
use super::store::{file_key, parse_file_key, Result, Store};
use super::AccountGuard;
use crate::crypto::policy;
use crate::models::FileMetadata;
use grammers_client::types::{Media, Message};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlite::{State, Value};
use std::collections::{BTreeMap, HashMap};

pub(super) const KIND: &str = "content-sha256-v1";

/// Hash only bytes consumed by a plaintext transfer. Check even split magic
/// bytes, since a locally renamed envelope need not have a .tdenc suffix.
#[derive(Default)]
pub(crate) struct PlaintextDigest {
    hash: Sha256,
    prefix: Vec<u8>,
    count: u64,
}
impl PlaintextDigest {
    fn protected(&self) -> bool {
        self.prefix.as_slice() == policy::MAGIC
            || self.prefix.as_slice() == policy::EXPERIMENTAL_TDENC1_MAGIC
    }
    pub(crate) fn update(&mut self, mut bytes: &[u8]) {
        self.count += bytes.len() as u64;
        if self.prefix.len() < policy::MAGIC.len() {
            let take = bytes.len().min(policy::MAGIC.len() - self.prefix.len());
            self.prefix.extend_from_slice(&bytes[..take]);
            if self.prefix.len() < policy::MAGIC.len() || self.protected() {
                return;
            }
            self.hash.update(&self.prefix);
            bytes = &bytes[take..];
        }
        if !self.protected() {
            self.hash.update(bytes);
        }
    }
    pub(crate) fn finish(mut self, size: u64) -> Option<String> {
        if size == 0 || self.count != size || self.protected() {
            return None;
        }
        if self.prefix.len() < policy::MAGIC.len() {
            self.hash.update(&self.prefix);
        }
        Some(format!("{:x}", self.hash.finalize()))
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct ContentHashRecord {
    pub sha256: String,
    pub size: u64,
    pub document_id: i64,
}
impl ContentHashRecord {
    fn valid(&self) -> bool {
        self.document_id != 0
            && self.size > 0
            && self.sha256.len() == 64
            && self
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }
}

pub(crate) fn plaintext_document_id(media: &Media, caption: &str) -> Option<i64> {
    match media {
        Media::Document(doc)
            if doc.id() != 0
                && crate::multipart::classify(doc.name(), caption)
                    == crate::multipart::Kind::Ordinary
                && !matches!(doc.name(), "TDENC1" | "TDENC2")
                && caption != "TDENC1"
                && !super::envelope_cache::suspected_envelope(doc.name(), caption) =>
        {
            Some(doc.id())
        }
        _ => None,
    }
}

/// Instrument the reader presented to Telegram rather than the source on
/// disk, which may have changed since a temporary file was staged.
pub(crate) struct DigestReader<R> {
    inner: R,
    digest: Option<PlaintextDigest>,
}
impl<R> DigestReader<R> {
    pub(crate) fn new(inner: R) -> Self {
        Self {
            inner,
            digest: Some(PlaintextDigest::default()),
        }
    }
    pub(crate) fn exclude_name(mut self, name: &str) -> Self {
        if name == "TDENC1" || super::envelope_cache::suspected_envelope(name, name) {
            self.digest = None;
        }
        self
    }
    pub(crate) fn finish(self, size: u64) -> Option<String> {
        self.digest?.finish(size)
    }
}
impl<R: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for DigestReader<R> {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let reader = self.get_mut();
        let before = buf.filled().len();
        std::task::ready!(std::pin::Pin::new(&mut reader.inner).poll_read(cx, buf))?;
        if let Some(digest) = &mut reader.digest {
            digest.update(&buf.filled()[before..]);
        }
        std::task::Poll::Ready(Ok(()))
    }
}

/// A failed local receipt must never cause another network publication.
pub(crate) async fn index_publication(
    account: &AccountGuard,
    folder: Option<i64>,
    message: &Message,
    digest: Option<String>,
    size: u64,
) {
    if message.edit_date().is_some() {
        return;
    }
    if let Some(digest) = digest {
        if let Err(error) = record_document(account, folder, message, digest, size).await {
            log::warn!("Could not index published document: {error}");
        }
    }
}

pub(crate) async fn record_document(
    account: &AccountGuard,
    folder: Option<i64>,
    message: &Message,
    sha256: String,
    size: u64,
) -> Result<()> {
    let media = message.media().ok_or("Document unavailable")?;
    let document_id =
        plaintext_document_id(&media, message.text()).ok_or("Not a plaintext document")?;
    if crate::commands::utils::media_size(&media) != size {
        return Err("Document size changed".into());
    }
    let key = file_key(folder, message.id().into());
    let account = account.clone();
    tokio::task::spawn_blocking(move || {
        let store = Store::open(&account.root, account.owner)?;
        account.commit(|| {
            store.transaction(|| store.put_content_hash(&key, &sha256, size, document_id))
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

impl Store {
    pub(crate) fn put_content_hash(
        &self,
        key: &str,
        sha256: &str,
        size: u64,
        document_id: i64,
    ) -> Result<()> {
        let record = ContentHashRecord {
            sha256: sha256.to_owned(),
            size,
            document_id,
        };
        if parse_file_key(key).is_none() || !record.valid() {
            return Err("Invalid document fingerprint".into());
        }
        // A delayed completion must never overwrite a newer protected
        // inventory observation. The server may have edited this message.
        if self.file(key)?.is_some_and(|row| {
            row.file.encryption_state != "plain"
                || row
                    .file
                    .document_id
                    .is_some_and(|doc| doc != document_id || row.file.size != size)
        }) {
            return Err("Document changed before indexing".into());
        }
        self.put_record(KIND, key, &record)
    }
    pub(crate) fn content_hash(&self, key: &str) -> Result<Option<ContentHashRecord>> {
        Ok(self
            .record::<ContentHashRecord>(KIND, key)?
            .filter(ContentHashRecord::valid))
    }
    pub(crate) fn has_content_size(&self, size: u64) -> Result<bool> {
        let query = "SELECT 1 FROM workspace_records WHERE kind=? AND json_valid(value)
            AND json_extract(value,'$.size')=? LIMIT 1";
        let mut stmt = self.db.prepare(query).map_err(|e| e.to_string())?;
        stmt.bind(
            &[
                KIND.into(),
                Value::Integer(i64::try_from(size).map_err(|e| e.to_string())?),
            ][..],
        )
        .map_err(|e| e.to_string())?;
        Ok(stmt.next().map_err(|e| e.to_string())? == State::Row)
    }
    pub(crate) fn find_by_content_hash(&self, sha256: &str, size: u64) -> Result<Vec<String>> {
        let query = "SELECT id FROM workspace_records WHERE kind=? AND json_valid(value)
            AND json_extract(value,'$.size')=? AND json_extract(value,'$.sha256')=? ORDER BY id";
        let mut stmt = self.db.prepare(query).map_err(|e| e.to_string())?;
        stmt.bind(
            &[
                KIND.into(),
                Value::Integer(i64::try_from(size).map_err(|e| e.to_string())?),
                sha256.into(),
            ][..],
        )
        .map_err(|e| e.to_string())?;
        let mut keys = Vec::new();
        while stmt.next().map_err(|e| e.to_string())? == State::Row {
            let key = stmt.read::<String, _>(0).map_err(|e| e.to_string())?;
            if parse_file_key(&key).is_some() {
                keys.push(key);
            }
        }
        Ok(keys)
    }
    pub(crate) fn remove_content_hash(&self, key: &str) -> Result<()> {
        self.remove_record(KIND, key)
    }
    /// A remote lookup of an old document must not evict a newer receipt.
    pub(crate) fn remove_content_hash_if(&self, key: &str, document_id: i64) -> Result<()> {
        let query = "DELETE FROM workspace_records WHERE kind=? AND id=?
            AND json_extract(value,'$.document_id')=?";
        self.execute(query, &[KIND.into(), key.into(), document_id.into()])
    }
    /// Run only at the end of a complete, revision-fenced inventory scan.
    pub(super) fn prune_content_hashes(&self, folder: Option<i64>) -> Result<()> {
        let folder = folder
            .map(|id| id.to_string())
            .unwrap_or_else(|| "saved".into());
        let query = "DELETE FROM workspace_records WHERE kind=? AND id LIKE ? AND NOT EXISTS (
            SELECT 1 FROM workspace_files f WHERE f.key=workspace_records.id
            AND json_extract(f.metadata,'$.encryption_state')='plain'
            AND json_extract(f.metadata,'$.document_id')=json_extract(workspace_records.value,'$.document_id')
            AND json_extract(f.metadata,'$.size')=json_extract(workspace_records.value,'$.size'))";
        self.execute(query, &[KIND.into(), format!("{folder}:%").into()])
    }

    fn hashes_for(&self, candidates: &[Candidate]) -> Result<HashMap<String, ContentHashRecord>> {
        let mut matches = HashMap::new();
        for batch in candidates.chunks(256) {
            let mut args = vec![Value::String(KIND.into())];
            args.extend(
                batch
                    .iter()
                    .filter(|f| f.document_id.is_some())
                    .map(|f| Value::String(f.key.clone())),
            );
            if args.len() == 1 {
                continue;
            }
            let mut stmt = self
                .db
                .prepare(format!(
                    "SELECT id,value FROM workspace_records WHERE kind=? AND id IN ({})",
                    vec!["?"; args.len() - 1].join(",")
                ))
                .map_err(|e| e.to_string())?;
            stmt.bind(args.as_slice()).map_err(|e| e.to_string())?;
            while stmt.next().map_err(|e| e.to_string())? == State::Row {
                let body = stmt.read::<String, _>(1).map_err(|e| e.to_string())?;
                if let Ok(record) = serde_json::from_str::<ContentHashRecord>(&body) {
                    if record.valid() {
                        matches.insert(
                            stmt.read::<String, _>(0).map_err(|e| e.to_string())?,
                            record,
                        );
                    }
                }
            }
        }
        Ok(matches)
    }
}

/// Each surface retains its own historical name comparison. Only an observed,
/// unprotected document provides an identity usable for exact matching.
pub(crate) struct Candidate {
    pub key: String,
    pub name: String,
    pub size: u64,
    pub document_id: Option<i64>,
}
impl From<&FileMetadata> for Candidate {
    fn from(file: &FileMetadata) -> Self {
        Self {
            key: file_key(file.folder_id, file.id),
            name: file.name.trim().to_lowercase(),
            size: file.size,
            document_id: file
                .document_id
                .filter(|_| file.encryption_state == "plain"),
        }
    }
}

pub(crate) struct Group {
    pub entries: Vec<usize>,
    pub sha256: Option<String>,
}
impl Group {
    pub fn kind(&self) -> &'static str {
        if self.sha256.is_some() {
            "exact_hash"
        } else {
            "name_and_size"
        }
    }
}

pub(crate) fn classify(store: &Store, candidates: &[Candidate]) -> Result<Vec<Group>> {
    let hashes = store.hashes_for(candidates)?;
    let mut exact = BTreeMap::<(&str, u64), Vec<usize>>::new();
    let mut possible = BTreeMap::<(&str, u64), Vec<usize>>::new();
    let mut known = vec![false; candidates.len()];
    for (index, file) in candidates.iter().enumerate() {
        if let Some(record) = hashes
            .get(&file.key)
            .filter(|entry| Some(entry.document_id) == file.document_id && entry.size == file.size)
        {
            known[index] = true;
            exact
                .entry((&record.sha256, file.size))
                .or_default()
                .push(index);
        } else {
            possible
                .entry((&file.name, file.size))
                .or_default()
                .push(index);
        }
    }
    let mut groups = Vec::new();
    for ((sha, _), entries) in exact {
        if entries.len() > 1 {
            groups.push(Group {
                entries,
                sha256: Some(sha.into()),
            });
        } else {
            let file = &candidates[entries[0]];
            possible
                .entry((&file.name, file.size))
                .or_default()
                .push(entries[0]);
        }
    }
    for mut entries in possible.into_values() {
        // Verified singletons have distinct digests. Never label them as
        // duplicates of each other, even in the presence of unverified rows.
        if entries.iter().filter(|i| known[**i]).count() > 1 {
            entries.retain(|i| !known[*i]);
        }
        if entries.len() > 1 {
            groups.push(Group {
                entries,
                sha256: None,
            });
        }
    }
    Ok(groups)
}
