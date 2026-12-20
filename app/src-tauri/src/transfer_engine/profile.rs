use super::*;

/// Open and recover the inactive profile's queue before touching the live
/// one. After the exchange this holds the outgoing state for rollback.
pub(crate) struct PreparedStore {
    store: TransferStore,
    jobs: HashMap<String, TransferJob>,
}

impl PreparedStore {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let (store, jobs) = TransferStore::open(path)?;
        Ok(Self {
            store,
            jobs: jobs.into_iter().map(|job| (job.id.clone(), job)).collect(),
        })
    }
}

impl TransferEngine {
    /// Stop claims and persist pauses in a single batch. A worker still
    /// owns its completion: a confirmed publication wins the pause race.
    pub(crate) async fn pause_for_profile(&self) -> Result<(), String> {
        {
            let _mutation = self.mutation_lock.lock().await;
            if !self.pending_commits.lock().await.is_empty() {
                return Err(
                    "PERSISTENCE_ERROR: Save pending transfer results before switching".into(),
                );
            }
            let active = self.active.lock().await;
            let mut jobs = self.jobs.write().await;
            let changes: Vec<_> = jobs
                .values()
                .filter(|job| {
                    !job.status.is_terminal()
                        && !matches!(
                            job.status,
                            TransferStatus::Paused | TransferStatus::WaitingForUnlock
                        )
                })
                .cloned()
                .map(|mut job| {
                    job.status = TransferStatus::Paused;
                    job.speed_bytes_per_sec = 0;
                    job.revision = job.revision.saturating_add(1);
                    job.updated_at = now_millis();
                    job
                })
                .collect();
            if !changes.is_empty() {
                commit_jobs(&self.store, &mut jobs, &changes).await?;
            }
            drop(jobs);
            for job in &changes {
                self.emit_job(job);
            }
            self.profile_paused.store(true, Ordering::Release);
            for id in active.keys() {
                commands::fs::cancel_running_transfer(
                    id.clone(),
                    self.app.state::<TelegramState>(),
                )
                .await?;
            }
        }
        // Do not hold the mutation lock while a worker needs it to finish.
        // A stalled worker prevents the switch rather than being detached.
        let drain = async {
            loop {
                let changed = self.changes.notified();
                {
                    let _mutation = self.mutation_lock.lock().await;
                    if self.active.lock().await.is_empty() {
                        if !self.pending_commits.lock().await.is_empty() {
                            return Err("PERSISTENCE_ERROR: Transfer result not yet saved".into());
                        }
                        return Ok(());
                    }
                }
                changed.await;
            }
        };
        tokio::time::timeout(WITHDRAW_SETTLE_TIMEOUT, drain)
            .await
            .map_err(|_| "Transfers are still stopping. Retry the profile switch.".to_string())?
    }

    pub(crate) async fn switch_store(&self, candidate: &mut PreparedStore) -> Result<(), String> {
        let _mutation = self.mutation_lock.lock().await;
        if !self.profile_paused.load(Ordering::Acquire)
            || !self.active.lock().await.is_empty()
            || !self.pending_commits.lock().await.is_empty()
        {
            return Err("Cannot switch a running transfer queue".into());
        }
        let mut jobs = self.jobs.write().await;
        let mut tokens = self.prompt_tokens.lock().await;
        let mut checkpoints = self.progress_checkpoints.lock().await;
        let mut startup = self
            .startup_jobs
            .lock()
            .map_err(|_| "Startup queue unavailable")?;
        crate::db::switch_database(&self.store.connection, &candidate.store.connection)?;
        std::mem::swap(&mut *jobs, &mut candidate.jobs);
        tokens.clear();
        checkpoints.clear();
        *startup = None;
        *self
            .displayed_waits
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.changes.notify_waiters();
        self.video_controls.notify_waiters();
        Ok(())
    }

    pub(crate) fn resume_profile(&self) {
        self.profile_paused.store(false, Ordering::Release);
        self.notify.notify_one();
    }
}
