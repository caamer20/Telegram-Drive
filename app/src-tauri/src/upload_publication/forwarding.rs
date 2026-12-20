//! A copy is a publication. Journal its intent before the RPC so retrying
//! an ambiguous reply cannot turn a forward into a fresh data upload.
use super::{queued, replaying, tl, Client, Peer, PeerRef, ATTEMPT};
use crate::transfer_engine::{TransferEngine, TransferJob};
use crate::workspace::AccountGuard;
use serde::{Deserialize, Serialize};
use std::{cell::Cell, future::Future, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CopyIntent {
    source: i64,
    target: i64,
    pub(crate) message: i32,
    pub(crate) document: i64,
    #[serde(default)]
    pub(crate) folder: Option<i64>,
    #[serde(default)]
    pub(crate) size: u64,
    pub(crate) posted: Option<i32>,
}

impl CopyIntent {
    pub(crate) fn new(
        source: &Peer,
        target: &Peer,
        folder: Option<i64>,
        message: i32,
        document: i64,
        size: u64,
    ) -> Self {
        Self {
            source: source.id().bot_api_dialog_id(),
            target: target.id().bot_api_dialog_id(),
            folder,
            message,
            document,
            size,
            posted: None,
        }
    }
    pub(crate) fn verify_replay(
        &self,
        account: &AccountGuard,
        target: &Peer,
    ) -> Result<(), String> {
        account.validate()?;
        let replay = ATTEMPT
            .try_with(|attempt| attempt.reclaimed && attempt.owner == account.owner)
            .unwrap_or(false);
        if !replay
            || target.id().bot_api_dialog_id() != self.target
            || self.document == 0
            || self.message <= 0
            || self.size == 0
        {
            return Err("Cannot safely recover this queued copy. Inspect the destination.".into());
        }
        Ok(())
    }
    pub(crate) fn verify_posted(&self, id: i32) -> Result<(), String> {
        if id <= 0 || (self.source == self.target && self.message == id) {
            return Err("Telegram did not return a new copy".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Shortcut {
    pub folder: Option<i64>,
    pub skipped: bool,
}

struct CopyJob {
    engine: Arc<TransferEngine>,
    job_id: String,
    intent: Cell<Option<CopyIntent>>,
    completed: Cell<Option<Shortcut>>,
}

tokio::task_local! { static JOB: CopyJob; }

pub(crate) async fn track_copy<F: Future>(
    engine: Arc<TransferEngine>,
    job: &TransferJob,
    work: F,
) -> (F::Output, Option<Shortcut>) {
    if job.copy_intent.is_none()
        && !matches!(job.dedup_mode.as_deref(), Some("skip" | "instant_copy"))
    {
        return (work.await, None);
    }
    JOB.scope(
        CopyJob {
            engine,
            job_id: job.id.clone(),
            intent: Cell::new(job.copy_intent),
            completed: Cell::new(None),
        },
        async { (work.await, JOB.with(|job| job.completed.get())) },
    )
    .await
}

pub(crate) fn copy_intent() -> Option<CopyIntent> {
    JOB.try_with(|job| job.intent.get()).ok().flatten()
}

pub(crate) fn allow_dedup(account: &AccountGuard) -> Result<bool, String> {
    account.validate()?;
    // A previous normal send may have been accepted. Reconcile that send
    // under its own random_id instead of replacing it with a skip or copy.
    Ok(!replaying() || copy_intent().is_some())
}

pub(crate) fn allow_data_upload(account: &AccountGuard) -> Result<(), String> {
    account.validate()?;
    if copy_intent().is_some() {
        return Err(
            "Unable to reconcile the previous copy. Inspect the destination before retrying."
                .into(),
        );
    }
    Ok(())
}

pub(crate) fn dedup_result(folder: Option<i64>, id: i32, skipped: bool) -> String {
    let _ = JOB.try_with(|job| job.completed.set(Some(Shortcut { folder, skipped })));
    id.to_string()
}

async fn save(account: &AccountGuard, intent: CopyIntent) -> Result<(), String> {
    let (engine, id) = JOB
        .try_with(|job| (job.engine.clone(), job.job_id.clone()))
        .map_err(|_| "Missing copy checkpoint")?;
    let publication = ATTEMPT
        .try_with(|attempt| attempt.id)
        .map_err(|_| "Missing copy publication")?;
    engine
        .save_copy_intent(account, &id, publication, intent)
        .await?;
    JOB.with(|job| job.intent.set(Some(intent)));
    Ok(())
}

pub(crate) async fn forward(
    account: &AccountGuard,
    client: &Client,
    target: &Peer,
    source: &Peer,
    mut expected: CopyIntent,
    state: &crate::TelegramState,
    folder: Option<i64>,
) -> Result<i32, String> {
    account.validate()?;
    if source.id().bot_api_dialog_id() != expected.source
        || target.id().bot_api_dialog_id() != expected.target
        || expected.posted.is_some()
    {
        return Err("The queued copy peers changed. Inspect the destination.".into());
    }
    if queued() {
        if let Some(previous) = copy_intent() {
            previous.verify_replay(account, target)?;
            if previous != expected {
                return Err("The queued copy changed. Inspect the destination.".into());
            }
        } else {
            save(account, expected).await?;
        }
    }
    state.flood_owners.admit_upload(account, folder).await?;
    let id = send_forward(client, target, source, expected.message).await?;
    account.validate()?;
    if queued() {
        expected.posted = Some(id);
        save(account, expected).await?;
    }
    Ok(id)
}

async fn send_forward(
    client: &Client,
    target: &Peer,
    source: &Peer,
    source_message: i32,
) -> Result<i32, String> {
    #[cfg(feature = "native-e2e")]
    if let Some(result) = crate::native_e2e::upload_dedup::forward(
        source_message,
        ATTEMPT.try_with(|attempt| attempt.id.get()).ok(),
    ) {
        return result;
    }
    let Ok(random_id) = ATTEMPT.try_with(|attempt| attempt.id.get()) else {
        let messages = client
            .forward_messages(target, &[source_message], source)
            .await
            .map_err(crate::commands::utils::map_error)?;
        return match messages.as_slice() {
            [Some(m)] if m.id() > 0 && m.peer_ref().id == target.id() => Ok(m.id()),
            _ => Err("Telegram did not confirm the copy.".into()),
        };
    };
    // The high-level forwarding helper generates a new random ID on every
    // call. Queued retries must use the ID already persisted by the engine.
    let reply = client
        .invoke(&tl::functions::messages::ForwardMessages {
            silent: true,
            background: false,
            with_my_score: false,
            drop_author: true,
            drop_media_captions: true,
            noforwards: false,
            allow_paid_floodskip: false,
            from_peer: PeerRef::from(source).into(),
            id: vec![source_message],
            random_id: vec![random_id],
            to_peer: PeerRef::from(target).into(),
            top_msg_id: None,
            reply_to: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            video_timestamp: None,
            allow_paid_stars: None,
            suggested_post: None,
        })
        .await
        .map_err(crate::commands::utils::map_error)?;
    let updates = match reply {
        tl::enums::Updates::Updates(r) => r.updates,
        tl::enums::Updates::Combined(r) => r.updates,
        tl::enums::Updates::UpdateShort(r) => vec![r.update],
        _ => return Err("Telegram did not confirm the queued copy.".into()),
    };
    super::receipt_id(&updates, random_id)
}
