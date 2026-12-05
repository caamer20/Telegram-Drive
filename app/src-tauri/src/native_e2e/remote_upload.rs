//! The exact HTTP fixture hostname/port is pinned to a disposable listener.
//! The real URL checks, redirect path and staging run before the sink.
use super::{child, error, Driver};
use crate::commands::fs;
use serde_json::{json, Value};
use std::{net::SocketAddr, path::Path};
use tauri::Manager;

tokio::task_local! {static PORT:u16;}

pub(crate) fn address(host: &str, port: u16) -> Option<Result<Vec<SocketAddr>, String>> {
    PORT.try_with(|expected| {
        if host == "remote-upload.invalid" && *expected == port {
            Ok(vec![SocketAddr::from(([127, 0, 0, 1], port))])
        } else {
            Err("Unexpected URL fixture destination".into())
        }
    })
    .ok()
}

pub(crate) fn consume(path: &Path) -> Option<Result<String, String>> {
    PORT.try_with(|_| {
        if std::fs::metadata(path).map_err(error)?.len() > 1024 {
            return Err("Oversized fixture".into());
        }
        std::fs::read_to_string(path).map_err(error)
    })
    .ok()
}

impl Driver {
    pub(super) async fn remote_upload_fixture(&mut self, input: Value) -> Result<Value, String> {
        self.profile_root(&json!({"integrationProfile":true}))?;
        let app = self.sync_app()?.handle().clone();
        if let Some(name) = input["zip"].as_str() {
            if !app
                .path()
                .app_cache_dir()
                .map_err(error)?
                .starts_with(&self.root)
            {
                return Err("Cache escaped fixture".into());
            }
            let path = fs::cmd_zip_folder(
                child(&self.root, name)?.to_string_lossy().into_owned(),
                app.clone(),
            )
            .await?;
            if input["mode"] != "vault" {
                return Ok(Value::String(path));
            }
            // A queue can select protection after ZIP creation. Simulate
            // an archive near the byte limit without allocating its data.
            std::fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .map_err(error)?
                .set_len(1_999_999_999)
                .map_err(error)?;
            let result = Box::pin(fs::cmd_upload_file(
                path.clone(),
                None,
                Some("folder-fixture".into()),
                Some("vault".into()),
                None,
                None,
                None,
                None,
                app.clone(),
                app.state(),
                app.state(),
                app.state(),
                app.state(),
                app.state(),
                Some("101".into()),
                None,
            ))
            .await;
            fs::cmd_delete_temp_zip(path, app).await?;
            return result.map(Value::String);
        }
        let port = input["port"]
            .as_u64()
            .and_then(|p| u16::try_from(p).ok())
            .ok_or("Missing port")?;
        let id = "url-fixture".to_owned();
        if input["cancel"] == true || input["cancelOnly"] == true {
            fs::cmd_cancel_transfer(id.clone(), app.clone(), app.state()).await?;
            if input["cancelOnly"] == true {
                return Ok(Value::Bool(true));
            }
        }
        let query = if input["otherUrl"] == true {
            "?changed"
        } else {
            ""
        };
        let command = fs::cmd_upload_from_url(
            format!("http://remote-upload.invalid:{port}/download.bin{query}"),
            None,
            id,
            input["mode"].as_str().map(str::to_owned),
            None,
            None,
            None,
            None,
            app.clone(),
            app.state(),
            app.state(),
            app.state(),
            app.state(),
            app.state(),
            Some("101".into()),
            None,
        );
        PORT.scope(port, command).await.map(Value::String)
    }
}
