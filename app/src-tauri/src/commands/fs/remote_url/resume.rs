//! Partial URL downloads are private and bound to one owner, the exact
//! effective URL and an HTTP representation validator. Size alone is unsafe.
use super::{validated_remote_get, PartialFileGuard};
use crate::{vpn_optimizer::NetworkConfig, workspace::AccountGuard, TelegramState};
use reqwest::{header, Response, StatusCode, Url};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

const MAX_META: u64 = 65536;
static ACTIVE: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
struct Active(PathBuf);
impl Drop for Active {
    fn drop(&mut self) {
        ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

#[derive(Serialize, Deserialize)]
struct RemoteResumeMeta {
    owner: i64,
    url: String,
    etag: Option<String>,
    last_modified: Option<String>,
    total: Option<u64>,
}
impl RemoteResumeMeta {
    fn capture(owner: i64, url: &Url, response: &Response, total: Option<u64>) -> Self {
        let header = |name: header::HeaderName| {
            let values = response.headers().get_all(name);
            let mut iter = values.iter();
            let value = iter.next()?.to_str().ok()?;
            iter.next().is_none().then(|| value.to_owned())
        };
        Self {
            owner,
            url: url.as_str().into(),
            etag: header(header::ETAG),
            last_modified: header(header::LAST_MODIFIED),
            total,
        }
    }
    fn validator(&self) -> Option<&str> {
        // RFC 9110 forbids weak entity tags in If-Range.
        if let Some(etag) = &self.etag {
            return etag
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .filter(|s| s.bytes().all(|b| b == b'!' || (b'#'..=b'~').contains(&b)))
                .map(|_| etag.as_str());
        }
        self.last_modified
            .as_deref()
            .filter(|value| value.parse::<actix_web::http::header::HttpDate>().is_ok())
    }
}

fn private(meta: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
            return false;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    meta.is_file()
}
fn read_meta(path: &Path) -> Option<RemoteResumeMeta> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !private(&meta) || meta.len() > MAX_META {
        return None;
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
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    } // FILE_FLAG_OPEN_REPARSE_POINT
    let file = options.open(path).ok()?;
    if !private(&file.metadata().ok()?) {
        return None;
    }
    serde_json::from_reader(std::io::BufReader::new(file.take(MAX_META))).ok()
}

pub(super) struct Range<'a> {
    pub url: &'a str,
    pub start: u64,
    pub validator: &'a str,
}
fn range_total(response: &Response, start: u64) -> Option<u64> {
    let value = response
        .headers()
        .get(header::CONTENT_RANGE)?
        .to_str()
        .ok()?;
    let (span, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (first, last) = span.split_once('-')?;
    let total = total.parse::<u64>().ok()?;
    if first.parse::<u64>().ok()? != start
        || last.parse::<u64>().ok()?.checked_add(1)? != total
        || start >= total
        || response
            .content_length()
            .is_some_and(|length| length != total - start)
    {
        return None;
    }
    Some(total)
}

pub(super) struct Stage {
    pub path: PathBuf,
    meta_path: PathBuf,
    owner: i64,
    data_guard: PartialFileGuard,
    meta_guard: PartialFileGuard,
    can_resume: bool,
    _active: Active,
}
impl Stage {
    pub fn new(root: &Path, id: &str, owner: i64) -> Result<Self, String> {
        let path = crate::temp_artifacts::staging_file_path(root, "tg_drive_", id, ".tmp")?;
        let meta_path =
            crate::temp_artifacts::staging_file_path(root, "tg_drive_", id, ".tmp.meta.json")?;
        if !ACTIVE
            .lock()
            .map_err(|_| "URL staging unavailable")?
            .insert(path.clone())
        {
            return Err("This URL transfer is already running".into());
        }
        let active = Active(path.clone());
        if read_meta(&meta_path).is_some_and(|m| m.owner != owner) {
            return Err("URL transfer belongs to another account".into());
        }
        Ok(Self {
            data_guard: PartialFileGuard::new(path.clone()),
            meta_guard: PartialFileGuard::new(meta_path.clone()),
            _active: active,
            owner,
            path,
            meta_path,
            can_resume: false,
        })
    }

    pub async fn request(
        &self,
        initial: Url,
        network: &NetworkConfig,
        limit: u64,
    ) -> Result<(Url, Response, u64, Option<u64>), String> {
        let old = read_meta(&self.meta_path);
        let size = fs::symlink_metadata(&self.path)
            .ok()
            .filter(private)
            .map_or(0, |m| m.len());
        let range = old
            .as_ref()
            .filter(|m| {
                m.owner == self.owner
                    && m.url == initial.as_str()
                    && size > 0
                    && size < limit
                    && m.total.is_none_or(|n| size < n)
            })
            .and_then(|m| {
                Some(Range {
                    url: &m.url,
                    start: size,
                    validator: m.validator()?,
                })
            });
        let (mut url, mut response) =
            validated_remote_get(initial.clone(), range.as_ref(), network).await?;
        if let Some(range) = range {
            if response.status() == StatusCode::PARTIAL_CONTENT {
                let current = RemoteResumeMeta::capture(self.owner, &url, &response, None);
                if let Some(total) = range_total(&response, size) {
                    if current.url == range.url
                        && current.validator() == Some(range.validator)
                        && old
                            .as_ref()
                            .and_then(|m| m.total)
                            .is_none_or(|n| n == total)
                    {
                        return Ok((url, response, size, Some(total)));
                    }
                }
            }
            // A 200 is already a complete new representation. A broken 206
            // or a 416 needs a fresh, independently validated request.
            if response.status() != StatusCode::OK {
                drop(response);
                (url, response) = validated_remote_get(initial, None, network).await?;
            }
        }
        if response.status() != StatusCode::OK {
            return Err("Expected a complete HTTP response".into());
        }
        let total = response.content_length();
        Ok((url, response, 0, total))
    }

    pub async fn open(
        &mut self,
        url: &Url,
        response: &Response,
        total: Option<u64>,
        prefix: u64,
    ) -> Result<tokio::fs::File, String> {
        if response
            .headers()
            .get(header::CONTENT_ENCODING)
            .is_some_and(|v| v != "identity")
        {
            return Err("Expected an unencoded download".into());
        }
        let meta = RemoteResumeMeta::capture(self.owner, url, response, total);
        let bytes = serde_json::to_vec(&meta).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_META {
            return Err("Download validators exceed the supported size".into());
        }
        self.can_resume = meta.validator().is_some();
        let mut opts = tokio::fs::OpenOptions::new();
        if prefix == 0 {
            // Unlink first, never truncate a link or append to an old response.
            match tokio::fs::remove_file(&self.path).await {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
            opts.write(true).create_new(true);
        } else {
            opts.append(true);
        }
        #[cfg(unix)]
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        #[cfg(windows)]
        opts.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
        let file = opts.open(&self.path).await.map_err(|e| e.to_string())?;
        let opened = file.metadata().await.map_err(|e| e.to_string())?;
        if !private(&opened) || opened.len() != prefix {
            return Err("Remote staging file changed".into());
        }
        // Publish the validator before the first byte of the representation.
        crate::atomic_fs::write_private_atomic(&self.meta_path, &bytes)
            .map_err(|e| e.to_string())?;
        Ok(file)
    }

    /// Only a transport interruption with a usable validator survives. All
    /// other exits, including explicit cancellation, clean both files.
    pub fn interrupted(mut self, received: u64) {
        if self.can_resume && received > 0 {
            self.data_guard.disarm();
            self.meta_guard.disarm();
        }
    }
}

pub(super) async fn until_cancelled<T>(
    account: &AccountGuard,
    state: &TelegramState,
    id: &str,
    work: impl std::future::Future<Output = T>,
) -> Result<T, String> {
    tokio::pin!(work);
    loop {
        if state.cancelled_transfers.read().await.contains(id) {
            state.cancelled_transfers.write().await.remove(id);
            return Err("Transfer cancelled".into());
        }
        tokio::select! {
            result=&mut work => return Ok(result),
            _=tokio::time::sleep(std::time::Duration::from_millis(200))=> account.validate()?,
        }
    }
}
pub(crate) fn discard_interrupted_url(id: &str, account: &AccountGuard) -> Result<(), String> {
    if crate::temp_artifacts::validate_transfer_id(id).is_err() {
        return Ok(());
    }
    let root = crate::temp_artifacts::staging_root().map_err(|error| error.to_string())?;
    let path = crate::temp_artifacts::staging_file_path(&root, "tg_drive_", id, ".tmp")?;
    let meta = crate::temp_artifacts::staging_file_path(&root, "tg_drive_", id, ".tmp.meta.json")?;
    let paths = ACTIVE.lock().map_err(|_| "URL staging unavailable")?;
    // Running transfers own both guards. An inactive file without our
    // private metadata cannot safely be attributed to this account.
    if paths.contains(&path) || read_meta(&meta).is_none_or(|m| m.owner != account.owner) {
        return Ok(());
    }
    account.commit(|| {
        for p in [&path, &meta] {
            if let Err(e) = fs::remove_file(p) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    return Err(e.to_string());
                }
            }
        }
        Ok(())
    })
}

/// Hand the protected uploader a logical filename within private staging.
/// Never reuse an existing directory, or follow a planted directory link.
pub(super) struct Named {
    pub path: PathBuf,
    directory: PathBuf,
}
impl Named {
    pub(super) fn create(source: &Path, root: &Path, id: &str, name: &str) -> Result<Self, String> {
        let directory =
            crate::temp_artifacts::staging_file_path(root, "tg_drive_encrypted_", id, "")?;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&directory)
            .map_err(|e| format!("Failed to stage protected upload: {e}"))?;
        let path = directory.join(name);
        if let Err(e) = fs::rename(source, &path) {
            let _ = fs::remove_dir(&directory);
            return Err(format!("Failed to stage protected upload: {e}"));
        }
        Ok(Self { directory, path })
    }
}
impl Drop for Named {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(&self.directory);
    }
}
