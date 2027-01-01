// Private backup process. Child output is intentionally never forwarded.
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const crypto = require('node:crypto');
const zlib = require('node:zlib');
const { spawnSync } = require('node:child_process');
const root = path.resolve(__dirname, '..');
const options = { wrangler: path.join(root, 'supporter-service/node_modules/wrangler/bin/wrangler.js'), aws: 'aws' };
let stage = 'configuration';
let privateRoot;
function cleanup() {
  if (privateRoot) fs.rmSync(privateRoot, { recursive: true, force: true });
}
for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => { cleanup(); process.exit(1); });
function execute(command, args, env) {
  const javascript = /\.(?:cjs|mjs|js)$/.test(command);
  const result = spawnSync(javascript ? process.execPath : command, javascript ? [command, ...args] : args, { cwd: path.join(root, 'supporter-service'), env, encoding: 'utf8', timeout: 600000, maxBuffer: 1024 * 1024 });
  if (result.error || result.status !== 0) throw new Error('child failed');
}
function digest(file) { return crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex'); }
try {
  process.umask(0o077);
  for (let i = 2; i < process.argv.length; i += 2) {
    const key = process.argv[i].slice(2);
    if (!['wrangler', 'aws'].includes(key) || !process.argv[i + 1]) throw new Error('invalid argument');
    options[key] = process.argv[i + 1];
  }
  for (const key of ['CLOUDFLARE_API_TOKEN', 'CLOUDFLARE_ACCOUNT_ID', 'AWS_ACCESS_KEY_ID', 'AWS_SECRET_ACCESS_KEY', 'R2_BUCKET']) {
    if (!process.env[key] || /[\s\x00-\x1f\x7f]/.test(process.env[key])) throw new Error('missing configuration');
  }
  if (!/^[a-f\d]{32}$/i.test(process.env.CLOUDFLARE_ACCOUNT_ID) || !/^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$/.test(process.env.R2_BUCKET)) throw new Error('invalid configuration');
  privateRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'td-private-backup-'));
  const home = path.join(privateRoot, 'home');
  fs.mkdirSync(home, { mode: 0o700 });
  // Explicit allowlist prevents unrelated CI credentials and Node hooks reaching children.
  const common = { PATH: process.env.PATH, HOME: home, TMPDIR: privateRoot, TMP: privateRoot, TEMP: privateRoot, LANG: 'C.UTF-8' };
  if (process.platform === 'win32') for (const key of ['SystemRoot', 'ComSpec', 'PATHEXT']) if (process.env[key]) common[key] = process.env[key];
  const cloudflare = { ...common, CLOUDFLARE_API_TOKEN: process.env.CLOUDFLARE_API_TOKEN, CLOUDFLARE_ACCOUNT_ID: process.env.CLOUDFLARE_ACCOUNT_ID, WRANGLER_SEND_METRICS: 'false', WRANGLER_LOG_PATH: path.join(privateRoot, 'wrangler-log') };
  const store = { ...common, AWS_ACCESS_KEY_ID: process.env.AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY: process.env.AWS_SECRET_ACCESS_KEY, AWS_DEFAULT_REGION: 'auto', AWS_EC2_METADATA_DISABLED: 'true' };
  const sql = path.join(privateRoot, 'supporter.sql');
  stage = 'export';
  execute(options.wrangler, ['d1', 'export', 'telegram-drive-supporter', '--remote', '--output=' + sql], cloudflare);
  fs.chmodSync(sql, 0o600);
  stage = 'source restore';
  const proof = path.join(privateRoot, 'source-proof.json');
  const migrations = path.join(root, 'supporter-service/migrations');
  const verifier = path.join(__dirname, 'supporter-backup-verify.py');
  execute('python3', [verifier, sql, migrations, proof], common);
  const stamp = new Date().toISOString().replace(/[-:]/g, '').replace(/\.\d+Z/, 'Z');
  const name = 'telegram-drive-supporter-' + stamp + '.sql.gz';
  const archive = path.join(privateRoot, name);
  fs.writeFileSync(archive, zlib.gzipSync(fs.readFileSync(sql), { level: 9 }), { mode: 0o600 });
  const sha = digest(archive);
  const checksum = archive + '.sha256';
  fs.writeFileSync(checksum, sha + '  ' + name + '\n', { mode: 0o600 });
  const prefix = 'd1/telegram-drive-supporter/' + stamp.slice(0, 4) + '/' + stamp.slice(4, 6) + '/' + stamp.slice(6, 8);
  const destination = 's3://' + process.env.R2_BUCKET + '/' + prefix + '/' + name;
  const endpoint = 'https://' + process.env.CLOUDFLARE_ACCOUNT_ID + '.r2.cloudflarestorage.com';
  function copy(source, destination) { execute(options.aws, ['s3', 'cp', source, destination, '--endpoint-url', endpoint, '--only-show-errors'], store); }
  stage = 'upload';
  copy(archive, destination);
  copy(checksum, destination + '.sha256');
  stage = 'download verification';
  const downloaded = path.join(privateRoot, 'download.sql.gz');
  const downloadedChecksum = downloaded + '.sha256';
  copy(destination, downloaded);
  copy(destination + '.sha256', downloadedChecksum);
  if (fs.readFileSync(downloadedChecksum, 'utf8') !== fs.readFileSync(checksum, 'utf8') || digest(downloaded) !== sha) throw new Error('checksum mismatch');
  stage = 'download restore';
  const restored = path.join(privateRoot, 'restored.sql');
  fs.writeFileSync(restored, zlib.gunzipSync(fs.readFileSync(downloaded)), { mode: 0o600 });
  const restoredProof = path.join(privateRoot, 'restored-proof.json');
  execute('python3', [verifier, restored, migrations, restoredProof], common);
  if (!fs.readFileSync(proof).equals(fs.readFileSync(restoredProof))) throw new Error('restore mismatch');
  console.log('[supporter-backup] Export, private round trip and restore verified.');
  console.log('[supporter-backup] UTC ' + new Date().toISOString() + ' SHA-256 ' + sha);
} catch {
  console.error('[supporter-backup] Failed at ' + stage + '. Private child output was suppressed.');
  process.exitCode = 1;
} finally {
  cleanup();
}
