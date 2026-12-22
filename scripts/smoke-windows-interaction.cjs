// Real NSIS-installed WebView2, ordinary startup, disposable hosted runner only.
// No smoke identifiers, fake sessions, account setup or application-side test hook.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const net = require('node:net');
const os = require('node:os');
const { spawn, execFileSync } = require('node:child_process');
const { setTimeout: delay } = require('node:timers/promises');
const { createRequire } = require('node:module');
const { chromium } = createRequire(path.resolve(__dirname, '../app/package.json'))('playwright');

async function localPort() {
  const server = net.createServer();
  await new Promise((resolve, reject) => server.once('error', reject).listen(0, '127.0.0.1', resolve));
  const port = server.address().port;
  await new Promise(resolve => server.close(resolve));
  return port;
}

function installedStack(exe) {
  const file = fs.readFileSync(exe);
  assert.equal(file.readUInt16LE(), 0x5a4d, 'Missing DOS header');
  const pe = file.readUInt32LE(0x3c);
  assert.equal(file.readUInt32LE(pe), 0x4550, 'Missing PE header');
  assert.equal(file.readUInt16LE(pe + 4), 0x8664, 'Expected x64');
  const optional = pe + 24;
  assert.equal(file.readUInt16LE(optional), 0x20b, 'Expected PE32+');
  return Number(file.readBigUInt64LE(optional + 72));
}

// Accept only the top-level application content on the loopback connection
// assigned to this child. A WebView that stops responding never counts as ready.
async function attach(port, record, stopped) {
  const deadline = Date.now() + 45000;
  let browser;
  while (!stopped() && Date.now() < deadline) {
    if (!browser && fs.existsSync(record)) {
      browser = await chromium.connectOverCDP('http://127.0.0.1:' + port, { timeout: 1500 }).catch(() => null);
    }
    const page = browser?.contexts().flatMap(context => context.pages())
      .find(page => /^https?:\/\/tauri\.localhost\//.test(page.url()));
    if (page) return page;
    await delay(100);
  }
  throw new Error('Installed WebView2 did not load the application');
}

async function normalLaunch(exe, version, firstRun, settled) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'td-interaction-'));
  const record = path.join(root, 'launch.json');
  const config = path.join(root, 'job.json');
  const port = await localPort();
  fs.writeFileSync(config, JSON.stringify({ executable: exe, args: [], record }));
  // Limit Playwright access to the child WebView in this disposable job.
  const env = { ...process.env, WEBVIEW2_USER_DATA_FOLDER: path.join(root, 'webview'),
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=' + port + ' --remote-debugging-address=127.0.0.1' };
  for (const key of Object.keys(env)) {
    if (/^(TELEGRAM_DRIVE_STARTUP_SMOKE_|TELEGRAM_DRIVE_SMOKE_)|TOKEN|SECRET|PASSWORD|PRIVATE_KEY/i.test(key)) delete env[key];
  }
  const job = spawn('pwsh.exe', ['-NoLogo', '-NoProfile', '-NonInteractive', '-File',
    path.join(__dirname, 'smoke-windows-job.ps1'), '-Configuration', config],
    { env, cwd: path.dirname(exe), stdio: 'ignore' });
  let exited = false;
  const finished = new Promise(resolve => {
    const done = () => { exited = true; resolve(); };
    job.once('error', done);
    job.once('close', done);
  });
  let stage = 'launch', failure, timer;
  const step = value => {
    stage = value;
    console.log('[windows-interaction]', version, settled ? 'restart' : 'first launch', stage);
  };
  const exercise = async () => {
    const page = await attach(port, record, () => exited);
    page.setDefaultTimeout(10000);
    const pid = JSON.parse(fs.readFileSync(record, 'utf8')).process_id;
    assert(Number.isSafeInteger(pid) && pid > 0);
    const windowHandle = () => execFileSync('pwsh.exe', ['-NoProfile', '-NonInteractive', '-Command',
      '$p = Get-Process -Id ' + pid + ' -ErrorAction Stop; if (!$p.Responding -or !$p.MainWindowHandle) {exit 1}; $p.MainWindowHandle.ToInt64()'],
    { timeout: 8000, encoding: 'utf8' }).trim();
    console.log('[windows-interaction] WebView2', page.context().browser().version(), 'PID', pid);
    const consent = page.getByRole('button', { name: 'No thanks', exact: true });
    const theme = page.getByRole('button', { name: /^Switch to (Light|Dark) Mode$/ });
    step('normal startup');
    await (firstRun ? consent : theme).waitFor();
    const hwnd = windowHandle();
    assert(hwnd && hwnd !== '0', 'No visible top-level window');
    if (settled) {
      step('idle control');
      await delay(5500);
    }
    await page.bringToFront();
    assert.equal(await page.evaluate(() => document.visibilityState), 'visible');
    const point = await page.evaluate(() => {
      for (const x of [16, 40, 72]) {
        const y = Math.floor(innerHeight / 2);
        const el = document.elementFromPoint(x, y);
        if (el && !el.closest('a,button,select,textarea,input,iframe,[role=button]')) return { x, y };
      }
    });
    assert(point, 'No blank application area');
    step('pointer movement');
    await page.mouse.move(point.x, point.y);
    step('blank-area click');
    await page.mouse.click(point.x, point.y);
    if (firstRun) {
      step('decline reporting');
      await consent.click();
      await consent.waitFor({ state: 'hidden' });
    }
    await theme.waitFor();
    assert.equal(await consent.count(), 0, 'Consent choice was lost during restart or upgrade');
    step('theme click');
    const before = await theme.getAttribute('aria-label');
    await theme.click();
    await page.getByRole('button', { name: before === 'Switch to Light Mode'
      ? 'Switch to Dark Mode' : 'Switch to Light Mode', exact: true }).waitFor();
    step('keyboard and help');
    const help = page.getByRole('button', { name: 'How do I get my API credentials?', exact: true });
    await help.press('Enter');
    const close = page.getByRole('button', { name: 'Close help', exact: true });
    await close.click();
    await close.waitFor({ state: 'hidden' });
    step('native response');
    const healthy = () => page.evaluate(async () => {
      const status = await window.__TAURI_INTERNALS__.invoke('cmd_get_startup_health');
      return document.visibilityState === 'visible' && status.database_ready && status.app_data_ready
        && status.streaming_runtime_ready && !status.packaged_probe && !status.folder_ipc_required;
    });
    assert.equal(await healthy(), true);
    if (version !== '4.6.0') {
      step('signed-out folder request');
      const rejected = await page.evaluate(async () => {
        try {
          await window.__TAURI_INTERNALS__.invoke('cmd_get_files', {
            ownerId: '-1', folderId: 1, requestId: 'first-interaction', forcePoll: true,
          });
        } catch (error) { return String(error).startsWith('ACCOUNT_REQUIRED:'); }
        return false;
      });
      assert(rejected, 'Expected signed-out account check');
    }
    step('follow-up response');
    assert.equal(await healthy(), true);
    assert.equal(windowHandle(), hwnd, 'Main window closed, hid or was replaced');
  };
  try {
    await Promise.race([exercise(), finished.then(() => { throw new Error('Application exited'); }),
      new Promise((_, reject) => { timer = setTimeout(() => reject(new Error('Journey timed out')), 90000); })]);
  } catch (error) { failure = error; }
  finally {
    clearTimeout(timer);
    fs.writeFileSync(record + '.stop', 'stop');
    await Promise.race([finished, delay(15000, undefined, { ref: false })]);
    if (!exited) { job.kill(); throw new Error('Windows owner did not confirm shutdown'); }
  }
  const outcome = JSON.parse(fs.readFileSync(record + '.reaped', 'utf8'));
  assert.equal(typeof outcome.natural_exit, 'boolean');
  assert(Number.isInteger(outcome.exit_code));
  fs.rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  if (outcome.natural_exit) {
    const code = outcome.exit_code >>> 0;
    console.log('[windows-interaction] natural exit at', stage, '0x' + code.toString(16));
    // The historical control may reproduce the known Windows stack fault.
    // Never accept a crash from a candidate, even at the identical stage.
    if (version === '4.7.0' && code === 0xc00000fd) return false;
    throw new Error('Unexpected natural exit');
  }
  if (failure) throw failure;
  console.log('[windows-interaction] Visible window and native bridge responsive on', version);
  return true;
}

async function main() {
  if (process.platform !== 'win32' || process.env.GITHUB_ACTIONS !== 'true' || process.env.RUNNER_ENVIRONMENT !== 'github-hosted')
    throw new Error('Requires a disposable GitHub-hosted Windows runner');
  const [, , file, version, mode] = process.argv;
  const exe = fs.realpathSync(file);
  const current = require('../app/package.json').version;
  assert(['4.6.0', '4.7.0', current].includes(version));
  assert(['fresh', 'upgrade'].includes(mode));
  const stack = installedStack(exe);
  console.log('[windows-interaction] Installed x64', version, 'Windows', os.release(), 'stack reserve', stack);
  if (version === current) assert(stack >= 8 * 1024 * 1024, 'Windows application stack reserve below 8 MiB');
  const ok = await normalLaunch(exe, version, mode === 'fresh', false);
  if (ok && version === current) await normalLaunch(exe, version, false, true);
}
main().catch(error => { console.error('[windows-interaction]', error.message); process.exitCode = 1; });
