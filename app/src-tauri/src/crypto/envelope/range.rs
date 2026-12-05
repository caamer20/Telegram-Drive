use super::length::calculate_chunk_count;
use crate::crypto::error::{CryptoError, CryptoResult};
use crate::crypto::policy;

/// Map a plaintext byte range to the set of full ciphertext record indices needed.
///
/// Returns (first_record_index, last_record_index) where each record contains
/// one data chunk. The caller must fetch and authenticate all records in this
/// range, then slice the verified plaintext to the requested range.
pub fn plaintext_range_to_ciphertext_records(
    range_start: u64,
    range_end: u64,
    chunk_size: u32,
    total_plaintext_length: u64,
) -> CryptoResult<(u32, u32)> {
    // Validate range
    if range_start > range_end {
        return Err(CryptoError::header_invalid("Invalid range: start > end"));
    }
    if range_end >= total_plaintext_length {
        return Err(CryptoError::header_invalid("Range exceeds file length"));
    }

    // Reject an unrepresentable envelope even if the requested range
    // happens to end before the first unrepresentable index.
    calculate_chunk_count(total_plaintext_length, chunk_size)?;
    let size = u64::from(chunk_size);
    let first_chunk =
        u32::try_from(range_start / size).map_err(|_| CryptoError::size_overflow())?;
    let last_chunk = u32::try_from(range_end / size).map_err(|_| CryptoError::size_overflow())?;

    Ok((first_chunk, last_chunk))
}

/// Calculate the ciphertext offset for a given chunk index within the data portion.
/// Does not include the header or metadata regions.
pub fn chunk_ciphertext_offset(
    chunk_index: u32,
    chunk_size: u32,
    plaintext_length: u64,
) -> CryptoResult<u64> {
    if chunk_index >= calculate_chunk_count(plaintext_length, chunk_size)? {
        return Err(CryptoError::header_invalid("Chunk index out of range"));
    }
    // All preceding records have full length, even for a short last record.
    u64::from(chunk_size)
        .checked_add(policy::AEAD_TAG_LENGTH as u64)
        .and_then(|stride| stride.checked_mul(u64::from(chunk_index)))
        .ok_or_else(CryptoError::size_overflow)
}

/// Calculate the total size of the data ciphertext region (all chunks and tags).
pub fn data_ciphertext_size(plaintext_length: u64, chunk_size: u32) -> CryptoResult<u64> {
    u64::from(calculate_chunk_count(plaintext_length, chunk_size)?)
        .checked_mul(policy::AEAD_TAG_LENGTH as u64)
        .and_then(|tags| plaintext_length.checked_add(tags))
        .ok_or_else(CryptoError::size_overflow)
}

/// Calculate the total envelope size from parsed header information.
pub fn total_envelope_size(header_length: u32, data_ct_size: u64) -> CryptoResult<u64> {
    if !(policy::CORE_HEADER_SIZE..=policy::MAX_HEADER_LENGTH).contains(&(header_length as usize)) {
        return Err(CryptoError::header_invalid(
            "Complete header length is outside policy",
        ));
    }
    let header_len: u64 = header_length.into();
    let total = header_len
        .checked_add(data_ct_size)
        .ok_or_else(CryptoError::size_overflow)?
        .checked_add(policy::FINAL_RECORD_CIPHERTEXT_SIZE as u64)
        .ok_or_else(CryptoError::size_overflow)?;

    if total > policy::MAX_CIPHERTEXT_SIZE {
        return Err(CryptoError::telegram_limit());
    }
    Ok(total)
}
