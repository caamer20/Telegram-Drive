//! Atomic replacement for mutable state. Exclusive download publication and
//! vault backup rotation have separate semantics.
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

// Construct only after create_new succeeds. Never unlink somebody else's
// temporary file, including after a successful rename.
struct Temporary(Option<PathBuf>);

impl Drop for Temporary {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

pub(crate) enum WriteStage {
    Save,
    Commit,
    #[cfg(unix)]
    SyncDirectory,
}

impl std::fmt::Display for WriteStage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Save => "save",
            Self::Commit => "commit",
            #[cfg(unix)]
            Self::SyncDirectory => "durably commit",
        })
    }
}

/// Return Err only if replacement failed. Once the file is visible, settings
/// must take effect: rolling back a password or withholding a rotated token
/// would leave credentials out of sync with the saved configuration.
pub(crate) fn write_private_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    match write_private_atomic_with_stage(path, bytes) {
        Ok(()) => Ok(()),
        #[cfg(unix)]
        Err((WriteStage::SyncDirectory, error)) => {
            log::warn!("Settings replaced but directory sync failed: {error}");
            Ok(())
        }
        Err((_, error)) => Err(error),
    }
}

/// Supporter receipts require confirmed durability before acknowledgement.
/// Preserve their separate save, commit and directory-sync errors.
pub(crate) fn write_private_atomic_with_stage(
    path: &Path,
    bytes: &[u8],
) -> Result<(), (WriteStage, io::Error)> {
    write_private_using(path, bytes, replace_file_atomic)
}

#[cfg(not(target_os = "windows"))]
pub(crate) use self::write_private_atomic as write_settings_atomic;

#[cfg(target_os = "windows")]
pub(crate) fn write_settings_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::{
        Foundation::ERROR_ACCESS_DENIED, Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
    };

    write_private_using(path, bytes, |source, destination| {
        // Prefer write-through. Windows can deny this rename while an ordinary
        // reader still holds the previous snapshot open.
        replace_file_atomic(source, destination).or_else(|error| {
            if error.raw_os_error() != Some(ERROR_ACCESS_DENIED as i32)
                || !fs::symlink_metadata(destination).is_ok_and(|m| {
                    m.is_file()
                        && !m.permissions().readonly()
                        && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
                })
            {
                return Err(error);
            }
            // Rust's Windows rename can use FileRenameInfoEx with POSIX
            // semantics. Existing readers retain the old file. Never unlink
            // or truncate the destination if the filesystem refuses the swap.
            fs::rename(source, destination)
        })
    })
    .map_err(|(_, error)| error)
}

fn write_private_using(
    path: &Path,
    bytes: &[u8],
    replace: fn(&Path, &Path) -> io::Result<()>,
) -> Result<(), (WriteStage, io::Error)> {
    let save = |error| (WriteStage::Save, error);
    let mut name = path
        .file_name()
        .ok_or_else(|| {
            save(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a file path",
            ))
        })?
        .to_os_string();
    name.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let temporary = path.with_file_name(name);
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary).map_err(save)?;
    let mut cleanup = Temporary(Some(temporary.clone()));
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    written.map_err(save)?;
    replace(&temporary, path).map_err(|error| (WriteStage::Commit, error))?;
    cleanup.0 = None;
    #[cfg(unix)]
    {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|error| (WriteStage::SyncDirectory, error))?;
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn replace_file_atomic(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::fs::rename(source, destination)
}

#[cfg(target_os = "windows")]
pub(crate) fn replace_file_atomic(source: &Path, destination: &Path) -> std::io::Result<()> {
    let source = windows_extended_path(source)?;
    let destination = windows_extended_path(destination)?;
    // SAFETY: Both buffers are NUL-terminated and live through the call.
    let result = unsafe {
        windows_sys::Win32::Storage::FileSystem::MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            windows_sys::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING
                | windows_sys::Win32::Storage::FileSystem::MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn windows_extended_path(path: &Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<u16> = std::path::absolute(path)?
        .as_os_str()
        .encode_wide()
        .collect();
    if path.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "NUL in path"));
    }
    const SLASH: u16 = b'\\' as u16;
    const QUESTION: u16 = b'?' as u16;
    let mut extended = if path.starts_with(&[SLASH, SLASH, QUESTION, SLASH]) {
        path
    } else if path.starts_with(&[SLASH, SLASH]) {
        "\\\\?\\UNC\\"
            .encode_utf16()
            .chain(path.into_iter().skip(2))
            .collect()
    } else {
        "\\\\?\\".encode_utf16().chain(path).collect()
    };
    extended.push(0);
    Ok(extended)
}
