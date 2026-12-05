use crate::crypto::error::{CryptoError, CryptoResult};
use serde::{Deserialize, Serialize};

/// Registry record for an encrypted file in the database.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedFileRecord {
    pub folder_key: String,
    pub message_id: i32,
    pub file_uuid: Vec<u8>,
    pub envelope_version: u16,
    pub cipher_suite: u16,
    pub ciphertext_size: u64,
    pub plaintext_size: Option<u64>,
    pub remote_name: String,
    pub key_profile_id: Option<String>,
    pub protection_mode: String,
    pub metadata_protected: bool,
    pub header_blob: Option<Vec<u8>>,
    pub header_sha256: Option<Vec<u8>>,
    pub record_state: EncryptedFileState,
    pub reconciliation_state: String,
    pub created_at: i64,
    pub last_verified_at: Option<i64>,
}

/// States an encrypted file record can be in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncryptedFileState {
    Active,
    Verifying,
    Migrating,
    Corrupt,
    Orphaned,
}

impl EncryptedFileState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Verifying => "verifying",
            Self::Migrating => "migrating",
            Self::Corrupt => "corrupt",
            Self::Orphaned => "orphaned",
        }
    }
}

/// Insert or update an encrypted-file registry entry. All bind and execution
/// errors are propagated; callers must never report a silently missing record.
pub fn upsert_encrypted_file(
    connection: &sqlite::Connection,
    record: &EncryptedFileRecord,
) -> CryptoResult<()> {
    let query = "INSERT OR REPLACE INTO encrypted_files (
        folder_key, message_id, file_uuid, envelope_version, cipher_suite,
        ciphertext_size, plaintext_size, remote_name, key_profile_id,
        protection_mode, metadata_protected, header_blob, header_sha256,
        record_state, reconciliation_state, created_at, last_verified_at
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
    let mut statement = connection
        .prepare(query)
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((1, record.folder_key.as_str()))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((2, i64::from(record.message_id)))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((3, record.file_uuid.as_slice()))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((4, i64::from(record.envelope_version)))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((5, i64::from(record.cipher_suite)))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((6, record.ciphertext_size as i64))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((7, record.plaintext_size.map(|value| value as i64)))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((8, record.remote_name.as_str()))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((9, record.key_profile_id.as_deref()))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((10, record.protection_mode.as_str()))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((
            11,
            if record.metadata_protected {
                1i64
            } else {
                0i64
            },
        ))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((12, record.header_blob.as_deref()))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((13, record.header_sha256.as_deref()))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((14, record.record_state.as_str()))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((15, record.reconciliation_state.as_str()))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((16, record.created_at))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .bind((17, record.last_verified_at))
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    statement
        .next()
        .map_err(|error| CryptoError::internal(error.to_string()))?;
    Ok(())
}

/// Execute a complete batch on the initiating profile's connection.
pub(crate) fn transaction(
    conn: &sqlite::Connection,
    action: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    conn.execute("BEGIN IMMEDIATE").map_err(|e| e.to_string())?;
    let result = action().and_then(|()| conn.execute("COMMIT").map_err(|e| e.to_string()));
    if result.is_err() {
        let _ = conn.execute("ROLLBACK");
    }
    result
}

/// Never claim a legacy row by folder and message alone. A fresh install
/// might have no registry yet; reconstruct it from the bound remote header.
pub(crate) fn ensure_source(
    conn: &sqlite::Connection,
    record: &EncryptedFileRecord,
) -> Result<(), String> {
    let mut row=conn.prepare("SELECT file_uuid, ciphertext_size, header_blob FROM encrypted_files WHERE folder_key=? AND message_id=?").map_err(|e|e.to_string())?;
    row.bind((1, record.folder_key.as_str()))
        .map_err(|e| e.to_string())?;
    row.bind((2, i64::from(record.message_id)))
        .map_err(|e| e.to_string())?;
    if row.next().map_err(|e| e.to_string())? == sqlite::State::Done {
        return upsert_encrypted_file(conn, record).map_err(|e| e.to_string());
    }
    if row.read::<Vec<u8>, _>(0).map_err(|e| e.to_string())? != record.file_uuid
        || row.read::<i64, _>(1).map_err(|e| e.to_string())? != record.ciphertext_size as i64
        || row
            .read::<Option<Vec<u8>>, _>(2)
            .map_err(|e| e.to_string())?
            != record.header_blob
    {
        return Err("Registry conflict: the local entry belongs to a different envelope".into());
    }
    Ok(())
}

/// Preserve every stored field verbatim, including reconciliation timestamps.
/// Explicit columns work with both new and ALTER TABLE migrated databases.
pub(crate) fn clone_entry_for_move(
    conn: &sqlite::Connection,
    src_folder: &str,
    src_msg: i32,
    dst_folder: &str,
    dst_msg: i32,
) -> Result<(), String> {
    const FIELDS:&str="file_uuid,envelope_version,cipher_suite,ciphertext_size,plaintext_size,remote_name,key_profile_id,protection_mode,metadata_protected,header_blob,header_sha256,record_state,reconciliation_state,created_at,last_verified_at";
    let mut stmt=conn.prepare(format!("INSERT INTO encrypted_files (folder_key,message_id,{FIELDS}) SELECT ?,?,{FIELDS} FROM encrypted_files WHERE folder_key=? AND message_id=?")).map_err(|e|e.to_string())?;
    stmt.bind((1, dst_folder)).map_err(|e| e.to_string())?;
    stmt.bind((2, i64::from(dst_msg)))
        .map_err(|e| e.to_string())?;
    stmt.bind((3, src_folder)).map_err(|e| e.to_string())?;
    stmt.bind((4, i64::from(src_msg)))
        .map_err(|e| e.to_string())?;
    stmt.next().map_err(|e| e.to_string())?;
    if conn.change_count() != 1 {
        return Err("Encrypted registry copy was not committed".into());
    }
    Ok(())
}

pub(crate) fn delete_entry(
    conn: &sqlite::Connection,
    src_folder: &str,
    src_msg: i32,
) -> Result<(), String> {
    let mut stmt = conn
        .prepare("DELETE FROM encrypted_files WHERE folder_key=? AND message_id=?")
        .map_err(|e| e.to_string())?;
    stmt.bind((1, src_folder)).map_err(|e| e.to_string())?;
    stmt.bind((2, i64::from(src_msg)))
        .map_err(|e| e.to_string())?;
    stmt.next().map_err(|e| e.to_string())?;
    Ok(())
}
