#!/usr/bin/env node
// Independently verify the exact final release bytes before attestation or publication.
const fs = require('node:fs');
const path = require('node:path');
const crypto = require('node:crypto');
const { verify } = require('./release-tag-policy.cjs');
const { verifyInstaller } = require('./finalize-windows-updater.cjs');
function requireTrue(value, message) { if (!value) throw new Error(message); }
async function sha256(file) {
  const digest = crypto.createHash('sha256');
  for await (const bytes of fs.createReadStream(file)) digest.update(bytes);
  return digest.digest('hex');
}
async function main() {
  requireTrue([3, 4].includes(process.argv.length) && (!process.argv[3] || process.argv[3] === '--final'), 'Expected ASSET_DIRECTORY and optional --final.');
  const final = process.argv[3] === '--final';
  const directory = path.resolve(process.argv[2]);
  const policy = verify({ tag: process.env.GITHUB_REF_NAME, appRoot: 'app', changelog: 'CHANGELOG.md' });
  const version = policy.applicationVersion;
  requireTrue(process.env.GITHUB_REPOSITORY === 'caamer20/Telegram-Drive', 'Unexpected artifact repository.');
  const baseUrl = 'https://github.com/caamer20/Telegram-Drive/releases/download/' + policy.tag + '/';
  const win = `Telegram.Drive_${version}_x64-setup.exe`;
  const appimage = `Telegram.Drive_${version}_amd64.AppImage`;
  const deb = `Telegram.Drive_${version}_amd64.deb`;
  const rpm = `Telegram.Drive-${version}-1.x86_64.rpm`;
  const apple = 'Telegram.Drive_aarch64.app.tar.gz';
  const intel = 'Telegram.Drive_x64.app.tar.gz';
  const signed = [win, appimage, deb, rpm, apple, intel];
  const aliases = {
    'windows-x86_64': win, 'windows-x86_64-nsis': win,
    'linux-x86_64': appimage, 'linux-x86_64-appimage': appimage, 'linux-x86_64-deb': deb, 'linux-x86_64-rpm': rpm,
    'darwin-aarch64': apple, 'darwin-aarch64-app': apple, 'darwin-x86_64': intel, 'darwin-x86_64-app': intel,
  };
  const expected = [...signed, ...signed.map(name => name + '.sig'),
    `Telegram.Drive_${version}_aarch64.dmg`, `Telegram.Drive_${version}_x64.dmg`,
    `telegram-drive-bin-${version}-1-x86_64.pkg.tar.zst`, 'latest.json',
    'telegram-drive-source-sbom.cdx.json', 'telegram-drive-arch-runtime-sbom.cdx.json'];
  if (final) expected.push('SHA256SUMS.txt', 'provenance.sigstore.json', 'sbom-attestation.sigstore.json', 'arch-sbom-attestation.sigstore.json');
  requireTrue(JSON.stringify(fs.readdirSync(directory).sort()) === JSON.stringify(expected.sort()), 'Release asset inventory contains missing or unexpected files.');
  for (const name of expected) {
    const info = fs.lstatSync(path.join(directory, name));
    requireTrue(info.isFile() && info.size > 0, 'Release asset must be a nonempty regular file.');
  }
  function readSmall(name) { const file = path.join(directory, name); requireTrue(fs.statSync(file).size <= 1024 * 1024, 'Unexpected metadata size.'); return fs.readFileSync(file, 'utf8'); }
  const config = JSON.parse(fs.readFileSync('app/src-tauri/tauri.conf.json', 'utf8'));
  const manifest = JSON.parse(readSmall('latest.json'));
  requireTrue(manifest.version === version && manifest.platforms && JSON.stringify(Object.keys(manifest.platforms).sort()) === JSON.stringify(Object.keys(aliases).sort()), 'Updater version or target inventory is incomplete.');
  for (const name of signed) {
    const signature = readSmall(name + '.sig');
    const labels = [name.replace(/^Telegram\.Drive/, 'Telegram Drive')];
    if (name.endsWith('.app.tar.gz')) labels.push('Telegram Drive.app.tar.gz');
    await verifyInstaller(path.join(directory, name), config.plugins.updater.pubkey, signature, version, labels);
  }
  for (const [platform, name] of Object.entries(aliases)) {
    const entry = manifest.platforms[platform];
    requireTrue(entry.url === baseUrl + name && entry.signature === readSmall(name + '.sig'), 'Updater target does not identify the exact signed bytes for ' + platform + '.');
  }
  for (const name of ['telegram-drive-source-sbom.cdx.json', 'telegram-drive-arch-runtime-sbom.cdx.json']) {
    const bom = JSON.parse(fs.readFileSync(path.join(directory, name), 'utf8'));
    requireTrue(bom.bomFormat === 'CycloneDX' && bom.specVersion === '1.5' && Array.isArray(bom.components), 'Expected a valid source or runtime SBOM.');
    if (name === 'telegram-drive-source-sbom.cdx.json') requireTrue(bom.metadata?.properties?.some(property => property.name === 'telegram-drive:commit' && property.value === process.env.GITHUB_SHA), 'Source SBOM refers to another revision.');
  }
  if (final) {
    const lines = readSmall('SHA256SUMS.txt').trimEnd().split('\n');
    const names = new Set();
    for (const line of lines) {
      const match = /^([a-f0-9]{64})  ([A-Za-z0-9][A-Za-z0-9._+-]*)$/.exec(line);
      requireTrue(match && expected.includes(match[2]) && match[2] !== 'SHA256SUMS.txt' && !names.has(match[2]), 'Invalid checksum inventory.');
      names.add(match[2]);
      requireTrue(await sha256(path.join(directory, match[2])) === match[1], 'Release checksum does not match the downloaded bytes.');
    }
    requireTrue(names.size === expected.length - 1, 'Checksums do not cover the complete release.');
    for (const name of ['provenance.sigstore.json', 'sbom-attestation.sigstore.json', 'arch-sbom-attestation.sigstore.json']) {
      const bundle = JSON.parse(fs.readFileSync(path.join(directory, name), 'utf8'));
      requireTrue(bundle.mediaType && bundle.verificationMaterial && (bundle.dsseEnvelope || bundle.messageSignature), 'Invalid attestation bundle.');
    }
  }
  console.log('[release-assets] Exact ' + expected.length + '-asset inventory and all ten signed updater entries verified.');
}
main().catch(error => { console.error('[release-assets] ' + error.message); process.exitCode = 1; });
