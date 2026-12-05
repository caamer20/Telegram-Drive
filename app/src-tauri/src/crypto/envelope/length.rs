use crate::crypto::error::{CryptoError, CryptoResult};
use crate::crypto::policy;

/// Calculate the exact TDENC2 ciphertext length. `complete_header_length`
/// includes the core header, every key slot, encrypted metadata (if present),
/// and the keyed header authenticator.
pub fn calculate_ciphertext_length(
    plaintext_length: u64,
    chunk_size: u32,
    complete_header_length: u32,
) -> CryptoResult<u64> {
    let body = super::range::data_ciphertext_size(plaintext_length, chunk_size)?;
    super::range::total_envelope_size(complete_header_length, body)
}

/// The final record stores a u32 count. Validate it even when no bytes
/// will be read (for example, a header-only probe).
pub fn calculate_chunk_count(plaintext_length: u64, chunk_size: u32) -> CryptoResult<u32> {
    let size = u64::from(policy::validate_chunk_size(chunk_size)?);
    u32::try_from(plaintext_length.div_ceil(size)).map_err(|_| CryptoError::size_overflow())
}
