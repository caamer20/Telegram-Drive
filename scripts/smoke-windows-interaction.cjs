// Real NSIS-installed WebView2, ordinary startup, disposable hosted runner only.
// No smoke identifiers, fake sessions, account setup or application-side test hook.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const { spawn } = require('node:child_process');
const { setTimeout: delay } = require('node:timers/promises');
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

async function normalLaunch(exe, version, firstRun, settled) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'td-interaction-'));
  const record = path.join(root, 'launch.json');
  const config = path.join(root, 'job.json');
  fs.writeFileSync(config, JSON.stringify({ executable: exe, args: [], record }));
  // Keep the normal runner profile across installations and restarts.
  const env = { ...process.env };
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
  let failure, timer, driver;
  const exercise = async () => {
    while (!exited && !fs.existsSync(record)) await delay(50);
    if (exited) throw new Error('Application exited before launch');
    const pid = JSON.parse(fs.readFileSync(record, 'utf8')).process_id;
    assert(Number.isSafeInteger(pid) && pid > 0);
    console.log('[windows-interaction]', version, settled ? 'restart' : 'first launch', 'PID', pid);
    // The Windows desktop edition includes the .NET Framework UI Automation assemblies.
    driver = spawn('powershell.exe', ['-NoProfile', '-NonInteractive', '-File',
      path.join(__dirname, 'smoke-windows-ui.ps1'), '-ApplicationId', String(pid),
      '-Phase', firstRun ? 'first' : settled ? 'restart' : 'upgrade',
      ...(['4.6.0', '4.7.0'].includes(version) ? ['-Historical'] : [])],
      { env, stdio: ['ignore', 'inherit', 'inherit'] });
    const code = await new Promise((resolve, reject) => {
      driver.once('error', reject);
      driver.once('close', resolve);
    });
    assert.equal(code, 0, 'Windows interaction failed');
    const settings = path.join(env.APPDATA, 'com.cameronamer.telegramdrive', 'settings.json');
    for (let retry = 0; retry < 60; retry++) {
      try {
        const saved = JSON.parse(fs.readFileSync(settings, 'utf8')).settings;
        if (saved.crashReportingConsentSeen === true && saved.crashReportingEnabled === false) return;
      } catch (error) {
        if (!(error instanceof SyntaxError) && !['ENOENT', 'EBUSY'].includes(error.code)) throw error;
      }
      await delay(100);
    }
    throw new Error('Reporting preference was not saved');
  };
  try {
    await Promise.race([exercise(), finished.then(() => { throw new Error('Application exited'); }),
      new Promise((_, reject) => { timer = setTimeout(() => reject(new Error('Journey timed out')), 90000); })]);
  } catch (error) { failure = error; }
  finally {
    clearTimeout(timer);
    if (driver && driver.exitCode === null) driver.kill();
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
    console.log('[windows-interaction] natural exit after the last reported stage', '0x' + code.toString(16));
    // The historical control may reproduce the known Windows stack fault.
    // Never accept a crash from a candidate, even at the identical stage.
    if (version === '4.7.0' && code === 0xc00000fd) return false;
    throw new Error('Unexpected natural exit');
  }
  if (failure) throw failure;
  console.log('[windows-interaction] Visible window, responsive controls and saved reporting choice on', version);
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
