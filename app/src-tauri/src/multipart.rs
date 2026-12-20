//! TDMP1 v1. The remote envelope is immutable; the logical ID is the
//! manifest message in a particular peer. See Docs/TDMP1_FORMAT.md.
use crate::workspace::AccountGuard;
use grammers_client::{
    types::{Media, Message, Peer},
    Client,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use uuid::{Uuid, Variant};

mod body;
#[cfg(desktop)]
pub(crate) mod download;
#[cfg(desktop)]
pub(crate) mod journal;
pub(crate) mod presentation;
pub(crate) mod read;
pub(crate) use body::{stream_reassembled, StreamOptions};
#[cfg(desktop)]
mod write;
#[cfg(desktop)]
pub(crate) use write::{publish_manifest, required, trusted_publication, upload, Writer};
#[cfg(desktop)]
mod mutations;
#[cfg(desktop)]
pub use mutations::*;
#[cfg(not(desktop))]
pub(crate) async fn remove(
    _: &Scope<'_>,
    _: i32,
    _: Option<&crate::crypto::state::CryptoState>,
) -> Result<(), String> {
    Err("MULTIPART_UNAVAILABLE".into())
}
#[cfg(not(desktop))]
pub(crate) fn deleting(_: &AccountGuard, _: Option<i64>, _: i32) -> Result<bool, String> {
    Ok(false)
}

pub(crate) const PART_SIZE: u64 = 1_900_000_000;
pub(crate) const ENCRYPTED_PART_SIZE: u64 = 1_899_905_404;
pub(crate) const MAX_PARTS: usize = 128;
pub(crate) const MAX_MANIFEST: usize = 65536;
pub(crate) const MAX_PROTECTED_MANIFEST: usize = 131156;
const INVALID: &str = "MULTIPART_INVALID: Preserve the original messages for recovery";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Ordinary,
    Manifest,
    Slice,
}

/// Reserve suspicious objects even when their other markers are missing.
pub(crate) fn classify(name: &str, caption: &str) -> Kind {
    let protected_slice = name
        .strip_suffix(".tdenc")
        .and_then(|s| s.rsplit_once(".part"))
        .is_some_and(|(id, n)| {
            id.len() == 36 && n.len() == 4 && n.bytes().all(|b| b.is_ascii_digit())
        });
    if caption == "TDMP1_PART" || name.ends_with(".tdpart") || protected_slice {
        Kind::Slice
    } else if caption == "TDMP1"
        || name.ends_with(".tdpart.json")
        || name.ends_with(".tdpart.json.tdenc")
    {
        Kind::Manifest
    } else {
        Kind::Ordinary
    }
}
pub(crate) fn kind(msg: &Message) -> Kind {
    match msg.media() {
        Some(Media::Document(doc)) => classify(doc.name(), msg.text()),
        _ => classify("", msg.text()),
    }
}

pub(crate) fn manifest_name(uuid: &str, encrypted: bool) -> String {
    format!(
        "{uuid}.tdpart.json{}",
        if encrypted { ".tdenc" } else { "" }
    )
}
pub(crate) fn part_name(uuid: &str, index: usize, encrypted: bool) -> String {
    format!(
        "{uuid}.part{index:04}.{}",
        if encrypted { "tdenc" } else { "tdpart" }
    )
}
fn valid_uuid(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|u| {
        u.get_version_num() == 4 && u.get_variant() == Variant::RFC4122 && u.to_string() == id
    })
}
fn digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b,b'a'..=b'f'|b'0'..=b'9'))
}
fn protected_digest<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    // A missing optional field is distinct from JSON null.
    String::deserialize(d).map(Some)
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Part {
    pub index: usize,
    pub message_id: i32,
    pub plaintext_size: u64,
    pub ciphertext_size: u64,
    pub sha256: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "protected_digest"
    )]
    pub envelope_header_sha256: Option<String>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct TdmpManifest {
    pub schema: String,
    pub file_uuid: String,
    pub original_name: String,
    pub mime_type: String,
    pub total_plaintext_size: u64,
    pub full_sha256: String,
    pub part_size: u64,
    pub encrypted: bool,
    pub parts: Vec<Part>,
}

// Serde allows positional arrays for structs. TDMP1 permits one array only:
// parts. Skip quoted text and reject numeric spellings outside the contract
// before decoding. Struct deserializers reject duplicate/unknown/missing keys.
fn check_shape(bytes: &[u8]) -> Result<(), String> {
    let mut quoted = false;
    let mut escaped = false;
    let mut array = false;
    for b in bytes {
        if quoted {
            if escaped {
                escaped = false;
            } else if *b == b'\\' {
                escaped = true;
            } else if *b == b'"' {
                quoted = false;
            }
        } else {
            match *b {
                b'"' => quoted = true,
                b'[' if array => return Err(INVALID.into()),
                b'[' => array = true,
                b'-' | b'+' | b'.' => return Err(INVALID.into()),
                _ => {}
            }
        }
    }
    Ok(())
}

impl TdmpManifest {
    pub fn filename(&self) -> String {
        manifest_name(&self.file_uuid, self.encrypted)
    }
    fn validate(&self, id: i32) -> Result<(), String> {
        let mime_token = |s: &str| {
            !s.is_empty()
                && s.bytes().all(|b| {
                    b.is_ascii_lowercase()
                        || b.is_ascii_digit()
                        || b"!#$%&'*+-.^_~|\x60".contains(&b)
                })
        };
        if self.schema != "tdmp/v1"
            || !valid_uuid(&self.file_uuid)
            || self.original_name.is_empty()
            || self.original_name.len() > 255
            || matches!(self.original_name.as_str(), "." | "..")
            || self
                .original_name
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\'))
            || self.mime_type.len() > 255
            || !self
                .mime_type
                .split_once('/')
                .is_some_and(|(a, b)| mime_token(a) && mime_token(b))
            || !digest(&self.full_sha256)
            || !(1..=PART_SIZE).contains(&self.part_size)
            || !(2..=MAX_PARTS).contains(&self.parts.len())
            || self.total_plaintext_size.div_ceil(self.part_size) != self.parts.len() as u64
        {
            return Err(INVALID.into());
        }
        let mut remaining = self.total_plaintext_size;
        let mut ids = HashSet::new();
        for (index, p) in self.parts.iter().enumerate() {
            let expected = remaining.min(self.part_size);
            if p.index != index
                || p.message_id <= 0
                || p.message_id == id
                || !ids.insert(p.message_id)
                || p.plaintext_size != expected
                || expected == 0
                || p.ciphertext_size > PART_SIZE
                || !digest(&p.sha256)
                || if self.encrypted {
                    p.ciphertext_size <= expected
                        || !p.envelope_header_sha256.as_deref().is_some_and(digest)
                } else {
                    p.ciphertext_size != expected || p.envelope_header_sha256.is_some()
                }
            {
                return Err(INVALID.into());
            }
            remaining = remaining.checked_sub(expected).ok_or(INVALID)?;
        }
        if remaining != 0 {
            return Err(INVALID.into());
        }
        Ok(())
    }
    pub fn parse(bytes: &[u8], id: i32) -> Result<Self, String> {
        if bytes.len() > MAX_MANIFEST || id <= 0 {
            return Err(INVALID.into());
        }
        check_shape(bytes)?;
        let value: Self = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        value.validate(id)?;
        Ok(value)
    }
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        self.validate(0)?;
        let bytes = serde_json::to_vec(self).map_err(|_| INVALID)?;
        if bytes.len() > MAX_MANIFEST {
            return Err(INVALID.into());
        }
        Ok(bytes)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Scope<'a> {
    pub account: &'a AccountGuard,
    pub telegram: &'a crate::TelegramState,
    /// Reference lookups follow the initiating operation. Reading any
    /// actual document bytes always needs the download allowance.
    pub lookup: crate::commands::flood::Operation,
    pub client: &'a Client,
    pub peer: &'a Peer,
    pub folder: Option<i64>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Object {
    pub id: i32,
    pub document: i64,
    pub size: u64,
    pub name: String,
}
impl Object {
    pub fn of(msg: &Message, scope: &Scope<'_>) -> Result<Self, String> {
        let Some(Media::Document(doc)) = msg.media() else {
            return Err(INVALID.into());
        };
        let name = doc.name();
        let uuid = name.split('.').next().ok_or(INVALID)?;
        let size = u64::try_from(doc.size()).map_err(|_| INVALID)?;
        if !valid_uuid(uuid)
            || msg.id() <= 0
            || doc.id() == 0
            || msg.peer_ref().id != scope.peer.id()
            || size == 0
            || size > PART_SIZE
        {
            return Err(INVALID.into());
        }
        let encrypted = name.ends_with(".tdenc");
        let mut mime = "application/octet-stream";
        match classify(name, msg.text()) {
            Kind::Manifest if msg.text() == "TDMP1" && name == manifest_name(uuid, encrypted) => {
                let max = if encrypted {
                    MAX_PROTECTED_MANIFEST
                } else {
                    mime = "application/json";
                    MAX_MANIFEST
                };
                if size > max as u64 {
                    return Err(INVALID.into());
                }
            }
            Kind::Slice if msg.text() == "TDMP1_PART" => {
                let index: usize = name
                    .get(41..45)
                    .and_then(|n| n.parse().ok())
                    .ok_or(INVALID)?;
                if index >= MAX_PARTS || name != part_name(uuid, index, encrypted) {
                    return Err(INVALID.into());
                }
            }
            _ => return Err(INVALID.into()),
        }
        if doc.mime_type() != Some(mime) {
            return Err(INVALID.into());
        }
        Ok(Self {
            id: msg.id(),
            document: doc.id(),
            size,
            name: name.to_string(),
        })
    }
}
impl Scope<'_> {
    pub async fn verify(&self, objects: &[Object]) -> Result<(), String> {
        for batch in objects.chunks(100) {
            let ids: Vec<_> = batch.iter().map(|o| o.id).collect();
            let current = self.messages(&ids).await?;
            if current.len() != batch.len() {
                return Err(INVALID.into());
            }
            for (message, expected) in current.iter().zip(batch) {
                if Object::of(message.as_ref().ok_or(INVALID)?, self)? != *expected {
                    return Err(INVALID.into());
                }
            }
        }
        self.account.validate()
    }
}
