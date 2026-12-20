//! Deterministic Telegram RPCs for real loopback WebDAV PUTs.
use super::{error, flood_wait, raw_inventory_row};
use grammers_client::{
    types::{media::Uploaded, Message, PeerMap},
    Client,
};
use grammers_mtsender::InvocationError;
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{Mutex, OnceLock},
};
use tokio::io::{AsyncRead, AsyncReadExt};

#[derive(Default)]
struct Transport {
    fault: Option<(String, String)>,
    calls: Vec<(&'static str, i64)>,
    sent: usize,
}

static REMOTE: OnceLock<Mutex<Transport>> = OnceLock::new();

pub(super) fn control(root: &Path, request: &Value) -> Result<Value, String> {
    if let Some(now) = request["now"].as_i64() {
        flood_wait::set_clock(now);
    }
    let mut remote = REMOTE.get_or_init(Default::default).lock().unwrap();
    if let Some(stage) = request["stage"].as_str() {
        remote.fault = Some((stage.to_owned(), super::text(request, "error")?.to_owned()));
    }
    let path = crate::profiles::transfers_db_path_for_owner(root, 101)?;
    let mut waits = json!({});
    if path.exists() {
        let db = sqlite::open(path).map_err(error)?;
        if let Ok(mut rows) =
            db.prepare("SELECT scope, until_ms FROM transfer_waits WHERE owner=101")
        {
            while rows.next().map_err(error)? == sqlite::State::Row {
                waits[rows.read::<String, _>(0).map_err(error)?] =
                    json!(rows.read::<i64, _>(1).map_err(error)?);
            }
        };
    }
    Ok(json!({"calls":remote.calls, "sent":remote.sent, "waits":waits}))
}

pub(crate) fn active() -> bool {
    REMOTE.get().is_some()
}

pub(crate) fn call(stage: &'static str) -> Result<(), InvocationError> {
    let Some(remote) = REMOTE.get() else {
        return Ok(());
    };
    let mut remote = remote.lock().unwrap();
    if stage == "get" && remote.fault.as_ref().is_none_or(|(at, _)| at != stage) {
        return Ok(());
    }
    remote.calls.push((stage, flood_wait::clock().unwrap()));
    if remote.fault.as_ref().is_some_and(|(at, _)| at == stage) {
        let (_, failure) = remote.fault.take().unwrap();
        return Err(if failure == "dropped" {
            InvocationError::Dropped
        } else {
            flood_wait::rpc(&failure)
        });
    }
    Ok(())
}

pub(crate) async fn upload<R: AsyncRead + Unpin>(
    file: &mut R,
    name: String,
) -> std::io::Result<Uploaded> {
    let mut payload = Vec::new();
    file.take(256).read_to_end(&mut payload).await?;
    if payload != b"staged payload" {
        return Err(std::io::Error::other("Incomplete staged payload"));
    }
    call("part").map_err(std::io::Error::other)?;
    Ok(Uploaded::from_raw(
        grammers_tl_types::types::InputFileBig {
            id: 51,
            parts: 1,
            name,
        }
        .into(),
    ))
}

pub(crate) fn send(client: &Client, filename: &str, size: u64) -> Result<Message, InvocationError> {
    call("send")?;
    let mut remote = REMOTE.get().unwrap().lock().unwrap();
    remote.sent += 1;
    let raw = raw_inventory_row(
        &json!({"id":100+remote.sent,"name":filename,"documentId":900+remote.sent,"size":size}),
    )
    .0;
    Ok(Message::from_raw(client, raw, None, &PeerMap::new([], [])))
}
