//! Authenticated, account-bound organization exchange. File bytes and credentials
//! have no representation in this format.
use super::{
    store::{Collection, SavedSearch, Store},
    AccountGuard,
};
use crate::crypto::{
    self,
    envelope::{
        decrypt_reader::DecryptReader,
        encrypt_reader::{EncryptingReader, EncryptionSession},
        EnvelopeHeader, KeySlotContext, KeySlotEntry,
    },
    policy,
    secret::SecretKey,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlite::State;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
};
use tauri::Manager;
use tokio::io::AsyncReadExt;
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, String>;
const MAX_PLAINTEXT: usize = 64 * 1024 * 1024;
const MAX_CIPHERTEXT: usize = MAX_PLAINTEXT
    + policy::MAX_HEADER_LENGTH
    + (MAX_PLAINTEXT / policy::MIN_CHUNK_SIZE as usize + 1) * policy::AEAD_TAG_LENGTH
    + policy::FINAL_RECORD_CIPHERTEXT_SIZE;
const MAX_RECORDS: usize = 100_000;
const MAX_RECORD: usize = 65_536;
const PURPOSE: &str = "telegram-drive-organization";
mod undo;
pub use undo::{recent_imports, undo_import, undo_preview, ImportHistory, UndoPreview, UndoResult};

#[cfg(feature = "native-e2e")]
fn test_stage(account: &AccountGuard, stage: &str) -> Result<()> {
    let control = account.root.join(format!(".organization-test-{stage}"));
    let Ok(action) = std::fs::read_to_string(&control) else {
        return Ok(());
    };
    if std::fs::read_to_string(account.root.join(".native-e2e-fixture"))
        .ok()
        .as_deref()
        != Some("telegram-drive-synthetic-e2e\n")
    {
        return Err("Invalid organization fixture root".into());
    }
    if action.trim() == "exit" {
        std::process::exit(0);
    }
    if action.trim() == "pause" {
        let ready = account.root.join(format!(".organization-ready-{stage}"));
        let release = account.root.join(format!(".organization-release-{stage}"));
        std::fs::write(&ready, b"ready").map_err(|e| e.to_string())?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !release.is_file() {
            if std::time::Instant::now() >= deadline {
                return Err("Organization fixture stage timed out".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::fs::remove_file(control).map_err(|e| e.to_string())?;
        std::fs::remove_file(release).map_err(|e| e.to_string())?;
    }
    Ok(())
}
#[cfg(not(feature = "native-e2e"))]
fn test_stage(_account: &AccountGuard, _stage: &str) -> Result<()> {
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct GraphReceipt {
    manifest_digest: String,
    undo_digest: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileOrganization {
    pub key: String,
    pub favorite: bool,
    pub pinned: bool,
    pub tags: Vec<String>,
    pub collections: Vec<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Organization {
    pub collections: Vec<Collection>,
    pub searches: Vec<SavedSearch>,
    pub files: Vec<FileOrganization>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    purpose: String,
    schema_major: u32,
    schema_minor: u32,
    minimum_reader: u32,
    required_capabilities: Vec<String>,
    export_id: String,
    owner: String,
    organization: Organization,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictLabels {
    pub local: String,
    pub incoming: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScalarConflict {
    pub local: bool,
    pub incoming: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub already_imported: bool,
    pub digest: String,
    pub revision: String,
    pub added: usize,
    pub identical: usize,
    pub conflicts: Vec<String>,
    pub unresolved: usize,
    pub organization: Organization,
    pub collection_labels: BTreeMap<String, String>,
    pub conflict_labels: BTreeMap<String, ConflictLabels>,
    pub scalar_conflicts: BTreeMap<String, ScalarConflict>,
    pub total_records: usize,
    pub total_conflicts: usize,
    pub record_offset: usize,
    pub conflict_offset: usize,
    pub next_record_offset: Option<usize>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportResult {
    pub added: usize,
    pub updated: usize,
    pub retained: usize,
    pub unresolved: usize,
}

fn hash(value: &impl Serialize) -> Result<String> {
    let bytes = serde_json::to_vec(value).map_err(|_| "ORGANIZATION_INVALID")?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
fn valid_key(key: &str) -> bool {
    let Some((folder, message)) = key.split_once(':') else {
        return false;
    };
    let number = |value: &str| {
        value
            .parse::<i64>()
            .is_ok_and(|n| n > 0 && n.to_string() == value)
    };
    (folder == "saved" || number(folder)) && number(message)
}
fn check_id(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
        return Err("ORGANIZATION_INVALID_ID".into());
    }
    Ok(())
}
fn validate(manifest: &Manifest) -> Result<()> {
    if manifest.purpose != PURPOSE
        || manifest.schema_major != 1
        || manifest.schema_minor != 0
        || manifest.minimum_reader > 1
        || !manifest.required_capabilities.is_empty()
    {
        return Err("ORGANIZATION_READER_REQUIRED".into());
    }
    if !manifest
        .owner
        .parse::<i64>()
        .is_ok_and(|id| id > 0 && id.to_string() == manifest.owner)
        || uuid::Uuid::parse_str(&manifest.export_id).is_err()
    {
        return Err("ORGANIZATION_INVALID".into());
    }
    let graph = &manifest.organization;
    let count = graph.collections.len()
        + graph.searches.len()
        + graph
            .files
            .iter()
            .map(|f| {
                1 + usize::from(f.favorite)
                    + usize::from(f.pinned)
                    + f.tags.len()
                    + f.collections.len()
            })
            .sum::<usize>();
    if count > MAX_RECORDS {
        return Err("ORGANIZATION_SIZE_LIMIT".into());
    }
    let mut ids = BTreeSet::new();
    for collection in &graph.collections {
        check_id(&collection.id)?;
        if !ids.insert(collection.id.as_str())
            || collection.name.trim().is_empty()
            || collection.name.len() > 120
            || !["blue", "green", "amber", "rose", "violet", "slate"]
                .contains(&collection.color.as_str())
            || !["folder", "heart", "plane", "briefcase", "film", "book"]
                .contains(&collection.icon.as_str())
            || collection
                .cover_key
                .as_ref()
                .is_some_and(|key| !valid_key(key))
        {
            return Err("ORGANIZATION_INVALID_COLLECTION".into());
        }
    }
    let mut search_ids = BTreeSet::new();
    for search in &graph.searches {
        check_id(&search.id)?;
        if !search_ids.insert(&search.id)
            || search.name.trim().is_empty()
            || search.name.len() > 120
            || search.query.len() > 500
            || search
                .collection_id
                .as_ref()
                .is_some_and(|id| !ids.contains(id.as_str()))
            || search
                .folder_key
                .as_ref()
                .is_some_and(|key| key != "saved" && !valid_key(&format!("{key}:1")))
            || search.tags.len() > 100
            || search
                .tags
                .iter()
                .any(|tag| tag.trim().is_empty() || tag.chars().count() > 40)
        {
            return Err("ORGANIZATION_INVALID_SEARCH".into());
        }
        let filters = search
            .filters
            .as_object()
            .ok_or("ORGANIZATION_INVALID_SEARCH")?;
        if filters
            .keys()
            .any(|key| !["scope", "type", "size", "date", "protection"].contains(&key.as_str()))
        {
            return Err("ORGANIZATION_INVALID_SEARCH".into());
        }
        for (key, options) in [
            ("scope", &["folder", "all"][..]),
            (
                "type",
                &[
                    "all", "image", "video", "audio", "document", "archive", "other",
                ][..],
            ),
            ("size", &["any", "small", "medium", "large"][..]),
            ("date", &["any", "7d", "30d", "1y"][..]),
        ] {
            if !filters
                .get(key)
                .and_then(|v| v.as_str())
                .is_some_and(|v| options.contains(&v))
            {
                return Err("ORGANIZATION_INVALID_SEARCH".into());
            }
        }
        if filters.get("protection").is_some_and(|v| {
            !v.as_str()
                .is_some_and(|v| ["any", "plain", "protected", "locked", "unlocked"].contains(&v))
        }) {
            return Err("ORGANIZATION_INVALID_SEARCH".into());
        }
    }
    let mut keys = BTreeSet::new();
    for file in &graph.files {
        if serde_json::to_vec(file)
            .map_err(|_| "ORGANIZATION_INVALID")?
            .len()
            > MAX_RECORD
        {
            return Err("ORGANIZATION_SIZE_LIMIT".into());
        }
        if !valid_key(&file.key)
            || !keys.insert(&file.key)
            || file
                .tags
                .iter()
                .any(|tag| tag.trim().is_empty() || tag.chars().count() > 40)
            || file.collections.iter().any(|id| !ids.contains(id.as_str()))
        {
            return Err("ORGANIZATION_INVALID_FILE".into());
        }
        if file
            .tags
            .iter()
            .map(|tag| tag.to_ascii_lowercase())
            .collect::<BTreeSet<_>>()
            .len()
            != file.tags.len()
            || file.collections.iter().collect::<BTreeSet<_>>().len() != file.collections.len()
        {
            return Err("ORGANIZATION_DUPLICATE_EDGE".into());
        }
    }
    Ok(())
}

fn canonicalize(graph: &mut Organization) {
    graph
        .collections
        .sort_by(|left, right| left.id.cmp(&right.id));
    graph.searches.sort_by(|left, right| left.id.cmp(&right.id));
    graph.files.sort_by(|left, right| left.key.cmp(&right.key));
    for search in &mut graph.searches {
        search.tags.sort();
    }
    for file in &mut graph.files {
        file.tags.sort();
        file.collections.sort();
    }
}

fn bounded_records<T: serde::de::DeserializeOwned>(store: &Store, kind: &str) -> Result<Vec<T>> {
    let mut query = store
        .db
        .prepare("SELECT value FROM workspace_records WHERE kind=? ORDER BY id LIMIT 100001")
        .map_err(|error| error.to_string())?;
    query.bind((1, kind)).map_err(|error| error.to_string())?;
    let mut values = Vec::new();
    let mut bytes = 0usize;
    while query.next().map_err(|error| error.to_string())? == State::Row {
        let value = query
            .read::<String, _>(0)
            .map_err(|error| error.to_string())?;
        bytes = bytes.saturating_add(value.len());
        if values.len() >= MAX_RECORDS || bytes > MAX_PLAINTEXT || value.len() > MAX_RECORD {
            return Err("ORGANIZATION_SIZE_LIMIT".into());
        }
        values.push(serde_json::from_str(&value).map_err(|_| "ORGANIZATION_INVALID")?);
    }
    Ok(values)
}

pub fn snapshot(store: &Store) -> Result<Organization> {
    let mut graph = Organization {
        collections: bounded_records(store, "collection")?,
        searches: bounded_records(store, "search")?,
        files: Vec::new(),
    };
    graph.collections.sort_by(|a, b| a.id.cmp(&b.id));
    graph.searches.sort_by(|a, b| a.id.cmp(&b.id));
    let mut files = BTreeMap::<String, FileOrganization>::new();
    let mut rows = store
        .db
        .prepare("SELECT key,json_extract(metadata,'$.is_favorite'),json_extract(metadata,'$.is_pinned') FROM workspace_files WHERE json_extract(metadata,'$.is_favorite')=1 OR json_extract(metadata,'$.is_pinned')=1 ORDER BY key")
        .map_err(|e| e.to_string())?;
    while rows.next().map_err(|e| e.to_string())? == State::Row {
        let key = rows.read::<String, _>(0).map_err(|e| e.to_string())?;
        if files.len() >= MAX_RECORDS {
            return Err("ORGANIZATION_SIZE_LIMIT".into());
        }
        files.insert(
            key.clone(),
            FileOrganization {
                key,
                favorite: rows
                    .read::<Option<i64>, _>(1)
                    .map_err(|error| error.to_string())?
                    == Some(1),
                pinned: rows
                    .read::<Option<i64>, _>(2)
                    .map_err(|error| error.to_string())?
                    == Some(1),
                tags: Vec::new(),
                collections: Vec::new(),
            },
        );
    }
    for (table, column, kind) in [
        ("workspace_records", "value", "favorite"),
        ("workspace_records", "value", "pin"),
        ("workspace_tags", "tag", "tag"),
        ("workspace_membership", "collection", "membership"),
    ] {
        let sql = if table == "workspace_records" {
            format!("SELECT id,{column} FROM {table} WHERE kind='{kind}' ORDER BY id")
        } else {
            format!("SELECT file,{column} FROM {table} ORDER BY file,{column}")
        };
        let mut rows = store.db.prepare(sql).map_err(|e| e.to_string())?;
        while rows.next().map_err(|e| e.to_string())? == State::Row {
            let key = rows.read::<String, _>(0).map_err(|e| e.to_string())?;
            let value = rows.read::<String, _>(1).map_err(|e| e.to_string())?;
            if matches!(kind, "favorite" | "pin") && value == "false" && !files.contains_key(&key) {
                continue;
            }
            if !files.contains_key(&key) && files.len() >= MAX_RECORDS {
                return Err("ORGANIZATION_SIZE_LIMIT".into());
            }
            let file = files
                .entry(key.clone())
                .or_insert_with(|| FileOrganization {
                    key,
                    favorite: false,
                    pinned: false,
                    tags: Vec::new(),
                    collections: Vec::new(),
                });
            match kind {
                "favorite" => {
                    file.favorite =
                        serde_json::from_str(&value).map_err(|_| "ORGANIZATION_INVALID")?
                }
                "pin" => {
                    file.pinned =
                        serde_json::from_str(&value).map_err(|_| "ORGANIZATION_INVALID")?
                }
                "tag" => file.tags.push(value),
                _ => file.collections.push(value),
            }
        }
    }
    let covers: BTreeSet<_> = graph
        .collections
        .iter()
        .filter_map(|collection| collection.cover_key.clone())
        .collect();
    for key in &covers {
        files
            .entry(key.clone())
            .or_insert_with(|| FileOrganization {
                key: key.clone(),
                favorite: false,
                pinned: false,
                tags: Vec::new(),
                collections: Vec::new(),
            });
    }
    graph.files = files
        .into_values()
        .filter(|file| {
            file.favorite
                || file.pinned
                || !file.tags.is_empty()
                || !file.collections.is_empty()
                || covers.contains(&file.key)
        })
        .collect();
    canonicalize(&mut graph);
    Ok(graph)
}

pub async fn encrypt_bytes(plaintext: &[u8], passphrase: &[u8]) -> Result<Vec<u8>> {
    if plaintext.len() > MAX_PLAINTEXT {
        return Err("ORGANIZATION_SIZE_LIMIT".into());
    }
    let uuid = crypto::random::random_uuid();
    let salt = crypto::random::random_salt();
    let key = crypto::kdf::derive_passphrase_key(
        passphrase,
        &salt,
        policy::ARGON2_MEMORY_FLOOR_KIB,
        policy::ARGON2_ITERATIONS_FLOOR,
        1,
    )
    .map_err(|e| e.to_string())?;
    let dek = SecretKey::new(crypto::random::random_key());
    let (wrapped_dek, wrap_nonce) = crypto::envelope::wrap_dek(
        &KeySlotContext {
            file_uuid: &uuid,
            format_version: 2,
        },
        &dek,
        &key,
        2,
        0,
        1,
        policy::ARGON2_MEMORY_FLOOR_KIB,
        policy::ARGON2_ITERATIONS_FLOOR,
        1,
        &salt,
    )
    .map_err(|e| e.to_string())?;
    let slot = KeySlotEntry {
        kind: 2,
        slot_id: 0,
        kdf_algorithm: 1,
        argon2_memory_kib: policy::ARGON2_MEMORY_FLOOR_KIB,
        argon2_iterations: policy::ARGON2_ITERATIONS_FLOOR,
        argon2_parallelism: 1,
        salt,
        wrap_nonce,
        wrapped_dek,
    };
    let session = EncryptionSession::new_with_keys(
        plaintext.len() as u64,
        vec![slot],
        Vec::new(),
        dek,
        uuid,
        crypto::random::random_nonce_prefix(),
    )
    .map_err(|e| e.to_string())?;
    let mut reader = EncryptingReader::new(plaintext, session);
    let mut output = Vec::new();
    reader
        .read_to_end(&mut output)
        .await
        .map_err(|e| e.to_string())?;
    Ok(output)
}
fn decrypt_bytes(bytes: &[u8], passphrase: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if bytes.len() > MAX_CIPHERTEXT {
        return Err("ORGANIZATION_SIZE_LIMIT".into());
    }
    let header = EnvelopeHeader::parse(bytes).map_err(|_| "ORGANIZATION_AUTH_FAILED")?;
    if header.core.total_plaintext_length > MAX_PLAINTEXT as u64 {
        return Err("ORGANIZATION_SIZE_LIMIT".into());
    }
    if header.key_slots.len() != 1 || header.key_slots[0].kind != 2 {
        return Err("ORGANIZATION_FORMAT_UNSUPPORTED".into());
    }
    let slot = &header.key_slots[0];
    let key = crypto::kdf::derive_passphrase_key(
        passphrase,
        &slot.salt,
        slot.argon2_memory_kib,
        slot.argon2_iterations,
        slot.argon2_parallelism,
    )
    .map_err(|_| "ORGANIZATION_AUTH_FAILED")?;
    let dek = crypto::envelope::unwrap_dek(
        &KeySlotContext {
            file_uuid: &header.core.file_uuid,
            format_version: 2,
        },
        &slot.wrapped_dek,
        &slot.wrap_nonce,
        &key,
        slot.kind,
        slot.slot_id,
        slot.kdf_algorithm,
        slot.argon2_memory_kib,
        slot.argon2_iterations,
        slot.argon2_parallelism,
        &slot.salt,
    )
    .map_err(|_| "ORGANIZATION_AUTH_FAILED")?;
    let size = header.core.header_length as usize;
    let mut reader =
        DecryptReader::new(&bytes[..size], dek).map_err(|_| "ORGANIZATION_AUTH_FAILED")?;
    let plaintext = Zeroizing::new(
        reader
            .feed(&bytes[size..])
            .map_err(|_| "ORGANIZATION_AUTH_FAILED")?,
    );
    reader.finish().map_err(|_| "ORGANIZATION_AUTH_FAILED")?;
    Ok(plaintext)
}
fn validate_json_shape(bytes: &[u8]) -> Result<()> {
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for byte in bytes {
        if quoted {
            if escaped {
                escaped = false;
            } else if *byte == b'\\' {
                escaped = true;
            } else if *byte == b'"' {
                quoted = false;
            }
        } else {
            match byte {
                b'"' => quoted = true,
                b'{' | b'[' => {
                    depth += 1;
                    if depth > 16 {
                        return Err("ORGANIZATION_SIZE_LIMIT".into());
                    }
                }
                b'}' | b']' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| "ORGANIZATION_INVALID")?;
    for (kind, fields) in [
        (
            "collections",
            &["id", "name", "color", "icon", "coverKey"][..],
        ),
        (
            "files",
            &["key", "favorite", "pinned", "tags", "collections"][..],
        ),
        (
            "searches",
            &[
                "id",
                "name",
                "query",
                "filters",
                "tags",
                "folderKey",
                "collectionId",
                "favoritesOnly",
            ][..],
        ),
    ] {
        let records = value["organization"][kind]
            .as_array()
            .ok_or("ORGANIZATION_INVALID")?;
        for record in records {
            let object = record.as_object().ok_or("ORGANIZATION_INVALID")?;
            if object.keys().any(|key| !fields.contains(&key.as_str())) {
                return Err("ORGANIZATION_READER_REQUIRED".into());
            }
            if serde_json::to_vec(record)
                .map_err(|_| "ORGANIZATION_INVALID")?
                .len()
                > MAX_RECORD
            {
                return Err("ORGANIZATION_SIZE_LIMIT".into());
            }
        }
    }
    Ok(())
}

fn read_manifest(path: &Path, passphrase: &[u8]) -> Result<Manifest> {
    let file = std::fs::File::open(path).map_err(|_| "ORGANIZATION_READ_FAILED")?;
    let mut bytes = Vec::new();
    file.take((MAX_CIPHERTEXT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "ORGANIZATION_READ_FAILED")?;
    let plaintext = decrypt_bytes(&bytes, passphrase)?;
    validate_json_shape(&plaintext)?;
    let mut manifest: Manifest =
        serde_json::from_slice(&plaintext).map_err(|_| "ORGANIZATION_INVALID")?;
    validate(&manifest)?;
    canonicalize(&mut manifest.organization);
    Ok(manifest)
}

pub async fn export(
    account: &AccountGuard,
    path: &Path,
    passphrase: &[u8],
) -> Result<serde_json::Value> {
    if passphrase.len() < 12 || passphrase.len() > 1024 {
        return Err("ORGANIZATION_PASSPHRASE_LENGTH".into());
    }
    account.validate()?;
    let store = Store::open(&account.root, account.owner)?;
    let organization = store.transaction(|| snapshot(&store))?;
    let collections = organization.collections.len();
    let searches = organization.searches.len();
    let files = organization.files.len();
    let manifest = Manifest {
        purpose: PURPOSE.into(),
        schema_major: 1,
        schema_minor: 0,
        minimum_reader: 1,
        required_capabilities: Vec::new(),
        export_id: uuid::Uuid::new_v4().to_string(),
        owner: account.owner.to_string(),
        organization,
    };
    validate(&manifest)?;
    let plaintext =
        Zeroizing::new(serde_json::to_vec(&manifest).map_err(|_| "ORGANIZATION_INVALID")?);
    let encrypted = encrypt_bytes(&plaintext, passphrase).await?;
    let parent = path.parent().ok_or("ORGANIZATION_DESTINATION_INVALID")?;
    let temp = parent.join(format!(".tdorg-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options
            .open(&temp)
            .map_err(|_| "ORGANIZATION_WRITE_FAILED")?;
        output
            .write_all(&encrypted)
            .map_err(|_| "ORGANIZATION_WRITE_FAILED")?;
        output.sync_all().map_err(|_| "ORGANIZATION_WRITE_FAILED")?;
        drop(output);
        let verified = read_manifest(&temp, passphrase)?;
        if hash(&manifest)? != hash(&verified)? {
            return Err("ORGANIZATION_AUTH_FAILED".into());
        }
        account.commit(|| {
            std::fs::hard_link(&temp, path)
                .map_err(|_| "ORGANIZATION_DESTINATION_EXISTS_OR_UNAVAILABLE".to_string())?;
            #[cfg(unix)]
            std::fs::File::open(parent)
                .and_then(|directory| directory.sync_all())
                .map_err(|_| "ORGANIZATION_WRITE_FAILED")?;
            Ok(())
        })?;
        Ok(serde_json::json!({"collections":collections,"searches":searches,"files":files}))
    })();
    let _ = std::fs::remove_file(&temp);
    result
}

fn record_value(store: &Store, kind: &str, id: &str) -> Result<Option<serde_json::Value>> {
    match kind {
        "collection" => store
            .record::<Collection>(kind, id)?
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| "ORGANIZATION_INVALID".into()),
        "search" => store
            .record::<SavedSearch>(kind, id)?
            .map(|mut search| {
                search.tags.sort();
                serde_json::to_value(search)
            })
            .transpose()
            .map_err(|_| "ORGANIZATION_INVALID".into()),
        _ => Err("ORGANIZATION_INVALID".into()),
    }
}

fn describe(store: &Store, manifest: &Manifest, generation: u64) -> Result<Preview> {
    let current = snapshot(store)?;
    let mut added = 0;
    let mut identical = 0;
    let mut conflicts = Vec::new();
    let mut conflict_labels = BTreeMap::new();
    let mut scalar_conflicts = BTreeMap::new();
    let mut local_scalars = Vec::new();
    for (kind, records) in [
        (
            "collection",
            manifest
                .organization
                .collections
                .iter()
                .map(|v| {
                    Ok((
                        v.id.clone(),
                        serde_json::to_value(v).map_err(|_| "ORGANIZATION_INVALID")?,
                    ))
                })
                .collect::<Result<Vec<_>>>()?,
        ),
        (
            "search",
            manifest
                .organization
                .searches
                .iter()
                .map(|v| {
                    Ok((
                        v.id.clone(),
                        serde_json::to_value(v).map_err(|_| "ORGANIZATION_INVALID")?,
                    ))
                })
                .collect::<Result<Vec<_>>>()?,
        ),
    ] {
        for (id, value) in records {
            match record_value(store, kind, &id)? {
                None => added += 1,
                Some(existing) if existing == value => identical += 1,
                Some(existing) => {
                    let key = format!("{kind}:{id}");
                    conflict_labels.insert(
                        key.clone(),
                        ConflictLabels {
                            local: existing
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or(&id)
                                .to_string(),
                            incoming: value
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or(&id)
                                .to_string(),
                        },
                    );
                    conflicts.push(key);
                }
            }
        }
    }
    for file in &manifest.organization.files {
        for (kind, value) in [("favorite", file.favorite), ("pin", file.pinned)] {
            let local = store.record::<bool>(kind, &file.key)?;
            local_scalars.push((kind, file.key.as_str(), local));
            if let Some(local) = local.filter(|local| *local != value) {
                let key = format!("{kind}:{}", file.key);
                scalar_conflicts.insert(
                    key.clone(),
                    ScalarConflict {
                        local,
                        incoming: value,
                    },
                );
                conflicts.push(key);
            }
        }
    }
    let mut unresolved = 0;
    for file in &manifest.organization.files {
        if store.file(&file.key)?.is_none() {
            unresolved += 1;
        }
    }
    let graph_digest = hash(&(&manifest.owner, &manifest.organization))?;
    Ok(Preview {
        already_imported: store
            .record::<GraphReceipt>("organization_graph", &graph_digest)?
            .is_some(),
        digest: hash(manifest)?,
        revision: hash(&(generation, &current, local_scalars))?,
        added,
        identical,
        total_conflicts: conflicts.len(),
        total_records: manifest.organization.collections.len()
            + manifest.organization.searches.len()
            + manifest.organization.files.len(),
        conflicts,
        unresolved,
        organization: Organization::default(),
        collection_labels: BTreeMap::new(),
        conflict_labels,
        scalar_conflicts,
        record_offset: 0,
        conflict_offset: 0,
        next_record_offset: None,
    })
}
pub fn preview(account: &AccountGuard, path: &Path, passphrase: &[u8]) -> Result<Preview> {
    preview_page(account, path, passphrase, 0, 0)
}
const PREVIEW_PAGE_RECORDS: usize = 50;
const MAX_PREVIEW_BYTES: usize = 8 * 1024 * 1024;

fn graph_page(graph: &Organization, start: usize, end: usize) -> Organization {
    fn segment<T: Clone>(values: &[T], start: usize, end: usize, base: usize) -> Vec<T> {
        let from = start.saturating_sub(base).min(values.len());
        let to = end.saturating_sub(base).min(values.len());
        values[from..to].to_vec()
    }
    Organization {
        collections: segment(&graph.collections, start, end, 0),
        searches: segment(&graph.searches, start, end, graph.collections.len()),
        files: segment(
            &graph.files,
            start,
            end,
            graph.collections.len() + graph.searches.len(),
        ),
    }
}

pub fn preview_page(
    account: &AccountGuard,
    path: &Path,
    passphrase: &[u8],
    record_offset: usize,
    conflict_offset: usize,
) -> Result<Preview> {
    let manifest = read_manifest(path, passphrase)?;
    if manifest.owner != account.owner.to_string() {
        return Err("ACCOUNT_MISMATCH".into());
    }
    let store = Store::open(&account.root, account.owner)?;
    let mut result = account
        .commit(|| store.transaction(|| describe(&store, &manifest, account.generation())))?;
    if record_offset > result.total_records || conflict_offset > result.total_conflicts {
        return Err("ORGANIZATION_INVALID_PAGE".into());
    }
    result.record_offset = record_offset;
    result.conflict_offset = conflict_offset;
    result.conflicts = result
        .conflicts
        .into_iter()
        .skip(conflict_offset)
        .take(PREVIEW_PAGE_RECORDS)
        .collect();
    let visible: BTreeSet<_> = result.conflicts.iter().cloned().collect();
    result
        .conflict_labels
        .retain(|key, _| visible.contains(key));
    result
        .scalar_conflicts
        .retain(|key, _| visible.contains(key));
    let mut page_len = PREVIEW_PAGE_RECORDS.min(result.total_records - record_offset);
    loop {
        let end = record_offset + page_len;
        result.organization = graph_page(&manifest.organization, record_offset, end);
        result.next_record_offset = (end < result.total_records).then_some(end);
        let references: BTreeSet<_> = result
            .organization
            .files
            .iter()
            .flat_map(|file| file.collections.iter())
            .chain(
                result
                    .organization
                    .searches
                    .iter()
                    .filter_map(|search| search.collection_id.as_ref()),
            )
            .collect();
        result.collection_labels = manifest
            .organization
            .collections
            .iter()
            .filter(|value| references.contains(&value.id))
            .map(|value| (value.id.clone(), value.name.clone()))
            .collect();
        if serde_json::to_vec(&result)
            .map_err(|_| "ORGANIZATION_INVALID")?
            .len()
            <= MAX_PREVIEW_BYTES
        {
            return Ok(result);
        }
        if page_len <= 1 {
            return Err("ORGANIZATION_PREVIEW_SIZE_LIMIT".into());
        }
        page_len = (page_len / 2).max(1);
    }
}

fn conflict_id(
    store: &Store,
    kind: &str,
    source: &str,
    incoming: &serde_json::Value,
) -> Result<String> {
    let identity = hash(&(kind, source, incoming))?;
    if let Some(id) = store.record::<String>("organization_conflict", &identity)? {
        return Ok(id);
    }
    let id = format!("import-{}", uuid::Uuid::new_v4());
    if record_value(store, kind, &id)?.is_some() {
        return Err("ORGANIZATION_ID_COLLISION".into());
    }
    store.put_record("organization_conflict", &identity, &id)?;
    Ok(id)
}

pub fn apply(
    account: &AccountGuard,
    path: &Path,
    passphrase: &[u8],
    revision: &str,
    digest: &str,
    decisions: &BTreeMap<String, String>,
) -> Result<ImportResult> {
    let manifest = read_manifest(path, passphrase)?;
    if manifest.owner != account.owner.to_string() {
        return Err("ACCOUNT_MISMATCH".into());
    }
    if hash(&manifest)? != digest {
        return Err("ORGANIZATION_PREVIEW_CHANGED".into());
    }
    let store = Store::open(&account.root, account.owner)?;
    let graph_digest = hash(&(&manifest.owner, &manifest.organization))?;
    test_stage(account, "before-fence")?;
    let result = account.commit(|| {
        store.transaction(|| {
            if let Some(receipt) = store.record::<ImportResult>("organization_import", digest)? {
                return Ok(receipt);
            }
            if store
                .record::<GraphReceipt>("organization_graph", &graph_digest)?
                .is_some()
            {
                return Ok(ImportResult {
                    unresolved: describe(&store, &manifest, account.generation())?.unresolved,
                    ..Default::default()
                });
            }
            let before = undo::capture(&store)?;
            let described = describe(&store, &manifest, account.generation())?;
            if described.revision != revision {
                return Err("ORGANIZATION_PREVIEW_CHANGED".into());
            }
            for (key, decision) in decisions {
                if !described.conflicts.contains(key)
                    || !["local", "backup", "both"].contains(&decision.as_str())
                    || (decision == "both"
                        && !key.starts_with("collection:")
                        && !key.starts_with("search:"))
                {
                    return Err("ORGANIZATION_INVALID_DECISION".into());
                }
            }
            let mut result = ImportResult {
                unresolved: described.unresolved,
                ..Default::default()
            };
            let mut collection_map = BTreeMap::<String, String>::new();
            for mut collection in manifest.organization.collections.clone() {
                let source = collection.id.clone();
                let key = format!("collection:{source}");
                let incoming =
                    serde_json::to_value(&collection).map_err(|_| "ORGANIZATION_INVALID")?;
                if let Some(existing) = record_value(&store, "collection", &source)? {
                    if existing == incoming {
                        continue;
                    }
                    match decisions.get(&key).map(String::as_str).unwrap_or("local") {
                        "local" => {
                            result.retained += 1;
                            continue;
                        }
                        "backup" => result.updated += 1,
                        "both" => {
                            collection.id = conflict_id(&store, "collection", &source, &incoming)?;
                            collection_map.insert(source, collection.id.clone());
                            if store
                                .record::<Collection>("collection", &collection.id)?
                                .is_some()
                            {
                                continue;
                            }
                            result.added += 1;
                        }
                        _ => return Err("ORGANIZATION_INVALID_DECISION".into()),
                    }
                } else {
                    result.added += 1;
                }
                store.save_collection(&collection)?;
            }
            for mut search in manifest.organization.searches.clone() {
                let original = serde_json::to_value(&search).map_err(|_| "ORGANIZATION_INVALID")?;
                let mut remapped = false;
                if let Some(id) = search
                    .collection_id
                    .as_ref()
                    .and_then(|id| collection_map.get(id))
                {
                    search.collection_id = Some(id.clone());
                    remapped = true;
                }
                let incoming = serde_json::to_value(&search).map_err(|_| "ORGANIZATION_INVALID")?;
                if let Some(existing) = record_value(&store, "search", &search.id)? {
                    if existing == incoming {
                        continue;
                    }
                    // An unchanged search belongs to both graphs when its collection
                    // is copied. Preserve the local search and create the imported
                    // reference rather than leaving the copy pointed at the old collection.
                    let inherited = if remapped && existing == original {
                        "both"
                    } else {
                        "local"
                    };
                    match decisions
                        .get(&format!("search:{}", search.id))
                        .map(String::as_str)
                        .unwrap_or(inherited)
                    {
                        "local" => {
                            result.retained += 1;
                            continue;
                        }
                        "backup" => result.updated += 1,
                        "both" => {
                            search.id = conflict_id(&store, "search", &search.id, &incoming)?;
                            if store.record::<SavedSearch>("search", &search.id)?.is_some() {
                                continue;
                            }
                            result.added += 1;
                        }
                        _ => return Err("ORGANIZATION_INVALID_DECISION".into()),
                    }
                } else {
                    result.added += 1;
                }
                store.save_search(&search)?;
            }
            for file in &manifest.organization.files {
                for (kind, value) in [("favorite", file.favorite), ("pin", file.pinned)] {
                    let local = store.record::<bool>(kind, &file.key)?;
                    let decision = decisions
                        .get(&format!("{kind}:{}", file.key))
                        .map(String::as_str)
                        .unwrap_or("local");
                    if local.is_some_and(|local| local != value) {
                        if decision == "backup" {
                            store.put_record(kind, &file.key, &value)?;
                            result.updated += 1;
                        } else {
                            result.retained += 1;
                        }
                    } else if value {
                        store.put_record(kind, &file.key, &true)?;
                    }
                    // False plus an absent scalar stays absent. Only an explicit
                    // conflicting local record can be changed by a backup choice.
                }
                for tag in &file.tags {
                    store.execute(
                        "INSERT OR IGNORE INTO workspace_tags VALUES(?,?)",
                        &[file.key.clone().into(), tag.clone().into()],
                    )?;
                }
                for collection in &file.collections {
                    let id = collection_map.get(collection).unwrap_or(collection);
                    store.execute(
                        "INSERT OR IGNORE INTO workspace_membership VALUES(?,?)",
                        &[id.clone().into(), file.key.clone().into()],
                    )?;
                }
            }
            store.put_record("organization_import", digest, &result)?;
            store.put_record(
                "organization_graph",
                &graph_digest,
                &GraphReceipt {
                    manifest_digest: digest.into(),
                    undo_digest: digest.into(),
                },
            )?;
            undo::record(&store, digest, &graph_digest, before)?;
            test_stage(account, "before-commit")?;
            Ok(result)
        })
    })?;
    test_stage(account, "after-commit")?;
    Ok(result)
}

#[tauri::command]
pub async fn cmd_organization_export(
    app: tauri::AppHandle,
    owner_id: String,
    path: String,
    passphrase: String,
) -> Result<serde_json::Value> {
    let root = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let passphrase = Zeroizing::new(passphrase);
    crypto::kdf::blocking(move || {
        let account = AccountGuard::open(&root, Some(&owner_id))?;
        tauri::async_runtime::block_on(export(&account, Path::new(&path), passphrase.as_bytes()))
    })
    .await?
}
#[tauri::command]
pub async fn cmd_organization_preview(
    app: tauri::AppHandle,
    owner_id: String,
    path: String,
    passphrase: String,
    record_offset: Option<usize>,
    conflict_offset: Option<usize>,
) -> Result<Preview> {
    let root = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let passphrase = Zeroizing::new(passphrase);
    crypto::kdf::blocking(move || {
        let account = AccountGuard::open(&root, Some(&owner_id))?;
        preview_page(
            &account,
            Path::new(&path),
            passphrase.as_bytes(),
            record_offset.unwrap_or(0),
            conflict_offset.unwrap_or(0),
        )
    })
    .await?
}
#[tauri::command]
pub async fn cmd_organization_apply(
    app: tauri::AppHandle,
    owner_id: String,
    path: String,
    passphrase: String,
    revision: String,
    digest: String,
    decisions: BTreeMap<String, String>,
) -> Result<ImportResult> {
    let root = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let passphrase = Zeroizing::new(passphrase);
    crypto::kdf::blocking(move || {
        let account = AccountGuard::open(&root, Some(&owner_id))?;
        apply(
            &account,
            Path::new(&path),
            passphrase.as_bytes(),
            &revision,
            &digest,
            &decisions,
        )
    })
    .await?
}

#[tauri::command]
pub async fn cmd_organization_imports(
    app: tauri::AppHandle,
    owner_id: String,
) -> Result<Vec<ImportHistory>> {
    let root = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    tokio::task::spawn_blocking(move || {
        let account = AccountGuard::open(&root, Some(&owner_id))?;
        recent_imports(&account)
    })
    .await
    .map_err(|error| error.to_string())?
}
#[tauri::command]
pub async fn cmd_organization_undo_preview(
    app: tauri::AppHandle,
    owner_id: String,
    digest: String,
) -> Result<UndoPreview> {
    let root = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    tokio::task::spawn_blocking(move || {
        let account = AccountGuard::open(&root, Some(&owner_id))?;
        undo_preview(&account, &digest)
    })
    .await
    .map_err(|error| error.to_string())?
}
#[tauri::command]
pub async fn cmd_organization_undo(
    app: tauri::AppHandle,
    owner_id: String,
    digest: String,
    revision: String,
) -> Result<UndoResult> {
    let root = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    tokio::task::spawn_blocking(move || {
        let account = AccountGuard::open(&root, Some(&owner_id))?;
        undo_import(&account, &digest, &revision)
    })
    .await
    .map_err(|error| error.to_string())?
}
