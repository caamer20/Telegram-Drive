use super::*;
use crate::workspace::pack_resume::{Download, Source};
use std::io::{Read, Seek, SeekFrom};

/// The file is the synthetic remote transport. Record the actual byte range it served.
pub(super) async fn run(root: &Path, request: &Value) -> Result<Value, String> {
    let owner = text(request, "owner")?;
    let account = AccountGuard::open(root, Some(owner))?;
    let mut source = std::fs::File::open(child(root, text(request, "source")?)?).map_err(error)?;
    let target = child(root, text(request, "target")?)?;
    let total = source.metadata().map_err(error)?.len();
    let chunk = 128 * 1024u32;
    let identity = Source {
        owner: account.owner,
        folder: Some(7),
        message: 42,
        media: text(request, "identity")?.into(),
        bytes: total,
        chunk,
    };
    let mut session = Download::begin(&target, identity, &|| account.validate()).await?;
    source
        .seek(SeekFrom::Start(session.offset))
        .map_err(error)?;
    let range_start = session.offset;
    let mut buffer = vec![0; chunk as usize];
    let limit = request["stopAfter"].as_u64().unwrap_or(u64::MAX);
    while session.offset < total && session.offset < limit {
        let n = source.read(&mut buffer).map_err(error)?;
        if n == 0 {
            return Err("FIXTURE_TRUNCATED".into());
        }
        session.append(&buffer[..n]).await?;
    }
    let end = session.offset;
    if end == total {
        session.finish(&target, &account).await?;
    }
    Ok(json!({"start":range_start,"bytesRead":end-range_start,"end":end}))
}
