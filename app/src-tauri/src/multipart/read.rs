//! Resolve only bounded, same-peer TDMP1 objects. The authenticated
//! manifest, never a caption or a filename, supplies the logical metadata.
use super::{
    kind, part_name, Kind, Object, Scope, TdmpManifest, MAX_MANIFEST, MAX_PROTECTED_MANIFEST,
};
use crate::{
    commands::fs,
    crypto::{
        envelope::EnvelopeHeader,
        policy,
        secret::{SecretBytes, SecretKey},
    },
    workspace::{envelope_cache, AccountGuard},
};
use grammers_client::{client::files::DownloadIter, types::Message};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use zeroize::Zeroizing;

const INVALID: &str = "MULTIPART_INVALID: Object identity, length or integrity mismatch";
const LOCKED: &str = "MULTIPART_LOCKED: Supply the original credentials to open this file";
const ALIGN: u64 = 524_288;

pub(crate) struct Resolved {
    pub manifest: TdmpManifest,
    /// Slice order, followed by the manifest.
    pub objects: Vec<Object>,
    pub remote_sha256: String,
    pub needs_prompt: bool,
    pub needs_vault: bool,
    pub manifest_header: Option<Vec<u8>>,
}

// Unknown, duplicate and recovery-only policies cannot be reproduced by
// this writer. Never strip such a slot while publishing a changed manifest.
fn protection(header: &EnvelopeHeader) -> Result<(bool, bool), String> {
    let mut vault = false;
    let mut pass = false;
    for slot in &header.key_slots {
        match slot.kind {
            v if v == policy::SlotKind::Vault as u8 && !vault => vault = true,
            p if p == policy::SlotKind::Passphrase as u8 && !pass => pass = true,
            _ => return Err(INVALID.into()),
        }
    }
    Ok((vault, pass))
}

impl Resolved {
    /// A successful read with one slot does not authorize recreating the
    /// other slot. Every supplied credential must unwrap exactly the same DEK.
    pub async fn verify_credentials(
        &self,
        key: Option<&SecretKey>,
        prompt: Option<&SecretBytes>,
    ) -> Result<(), String> {
        let Some(bytes) = self.manifest_header.clone() else {
            return Ok(());
        };
        let key = key.cloned();
        let prompt = prompt.cloned();
        crate::crypto::kdf::blocking(move || {
            let header = EnvelopeHeader::parse(&bytes).map_err(|_| INVALID)?;
            let mut previous: Option<SecretKey> = None;
            for slot in &header.key_slots {
                let dek = fs::unwrap_slot_dek(&header, slot, key.as_ref(), prompt.as_ref())
                    .ok_or(LOCKED)?;
                if previous.as_ref().is_some_and(|old| {
                    !constant_time_eq::constant_time_eq(old.expose(), dek.expose())
                }) {
                    return Err(INVALID.into());
                }
                previous = Some(dek);
            }
            header
                .verify_and_decrypt_metadata(&previous.ok_or(INVALID)?)
                .map_err(|_| INVALID)?;
            Ok(())
        })
        .await?
    }
}

/// One immutable remote document. A read starts on a CDN boundary; the
/// caller must account for the leading bytes when seeking.
pub(super) struct Source {
    account: AccountGuard,
    download: DownloadIter,
    size: u64,
    position: u64,
    block: usize,
    #[cfg(feature = "native-e2e")]
    fixture: Option<Vec<u8>>,
}
impl Source {
    pub(super) fn open(
        scope: &Scope<'_>,
        message: &Message,
        start: u64,
        probe: bool,
    ) -> Result<Self, String> {
        scope.account.validate()?;
        let object = Object::of(message, scope)?;
        if start >= object.size {
            return Err(INVALID.into());
        }
        let media = message.media().ok_or(INVALID)?;
        let aligned = start - start % ALIGN;
        let block = if probe {
            policy::MAX_HEADER_LENGTH as i32
        } else {
            ALIGN as i32
        };
        let skip = i32::try_from(aligned / block as u64).map_err(|_| INVALID)?;
        let download = scope
            .client
            .iter_download(&media)
            .chunk_size(block)
            .skip_chunks(skip);
        #[cfg(feature = "native-e2e")]
        let fixture = crate::native_e2e::multipart::read(scope.peer, message).transpose()?;
        #[cfg(feature = "native-e2e")]
        if fixture
            .as_ref()
            .is_some_and(|bytes| bytes.len() as u64 != object.size)
        {
            return Err(INVALID.into());
        }
        Ok(Self {
            account: scope.account.clone(),
            download,
            size: object.size,
            position: aligned,
            block: block as usize,
            #[cfg(feature = "native-e2e")]
            fixture,
        })
    }
    pub(super) async fn next(&mut self) -> Result<Option<Vec<u8>>, String> {
        self.account.validate()?;
        if self.position == self.size {
            return Ok(None);
        }
        let expected = (self.size - self.position).min(self.block as u64) as usize;
        let chunk = self.chunk(expected).await?;
        self.account.validate()?;
        if chunk.len() != expected {
            return Err(INVALID.into());
        }
        self.position = self
            .position
            .checked_add(chunk.len() as u64)
            .ok_or(INVALID)?;
        Ok(Some(chunk))
    }

    async fn chunk(&mut self, _expected: usize) -> Result<Vec<u8>, String> {
        #[cfg(feature = "native-e2e")]
        if let Some(bytes) = &self.fixture {
            let start = usize::try_from(self.position).map_err(|_| INVALID)?;
            return bytes
                .get(start..start + _expected)
                .map(|chunk| chunk.to_vec())
                .ok_or_else(|| INVALID.into());
        }
        self.download
            .next()
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| INVALID.into())
    }
}

impl Scope<'_> {
    pub async fn messages(&self, ids: &[i32]) -> Result<Vec<Option<Message>>, String> {
        let mut found = Vec::new();
        for batch in ids.chunks(100) {
            self.account.validate()?;
            let rows = fs::mutation_messages(self.client, self.peer, batch).await?;
            self.account.validate()?;
            if rows.len() != batch.len()
                || rows.iter().zip(batch).any(|(row, id)| {
                    row.as_ref()
                        .is_some_and(|m| m.id() != *id || m.peer_ref().id != self.peer.id())
                })
            {
                return Err(INVALID.into());
            }
            found.extend(rows);
        }
        Ok(found)
    }

    async fn load_manifest(
        &self,
        message: &Message,
        key: Option<&SecretKey>,
        prompt: Option<&SecretBytes>,
    ) -> Result<Resolved, String> {
        let object = Object::of(message, self)?;
        if kind(message) != Kind::Manifest {
            return Err(INVALID.into());
        }
        let protected = object.name.ends_with(".tdenc");
        let limit = if protected {
            MAX_PROTECTED_MANIFEST
        } else {
            MAX_MANIFEST
        };
        if object.size > limit as u64 {
            return Err(INVALID.into());
        }
        if protected && key.is_none() && prompt.is_none() {
            return Err(LOCKED.into());
        }
        let mut source = Source::open(self, message, 0, true)?;
        let mut bytes = Vec::with_capacity(object.size as usize);
        while let Some(chunk) = source.next().await? {
            bytes.extend_from_slice(&chunk);
        }
        let remote_sha256 = format!("{:x}", Sha256::digest(&bytes));
        let mut manifest_header = None;
        let (mut needs_vault, mut needs_prompt) = (false, false);
        let payload = if protected {
            let header = EnvelopeHeader::parse(&bytes).map_err(|_| INVALID)?;
            if header.core.total_plaintext_length > MAX_MANIFEST as u64 {
                return Err(INVALID.into());
            }
            let encoded = header.raw_bytes();
            envelope_cache::validate_header(encoded, object.size)?;
            (needs_vault, needs_prompt) = protection(&header)?;
            let (mut reader, _) =
                fs::initialize_tdenc2_decryptor_off_worker(encoded, key, prompt).await?;
            let payload = reader.feed(&bytes[encoded.len()..]).map_err(|_| INVALID)?;
            reader.finish().map_err(|_| INVALID)?;
            manifest_header = Some(encoded.to_vec());
            payload
        } else {
            Zeroizing::new(bytes)
        };
        self.account.validate()?;
        let manifest = TdmpManifest::parse(&payload, object.id)?;
        if manifest.encrypted != protected || manifest.filename() != object.name {
            return Err(INVALID.into());
        }
        Ok(Resolved {
            manifest,
            objects: vec![object],
            remote_sha256,
            needs_prompt,
            needs_vault,
            manifest_header,
        })
    }

    /// Listings need the manifest and valid references, never the slice bodies.
    pub async fn manifest(
        &self,
        message: &Message,
        key: Option<&SecretKey>,
        prompt: Option<&SecretBytes>,
    ) -> Result<TdmpManifest, String> {
        let mut resolved = self.load_manifest(message, key, prompt).await?;
        self.references(&mut resolved).await?;
        Ok(resolved.manifest)
    }

    async fn references(&self, resolved: &mut Resolved) -> Result<Vec<Message>, String> {
        let manifest = &resolved.manifest;
        let object = resolved.objects.first().ok_or(INVALID)?.clone();
        let ids = manifest
            .parts
            .iter()
            .map(|p| p.message_id)
            .chain([object.id])
            .collect::<Vec<_>>();
        let mut rows = self
            .messages(&ids)
            .await?
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or(INVALID)?;
        let current = rows.pop().ok_or(INVALID)?;
        if Object::of(&current, self)? != object {
            return Err(INVALID.into());
        }
        let mut documents = HashSet::from([object.document]);
        let mut objects = Vec::with_capacity(ids.len());
        for (part, current) in manifest.parts.iter().zip(&rows) {
            let slice = Object::of(current, self)?;
            if !documents.insert(slice.document)
                || slice.name != part_name(&manifest.file_uuid, part.index, manifest.encrypted)
                || slice.size != part.ciphertext_size
                || kind(current) != Kind::Slice
            {
                return Err(INVALID.into());
            }
            objects.push(slice);
        }
        objects.push(object);
        resolved.objects = objects;
        Ok(rows)
    }

    pub(super) async fn slice_header(
        &self,
        message: &Message,
        part: &super::Part,
        resolved: &Resolved,
    ) -> Result<Vec<u8>, String> {
        let first = Source::open(self, message, 0, true)?
            .next()
            .await?
            .ok_or(INVALID)?;
        let header = EnvelopeHeader::parse(&first).map_err(|_| INVALID)?;
        let bytes = header.raw_bytes();
        envelope_cache::validate_header(bytes, part.ciphertext_size)?;
        let digest = format!("{:x}", Sha256::digest(bytes));
        if header.core.total_plaintext_length != part.plaintext_size
            || part.envelope_header_sha256.as_deref() != Some(digest.as_str())
            || protection(&header)? != (resolved.needs_vault, resolved.needs_prompt)
        {
            return Err(INVALID.into());
        }
        Ok(bytes.to_vec())
    }

    pub async fn resolve(
        &self,
        message: &Message,
        key: Option<&SecretKey>,
        prompt: Option<&SecretBytes>,
    ) -> Result<Resolved, String> {
        let mut resolved = self.load_manifest(message, key, prompt).await?;
        let rows = self.references(&mut resolved).await?;
        if resolved.manifest.encrypted {
            let base = resolved.manifest_header.as_ref().ok_or(INVALID)?;
            let first = EnvelopeHeader::parse(base).map_err(|_| INVALID)?;
            let mut identities = HashSet::from([first.core.file_uuid]);
            for (part, row) in resolved.manifest.parts.iter().zip(&rows) {
                let header = self.slice_header(row, part, &resolved).await?;
                let (reader, _) =
                    fs::initialize_tdenc2_decryptor_off_worker(&header, key, prompt).await?;
                if !identities.insert(*reader.file_uuid()) {
                    return Err(INVALID.into());
                }
                self.account.validate()?;
            }
        }
        self.verify(&resolved.objects).await?;
        Ok(resolved)
    }

    pub async fn remote_sha256(
        &self,
        message: &Message,
        app: &tauri::AppHandle,
    ) -> Result<String, String> {
        use crate::bandwidth::{BandwidthManager, BandwidthReservation};
        use std::sync::Arc;
        use tauri::Manager;
        let object = Object::of(message, self)?;
        let bandwidth = app.state::<Arc<BandwidthManager>>().inner().clone();
        let network = app
            .state::<Arc<crate::vpn_optimizer::NetworkConfig>>()
            .inner()
            .clone();
        let mut source = Source::open(self, message, 0, false)?;
        let mut hash = Sha256::new();
        let mut reservation = BandwidthReservation::download(bandwidth, object.size)?;
        let result = async {
            while let Some(bytes) = source.next().await? {
                network
                    .pacer
                    .wait(
                        &network,
                        crate::traffic::Direction::Download,
                        bytes.len(),
                        || self.account.validate(),
                    )
                    .await?;
                hash.update(&bytes);
            }
            self.verify(&[object]).await?;
            Ok(format!("{:x}", hash.finalize()))
        }
        .await;
        reservation.resize(source.position)?;
        reservation.commit();
        result
    }
}
