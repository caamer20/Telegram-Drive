const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const { promisify } = require('node:util');
const { execFile } = require('node:child_process');
const { githubFixture, release } = require('./public-download-fixture.cjs');
const root = path.resolve(__dirname, '../..');

async function fixture(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'public-downloads-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const github = await githubFixture(t, dir);
  const env = {
    ...process.env, NODE_OPTIONS: [process.env.NODE_OPTIONS, github.nodeOption].filter(Boolean).join(' '),
    SUPPORTER_SERVICE_URL: '', TELEGRAM_DRIVE_SUPPORTER_SERVICE_URL: '',
    SUPPORTER_PUBLIC_KEY: '', TELEGRAM_DRIVE_SUPPORTER_PUBLIC_KEY: '',
  };
  const run = (command, ...args) => promisify(execFile)(process.execPath, [path.join(root, 'scripts', command), ...args],
    { cwd: dir, env, timeout: 30_000 });
  return { dir, github, run };
}

test('preflight verifies the stable desktop inventory separately from the held source, RC and Android APK', async t => {
  const { github, run } = await fixture(t);
  const check = () => run('release-preflight.cjs', '--allow-unreleased', '--service-url', github.url);
  const healthy = await check();
  assert.match(healthy.stdout, /7 desktop downloads .*v4\.2\.1.*Androidv4\.1\.3/);
  assert.match(healthy.stdout, /PASSED/);
  assert.ok(github.requests.every(([method, url]) => method === 'GET' && !url.includes('4.6.0')));
  for (const [label, mutate, expected] of [
    ['held draft', data => { data.desktop.draft = true; }, /published stable/],
    ['RC', data => { data.desktop.prerelease = true; data.desktop.tag_name = 'v4.6.0-rc.1'; }, /published stable/],
    ['missing installer', data => data.desktop.assets.shift(), /x64-setup.exe/],
    ['missing release', data => { data.desktop = null; }, /HTTP 404/],
    ['wrong Android release', data => { data.apk.tag_name = 'Androidv4.1.2'; }, /Androidv4.1.3/],
    ['missing universal APK', data => { data.apk.assets = []; }, /universal.apk/],
  ]) {
    Object.assign(github, release(label === 'held draft' ? '4.6.0' : '4.2.1'));
    mutate(github);
    await assert.rejects(check(), error => { assert.match(error.stderr, expected, label); return true; });
  }
});

test('Pages publishes complete verified bytes only, preserving the existing site when the mirror cannot be refreshed', async t => {
  const { dir, github, run } = await fixture(t);
  const build = () => run('build-product-site.cjs');
  const site = path.join(dir, '_site');
  const mirror = path.join(site, 'updates/latest.json');
  for (const [label, failure] of [
    ['asset missing', data => { data.omitManifest = true; }],
    ['network failure', data => { data.missing = true; }],
    ['malformed JSON', data => { data.raw = '{'; }],
    ['partial platform map', data => { delete data.manifest.platforms['darwin-aarch64']; }],
    ['stale mirror', data => { data.manifest.version = '4.2.0'; }],
    ['unsigned payload', data => { data.manifest.platforms['windows-x86_64'].signature = ''; }],
    ['foreign asset', data => { data.manifest.platforms['linux-x86_64'].url = 'https://example.invalid/bad.AppImage'; }],
    ['wrong platform', data => { data.manifest.platforms['darwin-aarch64'] = data.manifest.platforms['darwin-x86_64']; }],
    ['changed manifest bytes', data => { data.badDigest = true; }],
  ]) {
    const copy = release();
    failure(copy);
    Object.assign(github, { omitManifest: false, missing: false, raw: null, badDigest: false }, copy);
    await assert.rejects(build(), error => { assert.match(error.stderr, /Pages build failed/, label); return true; });
    assert.equal(fs.existsSync(site), false, label);
  }
  Object.assign(github, release(), { badDigest: false });
  await build();
  assert.equal(fs.readFileSync(mirror, 'utf8'), JSON.stringify(github.manifest));
  assert.equal(fs.readFileSync(path.join(site, 'index.html'), 'utf8'), fs.readFileSync(path.join(root, 'Docs/Telegram-Drive.html'), 'utf8'));
  for (const file of ['robots.txt', 'sitemap.xml', 'assets/logo.svg', '.nojekyll']) assert.ok(fs.existsSync(path.join(site, file)));
  github.missing = true;
  await assert.rejects(build());
  assert.equal(fs.readFileSync(mirror, 'utf8'), JSON.stringify(github.manifest));
});
