#!/usr/bin/env node
// Finish the draft updater index after every platform has uploaded its assets.
const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const { verify } = require('./release-tag-policy.cjs');

function readSmallFile(file, maxBytes) {
  const info = fs.lstatSync(file);
  if (!info.isFile() || info.size === 0 || info.size > maxBytes) {
    throw new Error('Invalid file: ' + path.basename(file));
  }
  return fs.readFileSync(file, 'utf8');
}

function decodeBase64(value) {
  const bytes = Buffer.from(value, 'base64');
  if (!bytes.length || bytes.toString('base64') !== value) {
    throw new Error('Invalid base64 in updater signing material.');
  }
  return bytes;
}

function decodeDocument(encoded, lineCount) {
  const text = decodeBase64(encoded).toString('utf8');
  const lines = text.replace(/\r?\n$/, '').split(/\r?\n/);
  if (lines.length !== lineCount || !lines[0].startsWith('untrusted comment: ')) {
    throw new Error('Invalid minisign document.');
  }
  return lines;
}

async function verifyInstaller(file, publicKey, sidecar, version, nativeName) {
  const key = decodeBase64(decodeDocument(publicKey, 2)[1]);
  const [, encodedPacket, commentLine, encodedGlobal] = decodeDocument(sidecar, 4);
  const packet = decodeBase64(encodedPacket);
  const globalSignature = decodeBase64(encodedGlobal);
  // Tauri uses minisign Ed25519 keys ("Ed") and BLAKE2b-prehashed signatures ("ED").
  if (key.length !== 42 || key.toString('latin1', 0, 2) !== 'Ed' ||
      packet.length !== 74 || packet.toString('latin1', 0, 2) !== 'ED' ||
      !key.subarray(2, 10).equals(packet.subarray(2, 10)) || globalSignature.length !== 64) {
    throw new Error('Unexpected minisign key, key ID or signature format.');
  }
  const fields = /^trusted comment: (timestamp:\d+\tfile:([^\t\r\n]+)\tversion:([^\t\r\n]+))$/.exec(commentLine);
  if (!fields || fields[3] !== version || ![...[nativeName].flat(), path.basename(file)].includes(fields[2])) {
    throw new Error('Updater signature does not identify the expected installer and application version.');
  }
  const edKey = crypto.createPublicKey({
    key: { kty: 'OKP', crv: 'Ed25519', x: key.subarray(10).toString('base64url') }, format: 'jwk',
  });
  const signature = packet.subarray(10);
  // minisign authenticates the signature bytes followed by the trusted comment payload.
  const signedComment = Buffer.concat([signature, Buffer.from(fields[1], 'utf8')]);
  if (!crypto.verify(null, signedComment, edKey, globalSignature)) {
    throw new Error('Updater signature has an invalid trusted comment.');
  }
  const digest = crypto.createHash('blake2b512');
  for await (const chunk of fs.createReadStream(file)) digest.update(chunk);
  if (!crypto.verify(null, digest.digest(), edKey, signature)) {
    throw new Error('Updater signature does not verify the final installer bytes.');
  }
}

function verifyUnixEntries(platforms, baseUrl) {
  const expected = {
    'darwin-x86_64': /\.app\.tar\.gz$/,
    'darwin-aarch64': /\.app\.tar\.gz$/,
    'linux-x86_64': /\.AppImage(?:\.tar\.gz)?$/,
  };
  for (const [name, extension] of Object.entries(expected)) {
    const entry = platforms[name];
    const filename = typeof entry?.url === 'string' && entry.url.startsWith(baseUrl)
      ? entry.url.slice(baseUrl.length) : '';
    if (typeof entry?.signature !== 'string' || !entry.signature.trim() ||
        !/^[A-Za-z0-9_-][A-Za-z0-9._+-]*$/.test(filename) || !extension.test(filename)) {
      throw new Error('Missing or invalid signed updater entry for ' + name + ' in this release.');
    }
  }
}

async function main() {
  if (![3, 4].includes(process.argv.length) || (process.argv[3] && process.argv[3] !== '--verify-only')) throw new Error('Usage: finalize-windows-updater.cjs RELEASE_ASSETS_DIR [--verify-only]');
  const verifyOnly = process.argv[3] === '--verify-only';
  const release = verify({ tag: process.env.GITHUB_REF_NAME, appRoot: 'app', changelog: 'CHANGELOG.md' });
  const version = release.applicationVersion;
  const repo = process.env.GITHUB_REPOSITORY || '';
  if (!/^[A-Za-z0-9-]+\/[A-Za-z0-9_-][A-Za-z0-9_.-]*$/.test(repo)) {
    throw new Error('Invalid GITHUB_REPOSITORY.');
  }
  const baseUrl = 'https://github.com/' + repo + '/releases/download/' + release.tag + '/';
  const assets = path.resolve(process.argv[2]);
  const latest = path.join(assets, 'latest.json');
  const manifest = JSON.parse(readSmallFile(latest, 1024 * 1024));
  if (manifest.version !== version || !manifest.platforms ||
      typeof manifest.platforms !== 'object' || Array.isArray(manifest.platforms)) {
    throw new Error('Updater index version or platform map does not match this release.');
  }
  if (!verifyOnly) verifyUnixEntries(manifest.platforms, baseUrl);

  const config = JSON.parse(fs.readFileSync('app/src-tauri/tauri.conf.json', 'utf8'));
  if (config.productName !== 'Telegram Drive') throw new Error('Unexpected Windows product name.');
  const nativeName = config.productName + '_' + version + '_x64-setup.exe';
  const filename = nativeName.replace(/ /g, '.');
  const installer = path.join(assets, filename);
  const candidates = fs.readdirSync(assets).filter(name => /-setup\.exe(?:\.sig)?$/i.test(name));
  if (candidates.length !== 2 || !candidates.includes(filename) || !candidates.includes(filename + '.sig') ||
      !fs.lstatSync(installer).isFile() || fs.statSync(installer).size === 0) {
    throw new Error('Expected exactly one normalized Windows x64 installer and its updater signature.');
  }
  const sidecar = readSmallFile(installer + '.sig', 8192);
  await verifyInstaller(installer, config.plugins.updater.pubkey, sidecar, version, nativeName);

  if (verifyOnly) { console.log('Verified final Windows installer bytes without changing the updater index.'); return; }
  const entry = { url: baseUrl + filename, signature: sidecar };
  manifest.platforms['windows-x86_64'] = entry;
  manifest.platforms['windows-x86_64-nsis'] = entry;
  const temp = latest + '.' + crypto.randomUUID() + '.tmp';
  try {
    fs.writeFileSync(temp, JSON.stringify(manifest, null, 2) + '\n', { flag: 'wx' });
    fs.renameSync(temp, latest);
  } finally {
    fs.rmSync(temp, { force: true });
  }
  console.log('Verified signed Windows installer and updated both platform entries in latest.json.');
}

if (require.main === module) main().catch(error => { console.error(error.message); process.exitCode = 1; });
module.exports = { verifyInstaller };
