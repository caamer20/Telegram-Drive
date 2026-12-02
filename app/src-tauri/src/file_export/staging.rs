//! A restarted export may remove only files it created in its own unpublished directory.
use super::*;
use crate::external_files::{opened_stable_id, StableId};
use std::collections::HashMap;

const MARKER: &str = ".telegram-drive-exporting";
const JOURNAL_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Header {
    version: u8,
    id: uuid::Uuid,
    owner: i64,
    destination: String,
    nonce: uuid::Uuid,
}

#[derive(Serialize, Deserialize)]
struct Created {
    name_hash: String,
    identity: Option<StableId>,
}

fn name_hash(name: &std::ffi::OsStr) -> String {
    format!("{:x}", Sha256::digest(name.as_encoded_bytes()))
}

fn append<T: Serialize>(mut file: &File, record: &T) -> Result<()> {
    let mut bytes = serde_json::to_vec(record).map_err(|_| "EXPORT_JOURNAL_FAILED")?;
    bytes.push(b'\n');
    file.write_all(&bytes).map_err(io_error)?;
    file.sync_data().map_err(io_error)
}

fn directory(path: &Path) -> Result<bool> {
    let info = match fs::symlink_metadata(path) {
        Ok(info) => info,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(io_error(error)),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if info.file_attributes() & 0x400 != 0 {
            return Ok(false);
        }
    }
    Ok(info.is_dir())
}

fn registered_file(path: &Path, identity: &StableId) -> bool {
    regular_file(path)
        .and_then(|f| opened_stable_id(&f))
        .is_ok_and(|id| id == *identity)
}

// Move the name out of the user-visible staging namespace before inspecting it.
// A replacement is restored without overwriting, or retained in quarantine.
fn discard_registered(
    path: &Path,
    identity: &StableId,
    receipt: &Path,
    gate: Option<&Path>,
) -> Result<bool> {
    if !registered_file(path, identity) {
        return Ok(false);
    }
    #[cfg(feature = "native-e2e")]
    if let Some(root) = gate {
        let pause = root.join("pause-before-export-discard");
        if pause.is_file() {
            fs::write(
                root.join("export-discard-paused"),
                path.to_string_lossy().as_bytes(),
            )
            .map_err(io_error)?;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while pause.is_file() {
                if std::time::Instant::now() > deadline {
                    return Err("EXPORT_FIXTURE_TIMEOUT".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }
    #[cfg(not(feature = "native-e2e"))]
    let _ = gate;
    let parent = path.parent().ok_or("INVALID_DESTINATION")?;
    let quarantine = parent.join(format!(".discard-{}", uuid::Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let journal = options.open(receipt).map_err(io_error)?;
    if journal.metadata().map_err(io_error)?.len() > (JOURNAL_LIMIT - 512) as u64 {
        return Err("EXPORT_JOURNAL_LIMIT".into());
    }
    // Authorize cleanup of this exact inode at its quarantine name before moving it.
    append(
        &journal,
        &Created {
            name_hash: name_hash(quarantine.file_name().ok_or("INVALID_DESTINATION")?),
            identity: Some(identity.clone()),
        },
    )?;
    quarantine_remove(path, identity, &quarantine, gate)
}

#[cfg(unix)]
fn quarantine_remove(
    path: &Path,
    identity: &StableId,
    quarantine: &Path,
    gate: Option<&Path>,
) -> Result<bool> {
    use std::os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    };
    fn rename(
        from: &File,
        name: &std::ffi::CStr,
        to: &File,
        target: &std::ffi::CStr,
    ) -> Result<()> {
        #[cfg(target_os = "macos")]
        let result = unsafe {
            libc::renameatx_np(
                from.as_raw_fd(),
                name.as_ptr(),
                to.as_raw_fd(),
                target.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        #[cfg(target_os = "linux")]
        let result = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                from.as_raw_fd(),
                name.as_ptr(),
                to.as_raw_fd(),
                target.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            if result == 0 {
                Ok(())
            } else {
                Err(io_error(std::io::Error::last_os_error()))
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = (from, name, to, target);
            Err(io_error(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "Atomic cleanup rename is unavailable",
            )))
        }
    }
    let open_dir = |path: &Path| {
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)
            .map_err(io_error)
    };
    let parent = open_dir(path.parent().ok_or("INVALID_DESTINATION")?)?;
    let name = std::ffi::CString::new(path.file_name().ok_or("INVALID_DESTINATION")?.as_bytes())
        .map_err(|_| "INVALID_DESTINATION")?;
    let target = std::ffi::CString::new(
        quarantine
            .file_name()
            .ok_or("INVALID_DESTINATION")?
            .as_bytes(),
    )
    .map_err(|_| "INVALID_DESTINATION")?;
    rename(&parent, &name, &parent, &target)?;
    after_quarantine(gate, path, quarantine)?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            target.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    let matches = if fd >= 0 {
        let file = unsafe { File::from_raw_fd(fd) };
        opened_stable_id(&file).is_ok_and(|actual| actual == *identity)
    } else {
        false
    };
    if !matches {
        let _ = rename(&parent, &target, &parent, &name);
        return Ok(false);
    }
    if unsafe { libc::unlinkat(parent.as_raw_fd(), target.as_ptr(), 0) } != 0 {
        return Err(io_error(std::io::Error::last_os_error()));
    }
    Ok(true)
}

#[cfg(not(unix))]
fn quarantine_remove(
    path: &Path,
    identity: &StableId,
    quarantine: &Path,
    gate: Option<&Path>,
) -> Result<bool> {
    let moved = quarantine;
    rename_without_replace(path, moved).map_err(io_error)?;
    after_quarantine(gate, path, quarantine)?;
    if !registered_file(&moved, identity) {
        let _ = rename_without_replace(&moved, path);
        return Ok(false);
    }
    fs::remove_file(moved).map_err(io_error)?;
    Ok(true)
}

fn after_quarantine(gate: Option<&Path>, source: &Path, quarantine: &Path) -> Result<()> {
    #[cfg(feature = "native-e2e")]
    if let Some(root) = gate {
        let marker = source.file_name().is_some_and(|name| name == MARKER);
        let pause = if marker {
            "pause-after-marker-quarantine"
        } else {
            "pause-after-export-quarantine"
        };
        if root.join(pause).is_file() {
            fs::write(
                root.join("export-quarantine-paused"),
                quarantine.to_string_lossy().as_bytes(),
            )
            .map_err(io_error)?;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }
    let _ = (gate, source, quarantine);
    Ok(())
}

// The caller holds the destination lock. The receipt contains no user-provided cleanup paths.
fn cleanup(receipt: &Path, parent: &Path, destination: &str, owner: i64) -> Result<()> {
    match fs::symlink_metadata(receipt) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io_error(e)),
        Ok(_) => (),
    }
    let bytes = bounded_read(receipt, JOURNAL_LIMIT)?;
    // A process can exit in the middle of its final append. An unterminated record
    // never authorized writing bytes through a new handle.
    let mut lines = bytes
        .split_inclusive(|b| *b == b'\n')
        .filter(|line| line.ends_with(b"\n"));
    let first = lines.next().ok_or("EXPORT_JOURNAL_INCOMPLETE")?;
    let header: Header = serde_json::from_slice(first).map_err(|_| "EXPORT_JOURNAL_INCOMPLETE")?;
    if header.version != 1 || header.owner != owner || header.destination != destination {
        return Err("EXPORT_JOURNAL_MISMATCH".into());
    }
    let mut created = HashMap::new();
    for line in lines {
        let entry: Created =
            serde_json::from_slice(line).map_err(|_| "EXPORT_JOURNAL_INCOMPLETE")?;
        if let Some(id) = entry.identity {
            created.insert(entry.name_hash, id);
        }
    }
    let stage = parent.join(format!(".{}.exporting", header.id));
    let final_dir = parent.join(format!("Telegram Drive Export {}", header.id));
    let marker_hash = name_hash(MARKER.as_ref());
    let marker_id = created
        .get(&marker_hash)
        .ok_or("EXPORT_JOURNAL_INCOMPLETE")?;
    // Quarantine names are cleanup authority only when the receipt registers
    // the ORIGINAL marker inode there and that same open file contains its nonce.
    let marker_candidates = |dir: &Path| -> Result<Vec<PathBuf>> {
        if !directory(dir)? {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        for entry in fs::read_dir(dir).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name();
            let quarantine = name
                .to_str()
                .and_then(|n| n.strip_prefix(".discard-"))
                .is_some_and(|suffix| uuid::Uuid::parse_str(suffix).is_ok());
            if name != MARKER && !quarantine {
                continue;
            }
            if created.get(&name_hash(&name)) != Some(marker_id) {
                continue;
            }
            let file = match regular_file(&entry.path()) {
                Ok(file) => file,
                Err(error) if error == "LOCAL_IO: NotFound" || error == "EXPECTED_REGULAR_FILE" => {
                    continue
                }
                Err(error) => return Err(error),
            };
            if opened_stable_id(&file)? != *marker_id {
                continue;
            }
            let mut nonce = Vec::new();
            file.take(17).read_to_end(&mut nonce).map_err(io_error)?;
            if nonce == header.nonce.as_bytes() {
                found.push(entry.path());
            }
        }
        Ok(found)
    };
    let owned_files = |dir: &Path| -> Result<Vec<(PathBuf, StableId)>> {
        if !directory(dir)? {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        for entry in fs::read_dir(dir).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            if let Some(id) = created.get(&name_hash(&entry.file_name())) {
                let file = match regular_file(&entry.path()) {
                    Ok(file) => file,
                    Err(error)
                        if error == "LOCAL_IO: NotFound" || error == "EXPECTED_REGULAR_FILE" =>
                    {
                        continue
                    }
                    Err(error) => return Err(error),
                };
                if opened_stable_id(&file)? == *id {
                    found.push((entry.path(), id.clone()));
                }
            }
        }
        Ok(found)
    };
    let stage_markers = marker_candidates(&stage)?;
    let final_markers = marker_candidates(&final_dir)?;
    if !stage_markers.is_empty() {
        // Keep the nonce proof until every owned data file has been removed.
        for (path, identity) in owned_files(&stage)? {
            if identity == *marker_id {
                continue;
            }
            if !discard_registered(&path, &identity, receipt, None)? {
                return Err("EXPORT_OUTPUT_CHANGED".into());
            }
        }
        if owned_files(&stage)?
            .iter()
            .any(|(path, id)| id != marker_id || !stage_markers.contains(path))
        {
            return Err("EXPORT_CLEANUP_INCOMPLETE".into());
        }
        for path in stage_markers {
            let gate = if path.file_name().is_some_and(|n| n == MARKER) {
                receipt.parent().and_then(Path::parent)
            } else {
                None
            };
            if !discard_registered(&path, marker_id, receipt, gate)? {
                return Err("EXPORT_OUTPUT_CHANGED".into());
            }
        }
        // Leave anything the user added to this folder in place.
        match fs::remove_dir(&stage) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty => (),
            Err(e) => return Err(io_error(e)),
        }
    } else if !final_markers.is_empty() {
        // Publication is complete: remove only authenticated marker names;
        // never use the journal's saved-file entries as deletion authority here.
        for path in final_markers {
            let gate = if path.file_name().is_some_and(|n| n == MARKER) {
                receipt.parent().and_then(Path::parent)
            } else {
                None
            };
            if !discard_registered(&path, marker_id, receipt, gate)? {
                return Err("EXPORT_OUTPUT_CHANGED".into());
            }
        }
    } else if !owned_files(&stage)?.is_empty() || !owned_files(&final_dir)?.is_empty() {
        // A replaced/missing/corrupt proof must not silently discard the only
        // durable recovery record while owned bytes still remain.
        return Err("EXPORT_CLEANUP_INCOMPLETE".into());
    }
    fs::remove_file(receipt).map_err(io_error)
}

pub(super) struct Journal {
    _lock: File,
    receipt: PathBuf,
    writer: Option<File>,
    parent: PathBuf,
    header: Header,
}

impl Journal {
    pub(super) fn start(root: &Path, parent: &Path, owner: i64) -> Result<Self> {
        let folder = root.join("file-export-receipts");
        let mut dirs = fs::DirBuilder::new();
        dirs.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dirs.mode(0o700);
        }
        dirs.create(&folder).map_err(io_error)?;
        let destination = name_hash(parent.as_os_str());
        let mut options = fs::OpenOptions::new();
        options.create(true).read(true).write(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let lock = options
            .open(folder.join(format!("{destination}.lock")))
            .map_err(io_error)?;
        lock.try_lock().map_err(|_| "EXPORT_BUSY")?;
        let receipt = folder.join(format!("{destination}-{owner}.jsonl"));
        cleanup(&receipt, parent, &destination, owner)?;
        let header = Header {
            version: 1,
            id: uuid::Uuid::new_v4(),
            owner,
            destination,
            nonce: uuid::Uuid::new_v4(),
        };
        let writer = create_private_partial_file(&receipt)?;
        if let Err(error) = append(&writer, &header) {
            drop(writer);
            let _ = fs::remove_file(&receipt);
            return Err(error);
        }
        Ok(Self {
            _lock: lock,
            receipt,
            writer: Some(writer),
            parent: parent.to_owned(),
            header,
        })
    }

    pub(super) fn id(&self) -> uuid::Uuid {
        self.header.id
    }

    pub(super) fn create(&self, dir: &Path, name: &str) -> Result<File> {
        if !valid_leaf(name) {
            return Err("INVALID_EXPORT_FILENAME".into());
        }
        let hash = name_hash(name.as_ref());
        let writer = self.writer.as_ref().ok_or("EXPORT_JOURNAL_CLOSED")?;
        append(
            writer,
            &Created {
                name_hash: hash.clone(),
                identity: None,
            },
        )?;
        let path = dir.join(name);
        let file = create_private_partial_file(&path).map_err(|e| format!("LOCAL_IO: {e}"))?;
        let registered = opened_stable_id(&file).and_then(|id| {
            append(
                writer,
                &Created {
                    name_hash: hash,
                    identity: Some(id),
                },
            )
        });
        if let Err(error) = registered {
            drop(file);
            let _ = fs::remove_file(path);
            return Err(format!("LOCAL_IO: {error}"));
        }
        Ok(file)
    }

    // Never remove a replacement supplied by the user while a copy was in flight.
    pub(super) fn discard(&self, path: &Path, identity: &StableId) -> Result<()> {
        let root = self.receipt.parent().and_then(Path::parent);
        if discard_registered(path, identity, &self.receipt, root)? {
            Ok(())
        } else {
            Err("EXPORT_OUTPUT_CHANGED".into())
        }
    }

    pub(super) fn mark(&self, stage: &Path) -> Result<()> {
        let mut marker = self.create(stage, MARKER)?;
        marker
            .write_all(self.header.nonce.as_bytes())
            .map_err(io_error)?;
        marker.sync_all().map_err(io_error)
    }

    pub(super) fn finish(&mut self) -> Result<()> {
        drop(self.writer.take());
        cleanup(
            &self.receipt,
            &self.parent,
            &self.header.destination,
            self.header.owner,
        )
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        if self.writer.is_some() {
            let _ = self.finish();
        }
    }
}
