//! Persist an exceptional scheduled video receipt and recover its definitive post ID.
use crate::{commands::utils::map_error, transfer_engine::TransferEngine, workspace::AccountGuard};
use grammers_client::Client;
use grammers_session::types::PeerId;
use grammers_tl_types as tl;
use serde::{Deserialize, Serialize};
use std::{
    future::Future,
    num::NonZeroI64,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingPost {
    peer: i64,
    #[serde(default)]
    folder_id: Option<i64>,
    scheduled_id: i32,
    cursor: Option<Cursor>,
    posted: Option<i32>,
    // Set only after the existing leaf has committed body/thumbnail quota and
    // finished its source cleanup. Receipt-only recovery can then skip all IO.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) resources_finalized: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Cursor {
    pts: i32,
    qts: i32,
    date: i32,
}

impl From<tl::enums::updates::State> for Cursor {
    fn from(value: tl::enums::updates::State) -> Self {
        let tl::enums::updates::State::State(state) = value;
        Self {
            pts: state.pts,
            qts: state.qts,
            date: state.date,
        }
    }
}

pub(crate) struct Checkpoint {
    pub engine: Arc<TransferEngine>,
    pub account: AccountGuard,
    pub job_id: String,
    pub folder_id: Option<i64>,
    pub publication_id: NonZeroI64,
    pub pending: Mutex<Option<PendingPost>>,
}

tokio::task_local! { static CURRENT: Checkpoint; }

impl Checkpoint {
    pub(crate) async fn run<F: Future>(self, work: F) -> F::Output {
        CURRENT.scope(self, work).await
    }
}

fn pending() -> Option<PendingPost> {
    CURRENT
        .try_with(|ctx| *ctx.pending.lock().unwrap_or_else(|e| e.into_inner()))
        .ok()
        .flatten()
}

pub(super) fn managed() -> bool {
    CURRENT.try_with(|_| ()).is_ok()
}

pub(super) fn recorded_delivery() -> Option<i32> {
    pending().and_then(|post| post.posted)
}

async fn save(post: PendingPost) -> Result<(), String> {
    let (engine, account, job_id, publication_id) = CURRENT.with(|ctx| {
        (
            ctx.engine.clone(),
            ctx.account.clone(),
            ctx.job_id.clone(),
            ctx.publication_id,
        )
    });
    engine
        .save_scheduled_post(&account, &job_id, publication_id, post)
        .await?;
    CURRENT.with(|ctx| *ctx.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(post));
    Ok(())
}

// A stalled connection after acceptance must not hold the upload's original
// reservations indefinitely. Only deferred-video receipt lookups use this limit.
async fn receipt_lookup<T>(work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::time::timeout(Duration::from_secs(10), work)
        .await
        .map_err(|_| {
            "Telegram's video receipt lookup timed out. Retry the same upload.".to_owned()
        })?
}

async fn difference(
    client: &Client,
    request: tl::functions::updates::GetDifference,
) -> Result<tl::enums::updates::Difference, String> {
    receipt_lookup(async { client.invoke(&request).await.map_err(map_error) }).await
}

pub(super) async fn remember(peer: PeerId, id: i32) -> Result<(), String> {
    let Ok((engine, account, folder_id)) =
        CURRENT.try_with(|ctx| (ctx.engine.clone(), ctx.account.clone(), ctx.folder_id))
    else {
        return Ok(());
    };
    if let Some(known) = pending() {
        return if known.peer == peer.bot_api_dialog_id() && known.scheduled_id == id {
            Ok(())
        } else {
            Err("Telegram returned a conflicting scheduled upload receipt.".into())
        };
    }
    let mut post = PendingPost {
        peer: peer.bot_api_dialog_id(),
        folder_id,
        scheduled_id: id,
        cursor: None,
        posted: None,
        resources_finalized: false,
    };
    save(post).await?;
    if let Ok(Some(final_id)) = super::recent_delivery(peer, id) {
        delivered(final_id).await?;
        return Ok(());
    }
    // If the connection drops now, retain the scheduling evidence. The
    // upload has been accepted and its existing reservations must still settle.
    // Only Telegram's deferred-video path needs an update cursor. Ordinary
    // sends still make a single SendMedia call. Do not consume the session's cursor.
    let snapshot = receipt_lookup(async {
        let client = engine.scheduled_client(&account, folder_id).await?;
        client
            .invoke(&tl::functions::updates::GetState {})
            .await
            .map_err(map_error)
    })
    .await;
    if let Ok(state) = engine
        .scheduled_snapshot(&account, folder_id, snapshot)
        .await
    {
        // A conversion may race the server cursor snapshot. Keep its final
        // ID with the cursor so a restart can recover either way.
        if let Ok(observed) = super::recent_delivery(peer, id) {
            post.posted = observed;
            post.cursor = Some(state.into());
            save(post).await?;
        }
    }
    Ok(())
}

pub(super) async fn delivered(id: i32) -> Result<i32, String> {
    if let Some(mut post) = pending() {
        post.posted = Some(id);
        save(post).await?;
    }
    Ok(id)
}

/// The only external operations here are a bounded GetDifference on a saved
/// cursor and checkpoint writes. Normal upload receipts never enter this path.
pub(crate) async fn recover_post<Fetch, Reply, Persist, Write>(
    mut post: PendingPost,
    peer: PeerId,
    mut fetch: Fetch,
    mut persist: Persist,
) -> Result<i32, String>
where
    Fetch: FnMut(tl::functions::updates::GetDifference) -> Reply,
    Reply: Future<Output = Result<tl::enums::updates::Difference, String>>,
    Persist: FnMut(PendingPost) -> Write,
    Write: Future<Output = Result<(), String>>,
{
    const UNKNOWN: &str = "Telegram's final video receipt is unavailable. Check the channel before removing this upload or retry it after delivery.";
    if post.peer != peer.bot_api_dialog_id() {
        return Err("Scheduled upload belongs to a different Telegram destination.".into());
    }
    if let Some(id) = post.posted.filter(|id| *id > 0) {
        return Ok(id);
    }
    for _ in 0..4 {
        if let Some(id) = super::recent_delivery(peer, post.scheduled_id)? {
            post.posted = Some(id);
            persist(post).await?;
            return Ok(id);
        }
        let cursor = post.cursor.ok_or(UNKNOWN)?;
        let difference = fetch(tl::functions::updates::GetDifference {
            pts: cursor.pts,
            date: cursor.date,
            qts: cursor.qts,
            pts_limit: Some(100),
            qts_limit: Some(100),
            pts_total_limit: Some(1000),
        })
        .await?;
        use tl::enums::updates::Difference;
        let (updates, next, more) = match difference {
            Difference::Difference(result) => (result.other_updates, result.state, false),
            Difference::Slice(result) => (result.other_updates, result.intermediate_state, true),
            Difference::TooLong(_) => return Err(UNKNOWN.into()),
            Difference::Empty(_) => break,
        };
        if let Some(id) = updates.iter().find_map(|update| match update {
            tl::enums::Update::DeleteScheduledMessages(mapping) => {
                super::delivery_id(mapping, peer, post.scheduled_id)
            }
            _ => None,
        }) {
            post.posted = Some(id);
            persist(post).await?;
            return Ok(id);
        }
        let next = Cursor::from(next);
        if next == cursor && more {
            return Err(UNKNOWN.into());
        }
        post.cursor = Some(next);
        persist(post).await?;
        if !more {
            break;
        }
    }
    let id = super::await_observed(peer, post.scheduled_id).await?;
    post.posted = Some(id);
    persist(post).await?;
    Ok(id)
}

pub(crate) async fn reconcile_known(client: &Client, peer: PeerId) -> Result<Option<i32>, String> {
    let Some(post) = pending() else {
        return Ok(None);
    };
    Box::pin(recover_post(
        post,
        peer,
        |request| difference(client, request),
        save,
    ))
    .await
    .map(Some)
}

/// Separate already-accounted server acceptance from delivery in the channel.
/// A finalized row owns no bandwidth reservations and does not need its source.
pub(crate) async fn finish_or_recover<Leaf, Pending, Persist, Write, Confirm, Read>(
    leaf: Leaf,
    pending: Pending,
    mut persist: Persist,
    confirm: Confirm,
) -> Result<String, String>
where
    Leaf: Future<Output = Result<String, String>>,
    Pending: Fn() -> Option<PendingPost>,
    Persist: FnMut(PendingPost) -> Write,
    Write: Future<Output = Result<(), String>>,
    Confirm: FnOnce(PendingPost, bool) -> Read,
    Read: Future<Output = Result<i32, String>>,
{
    let (post, resuming) = match pending() {
        Some(post) if post.resources_finalized => (post, true),
        _ => {
            let response = leaf.await?;
            let Some(mut post) = pending() else {
                return Ok(response);
            };
            let id = response.parse::<i32>().ok().filter(|id| *id > 0);
            if id.is_none() || (id != Some(post.scheduled_id) && id != post.posted) {
                return Err("The upload returned a conflicting video receipt.".into());
            }
            post.resources_finalized = true;
            persist(post).await?;
            (post, false)
        }
    };
    let final_id = confirm(post, resuming).await?;
    if final_id <= 0 {
        return Err("Telegram did not confirm the posted video.".into());
    }
    Ok(final_id.to_string())
}

pub(crate) async fn settle<F: Future<Output = Result<String, String>>>(
    leaf: F,
) -> Result<String, String> {
    if !managed() {
        return leaf.await;
    }
    finish_or_recover(leaf, pending, save, |post, resuming| async move {
        let (engine, account, id, folder) = CURRENT.with(|ctx| {
            (
                ctx.engine.clone(),
                ctx.account.clone(),
                ctx.job_id.clone(),
                ctx.folder_id,
            )
        });
        let confirmation = async {
            account.validate()?;
            if post.folder_id != folder {
                return Err("Scheduled upload belongs to a different Drive folder.".into());
            }
            if let Some(final_id) = post.posted.filter(|id| *id > 0) {
                return Ok(final_id);
            }
            let (client, peer) =
                receipt_lookup(engine.scheduled_destination(&account, folder)).await?;
            if post.peer != peer.bot_api_dialog_id() {
                return Err("Scheduled upload belongs to a different Telegram destination.".into());
            }
            if resuming {
                recover_post(post, peer, |request| difference(&client, request), save).await
            } else {
                let id = super::await_observed(peer, post.scheduled_id).await?;
                delivered(id).await
            }
        };
        let id = engine
            .while_waiting_for_video(&account, &id, confirmation)
            .await?;
        account.validate()?;
        crate::file_inventory::changed(&account, folder, &[id])?;
        Ok(id)
    })
    .await
}
