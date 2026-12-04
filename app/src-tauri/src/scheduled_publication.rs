//! Correlates Telegram's deferred channel video with its final channel post.
use grammers_session::types::PeerId;
use grammers_tl_types as tl;

pub(crate) fn delivery_id(
    update: &tl::types::UpdateDeleteScheduledMessages,
    peer: PeerId,
    scheduled_id: i32,
) -> Option<i32> {
    let sent = update.sent_messages.as_ref()?;
    if PeerId::from(update.peer.clone()) != peer || sent.len() != update.messages.len() {
        return None;
    }
    let index = update.messages.iter().position(|&id| id == scheduled_id)?;
    sent.get(index).copied().filter(|&id| id > 0)
}

#[cfg(desktop)]
use desktop::{await_observed, recent_delivery};
#[cfg(desktop)]
pub(crate) use desktop::{strict, Receipts};
#[cfg(desktop)]
pub(crate) mod checkpoint;
#[cfg(desktop)]
pub(crate) use checkpoint::{reconcile_known, Checkpoint, PendingPost};

#[cfg(desktop)]
mod desktop {
    use super::*;
    use grammers_session::updates::UpdatesLike;
    use std::{
        collections::VecDeque,
        future::Future,
        sync::{Arc, Mutex, Weak},
        time::Duration,
    };
    use tokio::sync::watch;

    #[derive(Default)]
    struct History {
        deliveries: VecDeque<(PeerId, i32, i32)>,
        login_updates: u64,
    }
    type Publisher = watch::Sender<History>;
    const MAX_RECENT_DELIVERIES: usize = 128;
    const DISCONNECTED: &str =
        "Telegram's connection changed while confirming the channel post. Retry the same upload.";

    // Each authenticated runner owns its publisher. It drops on shutdown. A late
    // update from a replaced runner cannot confirm a job in the new session.
    #[derive(Default)]
    pub(crate) struct Receipts(Mutex<Weak<Publisher>>);
    pub(crate) struct Feed(Arc<Publisher>);

    #[derive(Clone)]
    struct Subscription {
        owner: Arc<Receipts>,
        publisher: Weak<Publisher>,
        reader: Option<watch::Receiver<History>>,
    }

    tokio::task_local! {
        static STRICT: Subscription;
    }

    impl Receipts {
        pub(crate) fn connect(&self) -> Feed {
            let (sender, _) = watch::channel(History::default());
            let publisher = Arc::new(sender);
            let previous = std::mem::replace(
                &mut *self.0.lock().unwrap_or_else(|e| e.into_inner()),
                Arc::downgrade(&publisher),
            );
            if let Some(old) = previous.upgrade() {
                // Wake waiters even if the superseded runner is still shutting down.
                old.send_modify(|_| {});
            }
            Feed(publisher)
        }

        // Poll only after Telegram signals a scan. Re-exporting a still
        // visible QR on every poll would invalidate it. Each runner has its own counter.
        pub(crate) fn login_updates(&self) -> u64 {
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .upgrade()
                .map_or(0, |feed| feed.borrow().login_updates)
        }

        pub(crate) async fn with_strict_order<F: Future>(self: &Arc<Self>, work: F) -> F::Output {
            let publisher = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let reader = publisher.upgrade().map(|feed| feed.subscribe());
            STRICT
                .scope(
                    Subscription {
                        owner: self.clone(),
                        publisher,
                        reader,
                    },
                    work,
                )
                .await
        }
    }

    impl Feed {
        fn update(&self, update: &tl::enums::Update) {
            if matches!(update, tl::enums::Update::LoginToken) {
                self.0.send_modify(|history| {
                    history.login_updates = history.login_updates.wrapping_add(1);
                });
                return;
            }
            let tl::enums::Update::DeleteScheduledMessages(delivery) = update else {
                return;
            };
            let Some(sent) = &delivery.sent_messages else {
                return;
            };
            if sent.is_empty() || sent.len() != delivery.messages.len() {
                return;
            }
            let peer = PeerId::from(delivery.peer.clone());
            self.0.send_modify(|history| {
                let recent = &mut history.deliveries;
                for (&scheduled, &posted) in delivery.messages.iter().zip(sent) {
                    if scheduled > 0 && posted > 0 {
                        if recent.len() == MAX_RECENT_DELIVERIES {
                            recent.pop_front();
                        }
                        recent.push_back((peer, scheduled, posted));
                    }
                }
            });
        }

        pub(crate) fn observe(&self, incoming: UpdatesLike) {
            let UpdatesLike::Updates(updates) = incoming else {
                return;
            };
            match updates {
                tl::enums::Updates::UpdateShort(single) => self.update(&single.update),
                tl::enums::Updates::Updates(group) => {
                    group.updates.iter().for_each(|update| self.update(update))
                }
                tl::enums::Updates::Combined(group) => {
                    group.updates.iter().for_each(|update| self.update(update))
                }
                _ => {}
            }
        }

        pub(crate) async fn drive<F: Future>(
            self,
            runner: F,
            mut updates: tokio::sync::mpsc::UnboundedReceiver<UpdatesLike>,
        ) -> F::Output {
            tokio::pin!(runner);
            tokio::select! {
                result = &mut runner => result,
                () = async {
                    while let Some(update) = updates.recv().await {
                        self.observe(update);
                    }
                } => runner.await,
            }
        }
    }

    pub(crate) fn strict() -> bool {
        STRICT.try_with(|_| ()).is_ok()
    }

    pub(super) fn recent_delivery(peer: PeerId, scheduled_id: i32) -> Result<Option<i32>, String> {
        STRICT
            .try_with(|subscription| {
                let current = subscription
                    .owner
                    .0
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if !current.ptr_eq(&subscription.publisher) || current.strong_count() == 0 {
                    return Err(DISCONNECTED.to_owned());
                }
                let reader = subscription.reader.as_ref().ok_or(DISCONNECTED)?;
                Ok(reader
                    .borrow()
                    .deliveries
                    .iter()
                    .rev()
                    .find(|&&(p, id, _)| p == peer && id == scheduled_id)
                    .map(|x| x.2))
            })
            .map_err(|_| DISCONNECTED.to_string())?
    }

    pub(super) async fn await_observed(peer: PeerId, scheduled_id: i32) -> Result<i32, String> {
        let subscription = STRICT.try_with(Clone::clone).map_err(|_| DISCONNECTED)?;
        let mut reader = subscription.reader.ok_or(DISCONNECTED)?;
        let wait = async {
            loop {
                let current = subscription
                    .owner
                    .0
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if !current.ptr_eq(&subscription.publisher) || current.strong_count() == 0 {
                    return Err(DISCONNECTED.to_owned());
                }
                if let Some(&(_, _, posted)) = reader
                    .borrow_and_update()
                    .deliveries
                    .iter()
                    .rev()
                    .find(|&&(p, scheduled, _)| p == peer && scheduled == scheduled_id)
                {
                    return Ok(posted);
                }
                reader
                    .changed()
                    .await
                    .map_err(|_| DISCONNECTED.to_owned())?;
            }
        };
        tokio::time::timeout(Duration::from_secs(300), wait)
            .await
            .map_err(|_| "Telegram is still processing the video. Retry this upload after it appears in the channel.".to_owned())?
    }
}

#[cfg(desktop)]
pub(crate) async fn wait_for_delivery(peer: PeerId, scheduled_id: i32) -> Result<i32, String> {
    checkpoint::remember(peer, scheduled_id).await?;
    // The queue awaits the final ID after the ordinary leaf has settled quota.
    if checkpoint::managed() {
        return Ok(checkpoint::recorded_delivery().unwrap_or(scheduled_id));
    }
    let id = await_observed(peer, scheduled_id).await?;
    checkpoint::delivered(id).await
}
