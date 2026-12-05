//! Folder creation, visibility, invites and removal.

use crate::commands::utils::{map_error, resolve_peer};
use crate::db::DbConnection;
use crate::models::FolderMetadata;
use crate::TelegramState;
use grammers_client::types::Peer;
use grammers_tl_types as tl;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use tauri::State;

use super::file_mutation_account;

pub async fn create_folder_inner(
    name: &str,
    client: &grammers_client::Client,
    peer_cache: &Arc<tokio::sync::RwLock<HashMap<i64, Peer>>>,
) -> Result<FolderMetadata, String> {
    log::info!("Creating Telegram Channel: {}", name);

    let result = client
        .invoke(&tl::functions::channels::CreateChannel {
            broadcast: true,
            megagroup: false,
            title: format!("{} [TD]", name),
            about: "Telegram Drive Storage Folder\n[telegram-drive-folder]".to_string(),
            geo_point: None,
            address: None,
            for_import: false,
            forum: false,
            ttl_period: None,
        })
        .await
        .map_err(map_error)?;

    let (chat_id, access_hash) = match &result {
        tl::enums::Updates::Updates(u) => {
            let chat = u.chats.first().ok_or("No chat in updates")?;
            match chat {
                tl::enums::Chat::Channel(c) => {
                    let channel_obj = grammers_client::types::Channel { raw: c.clone() };
                    peer_cache
                        .write()
                        .await
                        .insert(c.id, grammers_client::types::Peer::Channel(channel_obj));
                    (c.id, c.access_hash.unwrap_or(0))
                }
                _ => return Err("Created chat is not a channel".to_string()),
            }
        }
        _ => return Err("Unexpected response (not Updates::Updates)".to_string()),
    };

    let _ = client
        .invoke(&tl::functions::messages::SetHistoryTtl {
            peer: tl::enums::InputPeer::Channel(tl::types::InputPeerChannel {
                channel_id: chat_id,
                access_hash,
            }),
            period: 0,
        })
        .await;
    Ok(FolderMetadata {
        id: chat_id,
        name: name.to_string(),
        parent_id: None,
        username: None,
        is_public: false,
        group_id: None,
        display_order: 0,
    })
}

/// Development-only stand-in for folder operations while no Telegram client is
/// connected. Release builds and the native E2E driver must report the real
/// disconnected state instead of fabricating a successful Telegram change.
#[cfg(all(debug_assertions, not(feature = "native-e2e")))]
fn disconnected_folder_stand_in(
    action: &str,
    folder: FolderMetadata,
) -> Result<FolderMetadata, String> {
    log::info!(
        "[MOCK] {} folder '{}' with ID {}",
        action,
        folder.name,
        folder.id
    );
    Ok(folder)
}

#[cfg(not(all(debug_assertions, not(feature = "native-e2e"))))]
fn disconnected_folder_stand_in(
    _action: &str,
    _folder: FolderMetadata,
) -> Result<FolderMetadata, String> {
    Err("Client not connected".to_string())
}

// A scan and a remote mutation must publish their results in the same order.
// Otherwise a scan taken before a create/delete can overwrite its confirmed result.
pub(super) static FOLDER_OPERATIONS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(super) async fn folder_client(
    state: &TelegramState,
    account: &crate::workspace::AccountGuard,
) -> Result<grammers_client::Client, String> {
    let client = state
        .client
        .lock()
        .await
        .clone()
        .ok_or_else(|| "[FOLDER_OFFLINE] Reconnect to Telegram and retry".to_string())?;
    account.validate_client(&client).await?;
    Ok(client)
}

#[tauri::command]
pub async fn cmd_create_folder(
    name: String,
    app: tauri::AppHandle,
    owner_id: Option<String>,
    state: State<'_, TelegramState>,
    db_pool: State<'_, DbConnection>,
) -> Result<FolderMetadata, String> {
    let account = file_mutation_account(&app, owner_id.as_deref())?;
    create_folder(name, state.inner(), db_pool.inner().clone(), account).await
}

pub(crate) async fn create_folder(
    name: String,
    state: &TelegramState,
    db_pool: DbConnection,
    account: crate::workspace::AccountGuard,
) -> Result<FolderMetadata, String> {
    let _lock = FOLDER_OPERATIONS.lock().await;
    let client = folder_client(state, &account).await?;
    let mut folder = create_folder_inner(&name, &client, &state.peer_cache).await?;
    crate::workspace::remote_changes::folders_changed(&account)?;

    // Save to SQLite
    let folder_for_db = folder.clone();
    let display_order = crate::db::with_connection(db_pool, move |conn| {
        account.validate()?;
        crate::commands::folder_groups::prepare_layout(conn, Some(&(account.root.clone(), Some(account.owner))))?;

    // Calculate new display order
    let mut max_stmt = conn.prepare("SELECT MAX(display_order) FROM folder_metadata").map_err(|e: sqlite::Error| e.to_string())?;
    let mut display_order = 0;
    if let sqlite::State::Row = max_stmt.next().map_err(|e: sqlite::Error| e.to_string())? {
        display_order = max_stmt.read::<Option<i64>, _>(0).ok().flatten().unwrap_or(0) + 1;
    }

    let mut insert_stmt = conn
        .prepare("INSERT INTO folder_metadata (channel_id, name, username, is_public, display_order, group_id) VALUES (?, ?, ?, ?, ?, NULL)")
        .map_err(|e: sqlite::Error| e.to_string())?;
    insert_stmt.bind((1, folder_for_db.id)).map_err(|e: sqlite::Error| e.to_string())?;
    insert_stmt.bind((2, folder_for_db.name.as_str())).map_err(|e: sqlite::Error| e.to_string())?;
    insert_stmt.bind((3, folder_for_db.username.as_deref())).map_err(|e: sqlite::Error| e.to_string())?;
    insert_stmt.bind((4, if folder_for_db.is_public { 1 } else { 0 })).map_err(|e: sqlite::Error| e.to_string())?;
    insert_stmt.bind((5, display_order)).map_err(|e: sqlite::Error| e.to_string())?;
    insert_stmt.next().map_err(|e: sqlite::Error| e.to_string())?;
    Ok(display_order)
    }).await?;

    folder.display_order = display_order as i32;
    Ok(folder)
}

pub async fn delete_folder_inner(
    folder_id: i64,
    client: &grammers_client::Client,
    peer_cache: &Arc<tokio::sync::RwLock<HashMap<i64, Peer>>>,
) -> Result<bool, String> {
    log::info!("Deleting folder/channel: {}", folder_id);

    let peer = resolve_peer(client, Some(folder_id), peer_cache).await?;

    let input_channel = match peer {
        Peer::Channel(c) => {
            let chan = &c.raw;
            tl::enums::InputChannel::Channel(tl::types::InputChannel {
                channel_id: chan.id,
                access_hash: chan.access_hash.ok_or("No access hash for channel")?,
            })
        }
        _ => return Err("Only channels (folders) can be deleted.".to_string()),
    };

    client
        .invoke(&tl::functions::channels::DeleteChannel {
            channel: input_channel,
        })
        .await
        .map_err(|e| format!("Failed to delete channel: {}", e))?;

    Ok(true)
}

#[tauri::command]
pub async fn cmd_delete_folder(
    folder_id: i64,
    app: tauri::AppHandle,
    owner_id: Option<String>,
    state: State<'_, TelegramState>,
    db_pool: State<'_, DbConnection>,
) -> Result<bool, String> {
    let account = file_mutation_account(&app, owner_id.as_deref())?;
    delete_folder(folder_id, state.inner(), db_pool.inner().clone(), account).await
}

pub(crate) async fn delete_folder(
    folder_id: i64,
    state: &TelegramState,
    db_pool: DbConnection,
    account: crate::workspace::AccountGuard,
) -> Result<bool, String> {
    let _lock = FOLDER_OPERATIONS.lock().await;
    let client = folder_client(state, &account).await?;
    delete_folder_inner(folder_id, &client, &state.peer_cache).await?;
    crate::workspace::remote_changes::folders_changed(&account)?;

    // Delete from SQLite
    crate::db::with_connection(db_pool, move |conn| {
        account.validate()?;
        crate::commands::folder_groups::prepare_layout(
            conn,
            Some(&(account.root.clone(), Some(account.owner))),
        )?;

        let mut stmt = conn
            .prepare("DELETE FROM folder_metadata WHERE channel_id = ?")
            .map_err(|e: sqlite::Error| e.to_string())?;
        stmt.bind((1, folder_id))
            .map_err(|e: sqlite::Error| e.to_string())?;
        stmt.next().map_err(|e: sqlite::Error| e.to_string())?;
        Ok(())
    })
    .await?;

    Ok(true)
}

pub async fn rename_folder_inner(
    folder_id: i64,
    new_name: &str,
    client: &grammers_client::Client,
    peer_cache: &Arc<tokio::sync::RwLock<HashMap<i64, Peer>>>,
) -> Result<bool, String> {
    log::info!("Renaming folder/channel: {} to {}", folder_id, new_name);

    let peer = resolve_peer(client, Some(folder_id), peer_cache).await?;

    let input_channel = match peer {
        Peer::Channel(c) => {
            let chan = &c.raw;
            tl::enums::InputChannel::Channel(tl::types::InputChannel {
                channel_id: chan.id,
                access_hash: chan.access_hash.ok_or("No access hash for channel")?,
            })
        }
        _ => return Err("Only channels (folders) can be renamed.".to_string()),
    };

    client
        .invoke(&tl::functions::channels::EditTitle {
            channel: input_channel,
            title: format!("{} [TD]", new_name),
        })
        .await
        .map_err(|e| format!("Failed to rename channel: {}", e))?;

    Ok(true)
}

#[tauri::command]
pub async fn cmd_rename_folder(
    folder_id: i64,
    new_name: String,
    app: tauri::AppHandle,
    owner_id: Option<String>,
    state: State<'_, TelegramState>,
    db_pool: State<'_, DbConnection>,
) -> Result<bool, String> {
    let account = file_mutation_account(&app, owner_id.as_deref())?;
    rename_folder(
        folder_id,
        new_name,
        state.inner(),
        db_pool.inner().clone(),
        account,
    )
    .await
}

pub(crate) async fn rename_folder(
    folder_id: i64,
    new_name: String,
    state: &TelegramState,
    db_pool: DbConnection,
    account: crate::workspace::AccountGuard,
) -> Result<bool, String> {
    let _lock = FOLDER_OPERATIONS.lock().await;
    let client = folder_client(state, &account).await?;
    rename_folder_inner(folder_id, &new_name, &client, &state.peer_cache).await?;
    crate::workspace::remote_changes::folders_changed(&account)?;

    // Update SQLite
    let new_name_for_db = new_name.clone();
    crate::db::with_connection(db_pool, move |conn| {
        account.validate()?;
        crate::commands::folder_groups::prepare_layout(
            conn,
            Some(&(account.root.clone(), Some(account.owner))),
        )?;

        let mut stmt = conn
            .prepare("UPDATE folder_metadata SET name = ? WHERE channel_id = ?")
            .map_err(|e: sqlite::Error| e.to_string())?;
        stmt.bind((1, new_name_for_db.as_str()))
            .map_err(|e: sqlite::Error| e.to_string())?;
        stmt.bind((2, folder_id))
            .map_err(|e: sqlite::Error| e.to_string())?;
        stmt.next().map_err(|e: sqlite::Error| e.to_string())?;
        Ok(())
    })
    .await?;

    Ok(true)
}

/// Toggle a folder (channel) between private and public.
/// When making public, a username is generated from the channel title.
/// When making private, the username is removed.
#[tauri::command]
pub async fn cmd_toggle_folder_visibility(
    app: tauri::AppHandle,
    owner_id: Option<String>,
    folder_id: i64,
    make_public: bool,
    desired_username: Option<String>,
    state: State<'_, TelegramState>,
    db_pool: State<'_, DbConnection>,
) -> Result<FolderMetadata, String> {
    let account = file_mutation_account(&app, owner_id.as_deref())?;
    let client_opt = { state.client.lock().await.clone() };

    let mut folder = if client_opt.is_none() {
        disconnected_folder_stand_in(
            "Changed visibility of",
            FolderMetadata {
                id: folder_id,
                name: "Mock Folder".to_string(),
                parent_id: None,
                username: if make_public { desired_username } else { None },
                is_public: make_public,
                group_id: None,
                display_order: 0,
            },
        )?
    } else {
        let client = client_opt.ok_or_else(|| "Client not connected".to_string())?;

        account.validate_client(&client).await?;
        let peer = resolve_peer(&client, Some(folder_id), &state.peer_cache).await?;
        let (channel_id, access_hash) = match &peer {
            Peer::Channel(c) => (
                c.raw.id,
                c.raw.access_hash.ok_or("No access hash for channel")?,
            ),
            _ => return Err("Only channels (folders) can be toggled.".to_string()),
        };

        let input_channel = tl::enums::InputChannel::Channel(tl::types::InputChannel {
            channel_id,
            access_hash,
        });

        // Extract channel name from the resolved peer for the return value
        let channel_name = match &peer {
            Peer::Channel(c) => c
                .raw
                .title
                .replace(" [TD]", "")
                .replace(" [td]", "")
                .trim()
                .to_string(),
            _ => "Folder".to_string(),
        };

        if make_public {
            // Generate a username from the desired_username or channel title.
            // If desired_username is provided AND non-empty, use it directly;
            // otherwise auto-generate from the channel title.
            let username = if let Some(ref u) = desired_username {
                if !u.is_empty() {
                    Some(u.clone())
                } else {
                    None // empty string → fall through to auto-generation below
                }
            } else {
                None
            };

            let username = match username {
                Some(given) => {
                    // User-provided username: check availability first
                    let available = client
                        .invoke(&tl::functions::channels::CheckUsername {
                            channel: tl::enums::InputChannel::Channel(tl::types::InputChannel {
                                channel_id,
                                access_hash,
                            }),
                            username: given.clone(),
                        })
                        .await
                        .map_err(|e| {
                            format!("Failed to check username availability: {}", map_error(e))
                        })?;
                    if !available {
                        return Err(format!(
                            "Username '{}' is not available. Try a different one.",
                            given
                        ));
                    }
                    given
                }
                None => {
                    // Auto-generate username from channel title
                    // channel_name already has [TD] stripped above
                    let mut base = channel_name
                        .clone()
                        .to_lowercase()
                        .chars()
                        .filter(|c| c.is_alphanumeric() || *c == '_')
                        .take(30)
                        .collect::<String>();
                    if base.len() < 5 {
                        let suffix: String = (0..6)
                            .map(|_| char::from(b'a' + (rand::random::<u8>() % 26)))
                            .collect();
                        base = format!("{}_{}", base, suffix);
                    }
                    // Try to find an available username
                    let mut candidate = base.clone();
                    for attempt in 1..=10 {
                        match client
                            .invoke(&tl::functions::channels::CheckUsername {
                                channel: tl::enums::InputChannel::Channel(
                                    tl::types::InputChannel {
                                        channel_id,
                                        access_hash,
                                    },
                                ),
                                username: candidate.clone(),
                            })
                            .await
                        {
                            Ok(true) => break,
                            _ => {
                                candidate = format!("{}{}", base, attempt);
                                if attempt == 10 {
                                    return Err(
                                        "Could not find an available username after 10 attempts"
                                            .to_string(),
                                    );
                                }
                            }
                        }
                    }
                    candidate
                }
            };

            log::info!("Setting channel {} username to '{}'", channel_id, username);
            account.validate()?;
            client
                .invoke(&tl::functions::channels::UpdateUsername {
                    channel: input_channel,
                    username: username.clone(),
                })
                .await
                .map_err(|e| format!("Failed to set username: {}", map_error(e)))?;

            FolderMetadata {
                id: channel_id,
                name: channel_name,
                parent_id: None,
                username: Some(username),
                is_public: true,
                group_id: None,
                display_order: 0,
            }
        } else {
            // Make private: remove username
            log::info!("Removing username from channel {}", channel_id);
            account.validate()?;
            client
                .invoke(&tl::functions::channels::UpdateUsername {
                    channel: input_channel,
                    username: String::new(),
                })
                .await
                .map_err(|e| format!("Failed to remove username: {}", map_error(e)))?;

            FolderMetadata {
                id: channel_id,
                name: channel_name,
                parent_id: None,
                username: None,
                is_public: false,
                group_id: None,
                display_order: 0,
            }
        }
    };

    crate::workspace::remote_changes::folders_changed(&account)?;
    // Update SQLite cache
    let folder_id_for_db = folder.id;
    let folder_username_for_db = folder.username.clone();
    let folder_is_public_for_db = folder.is_public;
    let (group_id, display_order) =
        crate::db::with_connection(db_pool.inner().clone(), move |conn| {
            account.validate()?;
            let mut stmt = conn
                .prepare(
                    "UPDATE folder_metadata SET username = ?, is_public = ? WHERE channel_id = ?",
                )
                .map_err(|e: sqlite::Error| e.to_string())?;
            stmt.bind((1, folder_username_for_db.as_deref()))
                .map_err(|e: sqlite::Error| e.to_string())?;
            stmt.bind((2, if folder_is_public_for_db { 1 } else { 0 }))
                .map_err(|e: sqlite::Error| e.to_string())?;
            stmt.bind((3, folder_id_for_db))
                .map_err(|e: sqlite::Error| e.to_string())?;
            stmt.next().map_err(|e: sqlite::Error| e.to_string())?;

            // Retrieve group_id and display_order from DB to ensure they are returned correctly
            let mut fm_stmt = conn
                .prepare("SELECT group_id, display_order FROM folder_metadata WHERE channel_id = ?")
                .map_err(|e: sqlite::Error| e.to_string())?;
            fm_stmt
                .bind((1, folder_id_for_db))
                .map_err(|e: sqlite::Error| e.to_string())?;
            if let sqlite::State::Row = fm_stmt.next().map_err(|e: sqlite::Error| e.to_string())? {
                let group_id = fm_stmt
                    .read::<Option<i64>, _>("group_id")
                    .ok()
                    .flatten()
                    .map(|id| id as i32);
                let display_order = fm_stmt
                    .read::<i64, _>("display_order")
                    .map_err(|e: sqlite::Error| e.to_string())?
                    as i32;
                return Ok((group_id, display_order));
            }
            Ok((None, 0))
        })
        .await?;
    folder.group_id = group_id;
    folder.display_order = display_order;

    Ok(folder)
}

/// Export a Telegram invite link for a folder (channel).
/// For public channels, returns the t.me/username link directly.
/// For private channels, exports a hash-based invite link via the API.
#[derive(Debug, Serialize)]
pub struct FolderInviteInfo {
    pub link: String,
    pub is_public: bool,
    pub username: Option<String>,
}

#[tauri::command]
pub async fn cmd_export_folder_invite(
    folder_id: i64,
    state: State<'_, TelegramState>,
) -> Result<FolderInviteInfo, String> {
    let client_opt = { state.client.lock().await.clone() };

    #[cfg(debug_assertions)]
    if client_opt.is_none() {
        log::info!("[MOCK] Export invite for folder {}", folder_id);
        return Ok(FolderInviteInfo {
            link: "https://t.me/joinchat/mock-invite-hash".to_string(),
            is_public: false,
            username: None,
        });
    }
    let client = client_opt.ok_or_else(|| "Client not connected".to_string())?;

    let peer = resolve_peer(&client, Some(folder_id), &state.peer_cache).await?;
    let (channel_id, access_hash) = match &peer {
        Peer::Channel(c) => (
            c.raw.id,
            c.raw.access_hash.ok_or("No access hash for channel")?,
        ),
        _ => return Err("Only channels (folders) can have invite links.".to_string()),
    };

    // Check if channel already has a public username (use the resolved peer directly)
    let username: Option<String> = match &peer {
        Peer::Channel(c) => c.raw.username.clone(),
        _ => None,
    };

    if let Some(ref uname) = username {
        // Public channel: return the t.me/username link
        Ok(FolderInviteInfo {
            link: format!("https://t.me/{}", uname),
            is_public: true,
            username: Some(uname.clone()),
        })
    } else {
        // Private channel: export an invite link
        let result = client
            .invoke(&tl::functions::messages::ExportChatInvite {
                peer: tl::enums::InputPeer::Channel(tl::types::InputPeerChannel {
                    channel_id,
                    access_hash,
                }),
                legacy_revoke_permanent: false,
                request_needed: false,
                expire_date: None,
                usage_limit: None,
                title: None,
                subscription_pricing: None,
            })
            .await
            .map_err(|e| format!("Failed to export invite: {}", map_error(e)))?;

        let link = match result {
            tl::enums::ExportedChatInvite::ChatInviteExported(c) => c.link,
            tl::enums::ExportedChatInvite::ChatInvitePublicJoinRequests => {
                return Err("Public join request channels do not have a custom private invite link. Share the public username directly instead.".to_string());
            }
        };

        Ok(FolderInviteInfo {
            link,
            is_public: false,
            username: None,
        })
    }
}
