const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const root = path.resolve(__dirname, '../..');
const script = path.join(root, 'scripts/supporter-backup.cjs');
const canary = 'https://private.invalid/export?token=BACKUP_CANARY_SECRET';
function setup(t, mode = 'ok') {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'td-backup-e2e-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const sql = path.join(dir, 'source.sql');
  const generated = spawnSync('python3', ['-c', `import sqlite3, pathlib\nc=sqlite3.connect(':memory:')\nfor p in sorted(pathlib.Path(${JSON.stringify(path.join(root,'supporter-service/migrations'))}).glob('*.sql')): c.executescript(p.read_text())\nc.executescript("INSERT INTO entitlements VALUES('fixture','order','capture','active','5.00','USD','lookup','2026-08-11',1,NULL,NULL); CREATE TABLE d1_migrations(id INTEGER PRIMARY KEY, name TEXT, applied_at TEXT); INSERT INTO d1_migrations VALUES(1,'0001_initial.sql','fixture'),(2,'0002_webhook_recovery.sql','fixture');")\npathlib.Path(${JSON.stringify(sql)}).write_text('\\n'.join(c.iterdump()))`], { encoding: 'utf8' });
  assert.equal(generated.status, 0, generated.stderr);
  if (mode === 'ledger') fs.writeFileSync(sql, fs.readFileSync(sql, 'utf8').replace('0002_webhook_recovery.sql', 'unknown.sql'));
  if (mode === 'literal') fs.writeFileSync(sql, fs.readFileSync(sql,'utf8').replace("'revoked'","'REVOKED'"));
  if (mode === 'attach') fs.appendFileSync(sql, "\nATTACH DATABASE ':memory:' AS other;");
  if (mode === 'schema') fs.appendFileSync(sql, '\nALTER TABLE webhook_events ADD COLUMN unexpected TEXT;');
  if (mode === 'foreign') fs.appendFileSync(sql, "\nINSERT INTO entitlement_devices VALUES('missing','device','public',1,1,NULL);");
  const wrangler = path.join(dir, 'wrangler.cjs');
  fs.writeFileSync(wrangler, `#!${process.execPath}\nconst fs=require('node:fs');const a=process.argv.slice(2);fs.appendFileSync(${JSON.stringify(path.join(dir,'envs.jsonl'))},JSON.stringify({kind:'export',env:process.env,homeMode:fs.statSync(process.env.HOME).mode&511,parentMode:fs.statSync(process.env.TMPDIR).mode&511})+'\\n');console.log(${JSON.stringify(canary)});console.error(${JSON.stringify(canary)});if(${JSON.stringify(mode)}==='exportfail')process.exit(1);fs.copyFileSync(${JSON.stringify(sql)},a.find(x=>x.startsWith('--output=')).slice(9));`, { mode: 0o700 });
  const aws = path.join(dir, 'aws.cjs');
  fs.writeFileSync(aws, `#!${process.execPath}\nconst fs=require('node:fs'),path=require('node:path');const a=process.argv.slice(2);fs.appendFileSync(${JSON.stringify(path.join(dir,'envs.jsonl'))},JSON.stringify({kind:'store',env:process.env,homeMode:fs.statSync(process.env.HOME).mode&511,parentMode:fs.statSync(process.env.TMPDIR).mode&511,sourceMode:a[2].startsWith('s3://')?null:fs.statSync(a[2]).mode&511})+'\\n');console.log(${JSON.stringify(canary)});console.error(${JSON.stringify(canary)});const source=a[2],target=a[3],local=${JSON.stringify(dir)};if(source.startsWith('s3://')){if(${JSON.stringify(mode)}==='missing')process.exit(1);fs.copyFileSync(path.join(local,path.basename(source)),target);if(!source.endsWith('.sha256')&&['corrupt','truncate'].includes(${JSON.stringify(mode)})){let b=fs.readFileSync(target);if(${JSON.stringify(mode)}==='corrupt')b[12]^=1;else b=b.subarray(0,b.length-1);fs.writeFileSync(target,b);}}else fs.copyFileSync(source,path.join(local,path.basename(target)));`, { mode: 0o700 });
  return { dir, wrangler, aws };
}
function run(f, extra = {}) {
  return spawnSync(process.execPath, [script, '--wrangler', f.wrangler, '--aws', f.aws], {
    cwd: root, encoding: 'utf8', timeout: 30000,
    env: { ...process.env, CLOUDFLARE_API_TOKEN: 'CF_PRIVATE', CLOUDFLARE_ACCOUNT_ID: 'a'.repeat(32), AWS_ACCESS_KEY_ID: 'R2_PRIVATE_ID', AWS_SECRET_ACCESS_KEY: 'R2_PRIVATE_SECRET', R2_BUCKET: 'fixture-backup', ...extra },
  });
}
test('backup crosses export, object-store round trip and SQLite restore without leaking output or credentials', t => {
  const f = setup(t); const r = run(f);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /restore verified/);
  assert.doesNotMatch(r.stdout+r.stderr, /BACKUP_CANARY|CF_PRIVATE|R2_PRIVATE|s3:\/\//);
  const entries=fs.readFileSync(path.join(f.dir,'envs.jsonl'),'utf8').trim().split('\n').map(JSON.parse);
  assert.equal(entries.length, 5);
  for(const e of entries){
    if(process.platform!=='win32'){assert.equal(e.homeMode,0o700);assert.equal(e.parentMode,0o700);if(e.sourceMode!==null&&e.sourceMode!==undefined)assert.equal(e.sourceMode,0o600);}
    if(e.kind==='export'){assert.equal(e.env.CLOUDFLARE_API_TOKEN,'CF_PRIVATE');assert.equal(e.env.AWS_SECRET_ACCESS_KEY,undefined);}
    else {assert.equal(e.env.CLOUDFLARE_API_TOKEN,undefined);assert.equal(e.env.AWS_SECRET_ACCESS_KEY,'R2_PRIVATE_SECRET');}
    assert.equal(e.env.NODE_OPTIONS,undefined);
    assert.equal(fs.existsSync(e.env.WRANGLER_LOG_PATH || path.join(e.env.HOME,'missing')),false);
    assert.equal(fs.existsSync(e.env.HOME),false);
  }
});
for(const mode of ['exportfail','corrupt','truncate','missing','ledger','schema','foreign','literal','attach']){
  test(`backup rejects ${mode} with generic output and cleans its private workspace`,t=>{
    const f=setup(t,mode);const r=run(f);assert.equal(r.status,1,r.stdout+r.stderr);
    const expected=mode==='exportfail'?'export':['ledger','schema','foreign','literal','attach'].includes(mode)?'source restore':'download verification';
    assert.match(r.stderr,new RegExp('Failed at '+expected));
    assert.equal(fs.existsSync(path.join(f.dir,'envs.jsonl')),true);
    assert.doesNotMatch(r.stdout+r.stderr,/BACKUP_CANARY|CF_PRIVATE|R2_PRIVATE|s3:\/\//);
    if(fs.existsSync(path.join(f.dir,'envs.jsonl'))){for(const e of fs.readFileSync(path.join(f.dir,'envs.jsonl'),'utf8').trim().split('\n').map(JSON.parse))assert.equal(fs.existsSync(e.env.HOME),false);}
  });
}
test('missing credentials fail before the exporter runs',t=>{
  const f=setup(t);const r=run(f,{AWS_SECRET_ACCESS_KEY:''});assert.equal(r.status,1);assert.equal(fs.existsSync(path.join(f.dir,'envs.jsonl')),false);
});

test('malformed backup inputs stop before export and keep sensitive values out of both streams', t => {
  const f = setup(t);
  for (const extra of [
    { CLOUDFLARE_API_TOKEN: '   ' },
    { CLOUDFLARE_API_TOKEN: ' CF_PRIVATE' },
    { AWS_ACCESS_KEY_ID: 'R2_PRIVATE_ID ' },
    { AWS_SECRET_ACCESS_KEY: 'R2_PRIVATE SECRET' },
    { CLOUDFLARE_ACCOUNT_ID: 'wrong-account' },
    { R2_BUCKET: 'fixture.backup' },
    { R2_BUCKET: 'fixture-backup-' },
  ]) {
    const r = run(f, extra);
    assert.equal(r.status, 1);
    assert.match(r.stderr, /Failed at configuration/);
    assert.doesNotMatch(r.stdout + r.stderr, /BACKUP_CANARY|CF_PRIVATE|R2_PRIVATE|wrong-account|fixture[.-]backup/);
    assert.equal(fs.existsSync(path.join(f.dir, 'envs.jsonl')), false);
  }
});

function stagingReceipt(t) {
  const f=setup(t);const verifier=path.join(root,'scripts/verify-supporter-deployment.cjs');
  const summary=spawnSync(process.execPath,[verifier,'--source-summary'],{cwd:root,encoding:'utf8'});
  assert.equal(summary.status,0,summary.stderr);
  const source=JSON.parse(summary.stdout);
  const names=['ENTITLEMENT_SIGNING_JWK','RECOVERY_LOOKUP_KEY','RECOVERY_ENCRYPTION_KEY','PAYPAL_CLIENT_ID','PAYPAL_CLIENT_SECRET','PAYPAL_MERCHANT_ID','PAYPAL_WEBHOOK_ID','PUBLIC_ORIGIN'];
  const key='cp3gvSJPjRZDYXZ5EDLfqxbxEe8VHSx5G_vfwMx7s5c';
  const health={status:'ok',price:'5.00',currency:'USD',max_active_devices:3,terms_version:'2026-08-11',entitlement_public_key:key};
  const counts = { checkout_claims: 3, entitlements: 2, entitlement_devices: 4, activation_challenges: 0, webhook_events: 5 };
  const receipt={...source,recordedAt:new Date().toISOString(),target:'telegram-drive-supporter-staging',origin:'https://supporter-staging.invalid',before:{secrets:names,ledger:['0001_initial.sql'],traffic:[{id:'old',percentage:100}],health},backup:{sha256:'a'.repeat(64),restoredSha256:'a'.repeat(64),integrity:'ok',foreignKeys:[],schemaVerified:true,webhookColumnsVerified:true,sourceCounts:{...counts},restoredCounts:{...counts},timeTravelBookmark:'staging-bookmark'},after:{secrets:names,ledger:['0001_initial.sql','0002_webhook_recovery.sql'],traffic:[{id:'new',percentage:100}],health,schemaVerified:true},deployment:{keepVars:true,workersDev:true,previousVersion:'old',version:'new'}};
  const file=path.join(f.dir,'receipt.json');
  const check=value=>{fs.writeFileSync(file,JSON.stringify(value));return spawnSync(process.execPath,[verifier,'--receipt',file,'--origin',receipt.origin,'--public-key',key],{cwd:root,encoding:'utf8'});};
  return { receipt, check };
}

test('staging deployment receipt verifies source, backup, names, migrations, traffic and the unchanged public contract', t => {
  const { receipt, check } = stagingReceipt(t);
  assert.equal(check(receipt).status,0);
  for(const change of [r=>r.recordedAt='2000-01-01T00:00:00Z',r=>r.sourceFingerprint='0'.repeat(64),r=>r.sourceSha='0'.repeat(40),r=>r.before.secrets.pop(),r=>r.after.secrets.push('UNEXPECTED'),r=>r.after.ledger.reverse(),r=>r.backup.restoredCounts.entitlements=1,r=>r.backup.integrity='failed',r=>r.backup.sha256='b'.repeat(64),r=>r.after.traffic[0].percentage=50,r=>r.deployment.keepVars=false,r=>r.after.health.price='6.00',r=>r.target='telegram-drive-supporter']){
    const altered=structuredClone(receipt);change(altered);const result=check(altered);assert.equal(result.status,1);assert.doesNotMatch(result.stdout+result.stderr,/staging-bookmark|entitlements|BACKUP_CANARY/);
  }
});

test('staging backup counts must cover exactly the application tables in the pre-deployment ledger', t => {
  const { receipt, check } = stagingReceipt(t);
  function rejectCounts(sourceCounts, restoredCounts = sourceCounts) {
    const result = check({ ...receipt, backup: { ...receipt.backup, sourceCounts, restoredCounts } });
    assert.equal(result.status, 1);
    assert.doesNotMatch(result.stdout + result.stderr, /staging-bookmark|entitlements|payment_revocations|BACKUP_CANARY/);
  }

  const initial = receipt.backup.sourceCounts;
  const current = { ...initial, payment_revocations: 1 };
  rejectCounts({ entitlements: 2 });
  rejectCounts(current);
  rejectCounts({ ...initial, [canary]: 0 });
  for (const count of [-1, 1.5, Number.MAX_SAFE_INTEGER + 1, '0']) {
    rejectCounts({ ...initial, activation_challenges: count });
  }

  receipt.before.ledger = [...receipt.after.ledger];
  rejectCounts(initial);
  rejectCounts(current, initial);
  rejectCounts(initial, current);
  receipt.backup.sourceCounts = current;
  receipt.backup.restoredCounts = Object.fromEntries(Object.entries(current).reverse());
  assert.equal(check(receipt).status, 0);
});
