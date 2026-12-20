//! User-owned local copies. Verification and envelope recovery require no Telegram session.
use crate::{
    commands::{
        download_destination::rename_without_replace,
        fs::{create_private_partial_file, unwrap_slot_dek, PartialFileGuard},
    },
    crypto::{
        envelope::{decrypt_reader::DecryptReader, CoreHeader, EnvelopeHeader},
        policy,
        secret::SecretBytes,
        vault::FileVault,
    },
    workspace::{packs, store::Store, AccountGuard},
};
mod staging;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use tauri::Manager;
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, String>;
const MAX_MANIFEST: usize = 4 * 1024 * 1024;
const MAX_COPY_BYTES: u64 = crate::multipart::PART_SIZE * crate::multipart::MAX_PARTS as u64;
const MAX_FILES: usize = 10_000;
const MANIFEST: &str = "telegram-drive-export.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    files: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, tag = "status", rename_all = "snake_case")]
enum Entry {
    Saved {
        file: String,
        bytes: u64,
        sha256: String,
    },
    Skipped {
        item: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<SkipReason>,
    },
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SkipReason {
    Missing,
    Changed,
    Unverified,
}

#[derive(Serialize)]
pub struct VerifiedFile {
    file: String,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<SkipReason>,
}

fn bounded_read(path: &Path, max: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    regular_file(path)?
        .take(max as u64 + 1)
        .read_to_end(&mut data)
        .map_err(io_error)?;
    if data.len() > max {
        return Err(crate::error_codes::FILE_TOO_LARGE.into());
    }
    Ok(data)
}

fn io_error(e: std::io::Error) -> String {
    format!("LOCAL_IO: {:?}", e.kind())
}

fn regular_file(path: &Path) -> Result<File> {
    let metadata = fs::symlink_metadata(path).map_err(io_error)?;
    if !metadata.is_file() {
        return Err("EXPECTED_REGULAR_FILE".into());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        if metadata.file_attributes() & 0x400 != 0 {
            return Err("EXPECTED_REGULAR_FILE".into());
        }
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path).map_err(io_error)?;
    let opened = file.metadata().map_err(io_error)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if opened.file_attributes() & 0x400 != 0 {
            return Err("EXPECTED_REGULAR_FILE".into());
        }
    }
    if !opened.is_file() {
        return Err("EXPECTED_REGULAR_FILE".into());
    }
    Ok(file)
}

fn copy_digest(
    source: File,
    output: &mut impl Write,
    expected: u64,
    check: impl Fn() -> Result<()>,
) -> Result<String> {
    if expected > MAX_COPY_BYTES || source.metadata().map_err(io_error)?.len() != expected {
        return Err("FILE_CHANGED".into());
    }
    let mut input = source.take(expected + 1);
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = Zeroizing::new(vec![0; 128 * 1024]);
    loop {
        check()?;
        let count = input.read(&mut buffer).map_err(io_error)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        if total > expected {
            return Err("FILE_CHANGED".into());
        }
        hasher.update(&buffer[..count]);
        output.write_all(&buffer[..count]).map_err(io_error)?;
    }
    if total != expected {
        return Err("FILE_CHANGED".into());
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(desktop)]
pub(crate) fn check_staged_copy(
    path: &Path,
    length: u64,
    digest: &str,
    check: impl Fn() -> Result<()>,
) -> Result<()> {
    if copy_digest(regular_file(path)?, &mut std::io::sink(), length, check)? != digest {
        return Err("VERIFICATION_FAILED".into());
    }
    Ok(())
}

fn valid_leaf(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 240
        && s != "."
        && s != ".."
        && !s.ends_with(['.', ' '])
        && !s
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
}

fn read_manifest(path: &Path) -> Result<Manifest> {
    let manifest: Manifest = serde_json::from_slice(&bounded_read(path, MAX_MANIFEST)?)
        .map_err(|_| "INVALID_MANIFEST")?;
    if manifest.version != 1 || manifest.files.is_empty() || manifest.files.len() > MAX_FILES {
        return Err("UNSUPPORTED_MANIFEST".into());
    }
    let mut names = HashSet::new();
    for entry in &manifest.files {
        if let Entry::Saved {
            file,
            bytes,
            sha256,
        } = entry
        {
            if !valid_leaf(file)
                || !file.as_bytes()[0].is_ascii_digit()
                || !names.insert(file.to_lowercase())
                || sha256.len() != 64
                || !sha256.bytes().all(|c| c.is_ascii_hexdigit())
                || *bytes > MAX_COPY_BYTES
                || (*bytes > policy::MAX_CIPHERTEXT_SIZE && file.as_bytes().get(5) != Some(&b'-'))
            {
                return Err("INVALID_MANIFEST".into());
            }
        }
    }
    Ok(manifest)
}

pub fn verify_manifest(path: &Path) -> Result<Vec<VerifiedFile>> {
    verify_manifest_checked(path, &|| Ok(()))
}
fn verify_manifest_checked(
    path: &Path,
    check: &impl Fn() -> Result<()>,
) -> Result<Vec<VerifiedFile>> {
    let manifest = read_manifest(path)?;
    let directory = path.parent().ok_or("INVALID_MANIFEST")?;
    let mut result = Vec::new();
    for entry in manifest.files {
        check()?;
        match entry {
            Entry::Saved {
                file,
                bytes,
                sha256,
            } => {
                let status = match regular_file(&directory.join(&file))
                    .and_then(|input| copy_digest(input, &mut std::io::sink(), bytes, check))
                {
                    Ok(actual) if actual.eq_ignore_ascii_case(&sha256) => "verified",
                    Ok(_) => "changed",
                    Err(error) if error == "FILE_CHANGED" => "changed",
                    Err(_) if !directory.join(&file).exists() => "missing",
                    Err(_) => "unverified",
                };
                result.push(VerifiedFile {
                    file,
                    status,
                    reason: None,
                });
            }
            Entry::Skipped { item, reason } => result.push(VerifiedFile {
                file: item.to_string(),
                status: "skipped",
                reason,
            }),
        }
    }
    Ok(result)
}

#[cfg(feature = "native-e2e")]
fn pause_recovery(parent: &Path, phase: &str, payload: &Path) -> Result<()> {
    let flag = parent.join(format!("pause-recovery-{phase}"));
    if flag.is_file() {
        fs::write(
            parent.join("recovery-paused"),
            payload.to_string_lossy().as_bytes(),
        )
        .map_err(io_error)?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(45);
        while flag.is_file() {
            if std::time::Instant::now() > deadline {
                return Err("RECOVERY_FIXTURE_TIMEOUT".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    Ok(())
}

pub fn recover_local(
    root: &Path,
    source: &Path,
    destination: &Path,
    bundle: Option<&Path>,
    passphrase: &[u8],
) -> Result<()> {
    let mut input = regular_file(source)?;
    let mut header = vec![0u8; policy::CORE_HEADER_SIZE];
    input.read_exact(&mut header).map_err(io_error)?;
    let core = CoreHeader::parse(&header).map_err(|e| e.to_string())?;
    header.resize(core.header_length as usize, 0);
    input
        .read_exact(&mut header[policy::CORE_HEADER_SIZE..])
        .map_err(io_error)?;
    let envelope = EnvelopeHeader::parse(&header).map_err(|e| e.to_string())?;
    let pass = SecretBytes::from_slice(passphrase);
    let keys = match bundle {
        Some(path) => {
            // The app exports Base64 text. Also accept the original binary TDREC2 container.
            let bytes = bounded_read(path, 1_500_000)?;
            let bundle_bytes = if bytes.starts_with(b"TDREC2") {
                bytes
            } else {
                let text = std::str::from_utf8(&bytes).map_err(|_| "INVALID_RECOVERY_BUNDLE")?;
                base64::engine::general_purpose::STANDARD
                    .decode(text.trim())
                    .map_err(|_| "INVALID_RECOVERY_BUNDLE")?
            };
            FileVault::offline_keys(&bundle_bytes, pass.expose()).map_err(|e| e.to_string())?
        }
        None => Vec::new(),
    };
    let dek = envelope
        .key_slots
        .iter()
        .find_map(|slot| {
            if bundle.is_none() {
                unwrap_slot_dek(&envelope, slot, None, Some(&pass))
            } else {
                keys.iter()
                    .find_map(|key| unwrap_slot_dek(&envelope, slot, Some(key), None))
            }
        })
        .ok_or("KEY_OR_PASSPHRASE_INVALID")?;
    let mut decoder = DecryptReader::new(&header, dek).map_err(|e| e.to_string())?;
    let parent = destination
        .parent()
        .ok_or("INVALID_DESTINATION")?
        .canonicalize()
        .map_err(io_error)?;
    let destination = parent.join(destination.file_name().ok_or("INVALID_DESTINATION")?);
    // Signed-out recovery has no Telegram owner. Its separate, local journal
    // stores no chosen names or credentials. Reclaim an interrupted operation
    // under the parent lock, even if its rename succeeded before process death.
    let journal = staging::Journal::start(&root.join("offline-recovery"), &parent, 0)?;
    if fs::symlink_metadata(&destination).is_ok() {
        return Err("DESTINATION_EXISTS".into());
    }
    let stage = journal.create_stage()?;
    let name = "payload.td-sync-tmp";
    let staging = stage.join(name);
    let mut out = journal.create(&stage, name)?;
    let identity = crate::external_files::opened_stable_id(&out)?;
    let mut plaintext_hash = Sha256::new();
    let mut buf = vec![0; 128 * 1024];
    loop {
        let n = input.read(&mut buf).map_err(io_error)?;
        if n == 0 {
            break;
        }
        let plain = decoder.feed(&buf[..n]).map_err(|e| e.to_string())?;
        plaintext_hash.update(&*plain);
        out.write_all(&plain).map_err(io_error)?;
        #[cfg(feature = "native-e2e")]
        if !plain.is_empty() {
            pause_recovery(&parent, "writing", &staging)?;
        }
    }
    decoder.finish().map_err(|e| e.to_string())?;
    out.sync_all().map_err(io_error)?;
    drop(out);
    // The authenticated stream establishes the expected content. Check the
    // exact file on disk as an in-place write need not change its stable ID.
    let saved = regular_file(&staging)?;
    let version = crate::external_files::file_identity(&saved)?;
    if crate::external_files::opened_stable_id(&saved)? != identity
        || copy_digest(
            saved,
            &mut std::io::sink(),
            decoder.plaintext_length(),
            || Ok(()),
        )? != format!("{:x}", plaintext_hash.finalize())
        || crate::external_files::file_identity(&regular_file(&staging)?)? != version
    {
        return Err("EXPORT_OUTPUT_CHANGED".into());
    }
    rename_without_replace(&staging, &destination).map_err(io_error)?;
    #[cfg(feature = "native-e2e")]
    pause_recovery(&parent, "published", &staging)?;
    // Drop retires the marker and staging directory. Cleanup can be retried
    // later and has no authority over the successfully published destination.
    drop(journal);
    Ok(())
}

struct ExportDirectory {
    #[cfg(desktop)]
    authorization: Option<crate::multipart::download::Authorization>,
    journal: staging::Journal,
    staging: PathBuf,
    destination: PathBuf,
}

impl ExportDirectory {
    fn new(root: &Path, owner: i64, destination: &Path, required: u64) -> Result<Self> {
        let parent = destination.canonicalize().map_err(io_error)?;
        if parent.starts_with(root.canonicalize().map_err(io_error)?) {
            return Err("CHOOSE_EXTERNAL_DESTINATION".into());
        }
        let journal = staging::Journal::start(root, &parent, owner)?;
        #[cfg(feature = "native-e2e")]
        if root.join("fail-export-space-admission").is_file() {
            fs::write(
                root.join("export-space-receipt-id"),
                journal.id().to_string(),
            )
            .map_err(io_error)?;
            return Err("INSUFFICIENT_SPACE".into());
        }
        crate::workspace::device_cache::ensure_free_space(&parent, required)
            .map_err(|_| "INSUFFICIENT_SPACE")?;
        let uuid = journal.id();
        let final_dir = parent.join(format!("Telegram Drive Export {uuid}"));
        let staging = journal.create_stage()?;
        Ok(Self {
            journal,
            staging,
            destination: final_dir,
            #[cfg(desktop)]
            authorization: None,
        })
    }

    fn publish(
        mut self,
        account: &AccountGuard,
        files: Vec<Entry>,
        check: impl Fn() -> Result<()>,
    ) -> Result<PathBuf> {
        let manifest_path = self.staging.join(MANIFEST);
        let mut file = self.journal.create(&self.staging, MANIFEST)?;
        serde_json::to_writer_pretty(&mut file, &Manifest { version: 1, files })
            .map_err(|_| "MANIFEST_WRITE_FAILED")?;
        file.sync_all().map_err(io_error)?;
        drop(file);
        if verify_manifest_checked(&manifest_path, &check)?
            .iter()
            .any(|row| !matches!(row.status, "verified" | "skipped"))
        {
            return Err("VERIFICATION_FAILED".into());
        }

        account.commit(|| {
            check()?;
            let rename =
                || rename_without_replace(&self.staging, &self.destination).map_err(io_error);
            #[cfg(desktop)]
            if let Some(auth) = &self.authorization {
                return auth.publish(rename);
            }
            rename()
        })?;
        self.journal.finish()?;
        Ok(self.destination.join(MANIFEST))
    }
}
fn export_name(ordinal: usize, name: &str, protected: bool) -> String {
    if protected {
        return format!("{ordinal:05}.tdenc");
    }
    if valid_leaf(name) && name.len() <= 210 {
        format!("{ordinal:05}-{name}")
    } else {
        format!("{ordinal:05}-file")
    }
}

fn pack_skip_reason(error: &str) -> Option<SkipReason> {
    match error {
        "FILE_NOT_FOUND" => Some(SkipReason::Missing),
        "FILE_CHANGED" => Some(SkipReason::Changed),
        "EXPORT_SOURCE_UNVERIFIED" | "EXPECTED_REGULAR_FILE" => Some(SkipReason::Unverified),
        _ => None,
    }
}

fn pack_input(
    account: &AccountGuard,
    store: &Store,
    pack: &packs::OfflinePack,
    item: &packs::PackItem,
) -> Result<(File, Option<String>)> {
    if item.status != "ready"
        || item.file.file.encryption_state != "plain"
        || !crate::legacy_external::current_allows(store, &item.file.key)?
    {
        return Err("EXPORT_SOURCE_UNVERIFIED".into());
    }
    if uuid::Uuid::parse_str(&pack.id).is_err() {
        return Err("EXPORT_SOURCE_UNVERIFIED".into());
    }
    let name = crate::workspace::assets::file_name(&item.file);
    let parts = [
        "workspace",
        &account.owner.to_string(),
        "offline",
        &pack.id,
        &name,
    ];
    let path = parts
        .iter()
        .fold(account.root.clone(), |p, part| p.join(part));
    let input = pack_open(&account.root, &parts)?;
    if input.metadata().map_err(io_error)?.len() != item.file.file.size {
        return Err("FILE_CHANGED".into());
    }
    let digest = crate::external_files::export_digest(account, &path, &input)?;
    Ok((input, digest))
}

fn pack_source_io(error: std::io::Error) -> String {
    #[cfg(unix)]
    if error.raw_os_error() == Some(libc::ELOOP) {
        return "EXPORT_SOURCE_UNVERIFIED".into();
    }
    match error.kind() {
        std::io::ErrorKind::NotFound => "FILE_NOT_FOUND".into(),
        std::io::ErrorKind::NotADirectory => "EXPORT_SOURCE_UNVERIFIED".into(),
        _ => io_error(error),
    }
}

#[cfg(unix)]
fn pack_open(root: &Path, parts: &[&str]) -> Result<File> {
    use std::os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::OpenOptionsExt,
    };
    let mut directory = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(root)
        .map_err(pack_source_io)?;
    for (index, part) in parts.iter().enumerate() {
        let name = std::ffi::CString::new(*part).map_err(|_| "EXPORT_SOURCE_UNVERIFIED")?;
        let flags = libc::O_RDONLY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | if index + 1 == parts.len() {
                libc::O_NONBLOCK
            } else {
                libc::O_DIRECTORY
            };
        let descriptor = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags) };
        if descriptor < 0 {
            return Err(pack_source_io(std::io::Error::last_os_error()));
        }
        directory = unsafe { File::from_raw_fd(descriptor) };
    }
    if !directory.metadata().map_err(io_error)?.is_file() {
        return Err("EXPORT_SOURCE_UNVERIFIED".into());
    }
    Ok(directory)
}

#[cfg(not(unix))]
fn pack_open(root: &Path, parts: &[&str]) -> Result<File> {
    let mut path = root.to_path_buf();
    for (index, part) in parts.iter().enumerate() {
        path.push(part);
        let info = fs::symlink_metadata(&path).map_err(pack_source_io)?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if info.file_attributes() & 0x400 != 0 {
                return Err("EXPORT_SOURCE_UNVERIFIED".into());
            }
        }
        if index + 1 < parts.len() && !info.is_dir() {
            return Err("EXPORT_SOURCE_UNVERIFIED".into());
        }
    }
    regular_file(&path).map_err(|error| {
        if error == "LOCAL_IO: NotFound" {
            "FILE_NOT_FOUND".into()
        } else {
            error
        }
    })
}

fn export_pack(
    account: &AccountGuard,
    owner: &str,
    id: &str,
    destination: &Path,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<PathBuf> {
    let root = &account.root;
    let current = || {
        if cancelled.load(std::sync::atomic::Ordering::Acquire) {
            return Err("CANCELLED".into());
        }
        account.validate()
    };
    current()?;
    let store = Store::open(root, account.owner)?;
    let pack = packs::read_pack(&store, id)?;
    if pack.owner_id != owner
        || pack.files.is_empty()
        || pack.files.len() > MAX_FILES
        || pack.status == "expired"
        || pack
            .expires_at
            .is_some_and(|ts| ts <= crate::app_time::unix_millis())
    {
        return Err("PACK_UNAVAILABLE".into());
    }
    // Reserve only copies which can actually be exported. Preflight does not create
    // provenance and every source is reopened and rechecked before its actual copy.
    let required = pack.files.iter().try_fold(0u64, |total, item| {
        current()?;
        match pack_input(account, &store, &pack, item) {
            Ok(_) => total
                .checked_add(item.file.file.size)
                .ok_or_else(|| crate::error_codes::FILE_TOO_LARGE.to_string()),
            Err(error) if pack_skip_reason(&error).is_some() => Ok(total),
            Err(error) => Err(error),
        }
    })?;
    let directory = ExportDirectory::new(root, account.owner, destination, required)?;
    let mut files = Vec::with_capacity(pack.files.len());
    for (index, item) in pack.files.iter().enumerate() {
        current()?;
        let ordinal = index + 1;
        let source = pack_input(account, &store, &pack, item);
        current()?;
        let (input, prior_digest) = match source {
            Ok(input) => input,
            Err(error) => {
                let reason = pack_skip_reason(&error).ok_or(error)?;
                files.push(Entry::Skipped {
                    item: ordinal,
                    reason: Some(reason),
                });
                continue;
            }
        };
        let filename = export_name(ordinal, &item.file.file.name, false);
        let mut out = directory.journal.create(&directory.staging, &filename)?;
        let identity = crate::external_files::opened_stable_id(&out)?;
        let bytes = item.file.file.size;
        let outcome = copy_digest(input, &mut out, bytes, current).and_then(|digest| {
            if prior_digest
                .as_ref()
                .is_some_and(|prior| !prior.eq_ignore_ascii_case(&digest))
            {
                Err("FILE_CHANGED".into())
            } else {
                Ok(digest)
            }
        });
        current()?;
        match outcome {
            Ok(digest) => {
                out.sync_all().map_err(io_error)?;
                drop(out);
                files.push(Entry::Saved {
                    file: filename,
                    bytes,
                    sha256: digest,
                });
            }
            Err(error) => {
                let reason = pack_skip_reason(&error).ok_or(error)?;
                drop(out);
                directory
                    .journal
                    .discard(&directory.staging.join(&filename), &identity)?;
                files.push(Entry::Skipped {
                    item: ordinal,
                    reason: Some(reason),
                });
            }
        }
    }
    directory.publish(account, files, current)
}

#[tauri::command]
pub async fn cmd_verify_file_export(path: PathBuf) -> Result<Vec<VerifiedFile>> {
    tauri::async_runtime::spawn_blocking(move || verify_manifest(&path))
        .await
        .map_err(|_| "VERIFY_FAILED")?
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "lowercase")]
pub enum LocalItem {
    Text(String),
    Image(String),
    Location(PathBuf),
}

/// The selected manifest supplies the expected digest. Every open verifies the same bytes
/// it displays. Other formats are revealed only, so a manifest cannot launch an executable.
pub fn open_item(manifest_path: &Path, name: &str) -> Result<LocalItem> {
    let manifest = read_manifest(manifest_path)?;
    let (bytes, expected) = manifest
        .files
        .into_iter()
        .find_map(|entry| match entry {
            Entry::Saved {
                file,
                bytes,
                sha256,
            } if file == name => Some((bytes, sha256)),
            _ => None,
        })
        .ok_or("FILE_NOT_IN_MANIFEST")?;
    let path = manifest_path.parent().ok_or("INVALID_MANIFEST")?.join(name);
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let text =
        matches!(extension.as_str(), "txt" | "md" | "csv" | "json" | "log") && bytes <= 1024 * 1024;
    let image = matches!(extension.as_str(), "png" | "jpg" | "jpeg") && bytes <= 8 * 1024 * 1024;
    if text || image {
        let mut output = Vec::new();
        let digest = copy_digest(regular_file(&path)?, &mut output, bytes, || Ok(()))?;
        if !digest.eq_ignore_ascii_case(&expected) {
            return Err("FILE_CHANGED".into());
        }
        if text {
            return String::from_utf8(output)
                .map(LocalItem::Text)
                .map_err(|_| "UNSUPPORTED_TEXT_ENCODING".into());
        }
        let mime = if output.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if output.starts_with(&[0xff, 0xd8, 0xff]) {
            "image/jpeg"
        } else {
            return Ok(LocalItem::Location(path));
        };
        return Ok(LocalItem::Image(format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(output)
        )));
    }
    let digest = copy_digest(regular_file(&path)?, &mut std::io::sink(), bytes, || Ok(()))?;
    if !digest.eq_ignore_ascii_case(&expected) {
        return Err("FILE_CHANGED".into());
    }
    Ok(LocalItem::Location(path))
}

#[tauri::command]
pub async fn cmd_open_export_item(path: PathBuf, file: String) -> Result<LocalItem> {
    tauri::async_runtime::spawn_blocking(move || open_item(&path, &file))
        .await
        .map_err(|_| "VERIFY_FAILED")?
}

#[tauri::command]
pub async fn cmd_recover_local_file(
    app: tauri::AppHandle,
    source: PathBuf,
    destination: PathBuf,
    bundle: Option<PathBuf>,
    passphrase: String,
) -> Result<()> {
    let pass = Zeroizing::new(passphrase);
    let root = app.path().app_data_dir().map_err(io_error_string)?;
    tauri::async_runtime::spawn_blocking(move || {
        recover_local(
            &root,
            &source,
            &destination,
            bundle.as_deref(),
            pass.as_bytes(),
        )
    })
    .await
    .map_err(|_| "RECOVERY_FAILED")?
}

#[tauri::command]
pub async fn cmd_export_offline_pack(
    app: tauri::AppHandle,
    owner_id: String,
    pack_id: String,
    destination: PathBuf,
    id: Option<String>,
) -> Result<PathBuf> {
    let root = app.path().app_data_dir().map_err(io_error_string)?;
    let account = AccountGuard::open(&root, Some(&owner_id))?;
    let token = id
        .as_deref()
        .map(uuid::Uuid::parse_str)
        .transpose()
        .map_err(|_| "INVALID_EXPORT")?
        .unwrap_or_else(uuid::Uuid::new_v4);
    let jobs = app.state::<ExportJobs>();
    let job = RunningExport::start(&jobs, account.owner, token)?;
    let cancelled = job.cancelled.clone();
    tauri::async_runtime::spawn_blocking(move || {
        export_pack(&account, &owner_id, &pack_id, &destination, &cancelled)
    })
    .await
    .map_err(|_| "EXPORT_FAILED")?
}

fn io_error_string(e: tauri::Error) -> String {
    e.to_string()
}

#[derive(Default)]
pub struct ExportJobs(
    std::sync::Mutex<
        std::collections::HashMap<i64, (uuid::Uuid, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    >,
);

struct RunningExport<'a> {
    jobs: &'a ExportJobs,
    owner: i64,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl<'a> RunningExport<'a> {
    fn start(jobs: &'a ExportJobs, owner: i64, id: uuid::Uuid) -> Result<Self> {
        let mut live = jobs.0.lock().map_err(|_| "EXPORT_UNAVAILABLE")?;
        if live.contains_key(&owner) {
            return Err("EXPORT_BUSY".into());
        }
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        live.insert(owner, (id, cancelled.clone()));
        Ok(Self {
            jobs,
            owner,
            cancelled,
        })
    }
    fn check(&self, account: &AccountGuard) -> Result<()> {
        if self.cancelled.load(std::sync::atomic::Ordering::Acquire) {
            return Err("CANCELLED".into());
        }
        account.validate()
    }
}
impl Drop for RunningExport<'_> {
    fn drop(&mut self) {
        if let Ok(mut live) = self.jobs.0.lock() {
            live.remove(&self.owner);
        }
    }
}

#[tauri::command]
pub fn cmd_cancel_file_export(app: tauri::AppHandle, owner_id: String, id: String) -> Result<()> {
    let root = app.path().app_data_dir().map_err(io_error_string)?;
    let owner = AccountGuard::open(&root, Some(&owner_id))?.owner;
    let token = uuid::Uuid::parse_str(&id).map_err(|_| "INVALID_EXPORT")?;
    app.state::<ExportJobs>().cancel(owner, token)
}

impl ExportJobs {
    fn cancel(&self, owner: i64, token: uuid::Uuid) -> Result<()> {
        if let Some((expected, cancel)) =
            self.0.lock().map_err(|_| "EXPORT_UNAVAILABLE")?.get(&owner)
        {
            if expected == &token {
                cancel.store(true, std::sync::atomic::Ordering::Release);
            }
        }
        Ok(())
    }
}

#[derive(PartialEq, Eq)]
struct ObjectIdentity {
    media: String,
    bytes: u64,
    envelope: Option<Vec<u8>>,
    header_digest: Option<Vec<u8>>,
}

struct ExportObject<T> {
    identity: ObjectIdentity,
    payload: T,
}

struct StagedFile {
    path: PathBuf,
    output: File,
}

trait SelectionSource {
    type Payload;
    async fn resolve(
        &self,
        account: &AccountGuard,
        file: &crate::workspace::store::WorkspaceFile,
    ) -> Result<ExportObject<Self::Payload>>;
    async fn receive(
        &self,
        account: &AccountGuard,
        object: &ExportObject<Self::Payload>,
        stage: StagedFile,
        job: &RunningExport<'_>,
    ) -> Result<String>;
}

impl SelectionSource for tauri::AppHandle {
    type Payload = crate::workspace::assets::ExportMedia;
    async fn resolve(
        &self,
        account: &AccountGuard,
        file: &crate::workspace::store::WorkspaceFile,
    ) -> Result<ExportObject<Self::Payload>> {
        let payload = crate::workspace::assets::export_media(self, account, file).await?;
        let kind = if matches!(payload.media, grammers_client::types::Media::Photo(_)) {
            "photo"
        } else {
            "document"
        };
        let identity = ObjectIdentity {
            media: format!("{kind}:{}", payload.media_id),
            bytes: payload.size,
            envelope: payload
                .envelope
                .as_ref()
                .map(|record| record.file_uuid.clone()),
            header_digest: payload
                .envelope
                .as_ref()
                .and_then(|record| record.header_sha256.clone()),
        };
        Ok(ExportObject { identity, payload })
    }

    async fn receive(
        &self,
        account: &AccountGuard,
        object: &ExportObject<Self::Payload>,
        stage: StagedFile,
        job: &RunningExport<'_>,
    ) -> Result<String> {
        use crate::workspace::assets;
        assets::download_export(
            assets::DownloadSource {
                app: self,
                account,
                client: &object.payload.client,
            },
            &object.payload.media,
            object.identity.bytes,
            &stage.path,
            stage.output,
            || job.check(account).is_err(),
        )
        .await
    }
}

async fn download_export_entry(
    source: &impl SelectionSource,
    account: &AccountGuard,
    file: &crate::workspace::store::WorkspaceFile,
    dir: &ExportDirectory,
    ordinal: usize,
    job: &RunningExport<'_>,
) -> Result<Entry> {
    let object = source.resolve(account, file).await?;
    if object.identity.bytes > policy::MAX_CIPHERTEXT_SIZE {
        return Err("FILE_CHANGED".into());
    }
    job.check(account)?;
    let filename = export_name(ordinal, &file.file.name, object.identity.envelope.is_some());
    let path = dir.staging.join(&filename);
    let mut guard = PartialFileGuard::new(path.clone());
    let output = dir.journal.create(&dir.staging, &filename)?;
    let wire_digest = source
        .receive(
            account,
            &object,
            StagedFile {
                path: path.clone(),
                output,
            },
            job,
        )
        .await?;
    job.check(account)?;
    let latest = source.resolve(account, file).await?;
    if object.identity != latest.identity {
        return Err("FILE_CHANGED".into());
    }
    let identity = object.identity;
    let size = identity.bytes;
    let account_check = account.clone();
    let cancel = job.cancelled.clone();
    let digest = tauri::async_runtime::spawn_blocking(move || {
        let mut input = regular_file(&path)?;
        if let Some(uuid) = identity.envelope {
            // The active message identifies the original envelope even with a locked vault.
            let mut header = vec![0; policy::CORE_HEADER_SIZE];
            input.read_exact(&mut header).map_err(io_error)?;
            let core = CoreHeader::parse(&header).map_err(|e| e.to_string())?;
            if core.file_uuid.as_slice() != uuid {
                return Err("FILE_CHANGED".into());
            }
            header.resize(core.header_length as usize, 0);
            input
                .read_exact(&mut header[policy::CORE_HEADER_SIZE..])
                .map_err(io_error)?;
            if identity
                .header_digest
                .is_some_and(|digest| digest != Sha256::digest(&header).as_slice())
            {
                return Err("FILE_CHANGED".into());
            }
            use std::io::Seek;
            input.rewind().map_err(io_error)?;
        }
        copy_digest(input, &mut std::io::sink(), size, || {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return Err("CANCELLED".into());
            }
            account_check.validate()
        })
    })
    .await
    .map_err(|_| "VERIFICATION_FAILED")??;
    if digest != wire_digest {
        return Err("VERIFICATION_FAILED".into());
    }
    guard.disarm();
    Ok(Entry::Saved {
        file: filename,
        bytes: size,
        sha256: digest,
    })
}

#[derive(Clone, Copy)]
struct PersonalCopy<'a> {
    app: &'a tauri::AppHandle,
    plaintext_allowed: bool,
    prompt: Option<u64>,
}

#[cfg(desktop)]
async fn copy_multipart(
    options: PersonalCopy<'_>,
    account: &AccountGuard,
    file: &crate::workspace::store::WorkspaceFile,
    directory: &ExportDirectory,
    ordinal: usize,
) -> Result<Entry> {
    use crate::multipart::{download, Scope};
    let auth = directory
        .authorization
        .as_ref()
        .ok_or("MULTIPART_UNAVAILABLE")?;
    let app = options.app;
    let state = app.state::<crate::TelegramState>();
    let client = state.client.lock().await.clone().ok_or("NOT_CONNECTED")?;
    account.validate_client(&client).await?;
    let folder = file.file.folder_id;
    let peer = crate::commands::utils::resolve_peer(&client, folder, &state.peer_cache).await?;
    let scope = Scope {
        account,
        telegram: state.inner(),
        lookup: crate::commands::flood::Operation::Download,
        client: &client,
        peer: &peer,
        folder,
    };
    let id = i32::try_from(file.file.id).map_err(|_| "INVALID_SELECTION")?;
    let message = scope
        .messages(&[id])
        .await?
        .pop()
        .flatten()
        .ok_or("FILE_NOT_FOUND")?;
    let input = auth.resolve(&scope, &message, app).await?;
    if input.manifest.encrypted != (file.file.encryption_state != "plain") {
        return Err("FILE_CHANGED".into());
    }
    if input.manifest.encrypted && !options.plaintext_allowed {
        return Err("MULTIPART_PLAINTEXT_CONSENT_REQUIRED".into());
    }
    let filename = export_name(ordinal, &input.manifest.original_name, false);
    let bytes = input.manifest.total_plaintext_size;
    let sha256 = input.manifest.full_sha256.clone();
    crate::workspace::device_cache::ensure_free_space(&directory.staging, bytes)?;
    let output = directory.journal.create(&directory.staging, &filename)?;
    download::receive(app, &scope, input, auth, output, "").await?;
    // ExportDirectory reopens and verifies every saved file before committing
    // the directory. Any failed multipart input rolls back the entire stage.
    Ok(Entry::Saved {
        file: filename,
        bytes,
        sha256,
    })
}

#[tauri::command]
pub async fn cmd_export_selected_files(
    app: tauri::AppHandle,
    owner_id: String,
    id: String,
    keys: Vec<String>,
    destination: PathBuf,
    allow_plaintext_multipart: Option<bool>,
    prompt_token: Option<crate::crypto::prompt::PromptToken>,
) -> Result<PathBuf> {
    let root = app.path().app_data_dir().map_err(io_error_string)?;
    let account = AccountGuard::open(&root, Some(&owner_id))?;
    let jobs = app.state::<ExportJobs>();
    let token = uuid::Uuid::parse_str(&id).map_err(|_| "INVALID_EXPORT")?;
    let options = PersonalCopy {
        app: &app,
        plaintext_allowed: allow_plaintext_multipart.unwrap_or(false),
        prompt: prompt_token.map(|token| token.0),
    };
    export_selection(
        &app,
        account,
        &jobs,
        token,
        keys,
        &destination,
        Some(options),
    )
    .await
}

async fn export_selection(
    source: &impl SelectionSource,
    account: AccountGuard,
    jobs: &ExportJobs,
    id: uuid::Uuid,
    keys: Vec<String>,
    destination: &Path,
    options: Option<PersonalCopy<'_>>,
) -> Result<PathBuf> {
    if keys.is_empty()
        || keys.len() > MAX_FILES
        || keys.iter().collect::<HashSet<_>>().len() != keys.len()
    {
        return Err("INVALID_SELECTION".into());
    }
    let root = &account.root;
    let job = RunningExport::start(jobs, account.owner, id)?;
    let inputs = {
        let store = Store::open(root, account.owner)?;
        keys.iter()
            .map(|key| store.file(key))
            .collect::<Result<Vec<_>>>()?
    };
    let bytes = inputs
        .iter()
        .flatten()
        .try_fold(0u64, |sum, f| sum.checked_add(f.file.size))
        .ok_or(crate::error_codes::FILE_TOO_LARGE)?;
    let mut directory = ExportDirectory::new(root, account.owner, destination, bytes)?;
    #[cfg(desktop)]
    let mut registrations = Vec::new();
    #[cfg(desktop)]
    if inputs.iter().flatten().any(|f| f.file.is_multipart) {
        let options = options.ok_or("MULTIPART_UNAVAILABLE")?;
        let protected = inputs
            .iter()
            .flatten()
            .filter(|f| f.file.is_multipart && f.file.encryption_state != "plain")
            .count();
        if protected != 0 && !options.plaintext_allowed {
            return Err("MULTIPART_PLAINTEXT_CONSENT_REQUIRED".into());
        }
        if options.prompt.is_some() && protected != 1 {
            return Err("INVALID_SELECTION".into());
        }
        let cancel = job.cancelled.clone();
        directory.authorization = Some(crate::multipart::download::Authorization::new(
            options.app,
            protected != 0,
            options.prompt,
            move || {
                if cancel.load(std::sync::atomic::Ordering::Acquire) {
                    return Err("CANCELLED".into());
                }
                Ok(())
            },
        )?);
    }
    let mut entries = Vec::with_capacity(inputs.len());
    // The revocation watcher and the command must not each embed the full staging future.
    let stage = Box::pin(async {
        for (index, input) in inputs.iter().enumerate() {
            let ordinal = index + 1;
            job.check(&account)?;
            let mut entry = Entry::Skipped {
                item: ordinal,
                reason: Some(SkipReason::Missing),
            };
            if let Some(file) = input {
                #[cfg(desktop)]
                if file.file.is_multipart {
                    let entry = copy_multipart(
                        options.ok_or("MULTIPART_UNAVAILABLE")?,
                        &account,
                        file,
                        &directory,
                        ordinal,
                    )
                    .await?;
                    if let Entry::Saved { file, sha256, .. } = &entry {
                        registrations.push((directory.destination.join(file), sha256.clone()));
                    }
                    entries.push(entry);
                    continue;
                }
                let outcome =
                    download_export_entry(source, &account, file, &directory, ordinal, &job).await;
                job.check(&account)?;
                match outcome {
                    Ok(saved) => entry = saved,
                    Err(reason)
                        if reason.contains("STORAGE_UNAVAILABLE")
                            || reason.starts_with("LOCAL_IO") =>
                    {
                        return Err(reason)
                    }
                    Err(error) => {
                        let reason = if error.starts_with("FILE_CHANGED") {
                            SkipReason::Changed
                        } else if error.starts_with("FILE_NOT_FOUND") {
                            SkipReason::Missing
                        } else {
                            SkipReason::Unverified
                        };
                        entry = Entry::Skipped {
                            item: ordinal,
                            reason: Some(reason),
                        };
                    }
                }
            }
            entries.push(entry);
        }
        Ok::<(), String>(())
    });
    // A protected item can already be staged while a later ordinary item
    // stalls. Keep the whole selection revocable until publication.
    #[cfg(desktop)]
    let stage = async {
        if let Some(auth) = &directory.authorization {
            let options = options.ok_or("MULTIPART_UNAVAILABLE")?;
            return auth.watch(&account, options.app, stage).await;
        }
        stage.await
    };
    stage.await?;
    job.check(&account)?;
    let cancel = job.cancelled.clone();
    #[cfg(desktop)]
    let owner = account.clone();
    let manifest = tauri::async_runtime::spawn_blocking(move || {
        #[cfg(desktop)]
        let authorization = directory.authorization.clone();
        directory.publish(&account, entries, || {
            #[cfg(desktop)]
            if let Some(auth) = &authorization {
                auth.check()?;
            }
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return Err("CANCELLED".into());
            }
            account.validate()
        })
    })
    .await
    .map_err(|_| "EXPORT_FAILED")??;
    #[cfg(desktop)]
    for (path, digest) in registrations {
        crate::multipart::download::register(&owner, &path, digest).await;
    }
    Ok(manifest)
}

#[cfg(feature = "native-e2e")]
#[path = "native_e2e/file_export_source.rs"]
pub(crate) mod fixture;
