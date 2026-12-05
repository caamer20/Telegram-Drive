use super::header::KeySlotEntry;
use crate::crypto::error::{CryptoError, CryptoResult};
use crate::crypto::secret::SecretKey;
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    XChaCha20Poly1305, XNonce,
};
use zeroize::Zeroizing;

const SLOT_AAD_DOMAIN: &[u8] = b"telegram-drive:tdenc2:key-slot";

/// Context for key-slot wrapping and unwrapping.
pub struct KeySlotContext<'a> {
    pub file_uuid: &'a [u8; 16],
    pub format_version: u16,
}

/// The fields authenticated by TDENC2. Use the same fields for the
/// associated data and for the slot written to the header.
pub struct SlotParameters {
    pub kind: u8,
    pub slot_id: u8,
    pub kdf_algorithm: u16,
    pub argon2_memory_kib: u32,
    pub argon2_iterations: u32,
    pub argon2_parallelism: u32,
    pub salt: [u8; 16],
}

impl From<&KeySlotEntry> for SlotParameters {
    fn from(slot: &KeySlotEntry) -> Self {
        Self {
            kind: slot.kind,
            slot_id: slot.slot_id,
            kdf_algorithm: slot.kdf_algorithm,
            argon2_memory_kib: slot.argon2_memory_kib,
            argon2_iterations: slot.argon2_iterations,
            argon2_parallelism: slot.argon2_parallelism,
            salt: slot.salt,
        }
    }
}

fn build_slot_aad(ctx: &KeySlotContext<'_>, slot: &SlotParameters) -> Vec<u8> {
    let mut aad = Vec::with_capacity(SLOT_AAD_DOMAIN.len() + 50);
    aad.extend_from_slice(SLOT_AAD_DOMAIN);
    aad.extend_from_slice(&ctx.format_version.to_le_bytes());
    aad.extend_from_slice(ctx.file_uuid);
    aad.push(slot.kind);
    aad.push(slot.slot_id);
    aad.extend_from_slice(&slot.kdf_algorithm.to_le_bytes());
    aad.extend_from_slice(&slot.argon2_memory_kib.to_le_bytes());
    aad.extend_from_slice(&slot.argon2_iterations.to_le_bytes());
    aad.extend_from_slice(&slot.argon2_parallelism.to_le_bytes());
    aad.extend_from_slice(&slot.salt);
    aad
}

/// Wrap a DEK with a caller-provided nonce. This is exposed for immutable test
/// vectors; production callers should use [`wrap_dek`].
pub fn wrap_dek_with_nonce(
    ctx: &KeySlotContext<'_>,
    dek: &SecretKey,
    wrapping_key: &SecretKey,
    slot: SlotParameters,
    wrap_nonce: [u8; 24],
) -> CryptoResult<KeySlotEntry> {
    let cipher = XChaCha20Poly1305::new_from_slice(wrapping_key.expose())
        .map_err(|_| CryptoError::internal("Invalid wrapping key"))?;
    let aad = build_slot_aad(ctx, &slot);
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&wrap_nonce),
            Payload {
                msg: dek.expose(),
                aad: &aad,
            },
        )
        .map_err(|_| CryptoError::internal("DEK wrap failed"))?;
    if ciphertext.len() != 48 {
        return Err(CryptoError::internal("Unexpected wrapped DEK length"));
    }
    let mut wrapped = [0u8; 48];
    wrapped.copy_from_slice(&ciphertext);
    Ok(KeySlotEntry {
        kind: slot.kind,
        slot_id: slot.slot_id,
        kdf_algorithm: slot.kdf_algorithm,
        argon2_memory_kib: slot.argon2_memory_kib,
        argon2_iterations: slot.argon2_iterations,
        argon2_parallelism: slot.argon2_parallelism,
        salt: slot.salt,
        wrap_nonce,
        wrapped_dek: wrapped,
    })
}

/// Wrap a DEK using XChaCha20-Poly1305 and a complete random 24-byte nonce.
pub fn wrap_dek(
    ctx: &KeySlotContext<'_>,
    dek: &SecretKey,
    wrapping_key: &SecretKey,
    slot: SlotParameters,
) -> CryptoResult<KeySlotEntry> {
    let nonce = crate::crypto::random::random_wrap_nonce();
    wrap_dek_with_nonce(ctx, dek, wrapping_key, slot, nonce)
}

/// Unwrap a DEK using the complete nonce stored in the slot.
pub fn unwrap_dek(
    ctx: &KeySlotContext<'_>,
    slot: &KeySlotEntry,
    wrapping_key: &SecretKey,
) -> CryptoResult<SecretKey> {
    let cipher = XChaCha20Poly1305::new_from_slice(wrapping_key.expose())
        .map_err(|_| CryptoError::internal("Invalid wrapping key"))?;
    let aad = build_slot_aad(ctx, &slot.into());
    let plaintext = cipher
        .decrypt(
            XNonce::from_slice(&slot.wrap_nonce),
            Payload {
                msg: &slot.wrapped_dek,
                aad: &aad,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| CryptoError::wrong_key_or_corrupt())?;
    if plaintext.len() != 32 {
        return Err(CryptoError::wrong_key_or_corrupt());
    }
    let mut dek = Zeroizing::new([0u8; 32]);
    dek.copy_from_slice(&plaintext);
    Ok(SecretKey::new(*dek))
}
