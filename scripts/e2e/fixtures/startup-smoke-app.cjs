// Controlled application boundary for the smoke CLI. Actual Tauri/WebView
// startup and package metadata are exercised separately in packaged CI.
const fs = require('node:fs'), path = require('node:path');
const { spawn } = require('node:child_process');
const [mode, base] = process.argv.slice(2);
const probe = process.env.TELEGRAM_DRIVE_STARTUP_SMOKE_PROBE || 'folder';
const evidence = probe === 'folder' && mode !== 'descendant' ? base + '.folder' : base;
function descendantReady() {
  try { const pid = Number(fs.readFileSync(`${evidence}.child`, 'utf8')); return Number.isSafeInteger(pid) && pid > 1; }
  catch { return false; }
}
if (mode === 'descendant') {
  const lock = fs.openSync(`${evidence}.lock`, 'w');
  fs.writeFileSync(evidence, String(process.pid));
  setInterval(() => fs.fsyncSync(lock), 100);
} else {
  const root = process.env.TELEGRAM_DRIVE_STARTUP_SMOKE_ROOT;
  const token = process.env.TELEGRAM_DRIVE_STARTUP_SMOKE_TOKEN;
  const identifier = `com.cameronamer.telegramdrive.smoke.${/^\d/.test(token) ? 'r' : ''}${token}`;
  fs.writeFileSync(evidence, JSON.stringify({ root, token, identifier, probe,
    USERPROFILE: process.env.USERPROFILE, APPDATA: process.env.APPDATA, LOCALAPPDATA: process.env.LOCALAPPDATA }));
  if (mode === 'orphan') {
    const child = spawn(process.execPath, [__filename, 'descendant', `${evidence}.child`], { stdio: 'ignore' });
    child.unref();
    const wait = setInterval(() => {
      if (descendantReady()) { clearInterval(wait); console.error('fixture startup failed'); process.exit(7); }
    }, 10);
  } else if (mode === 'deadline') {
    setInterval(() => {}, 100);
  } else {
    // Known-folder APIs can resolve a profile outside the smoke launcher root.
    const directory = path.join(mode.startsWith(probe + '-') ? path.dirname(evidence) : root, identifier);
    fs.mkdirSync(directory);
    const record = { process_id: process.pid, run_token: token, profile_identifier: identifier, version: '4.0.0',
      database_ready: true, app_data_ready: true, streaming_runtime_ready: true, bundle_type: mode === 'wrong-kind' ? 'rpm' : 'nsis' };
    const field = probe + '_ipc_ready';
    if (mode !== probe + '-missing') record[field] = mode !== probe + '-failed';
    if (mode === probe + '-string') record[field] = 'true';
    if (mode.startsWith(probe + '-')) record[probe === 'qr' ? 'folder_ipc_ready' : 'qr_ipc_ready'] = true;
    for (const name of ['app_data_dir', 'app_cache_dir', 'app_config_dir', 'app_local_data_dir']) record[name] = directory;
    const publish = () => {
      fs.writeFileSync(path.join(root, 'startup-ready.partial'), JSON.stringify(record));
      fs.renameSync(path.join(root, 'startup-ready.partial'), path.join(root, 'startup-ready.json'));
      if (mode === 'ready-exit') process.exit(7);
      setInterval(() => {}, 100);
    };
    if (mode === 'ready-exit') {
      const child = spawn(process.execPath, [__filename, 'descendant', `${evidence}.child`], { stdio: 'ignore' }); child.unref();
      const wait = setInterval(() => { if (descendantReady()) { clearInterval(wait); publish(); } }, 10);
    } else if (mode === 'ready-lock' && probe === 'qr') {
      // The external test-owned locker must deny deletion before readiness.
      const wait = setInterval(() => {
        if (fs.existsSync(`${evidence}.acquired`)) { clearInterval(wait); publish(); }
      }, 10);
    } else publish();
  }
}
