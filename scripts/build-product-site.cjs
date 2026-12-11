#!/usr/bin/env node
// Build a new Pages artifact only after GitHub's stable release inventory,
// manifest bytes and updater sidecars agree. The installed app still verifies
// artifact signatures against its embedded key before installation.
const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const { desktopRelease, asset } = require('./public-downloads.cjs');

function verifyBytes(item, bytes) {
  const digest = 'sha256:' + crypto.createHash('sha256').update(bytes).digest('hex');
  if (item.size !== bytes.length || item.digest !== digest) throw new Error('Size or SHA-256 mismatch for ' + item.name);
}

async function mirror() {
  const { release, files } = await desktopRelease();
  asset(release, 'SHA256SUMS.txt');
  const index = asset(release, 'latest.json');
  if (index.size > 1024 * 1024) throw new Error('Unexpected updater manifest size');
  const response = await fetch(index.browser_download_url, { signal: AbortSignal.timeout(60_000) });
  if (!response.ok) throw new Error('Updater manifest HTTP ' + response.status);
  const bytes = Buffer.from(await response.arrayBuffer());
  verifyBytes(index, bytes);
  const manifest = JSON.parse(bytes.toString('utf8'));
  const entries = manifest?.platforms;
  const expected = {
    'windows-x86_64': files.windows, 'windows-x86_64-nsis': files.windows,
    'linux-x86_64': files.appImage, 'linux-x86_64-appimage': files.appImage,
    'linux-x86_64-deb': files.deb, 'linux-x86_64-rpm': files.rpm,
    'darwin-x86_64': 'Telegram.Drive_x64.app.tar.gz', 'darwin-x86_64-app': 'Telegram.Drive_x64.app.tar.gz',
    'darwin-aarch64': 'Telegram.Drive_aarch64.app.tar.gz', 'darwin-aarch64-app': 'Telegram.Drive_aarch64.app.tar.gz',
  };
  if (manifest?.version !== release.tag_name.slice(1) || !entries || Object.keys(entries).length !== Object.keys(expected).length)
    throw new Error('Stale or incomplete updater manifest');
  for (const [platform, name] of Object.entries(expected)) {
    const entry = entries[platform];
    if (entry?.url !== asset(release, name).browser_download_url || typeof entry.signature !== 'string' || !entry.signature.trim())
      throw new Error('Invalid platform or missing signature for ' + platform);
    verifyBytes(asset(release, name + '.sig'), Buffer.from(entry.signature));
  }
  return bytes;
}

async function main() {
  const bytes = await mirror();
  const docs = path.resolve(__dirname, '../Docs');
  const site = path.resolve('_site');
  fs.mkdirSync(site);
  fs.mkdirSync(path.join(site, 'updates'));
  fs.copyFileSync(path.join(docs, 'Telegram-Drive.html'), path.join(site, 'index.html'));
  for (const name of ['robots.txt', 'sitemap.xml', 'assets'])
    fs.cpSync(path.join(docs, name), path.join(site, name), { recursive: true });
  fs.writeFileSync(path.join(site, '.nojekyll'), '');
  fs.writeFileSync(path.join(site, 'updates/latest.json'), bytes);
  console.log('Prepared Pages artifact with the verified stable manifest (' + bytes.length + ' bytes).');
}

main().catch(error => {
  console.error('Pages build failed: ' + error.message);
  process.exitCode = 1;
});
