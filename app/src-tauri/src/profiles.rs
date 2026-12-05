//! Desktop account bindings. Persist only validated, fixed relative layouts.
//! The original owner's files never leave the application data root.
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

const INDEX: &str = "profiles.json";
const INVALID: &str = "ACCOUNT_UNAVAILABLE: Invalid saved profile or storage path";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountProfile {
    pub owner_id: i64,
    pub display_name: String,
    pub username: Option<String>,
    pub api_id: i32,
    pub session_rel_path: String,
    pub shares_db_rel_path: String,
    pub transfers_db_rel_path: String,
    pub vault_rel_path: String,
    pub last_active_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileStore {
    pub primary_owner: Option<i64>,
    pub active_owner: Option<i64>,
    pub profiles: Vec<AccountProfile>,
}

// A running process must never rebind its readers because an index was
// externally replaced or deleted while its database handles were open.
#[derive(Default)]
struct Binding {
    saved: Option<ProfileStore>,
    draft: Option<PathBuf>,
}
static BINDINGS: LazyLock<Mutex<HashMap<PathBuf, Binding>>> = LazyLock::new(Mutex::default);

fn owner_ok(owner: i64) -> Result<(), String> {
    if (1..=0xffffffffff).contains(&owner) {
        Ok(())
    } else {
        Err(INVALID.into())
    }
}

fn layout(owner: i64, primary: bool) -> [String; 4] {
    if primary {
        [
            "telegram.session",
            "shares.db",
            "transfers.db",
            "encryption/vault.v2",
        ]
        .map(String::from)
    } else {
        ["telegram.session", "shares.db", "transfers.db", "vault.v2"]
            .map(|f| format!("profiles/{owner}/{f}"))
    }
}

fn check_node(path: &Path, dir: bool) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            #[cfg(unix)]
            if !dir && std::os::unix::fs::MetadataExt::nlink(&m) != 1 {
                return Err(INVALID.into());
            }
            #[cfg(windows)]
            if std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 != 0 {
                return Err(INVALID.into());
            }
            if m.is_symlink() || (dir && !m.is_dir()) || (!dir && !m.is_file()) {
                Err(INVALID.into())
            } else {
                Ok(())
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

fn validate_layout(root: &Path, owner: i64, primary: bool) -> Result<(), String> {
    if primary {
        check_node(&root.join("encryption"), true)?;
    } else {
        check_node(&root.join("profiles"), true)?;
        check_node(&root.join(format!("profiles/{owner}")), true)?;
    }
    for (index, file) in layout(owner, primary).into_iter().enumerate() {
        check_node(&root.join(&file), false)?;
        if index < 3 {
            for suffix in ["-wal", "-shm", "-journal"] {
                check_node(&root.join(format!("{file}{suffix}")), false)?;
            }
        }
    }
    Ok(())
}
impl ProfileStore {
    fn validate(&self) -> Result<(), String> {
        let primary = self.primary_owner.ok_or(INVALID)?;
        owner_ok(primary)?;
        if self.profiles.len() > 5 {
            return Err(INVALID.into());
        }
        self.get(self.active_owner.ok_or(INVALID)?)?;
        let mut seen = HashSet::new();
        for p in &self.profiles {
            owner_ok(p.owner_id)?;
            let actual = [
                &p.session_rel_path,
                &p.shares_db_rel_path,
                &p.transfers_db_rel_path,
                &p.vault_rel_path,
            ];
            if !seen.insert(p.owner_id)
                || p.api_id < 0
                || p.display_name.len() > 2048
                || p.username.as_ref().is_some_and(|s| s.len() > 256)
                || actual
                    .into_iter()
                    .zip(layout(p.owner_id, p.owner_id == primary))
                    .any(|(a, b)| *a != b)
            {
                return Err(INVALID.into());
            }
        }
        Ok(())
    }
    pub fn load(root: &Path) -> Result<Self, String> {
        if !cfg!(desktop) {
            return Ok(Self::default());
        }
        let mut bindings = BINDINGS.lock().unwrap_or_else(|e| e.into_inner());
        let path = root.join(INDEX);
        check_node(&path, false)?;
        let cached = bindings.get(root).and_then(|b| b.saved.as_ref());
        if !path.try_exists().map_err(|e| e.to_string())? {
            if cached.is_some() || root.join("profiles").exists() {
                return Err(INVALID.into());
            }
            return Ok(Self::default());
        }
        use std::io::Read;
        let mut bytes = Vec::new();
        fs::File::open(path)
            .and_then(|f| f.take(65537).read_to_end(&mut bytes))
            .map_err(|e| e.to_string())?;
        if bytes.len() > 65536 {
            return Err(INVALID.into());
        }
        let store: Self = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        store.validate()?;
        if cached.is_some_and(|old| *old != store) {
            return Err(INVALID.into());
        }
        bindings.entry(root.into()).or_default().saved = Some(store.clone());
        Ok(store)
    }

    pub fn get(&self, owner: i64) -> Result<&AccountProfile, String> {
        owner_ok(owner)?;
        self.profiles
            .iter()
            .find(|p| p.owner_id == owner)
            .ok_or_else(|| "ACCOUNT_REQUIRED: Unknown saved account".into())
    }
    pub fn select(&mut self, owner: i64) -> Result<(), String> {
        self.get(owner)?;
        self.active_owner = Some(owner);
        for p in &mut self.profiles {
            if p.owner_id == owner {
                p.last_active_at = crate::app_time::unix_seconds();
            }
        }
        Ok(())
    }
    pub fn record(
        &mut self,
        owner: i64,
        api_id: i32,
        display_name: String,
        username: Option<String>,
    ) -> Result<(), String> {
        owner_ok(owner)?;
        if self.get(owner).is_err() && self.profiles.len() >= 5 {
            return Err("At most five Telegram accounts can be saved".into());
        }
        let primary = *self.primary_owner.get_or_insert(owner);
        let [session_rel_path, shares_db_rel_path, transfers_db_rel_path, vault_rel_path] =
            layout(owner, owner == primary);
        let profile = AccountProfile {
            owner_id: owner,
            display_name,
            username,
            api_id,
            session_rel_path,
            shares_db_rel_path,
            transfers_db_rel_path,
            vault_rel_path,
            last_active_at: crate::app_time::unix_seconds(),
        };
        if let Some(previous) = self.profiles.iter_mut().find(|p| p.owner_id == owner) {
            *previous = profile;
        } else {
            self.profiles.push(profile);
        }
        self.active_owner = Some(owner);
        self.validate()
    }
    pub fn save(&self, root: &Path) -> Result<(), String> {
        self.validate()?;
        let previous = Self::load(root)?;
        if previous.primary_owner.is_some() && self.primary_owner != previous.primary_owner {
            return Err(INVALID.into());
        }
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        let mut bindings = BINDINGS.lock().unwrap_or_else(|e| e.into_inner());
        crate::atomic_fs::write_private_atomic(&root.join(INDEX), &bytes)
            .map_err(|e| e.to_string())?;
        bindings.entry(root.into()).or_default().saved = Some(self.clone());
        Ok(())
    }
}

pub fn startup(root: &Path) -> Result<(), String> {
    initialize(root)?;
    #[cfg(desktop)]
    login::startup(root)?;
    Ok(())
}

pub fn initialize(root: &Path) -> Result<(), String> {
    let store = ProfileStore::load(root)?;
    if let Some(owner) = store.active_owner {
        validate_target(root, &store, owner)?;
        #[cfg(desktop)]
        {
            let session = root.join(&store.get(owner)?.session_rel_path);
            if session.is_file()
                && crate::workspace::read_session_identity(&session)?
                    .is_some_and(|actual| actual != owner)
            {
                return Err(
                    "ACCOUNT_CHANGED: Saved session does not belong to this profile".into(),
                );
            }
        }
    } else {
        #[cfg(desktop)]
        {
            validate_layout(root, 0, true)?;
            // Pre-index corrupt or unsigned sessions retain the existing login
            // and quarantine flow. Never guess identity from DB rows.
            if let Ok(Some(owner)) =
                crate::workspace::read_session_identity(&root.join("telegram.session"))
            {
                let mut store = store;
                store.record(owner, 0, owner.to_string(), None)?;
                store.save(root)?;
            }
        }
    }
    Ok(())
}

pub fn validate_target(root: &Path, store: &ProfileStore, owner: i64) -> Result<(), String> {
    store.get(owner)?;
    validate_layout(root, owner, store.primary_owner == Some(owner))
}

pub(crate) fn draft(root: &Path) -> Option<PathBuf> {
    BINDINGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(root)
        .and_then(|b| b.draft.clone())
}

fn saved(root: &Path) -> Result<ProfileStore, String> {
    let cached = BINDINGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(root)
        .and_then(|b| b.saved.clone());
    match cached {
        Some(s) => Ok(s),
        None => ProfileStore::load(root),
    }
}

pub(crate) fn check_owner(root: &Path, owner: i64) -> Result<(), String> {
    owner_ok(owner)?;
    if draft(root).is_some()
        || saved(root)?
            .active_owner
            .is_some_and(|selected| owner != selected)
    {
        Err("ACCOUNT_CHANGED: Session does not belong to the active profile".into())
    } else {
        Ok(())
    }
}

pub fn active_data_dir(root: &Path) -> Result<PathBuf, String> {
    if let Some(path) = draft(root) {
        return Ok(path);
    }
    let store = saved(root)?;
    match store.active_owner {
        Some(owner) if Some(owner) != store.primary_owner => {
            Ok(root.join(format!("profiles/{owner}")))
        }
        _ => Ok(root.to_owned()),
    }
}

pub fn active_session_path(root: &Path) -> Result<PathBuf, String> {
    Ok(active_data_dir(root)?.join("telegram.session"))
}

pub fn active_vault_path(root: &Path) -> Result<PathBuf, String> {
    if let Some(path) = draft(root) {
        return Ok(path.join("vault.v2"));
    }
    match saved(root)?.active_owner {
        Some(owner) => vault_path_for_owner(root, owner),
        None => Ok(root.join("encryption/vault.v2")),
    }
}

fn owner_path(root: &Path, owner: i64, file: usize) -> Result<PathBuf, String> {
    owner_ok(owner)?;
    let store = saved(root)?;
    if store.primary_owner.is_some() {
        validate_target(root, &store, owner)?;
    }
    Ok(root.join(&layout(owner, store.primary_owner.is_none_or(|p| p == owner))[file]))
}
pub fn shares_db_path_for_owner(root: &Path, owner: i64) -> Result<PathBuf, String> {
    owner_path(root, owner, 1)
}
pub fn transfers_db_path_for_owner(root: &Path, owner: i64) -> Result<PathBuf, String> {
    owner_path(root, owner, 2)
}
pub fn vault_path_for_owner(root: &Path, owner: i64) -> Result<PathBuf, String> {
    owner_path(root, owner, 3)
}

#[cfg(desktop)]
mod login;
#[cfg(desktop)]
pub(crate) use login::{discard_draft, new_draft, prepare_secondary, remove_inactive, set_draft};
