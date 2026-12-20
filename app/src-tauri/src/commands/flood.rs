//! Telegram waits follow the originating account across worker, queue and
//! session changes. The profile journal is independent of mutable job rows.
#[cfg(desktop)]
mod journal;
mod wait;
#[cfg(desktop)]
pub(crate) use journal::{load, prepare};
pub(crate) use wait::{Operation, Scope, Wait};

use super::TelegramState;
use crate::vpn_optimizer::NetworkConfig;
use crate::workspace::AccountGuard;
use serde::Serialize;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::{Emitter, Manager};
use tokio::sync::Mutex;

pub(crate) const DEFERRED: &str =
    "TELEGRAM_COOLDOWN: Telegram is limiting requests. Try again later.";

pub(crate) fn now_millis() -> i64 {
    #[cfg(feature = "native-e2e")]
    if let Some(now) = crate::native_e2e::flood_wait::clock() {
        return now;
    }
    crate::app_time::unix_millis()
}

#[derive(Clone, Copy)]
struct Deadline {
    at: i64,
    started: Instant,
    duration_ms: i64,
}

impl Deadline {
    fn new(at: i64) -> Self {
        Self {
            at,
            started: Instant::now(),
            duration_ms: at.saturating_sub(now_millis()).max(0),
        }
    }
    fn effective(self, now: i64) -> i64 {
        #[cfg(feature = "native-e2e")]
        if crate::native_e2e::flood_wait::clock().is_some() {
            return self.at;
        }
        // A forward clock correction must not release a running wait early.
        let elapsed = i64::try_from(self.started.elapsed().as_millis()).unwrap_or(i64::MAX);
        let remaining = self.duration_ms.saturating_sub(elapsed);
        if remaining > 0 && now > self.at.saturating_sub(remaining).saturating_add(10) {
            now.saturating_add(remaining)
        } else {
            self.at
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Deadlines(HashMap<Scope, Deadline>);

impl Deadlines {
    fn extend(&mut self, scope: Scope, at: i64) {
        let now = now_millis();
        if self.0.get(&scope).is_none_or(|old| old.effective(now) < at) {
            self.0.insert(scope, Deadline::new(at));
        }
    }

    // At most three lookups per job, including large folder queues.
    pub(crate) fn applicable(&self, operation: Operation, now: i64) -> (i64, Scope) {
        let mut best = (0, Scope::Account);
        let mut include = |scope| {
            if let Some(value) = self.0.get(&scope) {
                let at = value.effective(now);
                if at > best.0 && at > now {
                    best = (at, scope);
                }
            }
        };
        include(Scope::Account);
        match operation {
            Operation::General => {}
            Operation::UploadRequest => include(Scope::Upload),
            Operation::Download => include(Scope::Download),
            Operation::Upload(folder) => {
                include(Scope::Upload);
                include(Scope::Send(folder));
            }
        }
        best
    }
}

#[derive(Default)]
struct Mounted {
    session: Option<u64>,
    waits: Deadlines,
    dirty: HashMap<Scope, i64>,
    previous: Option<(Instant, i64)>,
}

impl Mounted {
    fn recheck_clock(&mut self) {
        let now = now_millis();
        let previous = self.previous.replace((Instant::now(), now));
        let Some((started, wall)) = previous else {
            return;
        };
        let elapsed = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        if now.saturating_sub(wall).saturating_sub(elapsed) <= 1_000 {
            return;
        }
        // Preserve residual monotonic time across another restart following
        // a substantial forward clock jump, even for a removed queue row.
        for (&scope, deadline) in &mut self.waits.0 {
            let at = deadline.effective(now);
            if at > deadline.at {
                deadline.at = at;
                self.dirty.insert(scope, at);
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Owners {
    entries: Mutex<HashMap<(PathBuf, i64), Mounted>>,
}

impl Owners {
    pub(crate) async fn admit_upload(
        &self,
        account: &AccountGuard,
        folder: Option<i64>,
    ) -> Result<(), String> {
        let (until, _) = self
            .access(account, None, |waits| {
                waits.applicable(Operation::Upload(folder), now_millis())
            })
            .await?;
        if until > 0 {
            return Err(DEFERRED.into());
        }
        Ok(())
    }

    async fn access<T>(
        &self,
        account: &AccountGuard,
        extend: Option<(Scope, i64)>,
        read: impl FnOnce(&Deadlines) -> T,
    ) -> Result<T, String> {
        let mut entries = self.entries.lock().await;
        account.validate()?;
        let entry = entries
            .entry((account.root.clone(), account.owner))
            .or_default();
        entry.recheck_clock();
        if let Some((scope, at)) = extend {
            entry.waits.extend(scope, at);
            entry
                .dirty
                .insert(scope, entry.waits.0[&scope].effective(now_millis()));
        }
        if entry.session != Some(account.generation()) || !entry.dirty.is_empty() {
            // No SQLite work on ordinary part admission. Serialize the rare
            // write with loading, retain dirty waits when interrupted, and
            // never hold a synchronous account fence across an await.
            #[cfg(desktop)]
            let saved = {
                let changes = entry
                    .dirty
                    .iter()
                    .map(|(&scope, &at)| (scope, at))
                    .collect();
                journal::sync(account, changes).await?
            };
            // Only the desktop queue owns a durable transfer database.
            #[cfg(not(desktop))]
            let saved = Deadlines::default();
            let now = now_millis();
            entry
                .waits
                .0
                .retain(|_, deadline| deadline.effective(now) > now);
            for (scope, deadline) in saved.0 {
                entry.waits.extend(scope, deadline.at);
            }
            entry.dirty.clear();
            entry.session = Some(account.generation());
        }
        account.validate()?;
        Ok(read(&entry.waits))
    }
}

impl TelegramState {
    pub(crate) async fn deadlines(&self, account: &AccountGuard) -> Result<Deadlines, String> {
        self.flood_owners.access(account, None, Clone::clone).await
    }
    /// A failed deadline write prevents dispatch. Keep displaying the
    /// in-memory hold and the failed transfer so the queue remains usable.
    #[cfg(desktop)]
    pub(crate) async fn visible_deadlines(
        &self,
        account: &AccountGuard,
    ) -> Result<Deadlines, String> {
        let entries = self.flood_owners.entries.lock().await;
        account.validate()?;
        if let Some(entry) = entries.get(&(account.root.clone(), account.owner)) {
            if entry.session == Some(account.generation()) || !entry.dirty.is_empty() {
                return Ok(entry.waits.clone());
            }
        }
        drop(entries);
        self.deadlines(account).await
    }

    pub(crate) async fn operation_deadline(
        &self,
        account: &AccountGuard,
        operation: Operation,
    ) -> Result<i64, String> {
        self.flood_owners
            .access(account, None, |waits| {
                waits.applicable(operation, now_millis()).0
            })
            .await
    }
    pub(crate) async fn record_wait(
        &self,
        account: &AccountGuard,
        operation: Operation,
        wait: Wait,
    ) -> Result<i64, String> {
        self.record_wait_scope(account, operation, wait)
            .await
            .map(|(at, _)| at)
    }
    pub(crate) async fn record_wait_scope(
        &self,
        account: &AccountGuard,
        operation: Operation,
        wait: Wait,
    ) -> Result<(i64, Scope), String> {
        let scope = wait.scope(operation);
        let result = self
            .flood_owners
            .access(
                account,
                Some((scope, wait.deadline(now_millis()))),
                |waits| waits.applicable(operation, now_millis()),
            )
            .await;
        self.flood_notify.notify_waiters();
        result
    }

    /// Apply the same admission policy to direct commands and queue leaves.
    /// A deeper layer that already stored a reply returns DEFERRED, so its
    /// absolute deadline is never recalculated by a caller.
    pub(crate) async fn finish_operation<T>(
        &self,
        account: &AccountGuard,
        operation: Operation,
        result: Result<T, String>,
    ) -> Result<T, String> {
        if let Err(error) = &result {
            if let Some(wait) = Wait::parse(error) {
                self.record_wait(account, operation, wait).await?;
                return Err(DEFERRED.into());
            }
        }
        result
    }

    pub(crate) async fn wait_for_operation(
        &self,
        account: &AccountGuard,
        operation: Operation,
        tid: &str,
        allow_wait: bool,
    ) -> Result<(), String> {
        let mut lifecycle = self.sync_readiness.subscribe();
        loop {
            // Register before inspecting cancellation so no wakeup is lost.
            let changed = self.flood_notify.notified();
            if !tid.is_empty() && self.cancelled_transfers.read().await.contains(tid) {
                self.cancelled_transfers.write().await.remove(tid);
                return Err("Transfer cancelled".into());
            }
            let delay = self
                .operation_deadline(account, operation)
                .await?
                .saturating_sub(now_millis());
            if delay <= 0 {
                return Ok(());
            }
            // This bounds worker occupancy, not the server's deadline.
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
    owner_id: String,
    wait_kind: &'static str,
    retry_at: u64,
    seconds: u64,
    active: bool,
}

pub(crate) async fn wait_for_telegram_cooldown(
    app: &tauri::AppHandle,
    operation: &'static str,
    folder: Option<i64>,
    wait: Wait,
    account: &AccountGuard,
    tid: &str,
    can_retry: bool,
) -> Result<(), String> {
    let state = app.state::<TelegramState>();
    let op = Operation::Upload(folder);
    let (retry_at, scope) = state.record_wait_scope(account, op, wait).await?;
    let remaining = retry_at.saturating_sub(now_millis()).max(0) as u64;
    let respect = app
        .state::<Arc<NetworkConfig>>()
        .should_respect_flood_wait();
    let announce = |active| {
        app.emit(
            "telegram-cooldown",
            TelegramCooldownPayload {
                operation,
                owner_id: account.owner.to_string(),
                wait_kind: scope.name(),
                retry_at: retry_at as u64,
                seconds: if active { remaining.div_ceil(1000) } else { 0 },
                active,
            },
        )
    };
    let _ = announce(true);
    if !can_retry || !respect || remaining > 300_000 {
        return Err(DEFERRED.into());
    }
    let result = state.wait_for_operation(account, op, tid, true).await;
    // A cancelled caller frees its worker, not Telegram's deadline.
    if result.is_ok() && account.validate().is_ok() {
        let _ = announce(false);
    }
    result
}
