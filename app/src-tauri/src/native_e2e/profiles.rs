//! Profile migrations use real legacy SQLite/vault files and live loopback
//! listeners. Only credential storage and the Telegram login are synthetic.
use super::{error, text, AccountGuard, Driver, Store};
use crate::commands::auth;
use crate::commands::streaming::{cmd_get_stream_info, StreamConfig};
use crate::db::DbConnection;
use crate::transfer_engine::{cmd_transfer_enqueue_many, cmd_transfer_list, TransferEngine};
use crate::TelegramState;
use serde_json::{json, Value};
use std::{path::Path, sync::Arc};
use tauri::Manager;

async fn seed(app: &tauri::AppHandle, root: &Path) -> Result<(), String> {
    crate::api_secret::fixture_credentials();
    let session = crate::workspace::open_session(root).map_err(error)?;
    crate::workspace::register_session(root, &session)?;
    let account = AccountGuard::open(root, Some("101"))?;
    let db = crate::db::init_db_at(root)?;
    let layout = root.to_owned();
    const LEGACY_ROWS: &str = "INSERT INTO groups(id,name) VALUES(3,'Private group');
         INSERT INTO folder_metadata(channel_id,name,group_id) VALUES(907,'Private folder',3);
         INSERT INTO sync_pairs(local_path,channel_id,folder_key,label,is_active,created_at)
            VALUES('synthetic-source',907,'907','A-only pair',0,1);
         INSERT INTO encrypted_files(folder_key,message_id,file_uuid,envelope_version,cipher_suite,ciphertext_size,remote_name,created_at)
            VALUES('home',42,zeroblob(16),2,1,1049046,'historic.tdenc',1);
         INSERT INTO shared_links(id,owner_id,message_id,file_name,created_at)
            VALUES('share-a',101,42,'A-only share',1);
         INSERT INTO file_activity(folder_key,message_id,file_name) VALUES('home',42,'A-only file');
         INSERT INTO file_inventory(folder_key,message_id,file_name,last_seen_scan,updated_at)
            VALUES('home',42,'A-only file','1',1);";
    crate::db::with_connection(db, move |db| {
        crate::folder_layout::activate(db, &layout, 101)?;
        db.execute(LEGACY_ROWS).map_err(error)
    })
    .await?;
    let produced = root.join("produced.txt");
    std::fs::write(&produced, b"Account A plaintext").map_err(error)?;
    crate::external_files::register(&account, &produced)?;
    Store::open(root, 101)?.put_record("profile-fixture", "private", &"A")?;
    app.manage(TransferEngine::initialize(app.clone())?);
    let pending = serde_json::from_value(json!({
        "id":"profile-paused","ownerId":"101","direction":"upload","kind":"local_upload",
        "path":produced,"filename":"produced.txt","totalBytes":19,"initialStatus":"paused"
    }))
    .map_err(error)?;
    cmd_transfer_enqueue_many(vec![pending], app.state()).await?;
    Ok(())
}

pub(super) fn boot(driver: &mut Driver, app: &tauri::App) -> Result<DbConnection, String> {
    let root = app.path().app_data_dir().map_err(error)?;
    if !root.starts_with(&driver.root) || !driver.root.join(".integration-home").is_file() {
        return Err("Expected disposable integration profile".into());
    }
    crate::api_secret::fixture_credentials();
    app.manage(auth::FixtureProfileConnection);
    crate::profiles::startup(&root)?;
    let vault = crate::profiles::active_vault_path(&root)?;
    driver.crypto = crate::crypto::state::CryptoState::new(Box::new(
        crate::crypto::vault::FileVault::new(vault),
    ));
    app.manage(driver.network.clone());
    app.manage(driver.bandwidth.clone());
    crate::db::init_db(app.handle())
}

// Supply the verified remote identity at the Telegram boundary. Both the
// persisted peer and profile activation use the production login path.
async fn authenticate(app: &tauri::AppHandle, owner: i64) -> Result<Value, String> {
    auth::cmd_connect(app.clone(), app.state(), 12345).await?;
    let session = app
        .state::<TelegramState>()
        .session
        .lock()
        .await
        .clone()
        .ok_or("No login session")?;
    crate::workspace::AuthenticationSession::capture(&session)?.complete_verified(
        &grammers_session::types::PeerInfo::User {
            id: owner,
            auth: None,
            bot: Some(false),
            is_self: Some(true),
        },
        None,
    )?;
    drop(session);
    let user = grammers_client::types::User::from_raw(
        grammers_tl_types::types::UserEmpty { id: owner }.into(),
    );
    auth::finish_profile_login(app, &user).await?;
    Ok(json!(true))
}

async fn snapshot(app: &tauri::AppHandle, root: &Path) -> Result<Value, String> {
    let account = AccountGuard::open(root, None)?;
    let db = app.state::<DbConnection>().inner().clone();
    let records = crate::db::with_connection(db, |db| {
        let mut fields = json!({});
        for (table, field) in [
            ("sync_pairs", "label"),
            ("encrypted_files", "remote_name"),
            ("shared_links", "file_name"),
            ("groups", "name"),
            ("folder_metadata", "name"),
            ("file_activity", "file_name"),
            ("file_inventory", "file_name"),
        ] {
            let mut query = db
                .prepare(format!("SELECT {field} FROM {table} ORDER BY {field}"))
                .map_err(error)?;
            let mut names = Vec::new();
            while query.next().map_err(error)? == sqlite::State::Row {
                names.push(query.read::<String, _>(0).map_err(error)?);
            }
            fields[table] = json!(names);
        }
        Ok(fields)
    })
    .await?;
    let jobs = cmd_transfer_list(app.state()).await?;
    let produced =
        crate::external_files::validate_async(account.clone(), root.join("produced.txt"))
            .await
            .is_ok();
    let private =
        Store::open(root, account.owner)?.record::<String>("profile-fixture", "private")?;
    // Disconnected clients cannot fetch data. A cached listing obtained for
    // any previous owner must still be invisible.
    let catalog = crate::api_catalog::files(&account, &super::disconnected(), Some(None)).await;
    let files = match catalog {
        Ok((files, _)) => Some(files),
        Err(crate::api_catalog::CatalogError::NotConnected) => None,
        Err(e) => return Err(format!("{e:?}")),
    };
    let stream = cmd_get_stream_info(app.state(), app.state());
    Ok(
        json!({"owner":account.owner,"records":records,"private":private,"jobs":jobs,
        "produced":produced,"files":files,"token":stream.token,"credential":stream.operation_token,
        "locked":app.state::<crate::crypto::state::CryptoState>().is_locked()}),
    )
}

impl Driver {
    pub(super) async fn profile_fixture(&mut self, request: Value) -> Result<Value, String> {
        let root = self.profile_root(&json!({"integrationProfile":true}))?;
        let app = self.sync_app()?.handle().clone();
        let action = text(&request, "action")?;
        if action == "seed" {
            seed(&app, &root).await?;
            return Ok(json!(root));
        }
        if !self.root.join(".profiles-fixture").is_file() {
            return Err("Missing profile fixture marker".into());
        }
        match action {
            "boot" => {
                app.manage(TransferEngine::initialize(app.clone())?);
                let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(error)?;
                let address = listener.local_addr().map_err(error)?;
                let config = StreamConfig {
                    token: crate::generate_stream_token().into(),
                    port: address.port(),
                };
                let server = crate::server::start_server_with_listener(
                    crate::server::StreamContext {
                        token: config.token.clone(),
                        state: Arc::new(app.state::<TelegramState>().inner().clone()),
                        crypto_state: self.crypto.clone(),
                        db_pool: app.state::<DbConnection>().inner().clone(),
                        network: self.network.clone(),
                        bandwidth: self.bandwidth.clone(),
                        transcode_manager: Arc::new(crate::transcode::TranscodeManager::new(
                            root.join("streaming"),
                        )),
                        account_root: root.clone(),
                    },
                    listener,
                )
                .map_err(error)?;
                self.servers.push((server.handle(), tokio::spawn(server)));
                app.manage(config);
                auth::cmd_connect(app.clone(), app.state(), 12345).await?;
                Ok(json!({"url":format!("http://{address}"),"root":root}))
            }
            "switch_during_settings_sync" => {
                use crate::commands::settings_sync;
                // Queue the real switch behind its lifecycle gate. No timing
                // sleeps or live Telegram calls are needed to make it overlap.
                let gate = auth::profile_action().await?;
                let mut switch = Box::pin(auth::cmd_switch_profile(
                    app.clone(),
                    text(&request, "owner")?.into(),
                ));
                if futures::poll!(switch.as_mut()).is_ready() {
                    return Err("Profile switch did not wait for the lifecycle gate".into());
                }
                let upload = settings_sync::cmd_upload_settings_sync(
                    app.clone(),
                    app.state(),
                    json!({"viewMode":"grid"}),
                    "fixture settings phrase".into(),
                )
                .await
                .err();
                let download = settings_sync::cmd_download_settings_sync(
                    app.clone(),
                    app.state(),
                    "fixture settings phrase".into(),
                )
                .await
                .err();
                let status = settings_sync::cmd_get_settings_sync_status(app.clone(), app.state())
                    .await
                    .err();
                drop(gate);
                switch.await?;
                Ok(json!({"upload":upload,"download":download,"status":status}))
            }
            "group_delete" => {
                crate::commands::folder_groups::cmd_delete_group(
                    3,
                    app.clone(),
                    Some(text(&request, "owner")?.into()),
                    app.state(),
                )
                .await?;
                Ok(json!(true))
            }
            "folder_groups" => {
                let rows = crate::commands::folder_groups::cmd_get_enriched_folders(
                    app.clone(),
                    app.state(),
                )
                .await?;
                Ok(json!(rows
                    .iter()
                    .map(|row| (row.id, row.group_id))
                    .collect::<Vec<_>>()))
            }
            "list" => Ok(json!(auth::cmd_list_profiles(app).await?)),
            "logout" => Ok(json!(
                auth::cmd_logout(app.clone(), app.state(), app.state()).await?
            )),
            "begin" => Ok(json!(auth::cmd_begin_add_profile(app).await?)),
            "switch" => Ok(json!(
                auth::cmd_switch_profile(app, text(&request, "owner")?.to_string()).await?
            )),
            "remove" => Ok(json!(
                auth::cmd_remove_profile(app, text(&request, "owner")?.to_string()).await?
            )),
            "authenticate" => {
                authenticate(&app, text(&request, "owner")?.parse().map_err(error)?).await
            }
            "credential" => Ok(json!(crate::api_secret::cmd_load_api_hash(app)?)),
            "save_credential" => {
                crate::api_secret::cmd_store_api_hash(app, "secondary-api-hash".into())?;
                Ok(json!(true))
            }
            "snapshot" => snapshot(&app, &root).await,
            "capture" => {
                self.guard = Some(AccountGuard::open(&root, None)?);
                let prompt = self
                    .crypto
                    .stage_prompt_secret(b"fixture secret")
                    .map_err(error)?;
                Ok(json!(prompt))
            }
            "valid_capabilities" => {
                let credential = text(&request, "credential")?.parse().map_err(error)?;
                let prompt = request["prompt"].as_u64().ok_or("Missing prompt")?;
                let active = self
                    .crypto
                    .validate_operation(
                        credential,
                        crate::crypto::state::OperationClass::MediaStream,
                    )
                    .is_ok();
                Ok(json!([
                    active,
                    self.crypto.consume_prompt_secret(prompt).is_ok()
                ]))
            }
            _ => Err("Unknown profile command".into()),
        }
    }
}
