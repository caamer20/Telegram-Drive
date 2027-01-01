//! REST listings share the account/session folder inventory with desktop and DAV.
//! Cold reads walk newest history once; warm reads catch up above a high-water ID.
//! Snapshots can be reused for 30 seconds. External edits use a bounded rotating
//! audit, and folders over 50,000 files report partial results without errors.
use crate::commands::utils::media_size;
use crate::commands::TelegramState;
use crate::models::FolderMetadata;
use crate::workspace::AccountGuard;
use grammers_client::types::{Media, Message, Peer};
use jiff::{fmt::temporal::DateTimePrinter, Timestamp};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, LazyLock, Mutex,
    },
    time::{Duration, Instant},
};

/// Longest history walked for one folder; the application's own listing uses
/// the same ceiling. A folder that reaches it is reported as incomplete.
pub const MAX_FOLDER_FILES: usize = 50_000;
/// How long a walk is reused. Changes made through the API discard it at once;
/// changes made elsewhere appear after at most this long.
const CATALOG_TTL: Duration = Duration::from_secs(240);

#[derive(Serialize, Clone, Debug)]
pub struct ApiFile {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_multipart: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_count: Option<usize>,
    pub id: i64,
    pub folder_id: Option<i64>,
    pub name: String,
    pub size: u64,
    pub mime_type: Option<String>,
    /// RFC 3339 in UTC, for example `2026-06-05T10:00:00Z`.
    pub created_at: String,
    /// Stored as an encrypted envelope. Routes that would expose plaintext
    /// refuse these files.
    pub encrypted: bool,
    #[serde(skip)]
    pub timestamp: i64,
    /// The uploaded document's own name, which a rename does not change.
    #[serde(skip)]
    pub document_name: String,
    #[serde(skip)]
    pub(crate) document_id: Option<i64>,
    /// A document or photo, as opposed to another kind of message media.
    #[serde(skip)]
    pub is_document: bool,
}

pub fn rfc3339(seconds: i64) -> String {
    let timestamp = Timestamp::from_second(seconds)
        .expect("Telegram message timestamps fit the supported calendar");
    DateTimePrinter::new()
        .precision(Some(0))
        .timestamp_to_string(&timestamp)
}

/// Accepts RFC 3339, a plain date, Unix seconds, and the
/// `2026-06-05 10:00:00 UTC` form returned by releases before 4.0.
pub fn parse_time(value: &str) -> Option<i64> {
    let value = value.trim();
    if let Some(seconds) = crate::app_time::parse_rfc3339_seconds(value) {
        return Some(seconds);
    }
    if let Some(seconds) = crate::app_time::parse_legacy_calendar_seconds(value) {
        return Some(seconds);
    }
    value.parse::<i64>().ok().filter(|seconds| *seconds >= 0)
}

pub fn file_from_message(message: &Message, folder_id: Option<i64>) -> Option<ApiFile> {
    if crate::multipart::kind(message) != crate::multipart::Kind::Ordinary {
        return None;
    }
    let media = message.media()?;
    let size = media_size(&media);
    let caption = message.text();
    let (name, mime_type, document_name, is_document) = match &media {
        Media::Document(document) => {
            let document_name = document.name().to_string();
            // A rename is stored as the message caption.
            let name = if caption.is_empty() {
                document_name.clone()
            } else {
                caption.to_string()
            };
            (
                name,
                document.mime_type().map(str::to_string),
                document_name,
                true,
            )
        }
        Media::Photo(_) => (
            "Photo.jpg".to_string(),
            Some("image/jpeg".to_string()),
            "Photo.jpg".to_string(),
            true,
        ),
        _ => ("Unknown".to_string(), None, "Unknown".to_string(), false),
    };
    Some(ApiFile {
        is_multipart: false,
        part_count: None,
        id: i64::from(message.id()),
        folder_id,
        encrypted: is_document
            && crate::workspace::envelope_cache::suspected_envelope(&document_name, caption),
        name,
        size,
        mime_type,
        created_at: rfc3339(message.date().timestamp()),
        timestamp: message.date().timestamp(),
        document_name,
        document_id: crate::workspace::content_hash::plaintext_document_id(&media, caption),
        is_document,
    })
}

pub(crate) async fn logical_file(
    account: &AccountGuard,
    client: &grammers_client::Client,
    state: &TelegramState,
    message: &Message,
    folder_id: Option<i64>,
) -> Option<ApiFile> {
    if crate::multipart::kind(message) != crate::multipart::Kind::Manifest {
        return file_from_message(message, folder_id);
    }
    // HTTP clients do not have a vault credential. Never merge an unlocked
    // desktop row into this catalog, even while the desktop is unlocked.
    let file = crate::multipart::presentation::metadata(
        account,
        client,
        state,
        folder_id,
        message,
        None,
        (false, false),
    )
    .await;
    Some(ApiFile {
        id: file.id,
        folder_id,
        name: file.name.clone(),
        document_name: file.name,
        size: file.size,
        mime_type: file.mime_type,
        encrypted: file.encryption_state != "plain",
        created_at: rfc3339(message.date().timestamp()),
        timestamp: message.date().timestamp(),
        document_id: None,
        is_document: true,
        is_multipart: true,
        part_count: file.part_count,
    })
}

#[derive(Clone, Debug)]
pub struct Folder {
    /// `None` is Saved Messages.
    pub id: Option<i64>,
    pub name: String,
}

#[derive(Clone)]
pub struct Listing {
    pub files: Arc<Vec<ApiFile>>,
    /// False when the folder holds more than [`MAX_FOLDER_FILES`] files.
    pub complete: bool,
}

#[derive(Debug)]
pub enum CatalogError {
    NotConnected,
    Account(String),
    Folder(String),
    Remote(String),
}

fn inventory_error(error: String) -> CatalogError {
    if error.contains("ACCOUNT_") {
        CatalogError::Account(error)
    } else {
        CatalogError::Remote(error)
    }
}

struct Cached<T> {
    scope: Option<AccountGuard>,
    value: T,
    expires: Instant,
}

/// A bounded stream of changes for active directory indexes. Publishers
/// never acquire an index lock. A reader that misses updates must rebuild.
pub(crate) enum Invalidation {
    Folders,
    Files(AccountGuard, Option<i64>, Vec<i32>),
}

struct Observers {
    generation: Arc<AtomicU64>,
    sender: tokio::sync::broadcast::Sender<Arc<Invalidation>>,
}

pub(crate) struct Subscription {
    generation: Arc<AtomicU64>,
    observed: u64,
    receiver: tokio::sync::broadcast::Receiver<Arc<Invalidation>>,
}

impl Subscription {
    pub(crate) fn updates(&mut self) -> Option<Vec<Arc<Invalidation>>> {
        use tokio::sync::broadcast::error::TryRecvError;
        let now = self.generation.load(Ordering::Acquire);
        let mut updates = Vec::new();
        if now != self.observed {
            self.observed = now;
            loop {
                match self.receiver.try_recv() {
                    Ok(update) => updates.push(update),
                    Err(TryRecvError::Empty) => break,
                    Err(_) => return None,
                }
            }
        }
        Some(updates)
    }
}

pub(crate) fn subscribe(account: &AccountGuard) -> Subscription {
    let mut catalog = catalog();
    catalog
        .observers
        .retain(|_, o| o.sender.receiver_count() > 0);
    let observers = catalog
        .observers
        .entry(account.owner)
        .or_insert_with(|| Observers {
            generation: Arc::default(),
            sender: tokio::sync::broadcast::channel(64).0,
        });
    Subscription {
        generation: observers.generation.clone(),
        observed: observers.generation.load(Ordering::Acquire),
        receiver: observers.sender.subscribe(),
    }
}

#[derive(Default)]
struct Catalog {
    observers: HashMap<i64, Observers>,
    // For the mutation journey only. Simulated Telegram state survives cache eviction.
    #[cfg(feature = "native-e2e")]
    mutable_remote: Option<(AccountGuard, Listing)>,
    folders: HashMap<i64, Cached<Arc<Vec<Folder>>>>,
    listings: HashMap<(i64, Option<i64>), Cached<Listing>>,
}

static CATALOG: LazyLock<Mutex<Catalog>> = LazyLock::new(|| Mutex::new(Catalog::default()));

fn catalog() -> std::sync::MutexGuard<'static, Catalog> {
    CATALOG.lock().unwrap_or_else(|error| error.into_inner())
}

/// Explicit REST refresh also forces the underlying inventory to reconcile.
pub fn invalidate(owner: i64) {
    crate::file_inventory::invalidate(owner);
    publish_invalidation(owner, Invalidation::Folders);
}

/// Invalidate after publication, preserving other folders and accounts.
/// i64::MIN is the inventory's folder-directory scope, distinct from home.
pub(crate) fn invalidate_scope(account: &AccountGuard, folder: Option<i64>, ids: &[i32]) {
    let event = if folder == Some(i64::MIN) {
        Invalidation::Folders
    } else {
        Invalidation::Files(account.clone(), folder, ids.to_vec())
    };
    publish_invalidation(account.owner, event);
}

fn publish_invalidation(owner: i64, event: Invalidation) {
    let mut catalog = catalog();
    match &event {
        Invalidation::Folders => {
            catalog.folders.remove(&owner);
            catalog.listings.retain(|(account, _), _| *account != owner);
        }
        Invalidation::Files(_, folder, _) => {
            catalog.listings.remove(&(owner, *folder));
        }
    }
    if let Some(observers) = catalog.observers.get(&owner) {
        let _ = observers.sender.send(Arc::new(event));
        observers.generation.fetch_add(1, Ordering::Release);
    }
}

fn cached_folders(account: &AccountGuard) -> Option<Arc<Vec<Folder>>> {
    let mut catalog = catalog();
    let now = Instant::now();
    catalog.folders.retain(|_, cached| cached.expires > now);
    catalog
        .folders
        .get(&account.owner)
        .filter(|cached| {
            cached
                .scope
                .as_ref()
                .is_none_or(|scope| scope.same_session(account))
        })
        .map(|cached| cached.value.clone())
}

#[cfg(feature = "native-e2e")]
fn cached_listing(account: &AccountGuard, folder: Option<i64>) -> Option<Listing> {
    let mut catalog = catalog();
    let now = Instant::now();
    catalog.listings.retain(|_, cached| cached.expires > now);
    catalog
        .listings
        .get(&(account.owner, folder))
        .filter(|cached| {
            cached
                .scope
                .as_ref()
                .is_none_or(|scope| scope.same_session(account))
        })
        .map(|cached| cached.value.clone())
}

/// The signed-in account's connection, verified to still be that account.
pub async fn client(
    account: &AccountGuard,
    state: &TelegramState,
) -> Result<grammers_client::Client, CatalogError> {
    let client = state
        .client
        .lock()
        .await
        .clone()
        .ok_or(CatalogError::NotConnected)?;
    account
        .validate_client(&client)
        .await
        .map_err(CatalogError::Account)?;
    Ok(client)
}

// These historical spellings determine existing WebDAV mount paths, including
// disambiguation when names collide. Display labels must not rename those paths.
fn folder_alias_name(title: &str) -> String {
    title
        .replace(" [TD]", "")
        .replace(" [td]", "")
        .replace("[TD]", "")
        .replace("[td]", "")
        .trim()
        .to_string()
}

pub fn folder_display_name(title: &str) -> String {
    let name = folder_alias_name(title);
    display_from_alias(&name)
}

pub fn display_from_alias(name: &str) -> String {
    name.replace(" [Td]", "")
        .replace(" [tD]", "")
        .replace("[Td]", "")
        .replace("[tD]", "")
        .trim()
        .to_string()
}

/// Walk the account's dialogs for Telegram Drive folders. A failed walk is an
/// error rather than a shorter list.
pub async fn discover_folders(
    account: &AccountGuard,
    client: &grammers_client::Client,
    state: &TelegramState,
) -> Result<Vec<FolderMetadata>, CatalogError> {
    let mut folders = discover_folder_aliases(account, client, state).await?;
    for folder in &mut folders {
        folder.name = display_from_alias(&folder.name);
    }
    Ok(folders)
}

async fn discover_folder_aliases(
    account: &AccountGuard,
    client: &grammers_client::Client,
    state: &TelegramState,
) -> Result<Vec<FolderMetadata>, CatalogError> {
    account.validate().map_err(CatalogError::Account)?;
    let mut folders = Vec::new();
    let mut discovered = HashMap::new();
    let mut dialogs = client.iter_dialogs();
    while let Some(dialog) = dialogs
        .next()
        .await
        .map_err(|error| CatalogError::Remote(error.to_string()))?
    {
        if let Peer::Channel(ref channel) = dialog.peer {
            let id = channel.raw.id;
            discovered.insert(id, dialog.peer.clone());
            if channel.raw.title.to_lowercase().contains("[td]") {
                let username = channel.raw.username.clone();
                folders.push(FolderMetadata {
                    id,
                    name: folder_alias_name(&channel.raw.title),
                    parent_id: None,
                    is_public: username.is_some(),
                    username,
                    group_id: None,
                    display_order: 0,
                });
            }
        }
    }
    // Legacy folders are admitted only when their ID is among the current
    // account's dialogs. Names always come from Telegram, never unowned rows.
    let guard = account.clone();
    let legacy = tokio::task::spawn_blocking(move || {
        guard.validate()?;
        let path = crate::profiles::shares_db_path_for_owner(&guard.root, guard.owner)?;
        let marker = std::fs::read_to_string(path.with_file_name("folder-layout.owner"))
            .ok()
            .and_then(|value| value.trim().parse::<i64>().ok());
        if marker != Some(guard.owner) {
            return Ok::<_, String>(Vec::new());
        }
        if !path.is_file() {
            return Ok(Vec::new());
        }
        let mut db =
            sqlite::Connection::open_with_flags(path, sqlite::OpenFlags::new().with_read_only())
                .map_err(|error| error.to_string())?;
        db.set_busy_timeout(1000)
            .map_err(|error| error.to_string())?;
        let mut query = db
            .prepare("SELECT channel_id FROM folder_metadata")
            .map_err(|error| error.to_string())?;
        let mut ids = Vec::new();
        while query.next().map_err(|error| error.to_string())? == sqlite::State::Row {
            ids.push(query.read::<i64, _>(0).map_err(|error| error.to_string())?);
        }
        guard.validate()?;
        Ok(ids)
    })
    .await
    .map_err(|error| CatalogError::Remote(error.to_string()))?
    .map_err(CatalogError::Account)?;
    for id in legacy {
        if folders.iter().any(|folder| folder.id == id) {
            continue;
        }
        if let Some(Peer::Channel(channel)) = discovered.get(&id) {
            folders.push(FolderMetadata {
                id,
                name: folder_alias_name(channel.title()),
                parent_id: None,
                is_public: channel.raw.username.is_some(),
                username: channel.raw.username.clone(),
                group_id: None,
                display_order: 0,
            });
        }
    }
    account.validate().map_err(CatalogError::Account)?;
    let mut peers = state.peer_cache.write().await;
    account.validate().map_err(CatalogError::Account)?;
    peers.extend(discovered);
    Ok(folders)
}

/// Saved Messages followed by every Telegram Drive folder.
pub async fn folders(
    account: &AccountGuard,
    state: &TelegramState,
) -> Result<Arc<Vec<Folder>>, CatalogError> {
    let ticket = crate::file_inventory::RevisionTicket::capture(account);
    if let Some(cached) = ticket
        .with(account, || Ok(cached_folders(account)))
        .map_err(inventory_error)?
    {
        return Ok(cached);
    }
    let client = client(account, state).await?;
    let mut folders = vec![Folder {
        id: None,
        name: "Saved Messages".to_string(),
    }];
    folders.extend(
        discover_folder_aliases(account, &client, state)
            .await?
            .into_iter()
            .map(|folder| Folder {
                id: Some(folder.id),
                name: folder.name,
            }),
    );
    account.validate().map_err(CatalogError::Account)?;
    let folders = Arc::new(folders);
    ticket
        .with(account, || {
            catalog().folders.insert(
                account.owner,
                Cached {
                    scope: Some(account.clone()),
                    value: folders.clone(),
                    expires: Instant::now() + CATALOG_TTL,
                },
            );
            Ok(())
        })
        .map_err(inventory_error)?;
    Ok(folders)
}

/// Every file in one folder.
pub async fn listing(
    account: &AccountGuard,
    state: &TelegramState,
    folder: Option<i64>,
) -> Result<Listing, CatalogError> {
    account.validate().map_err(CatalogError::Account)?;
    #[cfg(feature = "native-e2e")]
    if let Some(cached) = cached_listing(account, folder).or_else(|| fixture_walk(account, folder))
    {
        return Ok(cached);
    }
    if state.client.lock().await.is_none() {
        return Err(CatalogError::NotConnected);
    }
    let messages = crate::file_inventory::messages(account, state, folder)
        .await
        .map_err(inventory_error)?;
    let client = state
        .client
        .lock()
        .await
        .clone()
        .ok_or(CatalogError::NotConnected)?;
    let mut files = Vec::with_capacity(messages.rows.len());
    for message in messages.rows.iter() {
        if let Some(row) = logical_file(account, &client, state, message, folder).await {
            files.push(row);
        }
    }
    messages.ticket.validate(account).map_err(inventory_error)?;
    let complete = messages.complete;
    let listing = Listing {
        files: Arc::new(files),
        complete,
    };
    account.validate().map_err(CatalogError::Account)?;
    Ok(listing)
}

/// Keep the immutable folder listings alive for the duration of one request.
/// Consumers can filter, sort and page references without copying file strings.
pub struct FileSnapshots(Vec<Listing>);

impl FileSnapshots {
    pub fn iter(&self) -> impl Iterator<Item = &ApiFile> {
        self.0.iter().flat_map(|listing| listing.files.iter())
    }
}

impl Serialize for FileSnapshots {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

/// Files of one folder, or of every folder when `scope` is `None`, with
/// whether every walk was complete.
pub async fn files(
    account: &AccountGuard,
    state: &TelegramState,
    scope: Option<Option<i64>>,
) -> Result<(FileSnapshots, bool), CatalogError> {
    let listings = match scope {
        Some(folder) => vec![listing(account, state, folder).await?],
        None => {
            let folders = folders(account, state).await?;
            let mut listings = Vec::with_capacity(folders.len());
            for folder in folders.iter() {
                listings.push(listing(account, state, folder.id).await?);
            }
            listings
        }
    };
    let complete = listings.iter().all(|listing| listing.complete);
    Ok((FileSnapshots(listings), complete))
}

#[cfg(feature = "native-e2e")]
static FIXTURE_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(feature = "native-e2e")]
pub(crate) fn fixture_revision() -> u64 {
    FIXTURE_REVISION.load(std::sync::atomic::Ordering::SeqCst)
}

#[cfg(feature = "native-e2e")]
pub(crate) fn fixture_allow_mutations(account: AccountGuard) -> Result<(), String> {
    let mut catalog = catalog();
    let rows = catalog
        .listings
        .get(&(account.owner, None))
        .ok_or("Missing Saved Messages fixture")?
        .value
        .clone();
    catalog.mutable_remote = Some((account, rows));
    Ok(())
}

#[cfg(feature = "native-e2e")]
pub(crate) fn fixture_mutation(
    account: &AccountGuard,
    folder: Option<i64>,
    message: i32,
    name: Option<&str>,
) -> Result<bool, String> {
    let mut catalog = catalog();
    let Some((scope, rows)) = &mut catalog.mutable_remote else {
        return Ok(false);
    };
    if !scope.same_session(account) || folder.is_some() {
        return Err("Unexpected fixture account or folder".into());
    }
    // Copy on write isolates the remote edit from snapshots retained by both
    // listeners. Deliberately leave FIXTURE_REVISION unchanged.
    let files = Arc::make_mut(&mut rows.files);
    let index = files
        .iter()
        .position(|file| file.id == i64::from(message) && !file.encrypted)
        .ok_or("Expected a plaintext fixture message")?;
    if let Some(name) = name {
        files[index].name = name.to_owned();
    } else {
        files.remove(index);
    }
    Ok(true)
}

#[cfg(feature = "native-e2e")]
fn fixture_walk(account: &AccountGuard, folder: Option<i64>) -> Option<Listing> {
    let mut catalog = catalog();
    let (scope, rows) = catalog.mutable_remote.as_ref()?;
    if folder.is_some() || !scope.same_session(account) {
        return None;
    }
    let value = rows.clone();
    catalog.listings.insert(
        (account.owner, folder),
        Cached {
            scope: Some(account.clone()),
            value: value.clone(),
            expires: Instant::now() + CATALOG_TTL,
        },
    );
    Some(value)
}

/// Stand-in for the Telegram walk in native journeys: the folders and files an
/// account's walk would have produced. Everything after the walk — account
/// scoping, filtering, ordering, paging and the HTTP contract — is production
/// code.
#[cfg(feature = "native-e2e")]
pub fn seed(owner: i64, folders: Vec<Folder>, files: Vec<ApiFile>, complete: bool) {
    FIXTURE_REVISION.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let expires = Instant::now() + Duration::from_secs(3600);
    let mut catalog = catalog();
    for folder in &folders {
        let listing = Listing {
            files: Arc::new(
                files
                    .iter()
                    .filter(|file| file.folder_id == folder.id)
                    .cloned()
                    .collect(),
            ),
            complete,
        };
        catalog.listings.insert(
            (owner, folder.id),
            Cached {
                scope: None,
                value: listing,
                expires,
            },
        );
    }
    catalog.folders.insert(
        owner,
        Cached {
            scope: None,
            value: Arc::new(folders),
            expires,
        },
    );
}
