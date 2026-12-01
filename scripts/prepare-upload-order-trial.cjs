// Generate an owner-run field corpus and evidence template in a new directory.
const fs = require('node:fs');
const path = require('node:path');
const { createHash } = require('node:crypto');
const { spawnSync } = require('node:child_process');

function main() {
  const args = process.argv.slice(2);
  if (args.length < 1 || args.length > 2 || (args[1] && args[1] !== '--vp9')) {
    throw new Error('Usage: node scripts/prepare-upload-order-trial.cjs NEW_DIRECTORY [--vp9]');
  }
  const root = path.resolve(args[0]);
  fs.mkdirSync(root, { mode: 0o700 });
  const inputs = path.join(root, 'inputs');
  fs.mkdirSync(inputs, { mode: 0o700 });
  const files = [];
  const timestamp = new Date('2026-01-01T12:00:00Z');
  for (let ordinal = 1; ordinal <= 18; ordinal++) {
    const prefix = String(ordinal).padStart(2, '0');
    let name;
    if (ordinal === 14 && args[1] === '--vp9') {
      name = prefix + '-test-pattern.webm';
      const result = spawnSync('ffmpeg', [
        '-nostdin', '-loglevel', 'error', '-n', '-f', 'lavfi', '-i',
        'testsrc2=size=640x360:rate=24', '-t', '4', '-an', '-c:v', 'libvpx-vp9',
        '-threads', '2', '-b:v', '600k', path.join(inputs, name),
      ], { encoding: 'utf8', timeout: 120000 });
      if (result.error || result.status !== 0) throw new Error('Could not generate the optional VP9 sample. Install FFmpeg with libvpx-vp9 and choose a new directory.');
    } else {
      name = prefix + (ordinal === 9 ? '-interrupt.bin' : '-sample.txt');
      const output = path.join(inputs, name);
      if (ordinal === 9) {
        const block = Buffer.alloc(1024 * 1024);
        for (let i = 0; i < block.length; i++) block[i] = (i + ordinal) % 251;
        const fd = fs.openSync(output, 'wx', 0o600);
        try {
          for (let n = 0; n < 32; n++) fs.writeFileSync(fd, block);
        } finally { fs.closeSync(fd); }
      } else {
        fs.writeFileSync(output, 'Telegram Drive field sample ' + prefix + '\n', { flag: 'wx', mode: 0o600 });
      }
    }
    const file = path.join(inputs, name);
    fs.utimesSync(file, timestamp, timestamp);
    const data = fs.readFileSync(file);
    files.push({ ordinal, name, bytes: data.length, sha256: createHash('sha256').update(data).digest('hex') });
  }
  const report = {
    files, bytes: files.reduce((sum, file) => sum + file.bytes, 0),
    runs: ['multi-select', 'drag-and-drop'].map(input => ({
      input, platform: null, installedVersion: null, previousVersion: null,
      observedEnqueueOrdinals: [], ascendingDisplay: [], descendingDisplay: [],
      postedOrdinals: [], duplicateCount: null, weeklyUsageBefore: null, weeklyUsageAfter: null,
      disconnectSeconds: null, restartPoint: null, result: 'unrun',
    })),
  };
  fs.writeFileSync(path.join(root, 'field-evidence.json'), JSON.stringify(report, null, 2) + '\n', { flag:'wx', mode:0o600 });
  console.log('Created 18 equal-timestamp files and a separate evidence template in ' + root);
}
try { main(); } catch (error) { console.error(error.message); process.exitCode = 1; }
