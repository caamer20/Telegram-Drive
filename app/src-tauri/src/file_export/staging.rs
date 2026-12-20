//! A restarted export may remove only files it created in its own unpublished directory.
use super::*;
use crate::external_files::{opened_directory_id, opened_stable_id, StableId};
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

impl Header {
    fn stage(&self, parent: &Path) -> PathBuf {
        // Only the separate signed-out recovery journal uses owner zero.
        // Keep its marker, plaintext and any cleanup quarantine out of both
        // full and incremental Folder Sync scans, even after process death.
        let suffix = if self.owner == 0 { ".td-sync-tmp" } else { "" };
        parent.join(format!(".{}.exporting{suffix}", self.id))
    }
}

#[derive(Serialize, Deserialize)]
struct Created {
    name_hash: String,
    identity: Option<StableId>,
    // Additive v1 extension: old readers still decode name_hash/identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    terminal: Option<Terminal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    directory_id: Option<StableId>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Terminal {
    Published,
    RolledBack,
}

struct Snapshot {
    header: Header,
    created: HashMap<String, StableId>,
    terminal: Option<Terminal>,
    directory_id: Option<StableId>,
}

// Only newline-terminated records authorized any subsequent filesystem work.
fn decode(bytes: &[u8]) -> Result<Option<Snapshot>> {
    let mut lines = bytes
        .split_inclusive(|b| *b == b'\n')
        .filter(|line| line.ends_with(b"\n"));
    let Some(first) = lines.next() else {
        return Ok(None);
    };
    let header: Header = serde_json::from_slice(first).map_err(|_| "EXPORT_JOURNAL_INCOMPLETE")?;
    if header.version != 1 {
        return Err("EXPORT_JOURNAL_MISMATCH".into());
    }
    let mut created = HashMap::new();
    let mut terminal = None;
    let mut directory_id = None;
    let marker_hash = name_hash(MARKER.as_ref());
    for line in lines {
        let entry: Created =
            serde_json::from_slice(line).map_err(|_| "EXPORT_JOURNAL_INCOMPLETE")?;
        if let Some(state) = entry.terminal {
            if entry.name_hash != marker_hash
                || entry.identity.is_some()
                || terminal.is_some_and(|previous| previous != state)
                || (state == Terminal::Published && !created.contains_key(&marker_hash))
            {
                return Err("EXPORT_JOURNAL_INCOMPLETE".into());
            }
            if state == Terminal::Published && entry.directory_id.is_some() {
                return Err("EXPORT_JOURNAL_INCOMPLETE".into());
            }
            if terminal.is_some() && directory_id != entry.directory_id {
                return Err("EXPORT_JOURNAL_INCOMPLETE".into());
            }
            directory_id = entry.directory_id;
            terminal = Some(state);
        } else if let Some(id) = entry.identity {
            // A terminal operation may journal only marker cleanup, never new payload.
            if terminal.is_some() && created.get(&marker_hash) != Some(&id) {
                return Err("EXPORT_JOURNAL_INCOMPLETE".into());
            }
            created.insert(entry.name_hash, id);
        }
    }
    Ok(Some(Snapshot {
        header,
        created,
        terminal,
        directory_id,
    }))
}

fn name_hash(name: &std::ffi::OsStr) -> String {
    format!("{:x}", Sha256::digest(name.as_encoded_bytes()))
}

// Windows append-only handles cannot truncate. Under the destination lock,
// reopen just for repair and require the same regular file and validated bytes.
// Keep the original append-only handle for the subsequent durable record.
#[cfg(windows)]
fn repair_handle(receipt: &Path, writer: &File, previous: &[u8]) -> Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    let mut repair = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(receipt)
        .map_err(io_error)?;
    let metadata = repair.metadata().map_err(io_error)?;
    if !metadata.is_file()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || metadata.len() != previous.len() as u64
        || opened_stable_id(&repair)? != opened_stable_id(writer)?
    {
        return Err("EXPORT_OUTPUT_CHANGED".into());
    }
    let mut current = Vec::new();
    Read::by_ref(&mut repair)
        .take(JOURNAL_LIMIT as u64 + 1)
        .read_to_end(&mut current)
        .map_err(io_error)?;
    if current != previous {
        return Err("EXPORT_OUTPUT_CHANGED".into());
    }
    Ok(repair)
}

fn append<T: Serialize>(file: &File, _receipt: &Path, record: &T) -> Result<()> {
    use std::io::{Seek, SeekFrom};
    let mut bytes = serde_json::to_vec(record).map_err(|_| "EXPORT_JOURNAL_FAILED")?;
    bytes.push(b'\n');
    let mut io = file.try_clone().map_err(io_error)?;
    let mut length = io.metadata().map_err(io_error)?.len();
    if length > JOURNAL_LIMIT as u64 {
        return Err("EXPORT_JOURNAL_LIMIT".into());
    }
    if length != 0 {
        io.seek(SeekFrom::End(-1)).map_err(io_error)?;
        let mut last = [0];
        io.read_exact(&mut last).map_err(io_error)?;
        if last[0] != b'\n' {
            io.seek(SeekFrom::Start(0)).map_err(io_error)?;
            let mut previous = Vec::new();
            Read::by_ref(&mut io)
                .take(JOURNAL_LIMIT as u64 + 1)
                .read_to_end(&mut previous)
                .map_err(io_error)?;
            // Validate the complete prefix before changing anything. Completed
            // malformed records are never repaired or silently discarded.
            if decode(&previous)?.is_none() {
                return Err("EXPORT_JOURNAL_INCOMPLETE".into());
            }
            length = previous
                .iter()
                .rposition(|b| *b == b'\n')
                .map(|n| n as u64 + 1)
                .ok_or("EXPORT_JOURNAL_INCOMPLETE")?;
            #[cfg(windows)]
            let repair = repair_handle(_receipt, &io, &previous)?;
            #[cfg(not(windows))]
            let repair = &io;
            repair.set_len(length).map_err(io_error)?;
            repair.sync_data().map_err(io_error)?;
        }
    }
    if length + bytes.len() as u64 > JOURNAL_LIMIT as u64 {
        return Err("EXPORT_JOURNAL_LIMIT".into());
    }
    // Every receipt handle is opened O_APPEND; reads/seeks cannot redirect writes.
    io.write_all(&bytes).map_err(io_error)?;
    io.sync_data().map_err(io_error)
}

fn receipt_append(receipt: &Path, record: &impl Serialize) -> Result<()> {
    let mut options = fs::OpenOptions::new();
    options.read(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    append(&options.open(receipt).map_err(io_error)?, receipt, record)
}

fn complete_receipt(receipt: &Path) -> Result<()> {
    #[cfg(feature = "native-e2e")]
    if let Some(root) = receipt.parent().and_then(Path::parent) {
        fixture_pause(
            root,
            "pause-before-export-receipt-unlink",
            "export-receipt-unlink-paused",
            receipt,
        )?;
        if root.join("fail-export-receipt-unlink").is_file() {
            return Err("LOCAL_IO: PermissionDenied (receipt fixture)".into());
        }
    }
    fs::remove_file(receipt).map_err(io_error)?;
    #[cfg(unix)]
    open_directory(receipt.parent().ok_or("INVALID_DESTINATION")?)?
        .sync_all()
        .map_err(io_error)?;
    Ok(())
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
    // This exact inode's quarantine intent is durable before the move.
    receipt_append(
        receipt,
        &Created {
            name_hash: name_hash(quarantine.file_name().ok_or("INVALID_DESTINATION")?),
            identity: Some(identity.clone()),
            terminal: None,
            directory_id: None,
        },
    )?;
    quarantine_remove(path, identity, &quarantine, gate)
}

#[cfg(unix)]
fn atomic_rename_at(
    from: &File,
    name: &std::ffi::CStr,
    to: &File,
    target: &std::ffi::CStr,
) -> Result<()> {
    use std::os::fd::AsRawFd;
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
    atomic_rename_at(&parent, &name, &parent, &target)?;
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
        let _ = atomic_rename_at(&parent, &target, &parent, &name);
        return Ok(false);
    }
    if unsafe { libc::unlinkat(parent.as_raw_fd(), target.as_ptr(), 0) } != 0 {
        return Err(io_error(std::io::Error::last_os_error()));
    }
    parent.sync_all().map_err(io_error)?;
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
    if !registered_file(moved, identity) {
        let _ = rename_without_replace(moved, path);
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

#[cfg(feature = "native-e2e")]
fn fixture_pause(root: &Path, flag: &str, marker: &str, value: &Path) -> Result<()> {
    if root.join(flag).is_file() {
        fs::write(root.join(marker), value.to_string_lossy().as_bytes()).map_err(io_error)?;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    Ok(())
}

fn open_directory(path: &Path) -> Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0200_0000 | 0x0020_0000);
    }
    options.open(path).map_err(io_error)
}

fn matching_directory(path: &Path, id: &StableId) -> Result<bool> {
    if !directory(path)? {
        return Ok(false);
    }
    match open_directory(path) {
        Ok(file) => Ok(opened_directory_id(&file)? == *id),
        Err(error) if error == "LOCAL_IO: NotFound" => Ok(false),
        Err(error) => Err(error),
    }
}

// The terminal rollback record binds this cleanup target to the ORIGINAL
// directory inode. The same no-replace quarantine primitive protects a swapped
// path; rmdir's empty-directory requirement protects any raced-in user additions.
fn rollback_directory(
    stage: &Path,
    target: &Path,
    identity: &StableId,
    receipt: &Path,
) -> Result<()> {
    let parent_path = stage.parent().ok_or("INVALID_DESTINATION")?;
    let parent = open_directory(parent_path)?;
    let move_path = |source: &Path, destination: &Path| -> Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let source =
                std::ffi::CString::new(source.file_name().ok_or("INVALID_DESTINATION")?.as_bytes())
                    .map_err(|_| "INVALID_DESTINATION")?;
            let destination = std::ffi::CString::new(
                destination
                    .file_name()
                    .ok_or("INVALID_DESTINATION")?
                    .as_bytes(),
            )
            .map_err(|_| "INVALID_DESTINATION")?;
            atomic_rename_at(&parent, &source, &parent, &destination)
        }
        #[cfg(not(unix))]
        {
            rename_without_replace(source, destination).map_err(io_error)
        }
    };
    let mut moved = false;
    if matching_directory(stage, identity)? {
        #[cfg(feature = "native-e2e")]
        if let Some(root) = receipt.parent().and_then(Path::parent) {
            fixture_pause(
                root,
                "pause-before-export-directory-quarantine",
                "export-directory-paused",
                stage,
            )?;
        }
        move_path(stage, target)?;
        moved = true;
    }
    if !matching_directory(target, identity)? {
        if moved {
            let _ = move_path(target, stage);
        }
        #[cfg(unix)]
        parent.sync_all().map_err(io_error)?;
        return Ok(());
    }
    let removed = {
        #[cfg(unix)]
        {
            use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
            let name =
                std::ffi::CString::new(target.file_name().ok_or("INVALID_DESTINATION")?.as_bytes())
                    .map_err(|_| "INVALID_DESTINATION")?;
            if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) } == 0
            {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        }
        #[cfg(not(unix))]
        {
            fs::remove_dir(target)
        }
    };
    match removed {
        Ok(()) => (),
        Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
            let _ = move_path(target, stage); // A replacement is never overwritten.
        }
        Err(error) => return Err(io_error(error)),
    }
    #[cfg(unix)]
    parent.sync_all().map_err(io_error)?;
    drop(parent);
    let _ = receipt;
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
    let Some(snapshot) = decode(&bytes)? else {
        // No complete header means preparation never authorized external writes.
        // Retire only the private receipt; do not infer or touch any user path.
        return complete_receipt(receipt);
    };
    let Snapshot {
        header,
        created,
        mut terminal,
        mut directory_id,
    } = snapshot;
    if header.owner != owner || header.destination != destination {
        return Err("EXPORT_JOURNAL_MISMATCH".into());
    }
    let stage = header.stage(parent);
    let final_dir = parent.join(format!("Telegram Drive Export {}", header.id));
    let marker_hash = name_hash(MARKER.as_ref());
    let marker_id = created.get(&marker_hash);
    // Quarantine names are cleanup authority only when the receipt registers
    // the ORIGINAL marker inode there and that same open file contains its nonce.
    let marker_candidates = |dir: &Path| -> Result<Vec<PathBuf>> {
        if !directory(dir)? {
            return Ok(Vec::new());
        }
        let Some(marker_id) = marker_id else {
            return Ok(Vec::new());
        };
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
    let payload_registered = created
        .iter()
        .any(|(hash, id)| hash != &marker_hash && Some(id) != marker_id);
    if terminal.is_none() {
        let state = if !stage_markers.is_empty() {
            directory_id = Some(opened_directory_id(&open_directory(&stage)?)?);
            // The rollback boundary is all registered data gone, with the nonce
            // proof still in place. Unknown and replaced paths are never removed.
            for (path, identity) in owned_files(&stage)? {
                if Some(&identity) == marker_id {
                    continue;
                }
                if !discard_registered(&path, &identity, receipt, None)? {
                    return Err("EXPORT_OUTPUT_CHANGED".into());
                }
            }
            if owned_files(&stage)?
                .iter()
                .any(|(path, id)| Some(id) != marker_id || !stage_markers.contains(path))
            {
                return Err("EXPORT_CLEANUP_INCOMPLETE".into());
            }
            Terminal::RolledBack
        } else if !final_markers.is_empty() {
            Terminal::Published
        } else {
            let stage_owned = owned_files(&stage)?;
            let final_owned = owned_files(&final_dir)?;
            if !payload_registered || (stage_owned.is_empty() && final_owned.is_empty()) {
                // Header/intent/empty-marker preparation has no registered payload.
                // Keep unproven external paths and allow a fresh export.
                Terminal::RolledBack
            } else {
                // Prior v1 receipts had no terminal record. A final manifest still
                // bound to its original registered inode proves published output;
                // recognizing it grants NO authority to delete published payload.
                let manifest = final_dir.join(MANIFEST);
                let manifest_id = created.get(&name_hash(MANIFEST.as_ref()));
                let legacy_published = stage_owned.is_empty()
                    && marker_id.is_some()
                    && manifest_id.is_some_and(|id| registered_file(&manifest, id))
                    && verify_manifest(&manifest)?
                        .iter()
                        .all(|row| matches!(row.status, "verified" | "skipped"));
                if legacy_published {
                    Terminal::Published
                } else {
                    return Err("EXPORT_CLEANUP_INCOMPLETE".into());
                }
            }
        };
        #[cfg(unix)]
        open_directory(parent)?.sync_all().map_err(io_error)?;
        receipt_append(
            receipt,
            &Created {
                name_hash: marker_hash.clone(),
                identity: None,
                terminal: Some(state),
                directory_id: directory_id.clone(),
            },
        )?;
        terminal = Some(state);
    }
    let (dir, markers) = if terminal == Some(Terminal::Published) {
        (&final_dir, final_markers)
    } else {
        (&stage, stage_markers)
    };
    if let Some(marker_id) = marker_id {
        // A copied nonce or a replaced known marker name is not proof. Preserve it
        // and retain the terminal receipt, unless this was payload-free preparation.
        if (payload_registered || terminal == Some(Terminal::Published)) && directory(dir)? {
            for entry in fs::read_dir(dir).map_err(io_error)? {
                let entry = entry.map_err(io_error)?;
                if created.get(&name_hash(&entry.file_name())) == Some(marker_id)
                    && !markers.contains(&entry.path())
                {
                    return Err("EXPORT_CLEANUP_INCOMPLETE".into());
                }
            }
        }
        for path in markers {
            let gate = if path.file_name().is_some_and(|n| n == MARKER) {
                receipt.parent().and_then(Path::parent)
            } else {
                None
            };
            if !discard_registered(&path, marker_id, receipt, gate)? {
                return Err("EXPORT_OUTPUT_CHANGED".into());
            }
        }
    }
    if terminal == Some(Terminal::RolledBack) {
        #[cfg(feature = "native-e2e")]
        if let Some(root) = receipt.parent().and_then(Path::parent) {
            fixture_pause(
                root,
                "pause-before-export-receipt-unlink",
                "export-receipt-unlink-paused",
                receipt,
            )?;
        }
        if let Some(id) = directory_id {
            rollback_directory(
                &stage,
                &parent.join(format!(".{}.removing", header.id)),
                &id,
                receipt,
            )?;
        }
        // Legacy/preparation receipts without a durable directory identity cannot
        // authorize deleting a markerless directory. Preserve it without blocking.
    }
    complete_receipt(receipt)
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
        let mut options = fs::OpenOptions::new();
        options.read(true).append(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let writer = options.open(&receipt).map_err(io_error)?;
        append(&writer, &receipt, &header)?;
        #[cfg(unix)]
        open_directory(&folder)?.sync_all().map_err(io_error)?;
        #[cfg(feature = "native-e2e")]
        fixture_pause(
            root,
            "pause-export-header",
            "export-header-paused",
            &receipt,
        )?;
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

    pub(super) fn create_stage(&self) -> Result<PathBuf> {
        let stage = self.header.stage(&self.parent);
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&stage).map_err(io_error)?;
        self.mark(&stage)?;
        Ok(stage)
    }

    pub(super) fn create(&self, dir: &Path, name: &str) -> Result<File> {
        if !valid_leaf(name) {
            return Err("INVALID_EXPORT_FILENAME".into());
        }
        let hash = name_hash(name.as_ref());
        let writer = self.writer.as_ref().ok_or("EXPORT_JOURNAL_CLOSED")?;
        append(
            writer,
            &self.receipt,
            &Created {
                name_hash: hash.clone(),
                identity: None,
                terminal: None,
                directory_id: None,
            },
        )?;
        #[cfg(feature = "native-e2e")]
        if name == MARKER {
            if let Some(root) = self.receipt.parent().and_then(Path::parent) {
                fixture_pause(
                    root,
                    "pause-export-marker-intent",
                    "export-marker-intent-paused",
                    &self.receipt,
                )?;
            }
        }
        let path = dir.join(name);
        let file = create_private_partial_file(&path).map_err(|e| format!("LOCAL_IO: {e}"))?;
        let registered = opened_stable_id(&file).and_then(|id| {
            append(
                writer,
                &self.receipt,
                &Created {
                    name_hash: hash,
                    identity: Some(id),
                    terminal: None,
                    directory_id: None,
                },
            )
        });
        if let Err(error) = registered {
            // A failed registration grants no deletion authority: keep an
            // unproven or concurrently replaced path for the user.
            drop(file);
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

    fn mark(&self, stage: &Path) -> Result<()> {
        let mut marker = self.create(stage, MARKER)?;
        #[cfg(feature = "native-e2e")]
        if let Some(root) = self.receipt.parent().and_then(Path::parent) {
            fixture_pause(
                root,
                "pause-export-empty-marker",
                "export-empty-marker-paused",
                &self.receipt,
            )?;
        }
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
