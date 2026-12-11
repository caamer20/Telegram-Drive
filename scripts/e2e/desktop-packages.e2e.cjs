const test = require('node:test');
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const crypto = require('node:crypto');

test('desktop CI collects only the complete target installer set and binds checksums to built bytes', t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'td-installers-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const version = require('../../app/package.json').version;
  const linux = ['Telegram Drive_' + version + '_amd64.deb', 'Telegram Drive-' + version + '-1.x86_64.rpm', 'Telegram Drive_' + version + '_amd64.AppImage'];
  const targets = {
    'linux-x64': linux, 'windows-x64': ['Telegram Drive_' + version + '_x64-setup.exe'],
    'macos-arm64': ['Telegram Drive_' + version + '_aarch64.dmg'],
    'macos-intel': ['Telegram Drive_' + version + '_x64.dmg'],
    'arch-x64': ['telegram-drive-bin-' + version + '-1-x86_64.pkg.tar.zst'],
  };
  for (const [target, files] of Object.entries(targets)) {
    const source = path.join(root, target);
    const out = source + '-out';
    const nested = path.join(source, 'bundle');
    fs.mkdirSync(nested, { recursive: true });
    const collect = () => spawnSync(process.execPath, [path.resolve(__dirname, '../collect-desktop-packages.cjs'), target, source, out], { encoding: 'utf8' });
    fs.writeFileSync(path.join(source, 'private.key'), 'canary');
    fs.writeFileSync(path.join(source, 'wrong-version.exe'), 'unrelated');
    for (const file of files) {
      assert.notEqual(collect().status, 0);
      assert.equal(fs.existsSync(out), false);
      fs.writeFileSync(path.join(nested, file), file);
    }
    const duplicate = path.join(source, files[0]);
    fs.writeFileSync(duplicate, 'ambiguous');
    assert.notEqual(collect().status, 0);
    fs.unlinkSync(duplicate);
    const result = collect();
    assert.equal(result.status, 0, result.stderr);
    const expected = files.map(file => file.replaceAll(' ', '.'));
    assert.deepEqual(fs.readdirSync(out).sort(), [...expected, 'SHA256SUMS.txt'].sort());
    const sums = fs.readFileSync(path.join(out, 'SHA256SUMS.txt'), 'utf8').trim().split('\n');
    for (const [i, file] of files.entries()) {
      assert.ok(sums.includes(crypto.createHash('sha256').update(file).digest('hex') + '  ' + expected[i]));
    }
  }
});
