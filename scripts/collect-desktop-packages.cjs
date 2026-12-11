// Only copy current-version installers from a successful, smoke-tested build.
// Never upload the target directory, updater metadata or signing inputs.
const fs = require('node:fs');
const path = require('node:path');
const { createHash } = require('node:crypto');
const version = require('../app/package.json').version;
const [platform, bundle, out] = process.argv.slice(2);
const targets = {
  'windows-x64': [`Telegram.Drive_${version}_x64-setup.exe`],
  'macos-arm64': [`Telegram.Drive_${version}_aarch64.dmg`],
  'macos-intel': [`Telegram.Drive_${version}_x64.dmg`],
  'linux-x64': [`Telegram.Drive_${version}_amd64.deb`, `Telegram.Drive-${version}-1.x86_64.rpm`, `Telegram.Drive_${version}_amd64.AppImage`],
  'arch-x64': [`telegram-drive-bin-${version}-1-x86_64.pkg.tar.zst`],
};
if (!Object.hasOwn(targets, platform) || !bundle || !out) throw new Error('Expected a platform, bundle and fresh output directory.');
const expected = targets[platform];
const found = new Map();
function visit(dir) {
  for (const item of fs.readdirSync(dir, { withFileTypes: true })) {
    const file = path.join(dir, item.name);
    if (item.isDirectory()) visit(file);
    const name = item.name.replaceAll(' ', '.');
    if (!item.isFile() || !expected.includes(name)) continue;
    if (found.has(name) || !fs.statSync(file).size) throw new Error('Duplicate or empty installer: ' + name);
    found.set(name, file);
  }
}
visit(bundle);
for (const name of expected) if (!found.has(name)) throw new Error('Missing installer: ' + name);
fs.mkdirSync(out);
const sums = expected.map(name => {
  const copy = path.join(out, name);
  fs.copyFileSync(found.get(name), copy, fs.constants.COPYFILE_EXCL);
  return createHash('sha256').update(fs.readFileSync(copy)).digest('hex') + '  ' + name;
});
fs.writeFileSync(path.join(out, 'SHA256SUMS.txt'), sums.join('\n') + '\n');
console.log('Collected ' + sums.length + ' unsigned ' + platform + ' test package(s) for ' + version);
