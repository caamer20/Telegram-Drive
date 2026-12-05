//! Only the Telegram boundary of these tiny uploads is synthetic. The real
//! scheduler, concurrent workers, cancellation and SQLite checkpoints run.
use super::{error, text, Driver};
use crate::{
    transfer_engine::{self as queue, TransferEngine},
    workspace::AccountGuard,
};
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};
use tauri::{AppHandle, Manager};
use tokio::sync::Notify;

#[derive(Default)]
pub(crate) struct Transport {
    cycles: AtomicU64,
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
pub(crate) fn publish(app: &AppHandle, path: &str, id: &str) -> Option<Result<String, String>> {
    let transport = app.try_state::<Transport>()?;
    let mut events = transport.issued.lock().unwrap();
    let first = !events.iter().any(|(prior, _)| prior == id);
    events.push((id.to_owned(), crate::app_time::unix_millis()));
    Some(if std::fs::read(path).ok().as_deref() != Some(b"fixture") {
        Err("Unexpected worker source".into())
    } else if first && id == "short" {
        Err("FLOOD_WAIT_2".into())
    } else if first && id == "medium" {
        Err("FLOOD_WAIT_20".into())
    } else if first && id == "long" {
        Err("FLOOD_WAIT_99999".into())
    } else {
        Ok("42".into())
    })
}

impl Driver {
    pub(super) async fn flood_fixture(&mut self, input: Value) -> Result<Value, String> {
        let root = self.profile_root(&json!({"integrationProfile":true}))?;
        let app = self.sync_app()?.handle().clone();
        let owner = AccountGuard::open(&root, None)?.owner.to_string();
        let action = text(&input, "action")?;
        if action == "boot" {
            if !app.manage(Transport::default()) {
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
            "enqueue" => {
                let ids: Vec<String> =
                    serde_json::from_value(input["ids"].clone()).map_err(error)?;
                let mut requests = Vec::new();
                for id in &ids {
                    crate::temp_artifacts::validate_transfer_id(id)?;
                    let path = root.join(format!("{id}.bin"));
                    std::fs::write(&path, b"fixture").map_err(error)?;
                    requests.push(
                        serde_json::from_value(
                            json!({"id":id,"ownerId":owner,"filename":format!("{id}.bin"),
                        "path":path,"direction":"upload","kind":"local_upload","totalBytes":7}),
                        )
                        .map_err(error)?,
                    );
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
