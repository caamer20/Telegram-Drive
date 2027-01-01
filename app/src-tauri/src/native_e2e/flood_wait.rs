//! Only the Telegram boundary of these tiny uploads is synthetic. The real
//! scheduler, concurrent workers, cancellation and SQLite checkpoints run.
use super::{error, text, Driver};
use crate::{
    transfer_engine::{self as queue, TransferEngine},
    workspace::AccountGuard,
};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicI64, AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::Instant,
};
use tauri::{AppHandle, Listener, Manager};
use tokio::sync::Notify;

// The disposable driver has one scheduler. Freeze both admission and
// publication time so long waits can be checked at the exact boundary.
static CLOCK: AtomicI64 = AtomicI64::new(0);

pub(crate) fn set_clock(now: i64) {
    CLOCK.store(now, Ordering::Release);
}

pub(crate) fn clock() -> Option<i64> {
    let millis = CLOCK.load(Ordering::Acquire);
    (millis != 0).then_some(millis)
}

// A separate driver process owns one disposable transport. Persist remote
// part receipts across process exits independently of the local checkpoints.
static PARTS: OnceLock<PathBuf> = OnceLock::new();
static THIRD_IN_FLIGHT: Notify = Notify::const_new();
static SHORT_REPLY: Notify = Notify::const_new();
const PASS: &[u8] = b"synthetic media passphrase";

pub(crate) async fn save_part(
    file_id: i64,
    part: i32,
    bytes: &[u8],
) -> Option<Result<bool, grammers_mtsender::InvocationError>> {
    let root = PARTS.get()?;
    let attempted = root.join(format!("partial-{part}"));
    if root.join("paced-parts").is_file() {
        // Let the four upload slots fill between replies, with one longer
        // interruption midstream. The reader and progress clock run normally.
        let delay = if (8..12).contains(&part) { 3500 } else { 900 };
        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
    } else if matches!(part, 2 | 3) && !attempted.exists() {
        std::fs::write(attempted, b"refused").unwrap();
        // Both replies have left the sender before the first wait is known.
        let error_message = if part == 2 {
            THIRD_IN_FLIGHT.notified().await;
            SHORT_REPLY.notify_one();
            "FLOOD_PREMIUM_WAIT_610"
        } else {
            THIRD_IN_FLIGHT.notify_one();
            SHORT_REPLY.notified().await;
            "FLOOD_PREMIUM_WAIT_950"
        };
        return Some(Err(rpc(error_message)));
    }
    let path = root.join(format!("part-{file_id}-{part}"));
    if part < 2 && path.exists() {
        std::fs::write(root.join("duplicate-prefix"), b"duplicate").unwrap();
    }
    std::fs::write(path, bytes).unwrap();
    Some(Ok(true))
}

pub(crate) fn send(
    media: &grammers_tl_types::types::InputMediaUploadedDocument,
    caption: &str,
) -> Option<Result<i32, String>> {
    let root = PARTS.get()?;
    let grammers_tl_types::enums::InputFile::Big(file) = &media.file else {
        return None;
    };
    Some((|| {
        if caption != "TDENC2" || !file.name.ends_with(".tdenc") {
            return Err("Missing protection".into());
        }
        let mut output = Vec::new();
        for part in 0..file.parts {
            match std::fs::read(root.join(format!("part-{}-{part}", file.id))) {
                Ok(bytes) => output.extend(bytes),
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotFound
                        && part == 0
                        && root.join("expired-remote-part").is_file() =>
                {
                    // The simulated service confirms a refusal before storing a post.
                    // A second attempt using this missing part must fail the journey.
                    std::fs::File::create_new(root.join("missing-remote-part"))
                        .and_then(|mut out| {
                            std::io::Write::write_all(&mut out, &file.id.to_le_bytes())
                        })
                        .map_err(error)?;
                    let refusal = grammers_mtsender::InvocationError::Rpc(
                        grammers_tl_types::types::RpcError {
                            error_code: 400,
                            error_message: "FILE_PART_0_MISSING".into(),
                        }
                        .into(),
                    );
                    return Err(crate::commands::utils::map_error(refusal));
                }
                Err(e) => return Err(error(e)),
            }
        }
        if root.join("posted.tdenc").exists() {
            std::fs::write(root.join("duplicate-post"), b"duplicate").map_err(error)?;
            return Err("Duplicate post".into());
        }
        std::fs::write(root.join("posted.tdenc"), output).map_err(error)?;
        Ok(884)
    })())
}

#[derive(Default)]
pub(crate) struct Transport {
    cycles: AtomicU64,
    updates: Arc<Mutex<Vec<Value>>>,
    issued: Mutex<Vec<(String, i64)>>,
    claims: Mutex<Vec<(String, Instant)>>,
    release: Notify,
    resumed: AtomicU64,
}

pub(crate) fn scheduling(app: &AppHandle) {
    if let Some(transport) = app.try_state::<Transport>() {
        transport.cycles.fetch_add(1, Ordering::SeqCst);
    }
}
pub(crate) async fn claimed(app: &AppHandle, id: &str) {
    if let Some(transport) = app.try_state::<Transport>() {
        transport
            .claims
            .lock()
            .unwrap()
            .push((id.to_owned(), Instant::now()));
        if id == "sibling" {
            transport.release.notified().await;
            transport.resumed.store(1, Ordering::SeqCst);
        }
    }
}
pub(crate) fn rpc(name: &str) -> grammers_mtsender::InvocationError {
    grammers_mtsender::InvocationError::Rpc(
        grammers_tl_types::types::RpcError {
            error_code: 420,
            error_message: name.to_owned(),
        }
        .into(),
    )
}

pub(crate) fn publish(app: &AppHandle, path: &str, id: &str) -> Option<Result<String, String>> {
    let transport = app.try_state::<Transport>()?;
    let mut events = transport.issued.lock().unwrap();
    let attempts = events.iter().filter(|(prior, _)| prior == id).count();
    let first = attempts == 0;
    events.push((
        id.to_owned(),
        clock().unwrap_or_else(crate::app_time::unix_millis),
    ));
    // Keep the same InvocationError and io::Error shapes as publication
    // and upload_stream respectively.
    let map = crate::commands::utils::map_error;
    Some(if std::fs::read(path).ok().as_deref() != Some(b"fixture") {
        Err("Unexpected worker source".into())
    } else if first && id == "short" {
        Err("FLOOD_WAIT_2".into())
    } else if first && id == "medium" {
        Err("FLOOD_WAIT_20".into())
    } else if first && id == "long" {
        Err(map(rpc("FLOOD_WAIT_99999")))
    } else if first && id == "maximum" {
        Err(map(rpc("FLOOD_WAIT_4294967295")))
    } else if id == "premium" && attempts < 2 {
        let wait = if first {
            "FLOOD_PREMIUM_WAIT_600"
        } else {
            "FLOOD_PREMIUM_WAIT_17"
        };
        Err(crate::commands::utils::map_error(std::io::Error::other(
            rpc(wait),
        )))
    } else if first && id == "slow" {
        Err(map(rpc("SLOWMODE_WAIT_120")))
    } else if first && id == "lookup" {
        Err(rpc("FLOOD_WAIT_5000").to_string())
    } else if id == "network" {
        Err("Network connection reset by peer".into())
    } else if id == "bad" {
        Err("Cannot open /private/tmp/FLOOD_WAIT_60.txt".into())
    } else if id == "zero" {
        Err(map(rpc("FLOOD_WAIT_0")))
    } else if id == "unrelated" {
        Err(map(rpc("2FA_CONFIRM_WAIT_9")))
    } else if id == "overflow" {
        Err(map(rpc("FLOOD_WAIT_999999999999999999999")))
    } else {
        Ok("42".into())
    })
}

impl Driver {
    pub(super) async fn flood_fixture(&mut self, input: Value) -> Result<Value, String> {
        let action = text(&input, "action")?;
        if action == "install_parts" {
            PARTS
                .set(self.root.clone())
                .map_err(|_| "Already installed")?;
            return Ok(json!(true));
        }
        let root = self.profile_root(&json!({"integrationProfile":true}))?;
        let app = self.sync_app()?.handle().clone();
        let owner = AccountGuard::open(&root, None)?.owner.to_string();
        if action == "boot" {
            let transport = Transport::default();
            let updates = transport.updates.clone();
            app.listen("transfer-upserted", move |event| {
                let job: Value = serde_json::from_str(event.payload()).unwrap();
                updates.lock().unwrap().push(job);
            });
            if !app.manage(transport) {
                return Err("Already running".into());
            }
            if app.try_state::<Arc<TransferEngine>>().is_none() {
                app.manage(TransferEngine::initialize(app.clone())?);
            }
            queue::cmd_transfer_set_limits(2, 1, Some(false), app.state()).await?;
            app.state::<Arc<TransferEngine>>().start();
            return Ok(json!(true));
        }
        let transport = app.try_state::<Transport>().ok_or("Transport missing")?;
        let engine = app.state::<Arc<TransferEngine>>();
        match action {
            "install_media" => {
                let account = AccountGuard::open(&root, Some("101"))?;
                super::encrypted_moves::install_read_fixture(
                    &account,
                    std::fs::read(self.root.join("historic.tdenc")).map_err(error)?,
                )?;
                PARTS
                    .set(self.root.clone())
                    .map_err(|_| "Already installed")?;
                Ok(json!(true))
            }
            "protected" => {
                let path = self.root.join("source.mp4");
                let bytes = std::fs::metadata(&path).map_err(error)?.len();
                let token = self.crypto.stage_prompt_secret(PASS).map_err(error)?;
                let request = serde_json::from_value(json!({
                    "id":"video","ownerId":owner,"filename":"source.mp4",
                    "direction":"upload","kind":"local_upload","path":path,
                    "totalBytes":bytes,"protectionMode":"vault_and_passphrase",
                    "protectMetadata":true,"promptToken":token.to_string()
                }))
                .map_err(error)?;
                queue::cmd_transfer_enqueue_many(vec![request], engine).await?;
                Ok(json!(true))
            }
            "supply" => {
                let token = self.crypto.stage_prompt_secret(PASS).map_err(error)?;
                queue::cmd_transfer_supply_prompt_token(
                    "video".into(),
                    token.into(),
                    engine,
                    Some(owner),
                )
                .await?;
                Ok(json!(true))
            }
            "enqueue" => {
                let ids: Vec<String> =
                    serde_json::from_value(input["ids"].clone()).map_err(error)?;
                let mut requests = Vec::new();
                for id in &ids {
                    crate::temp_artifacts::validate_transfer_id(id)?;
                    let path = root.join(format!("{id}.bin"));
                    std::fs::write(&path, b"fixture").map_err(error)?;
                    let req = if input["download"] == true {
                        json!({"id":id,"ownerId":owner,"filename":format!("{id}.bin"),
                            "savePath":root.join(format!("{id}.out")),"messageId":1,
                            "direction":"download","kind":"download","totalBytes":7})
                    } else {
                        json!({"id":id,"ownerId":owner,"filename":format!("{id}.bin"),
                            "path":path,"folderId":input["folderId"],"direction":"upload",
                            "initialStatus":input["initialStatus"],
                            "kind":"local_upload","totalBytes":7})
                    };
                    requests.push(serde_json::from_value(req).map_err(error)?);
                }
                let at = Instant::now();
                queue::cmd_transfer_enqueue_many(requests, engine).await?;
                if input["measure"] == true {
                    loop {
                        if let Some((_, claim)) = transport
                            .claims
                            .lock()
                            .unwrap()
                            .iter()
                            .find(|(id, _)| ids.contains(id))
                        {
                            return Ok(json!(claim.saturating_duration_since(at).as_millis()));
                        }
                        if at.elapsed().as_secs() > 2 {
                            return Err("Worker didn't wake".into());
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                    }
                }
                Ok(json!(true))
            }
            "clock" => {
                set_clock(input["now"].as_i64().ok_or("Expected clock")?);
                queue::cmd_transfer_set_limits(2, 1, input["strict"].as_bool(), engine).await?;
                Ok(json!(true))
            }
            "clear" => Ok(json!(
                queue::cmd_transfer_clear_terminal(
                    queue::TransferDirection::Upload,
                    input["ownerId"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or(owner),
                    input["includeFailedAndCancelled"]
                        .as_bool()
                        .ok_or("Missing terminal scope")?,
                    serde_json::from_value(input["approvedRecords"].clone()).map_err(error)?,
                    engine,
                )
                .await?
            )),
            "cancel_item" | "retry_item" | "pause_item" | "resume_item" => {
                let id = text(&input, "id")?.to_owned();
                match action {
                    "retry_item" => queue::cmd_transfer_retry(id, Some(owner), engine).await?,
                    "pause_item" => queue::cmd_transfer_pause(id, Some(owner), engine).await?,
                    "resume_item" => queue::cmd_transfer_resume(id, Some(owner), engine).await?,
                    _ => queue::cmd_transfer_cancel(id, Some(owner), engine).await?,
                };
                Ok(json!(true))
            }
            "override" => {
                let config = app.state::<Arc<crate::vpn_optimizer::NetworkConfig>>();
                let mut vpn = config.vpn.write().unwrap();
                vpn.enabled = true;
                vpn.flood_wait_respect = false;
                Ok(json!(true))
            }
            "release" => {
                transport.release.notify_one();
                Ok(json!(true))
            }
            "cancel" => {
                let start = Instant::now();
                queue::cmd_transfer_cancel("sibling".into(), Some(owner), app.state()).await?;
                while engine.fixture_active("sibling").await {
                    if start.elapsed().as_secs() > 1 {
                        return Err("Worker failed to cancel".into());
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                }
                Ok(json!(start.elapsed().as_millis()))
            }
            "visible" => {
                let list = queue::cmd_transfer_list(app.state()).await?;
                let activity = queue::cmd_transfer_activity(owner, app.state()).await?;
                Ok(
                    json!({"list":list, "activity":activity, "startup":engine.startup_snapshot(), "updates":*transport.updates.lock().unwrap()}),
                )
            }
            "snapshot" => {
                let jobs = engine.snapshot().await;
                let sibling = engine.fixture_active("sibling").await;
                Ok(
                    json!({"cycles":transport.cycles.load(Ordering::SeqCst),"jobs":jobs,"siblingActive":sibling,
                "released":transport.resumed.load(Ordering::SeqCst)==1,
                "calls":*transport.issued.lock().unwrap()}),
                )
            }
            _ => Err("Unknown flood fixture command".into()),
        }
    }
}
