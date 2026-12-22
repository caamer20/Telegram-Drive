#!/usr/bin/env node
// The sole final writer of the complete updater index after all matrix uploads.
const fs = require('node:fs');
const path = require('node:path');
const crypto = require('node:crypto');
const { verify } = require('./release-tag-policy.cjs');
const { verifyInstaller } = require('./finalize-windows-updater.cjs');
(async () => {
  if (process.argv.length !== 3 || process.env.GITHUB_REPOSITORY !== 'caamer20/Telegram-Drive') throw new Error('Expected this repository and one release directory.');
  const directory = path.resolve(process.argv[2]);
  const release = verify({ tag: process.env.GITHUB_REF_NAME, appRoot: 'app', changelog: 'CHANGELOG.md', includeNotes: true });
  const version = release.applicationVersion;
  const latest = path.join(directory, 'latest.json');
  // Parallel package jobs never create or read a shared draft index. Keep
  // accepting a same-version index for local re-verification of older builds.
  const manifest = fs.existsSync(latest)
    ? JSON.parse(fs.readFileSync(latest, 'utf8'))
    : { version, notes: release.notes, pub_date: new Date().toISOString() };
  if (manifest.version !== version) throw new Error('Existing updater version differs from the release.');
  const config = JSON.parse(fs.readFileSync('app/src-tauri/tauri.conf.json', 'utf8'));
  const windows = `Telegram.Drive_${version}_x64-setup.exe`;
  const image = `Telegram.Drive_${version}_amd64.AppImage`;
  const files = {
    'windows-x86_64': windows, 'windows-x86_64-nsis': windows,
    'linux-x86_64': image, 'linux-x86_64-appimage': image,
    'linux-x86_64-deb': `Telegram.Drive_${version}_amd64.deb`,
    'linux-x86_64-rpm': `Telegram.Drive-${version}-1.x86_64.rpm`,
    'darwin-aarch64': 'Telegram.Drive_aarch64.app.tar.gz', 'darwin-aarch64-app': 'Telegram.Drive_aarch64.app.tar.gz',
    'darwin-x86_64': 'Telegram.Drive_x64.app.tar.gz', 'darwin-x86_64-app': 'Telegram.Drive_x64.app.tar.gz',
  };
  const verified = new Map();
  for (const name of new Set(Object.values(files))) {
    const file = path.join(directory, name), sidecar = file + '.sig';
    if (!fs.lstatSync(file).isFile() || !fs.lstatSync(sidecar).isFile() || fs.statSync(sidecar).size > 8192) throw new Error('Invalid updater artifact or signature.');
    const signature = fs.readFileSync(sidecar, 'utf8');
    const labels = [name.replace(/^Telegram\.Drive/, 'Telegram Drive')];
    if (name.endsWith('.app.tar.gz')) labels.push('Telegram Drive.app.tar.gz');
    await verifyInstaller(file, config.plugins.updater.pubkey, signature, version, labels);
    verified.set(name, signature);
  }
  const base = 'https://github.com/caamer20/Telegram-Drive/releases/download/' + release.tag + '/';
  manifest.platforms = Object.fromEntries(Object.entries(files).map(([platform, name]) => [platform, { url: base + name, signature: verified.get(name) }]));
  const temporary = latest + '.' + crypto.randomUUID() + '.tmp';
  try {
    fs.writeFileSync(temporary, JSON.stringify(manifest, null, 2) + '\n', { flag: 'wx', mode: 0o600 });
    fs.renameSync(temporary, latest);
  } finally { fs.rmSync(temporary, { force: true }); }
  console.log('[release-updater] Final ten-platform manifest generated from verified artifact bytes.');
})().catch(error => { console.error('[release-updater] ' + error.message); process.exitCode = 1; });
