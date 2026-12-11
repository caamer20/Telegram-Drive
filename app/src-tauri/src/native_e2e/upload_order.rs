//! The driver publishes via the production request builder and receipt parser.
//! Its only network peer is a loopback fixture that sends Telegram TL updates.
use super::{error, text, Driver};
use crate::{
    scheduled_publication::Receipts,
    transfer_engine::{apply_failure, commit_result},
    workspace::AccountGuard,
};
use grammers_session::updates::UpdatesLike;
use grammers_tl_types::{self as tl, Deserializable, Identifiable, Serializable};
use serde_json::Value;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn delivered(request: &Value, key: &str) -> Result<Option<UpdatesLike>, String> {
    let Some(wire) = request.get(key) else {
        return Ok(None);
    };
    let wire = serde_json::from_value::<Vec<u8>>(wire.clone()).map_err(error)?;
    tl::enums::Updates::from_bytes(&wire)
        .map(UpdatesLike::Updates)
        .map(Some)
        .map_err(error)
}

pub(super) async fn publish(driver: &mut Driver, request: &Value) -> Result<Value, String> {
    let account = AccountGuard::open(&driver.root, None)?;
    let state = driver.transfer_retry()?;
    let id = text(request, "id")?;
    let mut job = state.jobs.get(id).cloned().ok_or("Missing upload")?;
    if job.owner_id.as_deref() != Some(&account.owner.to_string()) || !state.active.contains_key(id)
    {
        return Err("Upload is not claimed by this fixture account".into());
    }
    let port = request["port"]
        .as_u64()
        .and_then(|v| u16::try_from(v).ok())
        .ok_or("Invalid fixture port")?;
    let peer = tl::types::InputPeerChannel {
        channel_id: job.folder_id.ok_or("Missing fixture channel")?,
        access_hash: 1,
    }
    .into();
    let random_id = job
        .publication_random_id
        .ok_or("Missing publication ID")?
        .get();
    let file = grammers_client::types::media::Uploaded {
        raw: tl::types::InputFile {
            id: request["fileId"].as_i64().unwrap_or(1),
            parts: 1,
            name: job.filename.clone(),
            md5_checksum: String::new(),
        }
        .into(),
    };
    let video = request["video"].as_bool().unwrap_or(false);
    let document = crate::upload_publication::document(
        file,
        video.then_some((
            "video/mp4",
            grammers_client::types::Attribute::Video {
                round_message: false,
                supports_streaming: true,
                duration: std::time::Duration::from_secs(10),
                w: 320,
                h: 240,
            },
        )),
    );
    let caption = if video {
        job.filename.clone()
    } else if request["protected"].as_bool() == Some(true) {
        "TDENC2 fixture".into()
    } else {
        String::new()
    };
    let hub = Arc::new(Receipts::default());
    let feed = hub.connect();
    let early = delivered(request, "early")?;
    let late = delivered(request, "late")?;
    let (arrived, signal) = tokio::sync::oneshot::channel();
    // The wire and delivery futures are nested in task-local, join and timeout
    // wrappers. Those wrappers only need to carry a pinned reference to each.
    let operation = async {
        if let Some(update) = early {
            feed.observe(update);
        }
        crate::upload_publication::publish_with(
            random_id,
            peer,
            document.into(),
            caption,
            |rpc| async move {
                let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .map_err(error)?;
                socket.write_all(&rpc.to_bytes()).await.map_err(error)?;
                socket.shutdown().await.map_err(error)?;
                let mut reply = Vec::new();
                socket
                    .take(4096)
                    .read_to_end(&mut reply)
                    .await
                    .map_err(error)?;
                if reply.is_empty() {
                    return Err("connection reset before upload acknowledgement".into());
                }
                if reply.starts_with(&tl::types::RpcError::CONSTRUCTOR_ID.to_le_bytes()) {
                    return Err(tl::types::RpcError::from_bytes(&reply[4..])
                        .map_err(error)?
                        .error_message);
                }
                let _ = arrived.send(());
                tl::enums::Updates::from_bytes(&reply).map_err(error)
            },
        )
        .await
    };
    let events = async {
        if signal.await.is_ok() {
            // Closing/replacing the connection invalidates delayed updates from it.
            let _replacement = request["replaceConnection"]
                .as_bool()
                .unwrap_or(false)
                .then(|| hub.connect());
            if let Some(update) = late {
                feed.observe(update);
            }
        }
    };
    tokio::pin!(operation, events);
    let operation = crate::upload_publication::with_upload_id(
        account.owner,
        job.publication_random_id.ok_or("Missing publication ID")?,
        job.publication_replay,
        operation,
    );
    let operation = crate::upload_publication::capture_proof(operation);
    let drive = async { tokio::join!(biased; hub.with_strict_order(operation), events) };
    let ((result, proof), ()) = tokio::time::timeout(std::time::Duration::from_secs(10), drive)
        .await
        .map_err(|_| "Fixture timed out waiting for the original or replacement connection")?;
    match result {
        Ok(receipt) => {
            job.apply_success(&receipt.to_string());
            job.publication_proof = proof.filter(|proof| Some(proof.message_id) == job.message_id);
        }
        // Simulate elapsed backoff without extending the CI wall-clock time.
        Err(error) => apply_failure(&mut job, error, 0),
    }
    job.revision += 1;
    state.active.remove(id);
    serde_json::to_value(
        commit_result(&state.store, &mut state.jobs, &mut state.pending, job).await,
    )
    .map_err(error)
}

// Reopen the real transfer store for every simulated process recovery. The test
// supplies serialized GetDifference replies; using the same production cursor
// loop exercises both checkpoint writes and the no-RPC completed receipt.
pub(super) async fn recover(driver: &mut Driver, request: &Value) -> Result<Value, String> {
    let state = driver.transfer_retry()?;
    let job = state
        .jobs
        .get(text(request, "id")?)
        .ok_or("Missing scheduled job")?;
    let mut row = serde_json::to_value(job).map_err(error)?;
    let post = serde_json::from_value(row["scheduledPost"].clone()).map_err(error)?;
    let peer = grammers_session::types::PeerId::channel(job.folder_id.ok_or("Missing channel")?);
    let store = state.store.clone();
    let mut replies = request["replies"]
        .as_array()
        .ok_or("Missing GetDifference replies")?
        .iter();
    let mut cursors = Vec::new();
    let hub = Arc::new(Receipts::default());
    let _feed = hub.connect();
    let outcome = hub
        .with_strict_order(crate::scheduled_publication::checkpoint::recover_post(
            post,
            peer,
            |rpc| {
                cursors.push(serde_json::json!([
                    rpc.pts,
                    rpc.qts,
                    rpc.date,
                    rpc.pts_limit,
                    rpc.qts_limit,
                    rpc.pts_total_limit
                ]));
                let response = (|| {
                    let bytes: Vec<u8> = serde_json::from_value(
                        replies
                            .next()
                            .ok_or("Unexpected GetDifference request")?
                            .clone(),
                    )
                    .map_err(error)?;
                    tl::enums::updates::Difference::from_bytes(&bytes).map_err(error)
                })();
                std::future::ready(response)
            },
            |updated| {
                row["scheduledPost"] = serde_json::json!(updated);
                row["revision"] = serde_json::json!(row["revision"].as_u64().unwrap() + 1);
                let job =
                    serde_json::from_value::<crate::transfer_engine::TransferJob>(row.clone());
                let store = store.clone();
                async move { store.upsert(&job.map_err(error)?).await }
            },
        ))
        .await;
    Ok(
        serde_json::json!({"id":outcome.as_ref().ok(),"error":outcome.as_ref().err(),"cursors":cursors}),
    )
}

pub(super) async fn finish(driver: &mut Driver, request: &Value) -> Result<Value, String> {
    let account = AccountGuard::open(&driver.root, None)?;
    let source = driver.root.join("charged-upload.bin");
    let quota = Arc::new(crate::bandwidth::BandwidthManager::at(&driver.root));
    #[cfg(feature = "native-e2e")]
    if let Some(date) = request["accountingDate"].as_str() {
        quota.set_date(crate::app_time::parse_date(date).map_err(error)?);
    }
    let cleanup_obstruction = request["failReceiptCleanup"] == true;
    let accounting_path = driver.root.join("bandwidth.json");
    let state = driver.transfer_retry()?;
    crate::transfer_engine::reconcile_startup_upload_receipts(&quota, state.jobs.values());
    let row = serde_json::to_value(
        state
            .jobs
            .get("charged-upload")
            .ok_or("Missing fixture upload")?,
    )
    .map_err(error)?;
    if row["ownerId"].as_str() != Some(&account.owner.to_string()) {
        return Err("Account does not own the scheduled upload".into());
    }
    let post = serde_json::from_value::<Option<crate::scheduled_publication::PendingPost>>(
        row["scheduledPost"].clone(),
    )
    .map_err(error)?;
    let publication_id = row["publicationRandomId"]
        .as_i64()
        .and_then(std::num::NonZeroI64::new)
        .ok_or("Missing fixture publication ID")?;
    let pending = Arc::new(std::sync::Mutex::new(post));
    let resumed = std::cell::Cell::new(None);
    let starts = std::cell::Cell::new(0);
    let store = state.store.clone();
    let row = Arc::new(std::sync::Mutex::new(row));
    let fail_checkpoint = request["failCheckpoint"] == true;
    let result = crate::scheduled_publication::checkpoint::finish_or_recover(
        async {
            starts.set(starts.get() + 1);
            let bytes = tokio::fs::read(&source).await.map_err(error)?;
            let actual_bytes = bytes.len() as u64;
            let admitted_bytes = request["reservationBytes"]
                .as_u64()
                .unwrap_or(actual_bytes);
            let mut charge = crate::bandwidth::BandwidthReservation::upload(
                quota.clone(),
                admitted_bytes,
            )?;
            if admitted_bytes != actual_bytes {
                charge.resize(actual_bytes)?;
            }
            charge.commit();
            tokio::fs::remove_file(&source).await.map_err(error)?;
            Ok("77".to_string())
        },
        || *pending.lock().unwrap_or_else(|e| e.into_inner()),
        |updated| -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send>> {
            let finalized = updated.resources_finalized;
            if fail_checkpoint && finalized {
                return Box::pin(async {
                    Err("fixture checkpoint write failed after upload accounting".to_string())
                });
            }
            *pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(updated);
            let job = {
                let mut row = row.lock().unwrap_or_else(|e| e.into_inner());
                row["scheduledPost"] = serde_json::json!(updated);
                row["revision"] = serde_json::json!(row["revision"].as_u64().unwrap() + 1);
                serde_json::from_value::<crate::transfer_engine::TransferJob>(row.clone())
                    .map_err(error)
            };
            let store = store.clone();
            let quota = quota.clone();
            let owner = account.owner;
            let path = accounting_path.clone();
            Box::pin(async move {
                store.upsert(&job?).await?;
                if finalized && cleanup_obstruction {
                    std::fs::rename(&path, path.with_extension("preserved")).map_err(error)?;
                    std::fs::create_dir(&path).map_err(error)?;
                    quota.finalized_upload(&owner.to_string(), publication_id);
                    std::process::exit(87);
                }
                if finalized {
                    quota.finalized_upload(&owner.to_string(), publication_id);
                }
                Ok(())
            })
        },
        |_, replay| {
            resumed.set(Some(replay));
            std::future::ready(if request["interrupt"].as_bool() == Some(true) {
                Err("test connection lost after charging upload".to_string())
            } else {
                Ok(801)
            })
        },
    );
    let result =
        crate::upload_publication::with_upload_id(account.owner, publication_id, true, result)
            .await;
    Ok(
        serde_json::json!({"result":result.as_ref().ok(),"error":result.as_ref().err(),"replay":resumed.get(),
        "sourceExists":source.exists(),"bytesCharged":quota.get_stats().up_bytes,"stats":quota.get_stats(),"leafCalls":starts.get(),"post":*pending.lock().unwrap_or_else(|e| e.into_inner())}),
    )
}
