use super::*;
use crate::{api_secret, workspace};

fn create_private(path: &Path) -> Result<(), String> {
    check_node(path, true)?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .recursive(false)
        .create(path)
        .map_err(|e| e.to_string())
}

pub(crate) fn new_draft(root: &Path) -> Result<PathBuf, String> {
    let profiles = root.join("profiles");
    check_node(&profiles, true)?;
    if !profiles.exists() {
        create_private(&profiles)?;
    }
    let path = profiles.join(format!(".login-{}", uuid::Uuid::new_v4()));
    create_private(&path)?;
    Ok(path)
}

pub(crate) fn set_draft(root: &Path, draft: Option<PathBuf>) {
    BINDINGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(root.to_owned())
        .or_default()
        .draft = draft;
}

fn is_draft(path: &Path) -> bool {
    path.file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix(".login-"))
        .is_some_and(|suffix| uuid::Uuid::parse_str(suffix).is_ok())
}

pub(crate) fn discard_draft(root: &Path, path: &Path) -> Result<(), String> {
    if path.parent() != Some(root.join("profiles").as_path())
        || !is_draft(path)
        || draft(root).as_deref() == Some(path)
    {
        return Err(INVALID.into());
    }
    check_node(&root.join("profiles"), true)?;
    check_node(path, true)?;
    api_secret::clear_draft(path);
    fs::remove_dir_all(path).map_err(|e| e.to_string())
}

// Called once after the single-instance plugin and before opening managed
// stores. Discard only transient login material from interrupted sign-ins.
pub(super) fn startup(root: &Path) -> Result<(), String> {
    let store = ProfileStore::load(root)?;
    let Some(owner) = store.active_owner else {
        return Ok(());
    };
    let dir = root.join("profiles");
    check_node(&dir, true)?;
    if dir.is_dir() {
        for file in fs::read_dir(&dir).map_err(|e| e.to_string())? {
            let path = file.map_err(|e| e.to_string())?.path();
            if is_draft(&path) {
                discard_draft(root, &path)?;
            }
        }
    }
    if !root.join(&store.get(owner)?.session_rel_path).exists() {
        let pending = new_draft(root)?;
        workspace::suspend();
        set_draft(root, Some(pending));
    }
    Ok(())
}

// Snapshot SQLite including committed WAL pages. Never copy a live DB file
// byte-for-byte or substitute another account's previously saved session.
pub(crate) fn prepare_secondary(
    root: &Path,
    owner: i64,
    pending: &Path,
) -> Result<PathBuf, String> {
    owner_ok(owner)?;
    let store = ProfileStore::load(root)?;
    let primary = store.primary_owner.ok_or(INVALID)? == owner;
    if draft(root).as_deref() != Some(pending) || !is_draft(pending) {
        return Err(INVALID.into());
    }
    validate_layout(root, owner, primary)?;
    check_node(pending, true)?;
    let source = pending.join("telegram.session");
    check_node(&source, false)?;
    let dir = if primary {
        root.to_owned()
    } else {
        root.join(format!("profiles/{owner}"))
    };
    if dir.join("telegram.session").exists() {
        return Err("Account already saved. Switch to the saved account instead.".into());
    }
    if !dir.exists() {
        create_private(&dir)?;
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        if dir.join(format!("telegram.session{suffix}")).exists() {
            return Err(INVALID.into());
        }
    }
    let snapshot = pending.join(format!("{}.session", uuid::Uuid::new_v4()));
    let result = (|| {
        crate::atomic_fs::write_private_atomic(&snapshot, &[]).map_err(|e| e.to_string())?;
        {
            let mut db = sqlite::Connection::open_with_flags(
                &source,
                sqlite::OpenFlags::new().with_read_only(),
            )
            .map_err(|e| e.to_string())?;
            db.set_busy_timeout(1500).map_err(|e| e.to_string())?;
            let mut statement = db.prepare("VACUUM INTO ?").map_err(|e| e.to_string())?;
            statement
                .bind((1, snapshot.to_str().ok_or(INVALID)?))
                .map_err(|e| e.to_string())?;
            statement.next().map_err(|e| e.to_string())?;
        }
        if workspace::read_session_identity(&snapshot)? != Some(owner) {
            return Err(INVALID.to_owned());
        }
        fs::OpenOptions::new()
            .write(true)
            .open(&snapshot)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
        api_secret::promote(pending, (!primary).then_some(owner))?;
        fs::rename(&snapshot, dir.join("telegram.session")).map_err(|e| e.to_string())?;
        Ok(dir)
    })();
    if result.is_err() {
        let _ = fs::remove_file(snapshot);
    }
    result
}

/// Removal is restricted to inactive, explicitly indexed profiles. Keep the
/// original primary ownership reservation, legacy databases and vault forever.
pub(crate) fn remove_inactive(root: &Path, owner: i64) -> Result<ProfileStore, String> {
    let mut store = ProfileStore::load(root)?;
    validate_target(root, &store, owner)?;
    if store.active_owner == Some(owner) {
        return Err("Switch accounts before removing this profile".into());
    }
    api_secret::delete_for_profile(root, owner)?;
    if store.primary_owner == Some(owner) {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let file = root.join(format!("telegram.session{suffix}"));
            if file.exists() {
                fs::remove_file(file).map_err(|e| e.to_string())?;
            }
        }
    } else {
        let dir = root.join(format!("profiles/{owner}"));
        if dir.exists() {
            fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        }
    }
    store.profiles.retain(|p| p.owner_id != owner);
    store.save(root)?;
    Ok(store)
}
