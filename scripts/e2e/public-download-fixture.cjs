const crypto = require('node:crypto');
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');

const repository = 'caamer20/Telegram-Drive';
const api = '/repos/' + repository + '/releases/';
const base = 'https://github.com/' + repository + '/releases/download/';
const sha = bytes => 'sha256:' + crypto.createHash('sha256').update(bytes).digest('hex');
const asset = (tag, name, bytes = 'fixture') => ({
  name, state: 'uploaded', size: Buffer.byteLength(bytes), digest: sha(bytes),
  browser_download_url: base + tag + '/' + name,
});

function release(version = '4.2.1') {
  const tag = 'v' + version;
  const installers = [
    'Telegram.Drive_' + version + '_x64-setup.exe', 'Telegram.Drive_' + version + '_aarch64.dmg',
    'Telegram.Drive_' + version + '_x64.dmg', 'Telegram.Drive_' + version + '_amd64.AppImage',
    'Telegram.Drive_' + version + '_amd64.deb', 'Telegram.Drive-' + version + '-1.x86_64.rpm',
    'telegram-drive-bin-' + version + '-1-x86_64.pkg.tar.zst',
  ];
  const files = {
    'linux-x86_64': installers[3], 'linux-x86_64-appimage': installers[3],
    'linux-x86_64-deb': installers[4], 'linux-x86_64-rpm': installers[5],
    'windows-x86_64': installers[0], 'windows-x86_64-nsis': installers[0],
    'darwin-x86_64': 'Telegram.Drive_x64.app.tar.gz', 'darwin-x86_64-app': 'Telegram.Drive_x64.app.tar.gz',
    'darwin-aarch64': 'Telegram.Drive_aarch64.app.tar.gz', 'darwin-aarch64-app': 'Telegram.Drive_aarch64.app.tar.gz',
  };
  const assets = [...new Set([...installers, ...Object.values(files), 'SHA256SUMS.txt'])].map(name => asset(tag, name));
  const platforms = {};
  for (const [platform, name] of Object.entries(files)) {
    const signature = Buffer.from('fixture signature for ' + name).toString('base64');
    if (!assets.some(file => file.name === name + '.sig')) assets.push(asset(tag, name + '.sig', signature));
    platforms[platform] = { url: base + tag + '/' + name, signature };
  }
  const android = 'Androidv4.1.3';
  return {
    desktop: { tag_name: tag, prerelease: false, draft: false, assets },
    apk: { tag_name: android, prerelease: false, draft: false, assets: [asset(android, 'Telegram-Drive-v4.1.3-android-universal.apk')] },
    manifest: { version, platforms },
  };
}

// Exercise the shipped commands unchanged. Only replace the external GitHub
// transport with real requests to this fixture's isolated HTTP server.
async function githubFixture(t, directory) {
  const state = { ...release(), requests: [] };
  const server = http.createServer((request, response) => {
    const route = request.url;
    state.requests.push([request.method, route]);
    const bytes = state.raw ?? JSON.stringify(state.manifest);
    const result = structuredClone(state.desktop);
    if (result && !state.omitManifest) result.assets.push(asset(result.tag_name, 'latest.json', state.badDigest ? 'different bytes' : bytes));
    response.setHeader('Content-Type', 'application/json');
    if (route === '/health') return response.end(JSON.stringify({
      status: 'ok', price: '5.00', currency: 'USD', max_active_devices: 3, entitlement_public_key: 'fixture-key',
    }));
    if (route === api + 'latest' && result) return response.end(JSON.stringify(result));
    if (route === api + 'tags/Androidv4.1.3' && state.apk) return response.end(JSON.stringify(state.apk));
    if (route === '/' + repository + '/releases/download/' + result?.tag_name + '/latest.json' && !state.missing)
      return response.end(bytes);
    response.writeHead(404).end();
  });
  await new Promise((resolve, reject) => server.once('error', reject).listen(0, '127.0.0.1', resolve));
  t.after(() => server.close());
  state.url = 'http://127.0.0.1:' + server.address().port;
  const preload = path.join(directory, 'release-http.cjs');
  fs.writeFileSync(preload, `
    const transport = global.fetch;
    global.fetch = (input, init) => {
      const url = new URL(input);
      if (url.hostname === '127.0.0.1') return transport(input, init);
      if (!['api.github.com', 'github.com'].includes(url.hostname)) throw Error('Unexpected external request');
      return transport('http://127.0.0.1:${server.address().port}' + url.pathname + url.search, init);
    };
  `);
  state.nodeOption = '--require=' + JSON.stringify(preload);
  return state;
}

module.exports = { githubFixture, release };
