//! Native child-process fixtures for complete streaming-cache lifecycles.
use super::*;
use serde_json::{json, Value};
use std::{fs, time::Duration};

pub(super) fn slow_filesystem(cache: &Path) {
    let Some(root) = cache.parent() else { return };
    let hold = root.join("hold-eviction");
    if !hold.is_file() {
        return;
    }
    fs::write(root.join("eviction-started"), b"started").unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while hold.is_file() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub(crate) async fn evict(root: &Path) -> Result<Value, String> {
    let manager = Arc::new(TranscodeManager::new_with_max_cache_bytes(
        root.join("streaming"),
        1,
    ));
    let account = manager.account(Some("101"))?;
    let key = TranscodeKey {
        owner_id: account.owner,
        folder_id: 0,
        message_id: 1,
        quality: "360p".into(),
    };
    let (job, _) = manager.get_or_create_job(&key).await;
    let lease = job.lock().await.writer_lease();
    let hold = root.join("hold-eviction");
    fs::write(&hold, b"").map_err(|e| e.to_string())?;
    let worker = manager.clone();
    let run = tokio::spawn(async move {
        worker.evict_lru().await;
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while !root.join("eviction-started").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    let responsive = tokio::time::timeout(Duration::from_secs(2), manager.get_job_snapshot())
        .await
        .is_ok_and(|snapshot| snapshot.contains_key(&key.job_id()));
    fs::remove_file(&hold).map_err(|e| e.to_string())?;
    run.await.map_err(|e| e.to_string())?;
    let active = manager.original_path(&key.file_key());
    let hls = manager.hls_output_dir(&key.file_key(), &key.quality);
    let protected = active.is_file()
        && active.with_extension("mp4.part").is_file()
        && hls.join("segment_000.ts").is_file()
        && manager
            .cache_root
            .join("fmp4")
            .join(key.file_key())
            .is_dir();
    let freed = !manager.original_path("101_0_2").exists();
    drop(lease);
    manager.evict_lru().await;
    Ok(
        json!({"responsive":responsive,"protected":protected,"freed":freed,
        "released":!active.exists() && !hls.join("segment_000.ts").exists()}),
    )
}

pub(crate) async fn convert(root: &Path, real: bool) -> Result<Value, String> {
    let manager = TranscodeManager::new(root.join("streaming"));
    let account = manager.account(Some("101"))?;
    let input = manager.original_path("101_0_1");
    let output = manager.hls_output_dir("101_0_1", "360p");
    let frag = manager.cache_root.join("fmp4/101_0_1/output.mp4");
    let exe = if real {
        PathBuf::from("ffmpeg")
    } else {
        root.join(if cfg!(windows) {
            "ffmpeg-helper.exe"
        } else {
            "ffmpeg-helper"
        })
    };
    let (_tx, mut rx) = tokio::sync::oneshot::channel();
    run_transcode(
        &exe,
        HlsVariant {
            input_path: &input,
            output_dir: &output,
            quality: &QUALITY_PRESETS[0],
            duration_secs: None,
        },
        &mut rx,
        |_| {},
        &account,
    )
    .await?;
    crate::fmp4_remux::run_fmp4_remux(&exe, &input, &frag, &mut rx, |_| {}, &account).await?;
    Ok(json!({"hls":output.join("index.m3u8"),"fmp4":frag}))
}
