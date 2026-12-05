//! Telegram rate limits follow the owner across connections and profile
//! changes. The common read path for the active owner is lock-free.
use super::TelegramState;
use crate::vpn_optimizer::NetworkConfig;
use crate::{app_time::unix_millis, workspace::AccountGuard};
use serde::Serialize;
use std::sync::Arc;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicI64, Ordering},
        Mutex,
    },
    time::Duration,
};
use tauri::{Emitter, Manager};

pub(crate) const DEFERRED: &str =
    "TELEGRAM_COOLDOWN: Telegram is limiting requests. Try again later.";

#[derive(Default)]
pub(crate) struct Owners {
    active: AtomicI64,
    inactive: Mutex<HashMap<i64, i64>>,
}

pub(crate) fn seconds(error: &str) -> Option<u64> {
    super::utils::flood_wait_seconds(&error.to_ascii_uppercase()).map(|s| s.clamp(1, 3600))
}
pub(crate) fn deadline(seconds: u64, now: i64) -> i64 {
    use rand::Rng;
    let wait = seconds.clamp(1, 3600) as i64 * 1000;
    now.saturating_add(wait)
        .saturating_add(rand::rng().random_range(wait / 10..=wait / 5))
}

impl TelegramState {
    /// Call only inside AccountGuard::commit, which serializes owner switches
    /// and deadlines against late replies from a disconnected client.
    fn mount_flood_owner(&self, owner: i64) -> Result<(), String> {
        let owners = &self.flood_owners;
        let old = owners.active.load(Ordering::Acquire);
        if old != owner {
            let mut saved = owners
                .inactive
                .lock()
                .map_err(|_| "Cooldown state unavailable")?;
            let now = unix_millis();
            saved.retain(|_, v| *v > now);
            let previous = self.flood_wait_until_ms.load(Ordering::Acquire);
            if old > 0 && previous > now {
                saved.insert(old, previous);
            }
            self.flood_wait_until_ms
                .store(saved.remove(&owner).unwrap_or_default(), Ordering::Release);
            owners.active.store(owner, Ordering::Release);
        }
        Ok(())
    }
    pub(crate) fn flood_deadline(&self, account: &AccountGuard) -> Result<i64, String> {
        if self.flood_owners.active.load(Ordering::Acquire) != account.owner {
            account.commit(|| self.mount_flood_owner(account.owner))?;
        }
        Ok(self.flood_wait_until_ms.load(Ordering::Acquire))
    }
    pub(crate) fn extend_flood(&self, account: &AccountGuard, until: i64) -> Result<i64, String> {
        account.commit(|| {
            self.mount_flood_owner(account.owner)?;
            let previous = self.flood_wait_until_ms.fetch_max(until, Ordering::AcqRel);
            if until > previous {
                self.flood_notify.notify_waiters();
            }
            Ok(previous.max(until))
        })
    }
    pub(crate) fn record_flood_wait(
        &self,
        account: &AccountGuard,
        seconds: u64,
    ) -> Result<i64, String> {
        self.extend_flood(account, deadline(seconds, unix_millis()))
    }
    pub(crate) async fn wait_for_flood_cooldown(
        &self,
        account: &AccountGuard,
        tid: &str,
        allow_wait: bool,
    ) -> Result<(), String> {
        let mut lifecycle = self.sync_readiness.subscribe();
        loop {
            // Register before inspecting cancellation so no wakeup is lost.
            let changed = self.flood_notify.notified();
            account.validate()?;
            if !tid.is_empty() && self.cancelled_transfers.read().await.contains(tid) {
                self.cancelled_transfers.write().await.remove(tid);
                return Err("Transfer cancelled".into());
            }
            let delay = self.flood_deadline(account)?.saturating_sub(unix_millis());
            if delay <= 0 {
                return Ok(());
            }
            // Do not occupy a worker slot through an extended cooldown.
            if !allow_wait || delay > 300_000 {
                return Err(DEFERRED.into());
            }
            tokio::select! {
                _=changed=>{}
                _=lifecycle.changed()=>{}
                _=account.replaced()=>{}
                _=tokio::time::sleep(Duration::from_millis(delay as u64))=>{}
            }
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TelegramCooldownPayload {
    operation: &'static str,
    retry_at: u64,
    seconds: u64,
    active: bool,
}

pub(crate) async fn wait_for_telegram_cooldown(
    app: &tauri::AppHandle,
    operation: &'static str,
    seconds: u64,
    account: &crate::workspace::AccountGuard,
    tid: &str,
    can_retry: bool,
) -> Result<(), String> {
    let state = app.state::<TelegramState>();
    let retry_at = state.record_flood_wait(account, seconds)?;
    let remaining = retry_at
        .saturating_sub(crate::app_time::unix_millis())
        .max(0) as u64;
    let respect = app
        .state::<Arc<NetworkConfig>>()
        .should_respect_flood_wait();
    // Let the durable engine free the slot. It uses the existing deadline
    // directly, without treating the jittered duration as a new wait.
    if !can_retry || !respect || remaining > 300_000 {
        return Err(crate::commands::flood::DEFERRED.into());
    }
    let announce = |active| {
        app.emit(
            "telegram-cooldown",
            TelegramCooldownPayload {
                operation,
                retry_at: retry_at as u64,
                seconds: if active { remaining.div_ceil(1000) } else { 0 },
                active,
            },
        )
    };
    let _ = announce(true);
    let result = state.wait_for_flood_cooldown(account, tid, true).await;
    if account.validate().is_ok() {
        let _ = announce(false);
    }
    result
}
