// Read-only reconciliation of an operator's private staging receipt.
// This validates evidence, never performs a deployment or contacts a service.
const fs = require('node:fs');
const path = require('node:path');
const crypto = require('node:crypto');
const { execFileSync } = require('node:child_process');
const root = path.resolve(__dirname, '..');
const service = path.join(root, 'supporter-service');
function sourceSummary() {
  const files = [];
  function add(relative) {
    const location = path.join(service, relative);
    const stat = fs.lstatSync(location);
    if (stat.isSymbolicLink()) throw new Error();
    if (stat.isDirectory()) for (const name of fs.readdirSync(location).sort()) add(path.posix.join(relative, name));
    else files.push(relative);
  }
  for (const item of ['src', 'migrations', 'package.json', 'package-lock.json', 'tsconfig.json', 'wrangler.jsonc']) add(item);
  const manifest = files.sort((a, b) => Buffer.compare(Buffer.from(a), Buffer.from(b))).map(relative => crypto.createHash('sha256').update(fs.readFileSync(path.join(service, relative))).digest('hex') + '  ' + relative + '\n').join('');
  const digest = crypto.createHash('sha256').update(manifest);
  return { sourceSha: execFileSync('git', ['rev-parse', 'HEAD'], { cwd: root, encoding: 'utf8' }).trim(), sourceFingerprint: digest.digest('hex') };
}
function requireTrue(value) { if (!value) throw new Error(); }
function exact(left, right) { requireTrue(JSON.stringify(left) === JSON.stringify(right)); }
try {
  const options = {};
  for (let i = 2; i < process.argv.length; i++) {
    const flag = process.argv[i];
    if (flag === '--source-summary') options.summary = true;
    else if (['--receipt', '--origin', '--public-key'].includes(flag) && process.argv[i + 1]) options[flag.slice(2)] = process.argv[++i];
    else throw new Error();
  }
  const source = sourceSummary();
  if (options.summary && Object.keys(options).length === 1) { console.log(JSON.stringify(source)); process.exit(0); }
  requireTrue(!options.summary && options.receipt && options.origin && options['public-key']);
  const receipt = JSON.parse(fs.readFileSync(options.receipt, 'utf8'));
  const recorded = Date.parse(receipt.recordedAt);
  requireTrue(Number.isFinite(recorded) && recorded <= Date.now() + 60000 && Date.now() - recorded <= 3600000);
  requireTrue(/^telegram-drive-supporter-staging(?:-[a-z0-9-]+)?$/.test(receipt.target));
  const origin = new URL(options.origin);
  requireTrue(origin.protocol === 'https:' && origin.origin === options.origin && !origin.username && !origin.password);
  exact(receipt.origin, options.origin);
  const key = Buffer.from(options['public-key'], 'base64url');
  requireTrue(key.length === 32 && key.toString('base64url') === options['public-key']);
  exact(receipt.sourceSha, source.sourceSha);
  exact(receipt.sourceFingerprint, source.sourceFingerprint);
  const names = ['ENTITLEMENT_SIGNING_JWK', 'RECOVERY_LOOKUP_KEY', 'RECOVERY_ENCRYPTION_KEY', 'PAYPAL_CLIENT_ID', 'PAYPAL_CLIENT_SECRET', 'PAYPAL_MERCHANT_ID', 'PAYPAL_WEBHOOK_ID', 'PUBLIC_ORIGIN'].sort();
  exact([...receipt.before.secrets].sort(), names);
  exact([...receipt.after.secrets].sort(), names);
  const migrations = fs.readdirSync(path.join(service, 'migrations')).filter(name => name.endsWith('.sql')).sort();
  requireTrue(receipt.before.ledger.length > 0);
  exact(receipt.before.ledger, migrations.slice(0, receipt.before.ledger.length));
  exact(receipt.after.ledger, migrations);
  const backup = receipt.backup;
  requireTrue(/^[a-f0-9]{64}$/.test(backup.sha256));
  exact(backup.restoredSha256, backup.sha256);
  exact(backup.integrity, 'ok');
  exact(backup.foreignKeys, []);
  requireTrue(backup.schemaVerified === true && backup.webhookColumnsVerified === true && receipt.after.schemaVerified === true);
  requireTrue(typeof backup.timeTravelBookmark === 'string' && backup.timeTravelBookmark.length > 0);
  // The backup predates any pending migration. Matching partial inventories are insufficient.
  const initialTables = ['checkout_claims', 'entitlements', 'entitlement_devices', 'activation_challenges', 'webhook_events'];
  const tablesByRevision = {
    '0001_initial.sql': initialTables,
    '0002_webhook_recovery.sql': [...initialTables, 'payment_revocations'],
  };
  const tables = tablesByRevision[receipt.before.ledger.at(-1)].sort();
  exact(Object.keys(backup.sourceCounts).sort(), tables);
  exact(Object.keys(backup.restoredCounts).sort(), tables);
  for (const name of tables) {
    const count = backup.sourceCounts[name];
    requireTrue(Number.isSafeInteger(count) && count >= 0 && backup.restoredCounts[name] === count);
  }
  const deployment = receipt.deployment;
  requireTrue(deployment.keepVars === true && deployment.workersDev === true);
  requireTrue(typeof deployment.version === 'string' && deployment.version && deployment.previousVersion && deployment.version !== deployment.previousVersion);
  exact(receipt.before.traffic, [{ id: deployment.previousVersion, percentage: 100 }]);
  exact(receipt.after.traffic, [{ id: deployment.version, percentage: 100 }]);
  const health = { status: 'ok', price: '5.00', currency: 'USD', max_active_devices: 3, terms_version: '2026-08-11', entitlement_public_key: options['public-key'] };
  for (const name of Object.keys(health)) { exact(receipt.before.health[name], health[name]); exact(receipt.after.health[name], health[name]); }
  console.log('[supporter-staging] Source, recovery evidence and staging deployment receipt agree.');
} catch {
  console.error('[supporter-staging] Receipt validation failed. Review private source and staging evidence.');
  process.exitCode = 1;
}
