//! A switch never signs out of Telegram. Preflight target stores while the
//! current profile is intact, then fence readers until every handle agrees.
use super::{ensure_client_initialized, replace_auth_attempt, stop_runner, User};
use crate::{
    crypto::{state::CryptoState, vault::FileVault},
    db::{self, DbConnection},
    profiles::{self, ProfileStore},
    sync_engine::SyncEngine,
    transfer_engine::{PreparedStore, TransferEngine},
    workspace::{self, AccountGuard},
    TelegramState,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
};
use tauri::{AppHandle, Emitter, Manager};

type Result<T> = std::result::Result<T, String>;

#[cfg(feature = "native-e2e")]
pub(crate) struct FixtureProfileConnection;

static ACTION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static EPOCH: AtomicU64 = AtomicU64::new(0);
static RECOVERY_REQUIRED: AtomicBool = AtomicBool::new(false);

fn check_mount() -> Result<()> {
    if RECOVERY_REQUIRED.load(Ordering::Acquire) {
        return Err("ACCOUNT_UNAVAILABLE: Reopen the app to recover the selected account".into());
    }
    Ok(())
}

/// Commands waiting behind a switch must not act on the new profile.
pub(crate) async fn profile_action() -> Result<tokio::sync::MutexGuard<'static, ()>> {
    let epoch = EPOCH.load(Ordering::Acquire);
    let guard = ACTION.lock().await;
    check_mount()?;
    if epoch != EPOCH.load(Ordering::Acquire) {
        return Err("ACCOUNT_CHANGED: Retry for the selected account".into());
    }
    Ok(guard)
}

pub(crate) fn try_profile_action() -> Result<tokio::sync::MutexGuard<'static, ()>> {
    let guard = ACTION
        .try_lock()
        .map_err(|_| "ACCOUNT_CHANGED: Retry after the account transition")?;
    check_mount()?;
    Ok(guard)
}

fn data_root(app: &AppHandle) -> Result<PathBuf> {
    app.path().app_data_dir().map_err(|e| e.to_string())
}
fn parse_owner(id: &str) -> Result<i64> {
    id.parse::<i64>()
        .ok()
        .filter(|owner| *owner > 0 && owner.to_string() == id)
        .ok_or_else(|| "Invalid profile owner".to_string())
}

struct Selection {
    store: ProfileStore,
    draft: Option<PathBuf>,
}
impl Selection {
    fn current(root: &Path) -> Result<Self> {
        Ok(Self {
            store: ProfileStore::load(root)?,
            draft: profiles::draft(root),
        })
    }
    fn owner(&self) -> Option<i64> {
        self.store.active_owner.filter(|_| self.draft.is_none())
    }
    fn visible(&self) -> ProfileStore {
        let mut store = self.store.clone();
        store.active_owner = self.owner();
        store
    }
    fn directory(&self, root: &Path) -> Result<PathBuf> {
        if let Some(draft) = &self.draft {
            return Ok(draft.clone());
        }
        match self.owner() {
            Some(owner) => root
                .join(&self.store.get(owner)?.shares_db_rel_path)
                .parent()
                .map(Path::to_path_buf)
                .ok_or_else(|| "Invalid profile path".into()),
            None => Ok(root.into()),
        }
    }
    fn vault(&self, root: &Path) -> Result<PathBuf> {
        if let Some(draft) = &self.draft {
            return Ok(draft.join("vault.v2"));
        }
        match self.owner() {
            Some(owner) => Ok(root.join(&self.store.get(owner)?.vault_rel_path)),
            None => Ok(root.join("encryption/vault.v2")),
        }
    }
    fn install(&self, root: &Path) -> Result<()> {
        self.store.save(root)?;
        profiles::set_draft(root, self.draft.clone());
        Ok(())
    }
    fn preflight(&self, root: &Path) -> Result<(DbConnection, PreparedStore)> {
        if let Some(owner) = self.owner() {
            profiles::validate_target(root, &self.store, owner)?;
            let row = self.store.get(owner)?;
            if workspace::read_session_identity(&root.join(&row.session_rel_path))? != Some(owner) {
                return Err(
                    "ACCOUNT_CHANGED: Saved session does not match the selected profile".into(),
                );
            }
            if row.api_id <= 0 {
                return Err("The account's Telegram API ID is missing".into());
            }
        }
        let directory = self.directory(root)?;
        Ok((
            db::init_db_at(&directory)?,
            PreparedStore::open(&directory.join("transfers.db"))?,
        ))
    }
}

pub(super) async fn pause(app: &AppHandle) -> Result<()> {
    let sync = app.state::<SyncEngine>();
    if let Err(error) = sync.pause_for_profile().await {
        sync.resume_profile().await?;
        return Err(error);
    }
    let transfers = app.state::<Arc<TransferEngine>>();
    if let Err(error) = transfers.pause_for_profile().await {
        transfers.resume_profile();
        sync.resume_profile().await?;
        return Err(error);
    }
    Ok(())
}

/// No async lock is held by the account commit fence or database mutex while
/// waiting for the worker or runner to stop.
async fn disconnect(app: &AppHandle) {
    let state = app.state::<TelegramState>();
    state.sync_readiness.invalidate();
    stop_runner(&state).await;
    *state.client.lock().await = None;
    *state.session.lock().await = None;
    *state.api_id.lock().await = None;
    replace_auth_attempt(&state).await;
    app.state::<CryptoState>().lock();
    if let Some(config) = app.try_state::<crate::commands::streaming::StreamConfig>() {
        config.token.rotate();
    }
    let _ = app.emit("vault-locked", "account_switch");
    crate::commands::utils::clear_peer_cache(&state.peer_cache).await;
    state.active_file_loads.write().await.clear();
    state.cancelled_transfers.write().await.clear();
}

pub(super) fn deactivate(app: &AppHandle, root: &Path, owner: i64) -> Result<()> {
    crate::external_files::invalidate_account(root, owner)?;
    workspace::remote_changes::invalidate_owner(owner);
    let db = app.state::<DbConnection>();
    let conn = db.lock().map_err(|e| e.to_string())?;
    crate::folder_layout::deactivate(&conn, root, Some(owner))
}

async fn activate(app: &AppHandle, root: &Path, selection: &Selection) -> Result<()> {
    app.state::<CryptoState>()
        .switch_vault(Box::new(FileVault::new(selection.vault(root)?)));
    let Some(owner) = selection.owner() else {
        // Draft services stay paused and all workspace reads stay suspended
        // until Telegram confirms ownership and the session is promoted.
        return Ok(());
    };
    let profile = selection.store.get(owner)?;
    workspace::remote_changes::invalidate_owner(owner);
    {
        let db = app.state::<DbConnection>();
        let conn = db.lock().map_err(|e| e.to_string())?;
        crate::folder_layout::activate(&conn, root, owner)?;
    }
    let state = app.state::<TelegramState>();
    *state.api_id.lock().await = Some(profile.api_id);
    ensure_client_initialized(app, &state, profile.api_id).await?;
    workspace::resume();
    AccountGuard::open(root, Some(&owner.to_string()))?.validate()?;
    // Sync independently verifies the connected user. An offline selection
    // cannot mark readiness for an unverified runner.
    app.state::<Arc<TransferEngine>>().resume_profile();
    app.state::<SyncEngine>().resume_profile().await
}

async fn change(
    app: &AppHandle,
    root: &Path,
    previous: Selection,
    next: Selection,
) -> Result<ProfileStore> {
    if previous.directory(root)? == next.directory(root)? {
        return Err("Account stores are already mounted".into());
    }
    let (db, mut queue) = next.preflight(root)?;
    pause(app).await?;
    workspace::suspend();
    disconnect(app).await;
    let current_db = app.state::<DbConnection>();
    let engine = app.state::<Arc<TransferEngine>>();
    let mut db_changed = false;
    let mut queue_changed = false;
    let mut selection_changed = false;
    let attempt = async {
        if let Some(owner) = previous.owner() {
            deactivate(app, root, owner)?;
        }
        next.install(root)?;
        selection_changed = true;
        db::switch_database(current_db.inner(), &db)?;
        db_changed = true;
        engine.switch_store(&mut queue).await?;
        queue_changed = true;
        activate(app, root, &next).await
    }
    .await;
    EPOCH.fetch_add(1, Ordering::AcqRel);
    if let Err(error) = attempt {
        // Roll back only swaps that completed. If rollback itself fails,
        // leave guards suspended instead of serving mismatched stores.
        let rollback = async {
            pause(app).await?;
            workspace::suspend();
            disconnect(app).await;
            if queue_changed {
                engine.switch_store(&mut queue).await?;
            }
            if db_changed {
                db::switch_database(current_db.inner(), &db)?;
            }
            if selection_changed {
                previous.install(root)?;
            }
            activate(app, root, &previous).await
        }
        .await;
        if let Err(recovery) = rollback {
            RECOVERY_REQUIRED.store(true, Ordering::Release);
            workspace::suspend();
            disconnect(app).await;
            return Err(format!(
                "Profile switch failed ({error}). Reopen the app to recover ({recovery})."
            ));
        }
        return Err(error);
    }
    // Close the old SQLite handles before deleting disposable draft files.
    drop(queue);
    drop(db);
    if let Some(draft) = previous.draft {
        if let Err(error) = profiles::discard_draft(root, &draft) {
            // Windows may hold the captured session open until this login
            // command returns. Retry deletion after its handles are released.
            log::debug!("Deferring cleanup of the pending sign-in: {error}");
            let root = root.to_owned();
            tauri::async_runtime::spawn(async move {
                for delay in [100, 500, 2_000, 5_000] {
                    tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                    if profiles::discard_draft(&root, &draft).is_ok() {
                        return;
                    }
                }
                log::warn!("Unable to remove the temporary sign-in files");
            });
        }
    }
    let visible = next.visible();
    let _ = app.emit("account-switched", &visible);
    Ok(visible)
}

#[tauri::command]
pub async fn cmd_list_profiles(app: AppHandle) -> Result<ProfileStore> {
    let _action = profile_action().await?;
    let root = data_root(&app)?;
    if profiles::draft(&root).is_none() {
        profiles::initialize(&root)?;
    }
    Ok(Selection::current(&root)?.visible())
}

#[tauri::command]
pub async fn cmd_switch_profile(app: AppHandle, owner_id: String) -> Result<ProfileStore> {
    let _action = profile_action().await?;
    let root = data_root(&app)?;
    let previous = Selection::current(&root)?;
    let owner = parse_owner(&owner_id)?;
    if previous.owner() == Some(owner) {
        AccountGuard::open(&root, Some(&owner_id))?.validate()?;
        return Ok(previous.visible());
    }
    let mut store = previous.store.clone();
    store.select(owner)?;
    change(&app, &root, previous, Selection { store, draft: None }).await
}

async fn begin(app: &AppHandle, root: &Path, previous: Selection) -> Result<ProfileStore> {
    if previous.draft.is_some() {
        return Ok(previous.visible());
    }
    if previous.store.profiles.len() >= 5
        && previous
            .store
            .profiles
            .iter()
            .all(|row| root.join(&row.session_rel_path).is_file())
    {
        return Err("Up to five Telegram accounts can be saved".into());
    }
    let draft = profiles::new_draft(root)?;
    let next = Selection {
        store: previous.store.clone(),
        draft: Some(draft.clone()),
    };
    let result = change(app, root, previous, next).await;
    if result.is_err() && profiles::draft(root).is_none() {
        let _ = profiles::discard_draft(root, &draft);
    }
    result
}

#[tauri::command]
pub async fn cmd_begin_add_profile(app: AppHandle) -> Result<ProfileStore> {
    let _action = profile_action().await?;
    let root = data_root(&app)?;
    if profiles::draft(&root).is_none() {
        profiles::initialize(&root)?;
    }
    let selected = Selection::current(&root)?;
    if selected.store.primary_owner.is_none() {
        return Err("Sign in before adding an account".into());
    }
    begin(&app, &root, selected).await
}

#[tauri::command]
pub async fn cmd_remove_profile(app: AppHandle, owner_id: String) -> Result<ProfileStore> {
    let _action = profile_action().await?;
    let root = data_root(&app)?;
    let owner = parse_owner(&owner_id)?;
    let selected = Selection::current(&root)?;
    if selected.store.active_owner == Some(owner) {
        return Err("Switch away from this account before removing it".into());
    }
    selected.store.get(owner)?;
    crate::external_files::invalidate_account(&root, owner)?;
    workspace::remote_changes::invalidate_owner(owner);
    let store = profiles::remove_inactive(&root, owner)?;
    Ok(Selection {
        store,
        draft: selected.draft,
    }
    .visible())
}

pub(super) fn verify_saved_session(root: &Path) -> Result<()> {
    let selected = Selection::current(root)?;
    if let Some(owner) = selected.owner() {
        profiles::validate_target(root, &selected.store, owner)?;
        if workspace::read_session_identity(&profiles::active_session_path(root)?)? != Some(owner) {
            return Err(
                "ACCOUNT_CHANGED: Saved session does not match the selected profile".into(),
            );
        }
    }
    Ok(())
}

pub(super) fn outgoing_owner(root: &Path) -> Result<Option<i64>> {
    let selected = Selection::current(root)?;
    if let Some(owner) = selected.owner() {
        profiles::validate_target(root, &selected.store, owner)?;
        let path = profiles::active_session_path(root)?;
        if path.is_file() && workspace::read_session_identity(&path)?.is_some_and(|id| id != owner)
        {
            return Err("ACCOUNT_CHANGED: Refusing to remove a different session".into());
        }
    }
    Ok(selected.owner())
}

/// Retain this owner's databases and vault. The next login starts in a draft.
pub(super) async fn signed_out(app: &AppHandle, root: &Path) -> Result<()> {
    EPOCH.fetch_add(1, Ordering::AcqRel);
    let selected = Selection::current(root)?;
    if let Some(owner) = selected.owner() {
        crate::api_secret::delete_for_profile(root, owner)?;
        begin(app, root, selected).await?;
    }
    Ok(())
}

pub(super) async fn prepare_login(app: &AppHandle) -> Result<()> {
    let root = data_root(app)?;
    let selected = Selection::current(&root)?;
    if let Some(owner) = selected.owner() {
        if root
            .join(&selected.store.get(owner)?.session_rel_path)
            .exists()
        {
            // Grammers can cache a self peer before returning a password
            // result. Never let a new sign-in write an indexed session.
            return Err(
                "Use Add account, or sign out of the saved account before signing in again.".into(),
            );
        }
        begin(app, &root, selected).await?;
    }
    Ok(())
}

pub(super) fn connection_api_id(app: &AppHandle, requested: i32) -> Result<i32> {
    let root = data_root(app)?;
    let selected = Selection::current(&root)?;
    if let Some(owner) = selected.owner() {
        profiles::validate_target(&root, &selected.store, owner)?;
        let profile = selected.store.get(owner)?;
        if workspace::read_session_identity(&root.join(&profile.session_rel_path))? != Some(owner) {
            return Err(
                "ACCOUNT_CHANGED: Saved session does not match the selected profile".into(),
            );
        }
        if profile.api_id > 0 {
            return Ok(profile.api_id);
        }
        // Pre-profile installations retained the public ID in frontend settings.
        if requested > 0 {
            let mut store = selected.store.clone();
            store.record(
                owner,
                requested,
                profile.display_name.clone(),
                profile.username.clone(),
            )?;
            store.save(&root)?;
        }
    }
    if requested <= 0 {
        return Err("Invalid Telegram API ID".into());
    }
    Ok(requested)
}

/// Called only with a verified Telegram response on the current connection.
/// The draft's self peer is stored by AuthenticationSession before promotion.
pub(crate) async fn finish_profile_login(app: &AppHandle, user: &User) -> Result<()> {
    let root = data_root(app)?;
    let previous = Selection::current(&root)?;
    let state = app.state::<TelegramState>();
    let api_id = state
        .api_id
        .lock()
        .await
        .ok_or("Telegram API ID unavailable")?;
    let owner = user.bare_id();
    let mut name = user.full_name();
    if name.trim().is_empty() {
        name = owner.to_string();
    }
    let username = user.username().map(str::to_owned);
    let mut store = previous.store.clone();
    if let Some(draft) = &previous.draft {
        if workspace::read_session_identity(&profiles::active_session_path(&root)?)? != Some(owner)
        {
            return Err("ACCOUNT_CHANGED: Sign-in did not confirm the current session".into());
        }
        store.record(owner, api_id, name, username)?;
        store.select(owner)?;
        profiles::prepare_secondary(&root, owner, draft)?;
        // The new authorization is now durable. Save it with the *previous*
        // selection first, so a crash or a failed DB switch still leaves the
        // confirmed account selectable on restart.
        let mut recoverable = store.clone();
        recoverable.active_owner = previous.store.active_owner;
        recoverable.save(&root)?;
        let previous = Selection {
            store: recoverable,
            draft: previous.draft,
        };
        change(app, &root, previous, Selection { store, draft: None }).await?;
    } else {
        AccountGuard::open(&root, Some(&owner.to_string()))?.validate()?;
        if let Some(current) = previous.owner() {
            if current != owner {
                return Err("ACCOUNT_CHANGED: Sign-in confirmed a different account".into());
            }
            let p = store.get(owner)?;
            if p.api_id == api_id && p.display_name == name && p.username == username {
                return Ok(());
            }
        }
        store.record(owner, api_id, name, username)?;
        store.select(owner)?;
        store.save(&root)?;
    }
    Ok(())
}
