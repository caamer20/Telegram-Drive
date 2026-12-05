//! Renamed, registered TDENC2 media with existing loopback cache entries.
use super::{error, raw_inventory_row, Driver, PreviewSource, PREVIEW_SOURCE};
use crate::{
    commands::video_metadata,
    crypto::envelope::EnvelopeHeader,
    db::DbConnection,
    fmp4_remux, transcode,
    workspace::{self, envelope_cache, AccountGuard},
    TelegramState,
};
use grammers_client::{
    types::{Message, PeerMap},
    Client,
};
use serde_json::{json, Value};
use std::{
    fs,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};
use tauri::Manager;

impl Driver {
    pub(super) async fn renamed_video(&mut self) -> Result<Value, String> {
        let data = self.profile_root(&json!({"integrationProfile":true}))?;
        let app = self.sync_app()?.handle().clone();
        let session = workspace::open_session(&data).map_err(error)?;
        workspace::register_session(&data, &session)?;
        let pool = grammers_mtsender::SenderPool::new(session.clone(), 1);
        let client = Client::new(&pool);
        drop(pool);
        let state = app.state::<TelegramState>();
        *state.client.lock().await = Some(client.clone());
        *state.session.lock().await = Some(session);
        let account = AccountGuard::open(&data, Some("101"))?;
        let bytes = include_bytes!("../../test-support/crypto-vectors/current-envelope.tdenc");
        let header = EnvelopeHeader::parse(bytes).map_err(error)?;
        envelope_cache::write(
            &workspace::store::Store::open(&data, account.owner)?,
            &envelope_cache::RemoteEnvelopeIdentity {
                owner: account.owner,
                folder: None,
                message: 1,
                document: 1,
                ciphertext_size: bytes.len() as u64,
            },
            header.raw_bytes(),
        )?;
        let manager = Arc::new(
            transcode::TranscodeManager::new(data.join("streaming"))
                .with_transport(self.network.clone(), self.bandwidth.clone()),
        );
        app.manage(manager.clone());
        app.manage(fmp4_remux::Fmp4RemuxState::new());
        let hls = manager.hls_output_dir("101_0_1", "360p");
        let frag = manager.cache_root.join("fmp4/101_0_1");
        fs::create_dir_all(&frag).map_err(error)?;
        fs::create_dir_all(&hls).map_err(error)?;
        fs::write(
            hls.join("index.m3u8"),
            "#EXTM3U\n#EXTINF:2,\nsegment_000.ts\n#EXT-X-ENDLIST\n",
        )
        .map_err(error)?;
        fs::write(hls.join("segment_000.ts"), b"fixture").map_err(error)?;
        fs::write(frag.join("output.mp4"), b"fixture").map_err(error)?;
        let row = raw_inventory_row(
            &json!({"id":1,"documentId":1,"size":bytes.len(),"name":"renamed.mp4","caption":"renamed","mime":"video/mp4"}),
        );
        let downloaded = Arc::new(AtomicU64::new(0));
        let fixture = PreviewSource {
            message: Message::from_raw(&client, row.0, None, &PeerMap::new([], [])),
            bytes,
            downloaded: downloaded.clone(),
        };
        let errors = PREVIEW_SOURCE
            .scope(fixture, async {
                let metadata = video_metadata::cmd_get_video_metadata(
                    1,
                    None,
                    app.state(),
                    app.clone(),
                    app.state(),
                )
                .await
                .err();
                let hls = transcode::cmd_prepare_transcoded_stream(
                    1,
                    None,
                    "360p".into(),
                    app.state(),
                    app.state(),
                )
                .await
                .err();
                let remux = fmp4_remux::cmd_prepare_fmp4_stream(
                    1,
                    None,
                    app.state(),
                    app.state(),
                    app.state(),
                )
                .await
                .err();
                json!({"metadata":metadata,"hls":hls,"remux":remux})
            })
            .await;
        let token = crate::generate_stream_token();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(error)?;
        let address = listener.local_addr().map_err(error)?;
        let server = crate::server::start_server_with_listener(
            crate::server::StreamContext {
                token: token.clone().into(),
                state: Arc::new(state.inner().clone()),
                crypto_state: self.crypto.clone(),
                db_pool: app.state::<DbConnection>().inner().clone(),
                network: self.network.clone(),
                bandwidth: self.bandwidth.clone(),
                transcode_manager: manager,
                account_root: data,
            },
            listener,
        )
        .map_err(error)?;
        self.servers.push((server.handle(), tokio::spawn(server)));
        Ok(
            json!({"errors":errors,"downloaded":downloaded.load(Ordering::SeqCst),"host":format!("http://{address}"),"token":token}),
        )
    }
}
