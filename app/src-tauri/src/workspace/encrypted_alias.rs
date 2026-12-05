//! Local aliases are sealed independently of TDENC2. Their authentication
//! binds the owner, document and immutable envelope, so they can move locked.
use super::{
    store::{file_key, Store},
    AccountGuard,
};
use crate::crypto::{
    kdf, random, registry::EncryptedFileRecord, secret::SecretKey, state::CryptoState,
};
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    XChaCha20Poly1305, XNonce,
};
use serde::{Deserialize, Serialize};

pub(super) const KIND: &str = "encrypted-alias-v1";
const DOMAIN: &[u8] = b"telegram-drive:local-encrypted-alias:v1";
#[derive(Serialize, Deserialize)]
struct Alias {
    nonce: [u8; 24],
    ciphertext: Vec<u8>,
}

fn cipher(key: &SecretKey) -> Result<XChaCha20Poly1305, String> {
    let derived = kdf::derive_domain_key_32(key.expose(), DOMAIN).map_err(|e| e.to_string())?;
    Ok(XChaCha20Poly1305::new(derived.expose().into()))
}

fn binding(owner: i64, document: i64, record: &EncryptedFileRecord) -> Result<Vec<u8>, String> {
    let digest = record
        .header_sha256
        .as_deref()
        .filter(|d| d.len() == 32)
        .ok_or("Missing envelope digest")?;
    let mut aad = Vec::with_capacity(48);
    aad.extend_from_slice(&owner.to_le_bytes());
    aad.extend_from_slice(&document.to_le_bytes());
    aad.extend_from_slice(digest);
    Ok(aad)
}

fn valid(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 1024
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

fn folder(record: &EncryptedFileRecord) -> Result<Option<i64>, String> {
    if record.folder_key == "home" {
        return Ok(None);
    }
    record
        .folder_key
        .parse()
        .map(Some)
        .map_err(|_| "Invalid encrypted file location".into())
}

pub(crate) async fn set(
    account: &AccountGuard,
    crypto: &CryptoState,
    document: i64,
    record: &EncryptedFileRecord,
    name: &str,
) -> Result<(), String> {
    if !valid(name) {
        return Err("Choose a valid local filename".into());
    }
    let (session, key) = crypto.current_credential().map_err(|e| e.to_string())?;
    // The open vault must actually unlock this particular envelope.
    let header = record
        .header_blob
        .as_deref()
        .ok_or("Missing encrypted file header")?;
    crate::commands::fs::initialize_tdenc2_decryptor(header, Some(&key), None)?;
    let aad = binding(account.owner, document, record)?;
    let nonce = random::random_wrap_nonce();
    let ciphertext = cipher(&key)?
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: name.as_bytes(),
                aad: &aad,
            },
        )
        .map_err(|_| "Cannot protect local display name")?;
    let folder = folder(record)?;
    let id = record.message_id;
    let guard = account.clone();
    let crypto = crypto.clone();
    tokio::task::spawn_blocking(move || {
        guard.validate()?;
        let store = Store::open(&guard.root, guard.owner)?;
        crate::file_inventory::commit_remote_changes(&guard, [(folder, vec![id])].into(), || {
            store.transaction(|| {
                guard.validate()?;
                let key = file_key(folder, id.into());
                store.remove_content_hash(&key)?;
                store.put_record(KIND, &key, &Alias { nonce, ciphertext })?;
                guard.validate()?;
                crypto.validate_session(session).map_err(|e| e.to_string())
            })
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    account.validate()
}

/// Callers publish names only under the same revocable vault session that
/// supplied the key. An old alias on an edited document cannot authenticate.
pub(crate) async fn read(
    account: &AccountGuard,
    document: i64,
    record: &EncryptedFileRecord,
    key: &SecretKey,
) -> Result<Option<String>, String> {
    let id = file_key(folder(record)?, record.message_id.into());
    let guard = account.clone();
    let alias = tokio::task::spawn_blocking(move || {
        guard.validate()?;
        Store::open(&guard.root, guard.owner)?.record::<Alias>(KIND, &id)
    })
    .await
    .map_err(|e| e.to_string())??;
    account.validate()?;
    let Some(alias) = alias.filter(|a| a.ciphertext.len() <= 1040) else {
        return Ok(None);
    };
    let aad = binding(account.owner, document, record)?;
    Ok(cipher(key)?
        .decrypt(
            XNonce::from_slice(&alias.nonce),
            Payload {
                msg: &alias.ciphertext,
                aad: &aad,
            },
        )
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|name| valid(name)))
}
