//! Private interrupted downloads. A checkpoint is useful only for the same immutable
//! Telegram media and after hashing the retained bytes on disk again.
use crate::commands::{
    download_destination::{rename_without_replace, replace_download_file},
    fs::create_private_partial_file,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, SeekFrom, Write},
    path::{Path, PathBuf},
};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

const CHECKPOINT_INTERVAL: u64 = 2 * 1024 * 1024;
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub owner: i64,
    pub folder: Option<i64>,
    pub message: i64,
    pub media: String,
    pub bytes: u64,
    pub chunk: u32,
}

#[derive(Serialize, Deserialize)]
struct Checkpoint {
    version: u8,
    source: Source,
    offset: u64,
    digest: String,
}

#[derive(Clone)]
struct Paths {
    data: PathBuf,
    journal: PathBuf,
    next: PathBuf,
}
impl Paths {
    fn at(target: &Path) -> Result<Self> {
        let leaf = target
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("INVALID_PACK_PATH")?;
        let side = |suffix: &str| target.with_file_name(format!(".{leaf}.{suffix}"));
        Ok(Self {
            data: side("tdresume"),
            journal: side("tdcheckpoint"),
            next: side("tdcheckpoint-new"),
        })
    }
    fn clear(&self) -> Result<()> {
        for path in [&self.data, &self.journal, &self.next] {
            match fs::remove_file(path) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(storage(e)),
            }
        }
        Ok(())
    }
}

fn storage(e: std::io::Error) -> String {
    format!("STORAGE_UNAVAILABLE: {:?}", e.kind())
}

fn load(paths: &Paths) -> Option<Checkpoint> {
    let mut data = Vec::new();
    if !fs::symlink_metadata(&paths.journal).ok()?.is_file() {
        return None;
    }
    fs::File::open(&paths.journal)
        .ok()?
        .take(4097)
        .read_to_end(&mut data)
        .ok()?;
    if data.len() > 4096 {
        return None;
    }
    serde_json::from_slice(&data).ok()
}

fn write_checkpoint(paths: &Paths, checkpoint: &Checkpoint) -> Result<()> {
    let bytes = serde_json::to_vec(checkpoint).map_err(|_| "INVALID_CHECKPOINT")?;
    // A crash can leave only this unpublished, private sibling behind.
    match fs::remove_file(&paths.next) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(storage(e)),
    }
    let mut out = create_private_partial_file(&paths.next)?;
    out.write_all(&bytes).map_err(storage)?;
    out.sync_all().map_err(storage)?;
    drop(out);
    replace_download_file(&paths.next, &paths.journal).map_err(storage)
}

pub struct Download {
    source: Source,
    paths: Paths,
    output: tokio::fs::File,
    digest: Sha256,
    pub offset: u64,
    checkpoint_offset: u64,
}

impl Download {
    pub async fn begin(
        target: &Path,
        source: Source,
        current: &impl Fn() -> Result<()>,
    ) -> Result<Self> {
        if source.owner <= 0
            || source.chunk == 0
            || source.bytes > crate::crypto::policy::MAX_CIPHERTEXT_SIZE
        {
            return Err("INVALID_PACK_SOURCE".into());
        }
        current()?;
        let paths = Paths::at(target)?;
        if let Some(check) = load(&paths).filter(|j| {
            j.version == 1
                && j.source == source
                && j.offset <= source.bytes
                && j.offset % u64::from(source.chunk) == 0
        }) {
            if let Some((file, digest)) = Self::verify_prefix(&paths.data, &check, current).await? {
                return Ok(Self {
                    source,
                    paths,
                    output: file,
                    digest,
                    offset: check.offset,
                    checkpoint_offset: check.offset,
                });
            }
        }
        current()?;
        paths.clear()?;
        let file = tokio::fs::File::from_std(create_private_partial_file(&paths.data)?);
        Ok(Self {
            source,
            paths,
            output: file,
            digest: Sha256::new(),
            offset: 0,
            checkpoint_offset: 0,
        })
    }

    async fn verify_prefix(
        path: &Path,
        check: &Checkpoint,
        current: &impl Fn() -> Result<()>,
    ) -> Result<Option<(tokio::fs::File, Sha256)>> {
        if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() >= check.offset) {
            return Ok(None);
        }
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(0x0020_0000);
        }
        let opened = options.open(path).map_err(storage)?;
        let meta = opened.metadata().map_err(storage)?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Ok(None);
            }
        }
        if !meta.is_file() {
            return Ok(None);
        }
        let mut file = tokio::fs::File::from_std(opened);
        let mut digest = Sha256::new();
        let mut left = check.offset;
        let mut buffer = vec![0; 128 * 1024];
        while left > 0 {
            current()?;
            let count = left.min(buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..count])
                .await
                .map_err(storage)?;
            digest.update(&buffer[..count]);
            left -= count as u64;
        }
        if format!("{:x}", digest.clone().finalize()) != check.digest {
            return Ok(None);
        }
        current()?;
        file.set_len(check.offset).await.map_err(storage)?;
        file.seek(SeekFrom::Start(check.offset))
            .await
            .map_err(storage)?;
        Ok(Some((file, digest)))
    }

    pub async fn append(&mut self, bytes: &[u8]) -> Result<()> {
        let end = self
            .offset
            .checked_add(bytes.len() as u64)
            .ok_or("FILE_CHANGED")?;
        if end > self.source.bytes {
            return Err("FILE_CHANGED".into());
        }
        self.output.write_all(bytes).await.map_err(storage)?;
        self.digest.update(bytes);
        self.offset = end;
        if end - self.checkpoint_offset >= CHECKPOINT_INTERVAL
            && end % u64::from(self.source.chunk) == 0
        {
            self.output.sync_data().await.map_err(storage)?;
            let paths = self.paths.clone();
            let saved = Checkpoint {
                version: 1,
                source: self.source.clone(),
                offset: end,
                digest: format!("{:x}", self.digest.clone().finalize()),
            };
            tokio::task::spawn_blocking(move || write_checkpoint(&paths, &saved))
                .await
                .map_err(|_| "STORAGE_UNAVAILABLE: checkpoint interrupted")??;
            self.checkpoint_offset = end;
        }
        Ok(())
    }

    pub async fn finish(self, target: &Path, account: &super::AccountGuard) -> Result<()> {
        if self.offset != self.source.bytes {
            return Err("FILE_CHANGED: Incomplete download".into());
        }
        self.output.sync_all().await.map_err(storage)?;
        drop(self.output);
        let mut input = tokio::fs::File::open(&self.paths.data)
            .await
            .map_err(storage)?;
        let mut actual = Sha256::new();
        let mut buffer = vec![0; 128 * 1024];
        let mut read = 0u64;
        loop {
            account.validate()?;
            let n = input.read(&mut buffer).await.map_err(storage)?;
            if n == 0 {
                break;
            }
            read = read.checked_add(n as u64).ok_or("FILE_CHANGED")?;
            if read > self.offset {
                drop(input);
                self.paths.clear()?;
                return Err("FILE_CHANGED".into());
            }
            actual.update(&buffer[..n]);
        }
        drop(input);
        if read != self.offset || actual.finalize() != self.digest.finalize() {
            self.paths.clear()?;
            return Err("FILE_CHANGED: completed copy did not verify".into());
        }
        account.commit(|| match fs::symlink_metadata(target) {
            Ok(meta) if meta.is_file() => {
                replace_download_file(&self.paths.data, target).map_err(storage)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                rename_without_replace(&self.paths.data, target).map_err(storage)
            }
            _ => Err("STORAGE_UNAVAILABLE: invalid offline destination".into()),
        })?;
        let _ = fs::remove_file(self.paths.journal);
        Ok(())
    }
}

pub fn discard(target: &Path) -> Result<()> {
    Paths::at(target)?.clear()
}
