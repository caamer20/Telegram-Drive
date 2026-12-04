//! Account-scoped message renames, moves and deletions.

use crate::commands::utils::resolve_peer;
use crate::db::DbConnection;
use crate::TelegramState;
use grammers_client::types::Peer;
use grammers_tl_types as tl;
use tauri::{Manager, State};

use super::resolve_remote_envelope;

pub(super) fn file_mutation_account(
    app: &tauri::AppHandle,
    expected: Option<&str>,
) -> Result<crate::workspace::AccountGuard, String> {
    if let Some(account) = crate::workspace::operation_account()? {
        if expected.is_some_and(|owner| owner != account.owner.to_string()) {
            return Err(
                "ACCOUNT_CHANGED: The file operation belongs to a different account".into(),
            );
        }
        return Ok(account);
    }
    let root = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    crate::workspace::AccountGuard::open(&root, expected)
}

async fn rename_remote(
    account: &crate::workspace::AccountGuard,
    state: &TelegramState,
    folder_id: Option<i64>,
    message_id: i32,
    new_name: &str,
) -> Result<(), String> {
    #[cfg(feature = "native-e2e")]
    if crate::api_catalog::fixture_mutation(account, folder_id, message_id, Some(new_name))? {
        return Ok(());
    }
    let client = state
        .client
        .lock()
        .await
        .clone()
        .ok_or("Client not connected")?;
    account.validate_client(&client).await?;
    let peer = resolve_peer(&client, folder_id, &state.peer_cache).await?;
    account.validate()?;
    let messages = client
        .get_messages_by_id(&peer, &[message_id])
        .await
        .map_err(|error| error.to_string())?;
    let message = messages
        .first()
        .and_then(Option::as_ref)
        .ok_or("The file was not found; refresh the folder")?;
    if let Some(media) = message.media() {
        if resolve_remote_envelope(
            account,
            &client,
            folder_id,
            message_id,
            &media,
            message.text(),
        )
        .await?
        .is_some()
        {
            return Err("[ENCRYPTED_RENAME_UNAVAILABLE] Renaming encrypted files requires authenticated metadata rewrapping and is not yet available".into());
        }
    }
    let input_peer = match &peer {
        Peer::User(u) => {
            let (id, access_hash) = match &u.raw {
                tl::enums::User::User(usr) => (usr.id, usr.access_hash.unwrap_or(0)),
                tl::enums::User::Empty(usr) => (usr.id, 0),
            };
            tl::enums::InputPeer::User(tl::types::InputPeerUser {
                user_id: id,
                access_hash,
            })
        }
        Peer::Channel(c) => tl::enums::InputPeer::Channel(tl::types::InputPeerChannel {
            channel_id: c.raw.id,
            access_hash: c.raw.access_hash.ok_or("No access hash for channel")?,
        }),
        _ => return Err("Unsupported peer type".to_string()),
    };

    account.validate()?;
    client
        .invoke(&tl::functions::messages::EditMessage {
            peer: input_peer,
            id: message_id,
            no_webpage: false,
            invert_media: false,
            message: Some(new_name.to_owned()),
            media: None,
            reply_markup: None,
            entities: None,
            schedule_date: None,
            quick_reply_shortcut_id: None,
            schedule_repeat_period: None,
        })
        .await
        .map_err(|e| format!("Failed to rename file: {}", e))?;

    Ok(())
}

#[tauri::command]
pub async fn cmd_rename_file(
    message_id: i32,
    folder_id: Option<i64>,
    new_name: String,
    state: State<'_, TelegramState>,
    _db_pool: State<'_, DbConnection>,
    app: tauri::AppHandle,
    owner_id: Option<String>,
) -> Result<bool, String> {
    let account = file_mutation_account(&app, owner_id.as_deref())?;
    rename_remote(&account, state.inner(), folder_id, message_id, &new_name).await?;
    if let Err(error) = crate::workspace::remote_changes::record_and_invalidate(
        &account,
        vec![crate::workspace::remote_changes::Change::Rename {
            folder: folder_id,
            message: message_id,
            name: new_name,
        }],
    )
    .await
    {
        log::warn!("Remote rename succeeded but its account cache could not be updated: {error}");
    }
    account.validate()?;
    Ok(true)
}

async fn delete_remote(
    account: &crate::workspace::AccountGuard,
    state: &TelegramState,
    folder_id: Option<i64>,
    message_id: i32,
) -> Result<(), String> {
    #[cfg(feature = "native-e2e")]
    if crate::api_catalog::fixture_mutation(account, folder_id, message_id, None)? {
        return Ok(());
    }
    let client = state
        .client
        .lock()
        .await
        .clone()
        .ok_or("Client not connected")?;
    account.validate_client(&client).await?;
    let peer = resolve_peer(&client, folder_id, &state.peer_cache).await?;
    account.validate()?;
    let messages = client
        .get_messages_by_id(&peer, &[message_id])
        .await
        .map_err(|error| error.to_string())?;
    if messages.iter().flatten().next().is_none() {
        return Err("The file was not found; refresh the folder".into());
    }
    account.validate()?;
    client
        .delete_messages(&peer, &[message_id])
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn cmd_delete_file(
    message_id: i32,
    folder_id: Option<i64>,
    state: State<'_, TelegramState>,
    _db_pool: State<'_, DbConnection>,
    app: tauri::AppHandle,
    owner_id: Option<String>,
) -> Result<bool, String> {
    let account = file_mutation_account(&app, owner_id.as_deref())?;
    delete_remote(&account, state.inner(), folder_id, message_id).await?;
    if let Err(error) = crate::workspace::remote_changes::record_and_invalidate(
        &account,
        vec![crate::workspace::remote_changes::Change::Delete {
            folder: folder_id,
            message: message_id,
        }],
    )
    .await
    {
        log::warn!("Remote delete succeeded but its account cache could not be updated: {error}");
    }
    account.validate()?;
    Ok(true)
}

/// A successful forward RPC can still contain failed individual messages.
/// Source deletion is safe only after every requested copy has an identifier.
pub(crate) fn verify_forwarded_messages<T>(
    message_ids: &[i32],
    forwarded: &[Option<T>],
) -> Result<(), String> {
    if forwarded.len() != message_ids.len() || forwarded.iter().any(Option::is_none) {
        return Err("Some files were not copied; the originals were kept".to_string());
    }
    Ok(())
}

#[tauri::command]
pub async fn cmd_move_files(
    message_ids: Vec<i32>,
    source_folder_id: Option<i64>,
    target_folder_id: Option<i64>,
    state: State<'_, TelegramState>,
    _db_pool: State<'_, DbConnection>,
    app: tauri::AppHandle,
    owner_id: Option<String>,
) -> Result<bool, String> {
    let account = file_mutation_account(&app, owner_id.as_deref())?;
    if source_folder_id == target_folder_id {
        return Ok(true);
    }
    let client = state
        .client
        .lock()
        .await
        .clone()
        .ok_or("Client not connected")?;
    account.validate_client(&client).await?;
    let source_peer = resolve_peer(&client, source_folder_id, &state.peer_cache).await?;
    let target_peer = resolve_peer(&client, target_folder_id, &state.peer_cache).await?;
    account.validate()?;
    let forwarded = client
        .forward_messages(&target_peer, &message_ids, &source_peer)
        .await
        .map_err(|error| format!("Forward failed: {error}"))?;
    crate::file_inventory::changed(&account, target_folder_id, &[])?;
    verify_forwarded_messages(&message_ids, &forwarded)?;
    // An account change after forwarding leaves the verified copies and original
    // files intact. It can never authorize deletion through another session.
    account.validate()?;
    client
        .delete_messages(&source_peer, &message_ids)
        .await
        .map_err(|error| format!("Delete original failed: {error}"))?;
    let changes = message_ids
        .iter()
        .zip(forwarded.iter())
        .filter_map(|(old, message)| {
            message
                .as_ref()
                .map(|message| crate::workspace::remote_changes::Change::Move {
                    source: source_folder_id,
                    message: *old,
                    target: target_folder_id,
                    new_message: message.id(),
                })
        })
        .collect();
    if let Err(error) =
        crate::workspace::remote_changes::record_and_invalidate(&account, changes).await
    {
        log::warn!("Remote move succeeded but its account cache could not be updated: {error}");
    }
    account.validate()?;
    Ok(true)
}
