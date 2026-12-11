use crate::client::{failed, invalid, Result};
use reqwest::blocking::Response;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use walkdir::WalkDir;

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn linked(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions and other reparse points can escape a directory too.
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    metadata.is_symlink()
}

pub(crate) fn sources(input: &Path, recursive: bool) -> Result<Vec<PathBuf>> {
    let bad = || invalid("Cannot read upload source");
    // Strip trailing slash/dot before checking the root for a symlink.
    let path: PathBuf = input.components().collect();
    let root = match path.file_name() {
        Some(name) => parent(&path).canonicalize().map_err(|_| bad())?.join(name),
        None => path.canonicalize().map_err(|_| bad())?,
    };
    let metadata = fs::symlink_metadata(&root).map_err(|_| bad())?;
    if linked(&metadata) {
        return Err(invalid("A link cannot be the upload source"));
    }
    if metadata.is_file() {
        return Ok(vec![root]);
    }
    if !metadata.is_dir() || !recursive {
        return Err(invalid("Use a regular file or --recursive for a directory"));
    }

    let mut files = Vec::new();
    let mut entries = WalkDir::new(root)
        .follow_links(false)
        .follow_root_links(false)
        .sort_by_file_name()
        .into_iter();
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|_| bad())?;
        let metadata = fs::symlink_metadata(entry.path()).map_err(|_| bad())?;
        if linked(&metadata) {
            if entry.file_type().is_dir() {
                entries.skip_current_dir();
            }
        } else if metadata.is_file() {
            files.push(entry.into_path());
        }
    }
    Ok(files)
}

// Re-check ancestors at open time. Replacing a scanned directory with a
// symlink between traversal and upload must not redirect the file read.
#[cfg(unix)]
fn open_nofollow(path: &Path) -> io::Result<File> {
    use rustix::fs::{open, openat, Mode, OFlags};
    use std::path::Component;
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let mut dir = open("/", flags | OFlags::DIRECTORY, Mode::empty())?;
    for component in parent(path).components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                dir = openat(dir, name, flags | OFlags::DIRECTORY, Mode::empty())?;
            }
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        }
    }
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    Ok(openat(dir, name, flags, Mode::empty())?.into())
}

#[cfg(windows)]
fn open_nofollow(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    // Hold directories without FILE_SHARE_DELETE until the leaf is open.
    // OPEN_REPARSE_POINT and BACKUP_SEMANTICS allow checking the handles.
    let mut lineage = Vec::new();
    let paths: Vec<_> = path.ancestors().collect();
    for part in paths.into_iter().rev() {
        let handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(1 | 2)
            .custom_flags(0x00200000 | 0x02000000)
            .open(part)?;
        if linked(&handle.metadata()?) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        lineage.push(handle);
    }
    lineage
        .pop()
        .ok_or_else(|| io::ErrorKind::InvalidInput.into())
}

pub(crate) fn open_regular(path: &Path) -> Result<File> {
    let file = open_nofollow(path).map_err(|_| invalid("Cannot safely open upload source"))?;
    if !file.metadata().is_ok_and(|m| m.is_file() && !linked(&m)) {
        return Err(invalid("Upload source is not a regular file"));
    }
    Ok(file)
}

pub(crate) fn reserve(dest: &Path) -> Result<NamedTempFile> {
    if dest.file_name().is_none() {
        return Err(invalid("Expected a new destination file"));
    }
    match dest.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Ok(_) => return Err(invalid("Download destination already exists")),
        Err(_) => return Err(invalid("Cannot inspect download destination")),
    }
    NamedTempFile::new_in(parent(dest))
        .map_err(|_| invalid("Cannot create a file in the destination directory"))
}

pub(crate) fn publish(
    mut response: Response,
    mut tmp: NamedTempFile,
    dest: &Path,
    id: i32,
    expected_digest: Option<&str>,
) -> Result<Value> {
    let expected = response.content_length();
    let mut bytes = 0u64;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let count = response
            .read(&mut buffer)
            .map_err(|_| failed("Incomplete download"))?;
        if count == 0 {
            break;
        }
        tmp.write_all(&buffer[..count])
            .map_err(|_| failed("Cannot write download"))?;
        hash.update(&buffer[..count]);
        bytes += count as u64;
    }
    if expected.is_some_and(|length| length != bytes) {
        return Err(failed("Incomplete download"));
    }
    let digest = format!("{:x}", hash.finalize());
    if expected_digest.is_some_and(|expected| expected != digest) {
        return Err(failed(
            "Download SHA-256 does not match the expected digest",
        ));
    }
    tmp.as_file()
        .sync_all()
        .map_err(|_| failed("Cannot flush download"))?;
    tmp.persist_noclobber(dest)
        .map_err(|_| invalid("Cannot publish download to a new file"))?;
    Ok(json!({"message_id":id,"bytes":bytes,"sha256":digest}))
}
