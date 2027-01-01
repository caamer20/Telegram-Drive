const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const root = path.resolve(__dirname, '../..');
function fixture(t, headingSuffix = '') {
  const directory=fs.mkdtempSync(path.join(os.tmpdir(),'td-release-authorization-'));
  t.after(()=>fs.rmSync(directory,{recursive:true,force:true}));
  function git(...args){const r=spawnSync('git',args,{cwd:directory,encoding:'utf8'});assert.equal(r.status,0,r.stderr);return r.stdout.trim();}
  git('init','-q');git('config','user.name','Release fixture');git('config','user.email','fixture@example.invalid');
  fs.mkdirSync(path.join(directory,'app/src-tauri'),{recursive:true});
  fs.writeFileSync(path.join(directory,'app/package.json'),JSON.stringify({version:'4.6.0'}));
  fs.writeFileSync(path.join(directory,'app/src-tauri/Cargo.toml'),'[package]\nname="app"\nversion="4.6.0"\n');
  fs.writeFileSync(path.join(directory,'app/src-tauri/tauri.conf.json'),JSON.stringify({version:'4.6.0'}));
  fs.writeFileSync(path.join(directory,'CHANGELOG.md'),`## [4.6.0]${headingSuffix}\nReviewed changes.\n`);
  git('add','.');git('commit','-qm','Fixture source');const sha=git('rev-parse','HEAD');
  git('update-ref','refs/remotes/origin/main',sha);git('tag','v4.6.0-rc.1');
  const file=path.join(directory,'environment.json');
  fs.writeFileSync(file,JSON.stringify({name:'desktop-release-approval',protection_rules:[{type:'required_reviewers',reviewers:[{type:'User',reviewer:{login:'maintainer'}}]}],deployment_branch_policy:{custom_branch_policies:true}}));
  const env={...process.env,GITHUB_ACTIONS:'',GITHUB_REPOSITORY:'caamer20/Telegram-Drive',GITHUB_REPOSITORY_PRIVATE:'false',GITHUB_REF_TYPE:'tag',GITHUB_REF_NAME:'v4.6.0-rc.1',GITHUB_REF_PROTECTED:'true',GITHUB_SHA:sha,RELEASE_APPROVED_SHA:sha,RELEASE_APPROVED_TREE:git('rev-parse','HEAD^{tree}'),RELEASE_APPROVED_TAG:'v4.6.0-rc.1',RELEASE_HOLD:'lifted'};
  const run=(changes={})=>spawnSync(process.execPath,[path.join(root,'scripts/authorize-release.cjs'),'--environment-file',file],{cwd:directory,env:{...env,...changes},encoding:'utf8'});
  return {directory,git,sha,file,env,run};
}
test('release authorization fails before write jobs for held, unprotected, unreviewed or mismatched source',t=>{
  const f=fixture(t);assert.equal(f.run().status,0);
  for(const changes of [{RELEASE_HOLD:'active'},{RELEASE_HOLD:''},{RELEASE_APPROVED_SHA:'0'.repeat(40)},{RELEASE_APPROVED_TREE:'0'.repeat(40)},{RELEASE_APPROVED_TAG:'v4.6.0'},{GITHUB_REF_PROTECTED:'false'},{GITHUB_REPOSITORY_PRIVATE:'true'},{GITHUB_REPOSITORY:'someone/fork'},{GITHUB_REF_TYPE:'branch'},{GITHUB_ACTIONS:'true'}]){
    const r=f.run(changes);assert.equal(r.status,1,r.stdout);assert.doesNotMatch(r.stdout,/authorized/);
  }
  const environment=JSON.parse(fs.readFileSync(f.file));environment.protection_rules=[];fs.writeFileSync(f.file,JSON.stringify(environment));assert.equal(f.run().status,1);
});
test('stable authorization rejects an Unreleased heading while RC and local rehearsal remain available', t => {
  const stable = { GITHUB_REF_NAME: 'v4.6.0', RELEASE_APPROVED_TAG: 'v4.6.0' };
  const draft = fixture(t, ' - Unreleased');
  draft.git('tag', stable.GITHUB_REF_NAME);
  const rc = draft.run();
  assert.equal(rc.status, 0, rc.stderr);
  const rehearsal = spawnSync(process.execPath, [
    path.join(root, 'scripts/release-tag-policy.cjs'), '--tag', stable.GITHUB_REF_NAME,
    '--app-root', 'app', '--changelog', 'CHANGELOG.md'
  ], { cwd: draft.directory, encoding: 'utf8' });
  assert.equal(rehearsal.status, 0, rehearsal.stderr);

  const dated = fixture(t, ' - 2026-12-01');
  dated.git('tag', stable.GITHUB_REF_NAME);
  const approved = dated.run(stable);
  assert.equal(approved.status, 0, approved.stderr);

  const rejected = draft.run(stable);
  assert.equal(rejected.status, 1, rejected.stdout);
  assert.match(rejected.stderr, /stable release.*Unreleased/i);
});
test('release authorization rejects source outside main or mismatched numeric packaging version',t=>{
  const f=fixture(t);fs.writeFileSync(path.join(f.directory,'extra'),'changed');f.git('add','.');f.git('commit','-qm','Unreviewed future source');
  const changes={GITHUB_SHA:f.git('rev-parse','HEAD'),RELEASE_APPROVED_SHA:f.git('rev-parse','HEAD'),RELEASE_APPROVED_TREE:f.git('rev-parse','HEAD^{tree}')};
  f.git('update-ref','refs/tags/v4.6.0-rc.1',changes.GITHUB_SHA);
  assert.equal(f.run(changes).status,1);
  f.git('update-ref','refs/remotes/origin/main',changes.GITHUB_SHA);
  fs.writeFileSync(path.join(f.directory,'app/package.json'),JSON.stringify({version:'4.7.0'}));f.git('add','.');f.git('commit','-qm','Inconsistent numeric version');
  const mismatch=f.git('rev-parse','HEAD');f.git('update-ref','refs/tags/v4.6.0-rc.1',mismatch);f.git('update-ref','refs/remotes/origin/main',mismatch);assert.equal(f.run({GITHUB_SHA:mismatch,RELEASE_APPROVED_SHA:mismatch,RELEASE_APPROVED_TREE:f.git('rev-parse','HEAD^{tree}')}).status,1);
});

test('final release inventory verifies every signed updater target and rejects altered bytes, stale URLs and extra assets', async t => {
  const crypto=require('node:crypto');const f=fixture(t);const assets=path.join(f.directory,'assets');fs.mkdirSync(assets);
  const keys=crypto.generateKeyPairSync('ed25519');const raw=Buffer.from(keys.publicKey.export({format:'jwk'}).x,'base64url');const id=Buffer.from('0102030405060708','hex');
  const pubkey=Buffer.from('untrusted comment: fixture\n'+Buffer.concat([Buffer.from('Ed'),id,raw]).toString('base64')+'\n').toString('base64');
  const config=path.join(f.directory,'app/src-tauri/tauri.conf.json');fs.writeFileSync(config,JSON.stringify({version:'4.6.0',plugins:{updater:{pubkey}}}));
  const version='4.6.0',tag='v4.6.0-rc.1';
  const files=[`Telegram.Drive_${version}_x64-setup.exe`,`Telegram.Drive_${version}_aarch64.dmg`,`Telegram.Drive_${version}_x64.dmg`,`Telegram.Drive_${version}_amd64.AppImage`,`Telegram.Drive_${version}_amd64.deb`,`Telegram.Drive-${version}-1.x86_64.rpm`,`telegram-drive-bin-${version}-1-x86_64.pkg.tar.zst`,'Telegram.Drive_aarch64.app.tar.gz','Telegram.Drive_x64.app.tar.gz'];
  const signed=files.filter(name=>!name.endsWith('.dmg')&&!name.endsWith('.zst'));
  for(const name of files)fs.writeFileSync(path.join(assets,name),'signed fixture '+name);
  for(const name of signed){
    const signature=crypto.sign(null,crypto.createHash('blake2b512').update(fs.readFileSync(path.join(assets,name))).digest(),keys.privateKey);
    const comment='timestamp:12345\tfile:'+name+'\tversion:'+version;
    const packet=Buffer.concat([Buffer.from('ED'),id,signature]);
    const global=crypto.sign(null,Buffer.concat([signature,Buffer.from(comment)]),keys.privateKey);
    fs.writeFileSync(path.join(assets,name+'.sig'),Buffer.from('untrusted comment: fixture\n'+packet.toString('base64')+'\ntrusted comment: '+comment+'\n'+global.toString('base64')+'\n').toString('base64'));
  }
  const aliases={'linux-x86_64':files[3],'linux-x86_64-appimage':files[3],'linux-x86_64-deb':files[4],'linux-x86_64-rpm':files[5],'darwin-aarch64':files[7],'darwin-aarch64-app':files[7],'darwin-x86_64':files[8],'darwin-x86_64-app':files[8],'windows-x86_64':files[0],'windows-x86_64-nsis':files[0]};
  const manifest={version,platforms:Object.fromEntries(Object.entries(aliases).map(([key,name])=>[key,{url:'https://github.com/caamer20/Telegram-Drive/releases/download/'+tag+'/'+name,signature:fs.readFileSync(path.join(assets,name+'.sig'),'utf8')}]))};
  const index=path.join(assets,'latest.json');
  for(const name of ['telegram-drive-source-sbom.cdx.json','telegram-drive-arch-runtime-sbom.cdx.json'])fs.writeFileSync(path.join(assets,name),JSON.stringify({bomFormat:'CycloneDX',specVersion:'1.5',components:[],metadata:{properties:[{name:'telegram-drive:commit',value:f.sha}]}}));
  const verify=()=>spawnSync(process.execPath,[path.join(root,'scripts/verify-release-assets.cjs'),assets],{cwd:f.directory,env:{...f.env,GITHUB_REF_NAME:tag},encoding:'utf8'});
  // Matrix jobs upload disjoint files in parallel. No platform owns latest.json.
  // Model a late Intel upload: assembly must not create a partial public index.
  const assembly = path.join(f.directory, 'assembly');
  fs.mkdirSync(assembly);
  const intelSignature = 'Telegram.Drive_x64.app.tar.gz.sig';
  const upload = name => fs.promises.copyFile(path.join(assets, name), path.join(assembly, name));
  await Promise.all(fs.readdirSync(assets).filter(name => name !== intelSignature).map(upload));
  const assemble = () => spawnSync(process.execPath, [path.join(root, 'scripts/finalize-release-updater.cjs'), assembly],
    {cwd: f.directory, env: {...f.env, GITHUB_REF_NAME: tag}, encoding: 'utf8'});
  const assembledIndex = path.join(assembly, 'latest.json');
  assert.equal(assemble().status, 1);
  assert.equal(fs.existsSync(assembledIndex), false);
  await upload(intelSignature);
  const first = assemble();
  assert.equal(first.status, 0, first.stderr);
  const fresh = JSON.parse(fs.readFileSync(assembledIndex));
  assert.equal(fresh.version, version);
  assert.equal(fresh.notes, 'Reviewed changes.');
  assert.equal(new Date(fresh.pub_date).toISOString(), fresh.pub_date);
  assert.deepEqual(fresh.platforms, manifest.platforms);
  fs.copyFileSync(assembledIndex, index);
  let result=verify();assert.equal(result.status,0,result.stderr);
  manifest.platforms={};fs.writeFileSync(index,JSON.stringify(manifest));
  const rebuilt=spawnSync(process.execPath,[path.join(root,'scripts/finalize-release-updater.cjs'),assets],{cwd:f.directory,env:{...f.env,GITHUB_REF_NAME:tag},encoding:'utf8'});assert.equal(rebuilt.status,0,rebuilt.stderr);
  const rebuiltManifest=JSON.parse(fs.readFileSync(index));assert.deepEqual(rebuiltManifest.platforms,Object.fromEntries(Object.entries(aliases).map(([key,name])=>[key,{url:'https://github.com/caamer20/Telegram-Drive/releases/download/'+tag+'/'+name,signature:fs.readFileSync(path.join(assets,name+'.sig'),'utf8')}])));
  manifest.platforms=rebuiltManifest.platforms;assert.equal(verify().status,0);
  for(const mutation of [()=>fs.appendFileSync(path.join(assets,files[0]),'tampered'),()=>manifest.platforms['linux-x86_64'].url=manifest.platforms['linux-x86_64'].url.replace(tag,'v4.2.1'),()=>delete manifest.platforms['windows-x86_64-nsis'],()=>fs.writeFileSync(path.join(assets,'unexpected.exe'),'unknown')]){
    const backup=new Map(fs.readdirSync(assets).map(name=>[name,fs.readFileSync(path.join(assets,name))]));const before=structuredClone(manifest);
    mutation();fs.writeFileSync(index,JSON.stringify(manifest));result=verify();assert.equal(result.status,1,result.stdout);
    for(const name of fs.readdirSync(assets))fs.unlinkSync(path.join(assets,name));for(const [name,bytes]of backup)fs.writeFileSync(path.join(assets,name),bytes);
    manifest.platforms=before.platforms;
  }
  for(const name of ['provenance.sigstore.json','sbom-attestation.sigstore.json','arch-sbom-attestation.sigstore.json'])fs.writeFileSync(path.join(assets,name),JSON.stringify({mediaType:'fixture',verificationMaterial:{},dsseEnvelope:{}}));
  const sums=()=>fs.readdirSync(assets).filter(name=>name!=='SHA256SUMS.txt').sort().map(name=>crypto.createHash('sha256').update(fs.readFileSync(path.join(assets,name))).digest('hex')+'  '+name).join('\n')+'\n';
  fs.writeFileSync(path.join(assets,'SHA256SUMS.txt'),sums());
  const finalCheck=()=>spawnSync(process.execPath,[path.join(root,'scripts/verify-release-assets.cjs'),assets,'--final'],{cwd:f.directory,env:{...f.env,GITHUB_REF_NAME:tag},encoding:'utf8'});
  result=finalCheck();assert.equal(result.status,0,result.stderr);
  fs.appendFileSync(path.join(assets,'telegram-drive-arch-runtime-sbom.cdx.json'),' ');assert.equal(finalCheck().status,1);
});

test('draft release refuses a populated or foreign-run draft before any write', async t=>{
  const http=require('node:http');const {spawn}=require('node:child_process');const f=fixture(t);
  let releases=[];const writes=[];
  const server=http.createServer((req,res)=>{let body='';req.on('data',bytes=>body+=bytes);req.on('end',()=>{
    res.setHeader('Content-Type','application/json');
    if(req.method==='GET'){const page=new URL(req.url,'http://fixture').searchParams.get('page');return res.end(JSON.stringify(page==='1'?releases:[]));}
    const data=JSON.parse(body);writes.push(data);const item={...(req.method==='PATCH'?releases[0]:{}),id:1,...data};releases=[item];res.end(JSON.stringify(item));
  });});
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));t.after(()=>new Promise(resolve=>server.close(resolve)));
  const body=path.join(f.directory,'notes');fs.writeFileSync(body,'Reviewed notes.');
  const run=(env={})=>new Promise((resolve,reject)=>{const child=spawn(process.execPath,[path.join(root,'scripts/release-draft.cjs'),'--fixture-api','http://127.0.0.1:'+server.address().port,'--repo','owner/repo','--tag','v4.6.0-rc.1','--body-file',body],{env:{...process.env,GITHUB_SHA:f.sha,GITHUB_RUN_ID:'42',GITHUB_RUN_ATTEMPT:'1',...env}});let stdout='',stderr='';child.stdout.on('data',x=>stdout+=x);child.stderr.on('data',x=>stderr+=x);child.on('error',reject);child.on('close',status=>resolve({status,stdout,stderr}));});
  assert.equal((await run()).status,0);assert.equal((await run()).status,0);
  let prior=writes.length;assert.equal((await run({GITHUB_RUN_ID:'43'})).status,1);assert.equal(writes.length,prior);
  releases[0].assets=[{name:'leftover.exe'}];prior=writes.length;assert.equal((await run()).status,1);assert.equal(writes.length,prior);
});
