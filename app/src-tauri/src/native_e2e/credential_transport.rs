//! Real desktop WebView and IPC. Neither journey has a network runner.
//! QR uses synthetic pending token replies. Transfers use a disposable
//! encrypted part sink and document fixture.
use super::{error, CryptoState, FileVault};
use crate::commands::fs::DownloadFileRequest;
use crate::transfer_engine::TransferEnqueueRequest;
use serde_json::{json, Value};
use std::{borrow::Cow, path::PathBuf, sync::Mutex};
use tauri::utils::assets::{AssetKey, AssetsIter, CspHash};
use tauri::{AppHandle, Manager, State};

struct Page;
impl tauri::Assets<tauri::Wry> for Page {
    fn get(&self, _: &AssetKey) -> Option<Cow<'_, [u8]>> {
        Some(Cow::Borrowed(
            b"<!doctype html><title>Private desktop fixture</title>",
        ))
    }
    fn iter(&self) -> Box<AssetsIter<'_>> {
        Box::new(std::iter::empty())
    }
    fn csp_hashes(&self, _: &AssetKey) -> Box<dyn Iterator<Item = CspHash<'_>> + '_> {
        Box::new(std::iter::empty())
    }
}

#[tauri::command]
fn legacy_input(token: crate::crypto::prompt::PromptToken) -> bool {
    token.0 == (1_u64 << 53) - 1
}

struct FixtureRoot(PathBuf);

#[tauri::command]
async fn prepare_transfer(
    app: AppHandle,
    fixture: State<'_, FixtureRoot>,
) -> Result<Value, String> {
    let data = app.path().app_data_dir().map_err(error)?;
    let root = &fixture.0;
    if !data.starts_with(root) {
        return Err("Expected disposable WebView profile".into());
    }
    std::fs::create_dir_all(&data).map_err(error)?;
    std::fs::copy(root.join("telegram.session"), data.join("telegram.session")).map_err(error)?;
    let session = crate::workspace::open_session(&data).map_err(error)?;
    crate::workspace::register_session(&data, &session)?;
    let account = crate::workspace::AccountGuard::open(&data, Some("101"))?;
    super::encrypted_moves::install_read_fixture(
        &account,
        include_bytes!("../../test-support/crypto-vectors/v3.9.8-envelope.tdenc").to_vec(),
    )?;
    let pool = grammers_mtsender::SenderPool::new(session.clone(), 1);
    let client = grammers_client::Client::new(&pool);
    drop(pool);
    let state = app.state::<crate::TelegramState>();
    *state.session.lock().await = Some(session);
    *state.client.lock().await = Some(client);
    let engine = crate::transfer_engine::TransferEngine::initialize(app.clone())?;
    app.manage(engine.clone());
    engine.start();
    Ok(json!({"source":root.join("input.bin"),"target":root.join("received.bin")}))
}

#[tauri::command]
fn attach_upload(fixture: State<'_, FixtureRoot>) -> Result<(), String> {
    super::encrypted_moves::attach_uploaded_document(
        std::fs::read(fixture.0.join("posted.tdenc")).map_err(error)?,
    )
}

#[tauri::command]
fn accept_credentials(
    upload: TransferEnqueueRequest,
    download: DownloadFileRequest,
    crypto: State<'_, CryptoState>,
) -> Result<(), String> {
    for (handle, expected) in [
        (upload.prompt_token, "first synthetic credential"),
        (download.prompt_token, "second synthetic credential"),
    ] {
        let handle = handle.ok_or("missing")?;
        let pass = crypto.consume_prompt_secret(handle).map_err(error)?;
        if handle < (1 << 53)
            || pass.expose() != expected.as_bytes()
            || crypto.consume_prompt_secret(handle).is_ok()
        {
            return Err("incorrect delivery".into());
        }
    }
    Ok(())
}

#[tauri::command]
fn complete_journey(app: AppHandle, outcome: String) {
    *app.state::<Mutex<String>>().lock().unwrap() = outcome;
    app.exit(0);
}

const SCRIPT: &str = r#"
(async () => {
  const send = (command, args) => window.__TAURI_INTERNALS__.invoke(command, args);
  const finish = outcome => send('complete_journey', { outcome });
  async function stage(passphrase) {
    for (let i = 0; i < 12; ++i) {
      const value = await send('cmd_stage_file_passphrase', {passphrase});
      if (typeof value !== 'string') throw new Error('lossy numeric credential');
      if (BigInt(value) > BigInt(Number.MAX_SAFE_INTEGER)) return value;
    }
    throw new Error('missing high handle');
  }
  let step = 'decoder';
  try {
    if (!await send('legacy_input', {token: Number.MAX_SAFE_INTEGER})) throw new Error('legacy input');
    for (const token of [0, -1, 1.25, Number.MAX_SAFE_INTEGER + 1, '0', '01', '2 ', '1e3', '+7',
                         '18446744073709551616', null, true, {}]) {
      let accepted = false;
      try { await send('legacy_input', {token}); accepted = true; } catch {}
      if (accepted) throw new Error('malformed input accepted');
    }
    step = 'prepare';
    const {source, target} = await send('prepare_transfer', {});
    step = 'credential';
    const upload = { id:'job', ownerId:'101', path:source, filename:'input.bin', direction:'upload', kind:'local_upload',
        promptToken: await stage('first synthetic credential') };
    const download = { owner_id:'101', message_id:884, save_path:target, prompt_token: await stage('second synthetic credential') };
    await send('accept_credentials', {upload, download});
    step = 'queued upload';
    const pass = 'synthetic WebView transfer passphrase';
    upload.promptToken = await stage(pass);
    upload.protectionMode = 'passphrase';
    upload.protectMetadata = true;
    await send('cmd_transfer_enqueue_many', {requests:[upload]});
    let row;
    for (let n = 0; n < 600; ++n) {
      [row] = await send('cmd_transfer_list', {});
      if (!['uploading','pending','preparing'].includes(row.status)) break;
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    if (row.status !== 'completed' || row.messageId !== 884 || row.promptToken != null) throw new Error();
    step = 'published bytes';
    await send('attach_upload', {});
    step = 'protected download';
    download.prompt_token = await stage(pass);
    download.expected_protection = 'passphrase';
    await send('cmd_download_file', {req:download});
    await finish('verified');
  } catch (e) { await finish(e.message === 'lossy numeric credential' ? e.message : step + ' failed'); }
})();
"#;

// No authorization is fabricated. Only the Telegram export response is
// controlled, so the real command dispatcher and attempt guards run.
pub(crate) struct QrWebviewTransport;
impl QrWebviewTransport {
    pub(crate) fn pending(&self, attempt: u64) -> grammers_tl_types::enums::auth::LoginToken {
        grammers_tl_types::types::auth::LoginToken {
            token: attempt.to_be_bytes().to_vec(),
            expires: i32::MAX,
        }
        .into()
    }
}

const QR_SCRIPT: &str = r#"
(async () => {
  const send = (command, args) => window.__TAURI_INTERNALS__.invoke(command, args);
  const finish = outcome => send('complete_journey', { outcome });
  const credentials = {apiId: 1, apiHash: 'synthetic-client'};
  const login = () => send('cmd_auth_qr_login', credentials);
  const poll = attempt => send('cmd_auth_qr_poll', {...credentials, attempt});
  async function rejected(request, expected) {
    try { await request; } catch (error) { if (error === expected) return; }
    throw new Error('Expected specific error');
  }
  let step = 'cold dispatch';
  try {
    await rejected(send('cmd_auth_qr_login', {apiId: 0, apiHash: ''}), 'API Hash cannot be empty.');
    await rejected(send('cmd_auth_qr_poll', {apiId: 0, apiHash: '', attempt: 0}), 'Telegram client is not initialized.');
    const stale = 'This sign-in was replaced by a newer attempt.';
    for (let index = 0; index < 10; index++) {
      step = 'start';
      const first = await login();
      if (first.status !== 'pending' || !first.url.startsWith('tg://login?token=')) throw new Error();
      step = 'poll';
      const live = await poll(first.attempt);
      if (live.status !== 'pending' || live.attempt !== first.attempt || live.url) throw new Error();
      step = 'refresh';
      const second = await login();
      if (second.status !== 'pending' || !second.url || second.url === first.url) throw new Error();
      await rejected(poll(first.attempt), stale);
      if ((await poll(second.attempt)).status !== 'pending') throw new Error();
      step = 'cancel';
      await send('cmd_auth_cancel_code', {});
      await rejected(poll(second.attempt), stale);
    }
    await finish('verified');
  } catch { await finish(step + ' failed'); }
})();
"#;

pub(super) fn run(driver: &super::Driver, qr: bool) -> Result<Value, String> {
    let root = &driver.root;
    let marker = if qr { ".qr-webview" } else { ".prompt-webview" };
    if !root.join(marker).is_file() || !root.join(".integration-home").is_file() {
        return Err("Missing private WebView fixture".into());
    }
    let mut context = crate::application_context();
    context.config_mut().identifier = format!("org.telegramdrive.fixture.{}", uuid::Uuid::new_v4());
    // Known folders on Windows are independent of HOME and XDG. Also
    // contain WebView2's default data directory inside this disposable root.
    context.config_mut().app.app_directories_override = Some(
        tauri::utils::config::AppDirectoriesOverride::Root(root.join("webview-profile")),
    );
    context.config_mut().build.dev_url = None;
    context.config_mut().app.tray_icon = None;
    context.config_mut().app.windows.clear();
    context.set_assets(Box::new(Page));
    let app = tauri::Builder::default()
        .enable_macos_default_menu(false)
        .manage(FixtureRoot(root.clone()))
        .manage(super::disconnected().as_ref().clone())
        .manage(crate::db::init_db_at(root)?)
        .manage(driver.network.clone())
        .manage(driver.bandwidth.clone())
        .manage(CryptoState::new(Box::new(FileVault::new(
            root.join("isolated.vault"),
        ))))
        .manage(Mutex::new(String::from("no callback")))
        .invoke_handler(tauri::generate_handler![
            crate::crypto_commands::cmd_stage_file_passphrase,
            crate::transfer_engine::cmd_transfer_enqueue_many,
            crate::transfer_engine::cmd_transfer_list,
            crate::commands::cmd_download_file,
            crate::commands::cmd_auth_qr_login,
            crate::commands::cmd_auth_qr_poll,
            crate::commands::cmd_auth_cancel_code,
            prepare_transfer,
            attach_upload,
            legacy_input,
            accept_credentials,
            complete_journey
        ])
        .setup(move |app| {
            if qr {
                let profile = app.path().app_data_dir()?;
                if !profile.starts_with(&app.state::<FixtureRoot>().0) {
                    return Err("Expected disposable QR profile".into());
                }
                app.manage(crate::commands::auth::FixtureProfileConnection);
                app.manage(QrWebviewTransport);
            }
            tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::default())
                .visible(false)
                .on_page_load(move |webview, event| {
                    if matches!(event.event(), tauri::webview::PageLoadEvent::Finished) {
                        let _ = webview.eval(if qr { QR_SCRIPT } else { SCRIPT });
                    }
                })
                .build()?;
            Ok(())
        })
        .build(context)
        .map_err(error)?;
    let handle = app.handle().clone();
    let watchdog = handle.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(100));
        watchdog.exit(1);
    });
    app.run_return(|_, _| {});
    let outcome = handle.state::<Mutex<String>>().lock().unwrap().clone();
    Ok(json!({"outcome":outcome}))
}
