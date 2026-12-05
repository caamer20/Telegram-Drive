//! Native commands in a disposable Telegram fixture, including cleanup deadline simulation.
use crate::{
    commands::{fs, sharing, utils::resolve_peer, TelegramState},
    workspace::{
        cleanup, packs,
        store::{file_key, Store},
    },
};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

pub(super) async fn run(app: AppHandle, request: &Value) -> Result<Value, String> {
    let owner = "101".to_string();
    let id =
        i32::try_from(request["id"].as_i64().ok_or("Missing ID")?).map_err(|e| e.to_string())?;
    let key = file_key(None, i64::from(id));
    let data = app.path().app_data_dir().map_err(|e| e.to_string())?;
    match request["action"].as_str().ok_or("Missing action")? {
        "raw_ids" => {
            let state = app.state::<TelegramState>();
            let client = state
                .client
                .lock()
                .await
                .clone()
                .ok_or("No Telegram fixture")?;
            let peer = resolve_peer(&client, None, &state.peer_cache).await?;
            let rows = super::multipart::scan(&client, &peer).ok_or("No Telegram fixture")?;
            Ok(json!(rows.iter().map(|m| m.id()).collect::<Vec<_>>()))
        }
        "rename" => Ok(json!(
            fs::cmd_rename_file(
                id,
                None,
                "unsafe.txt".into(),
                app.state(),
                None,
                app.clone(),
                Some(owner)
            )
            .await?
        )),
        "share" => Ok(json!(
            sharing::cmd_create_share(
                app.clone(),
                Some(owner),
                None,
                id,
                "unsafe.txt".into(),
                10,
                None,
                request["hours"].as_i64(),
                app.state(),
                app.state()
            )
            .await?
        )),
        "pack" => Ok(json!(packs::cmd_offline_pack_create(
            app,
            owner,
            "travel".into(),
            vec![key],
            false,
            None
        )?)),
        "stored" => Ok(json!(
            Store::open(&data, 101)?
                .file(&key)?
                .ok_or("Missing file")?
                .file
        )),
        "schedule" => Ok(json!(
            cleanup::cmd_cleanup_schedule(app, owner, vec![key], 1).await?
        )),
        "restore" => Ok(json!(cleanup::cmd_cleanup_restore(app, owner, key).await?)),
        "expire" => {
            {
                let store = Store::open(&data, 101)?;
                let mut item = store
                    .record::<cleanup::Removal>("removal", &key)?
                    .ok_or("Missing removal")?;
                item.delete_after = 0;
                store.put_record("removal", &key, &item)?;
            }
            Ok(json!(cleanup::cmd_cleanup_process(app, owner).await?))
        }
        _ => Err("Unknown multipart action".into()),
    }
}
