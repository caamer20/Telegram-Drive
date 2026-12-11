const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const crypto = require('node:crypto');
const { spawnSync } = require('node:child_process');
const script = path.resolve(__dirname, '../recover-multipart.py');
const hash = value => crypto.createHash('sha256').update(value).digest('hex');
function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'td-recovery-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const uuid = 'd8238c04-bc0a-4846-b880-eebcf88d17c0';
  const chunks = [Buffer.from('ab'), Buffer.from('c')];
  const manifest = { schema:'tdmp/v1', file_uuid:uuid, original_name:'example.txt', mime_type:'text/plain', total_plaintext_size:3, full_sha256:hash('abc'), part_size:2, encrypted:false,
    parts: chunks.map((chunk,index) => ({ index, message_id:101+index, plaintext_size:chunk.length, ciphertext_size:chunk.length, sha256:hash(chunk) })) };
  const index = { schema:'tdmp-export/v1', manifest_message_id:100, documents:chunks.map((chunk,i) => ({ message_id:101+i, filename:uuid+'.part'+String(i).padStart(4,'0')+'.tdpart', caption:'TDMP1_PART' })) };
  const output = path.join(root, 'restored.txt');
  const save = () => { fs.writeFileSync(path.join(root, uuid+'.tdpart.json'), JSON.stringify(manifest)); fs.writeFileSync(path.join(root,'export-index.json'), JSON.stringify(index)); };
  chunks.forEach((chunk,i) => fs.writeFileSync(path.join(root,index.documents[i].filename),chunk));
  save();
  const invoke = (...args) => spawnSync(process.platform === 'win32' ? 'python' : 'python3', [script,'--manifest',path.join(root,uuid+'.tdpart.json'),'--index',path.join(root,'export-index.json'),'--parts',root,...args], { encoding:'utf8' });
  return {root,uuid,chunks,manifest,index,output,save,invoke};
}
function fail(f) { const result=f.invoke('--output',f.output); assert.notEqual(result.status,0,result.stdout); assert.equal(fs.existsSync(f.output),false); assert.deepEqual(fs.readdirSync(f.root).filter(name => name.startsWith('.tdmp-')),[]); return result; }
test('standalone recovery verifies local exports before atomic publication and refuses collisions',t => {
  const f=fixture(t);
  const inspected=f.invoke('--inspect');
  assert.equal(inspected.status,0,inspected.stderr);
  assert.deepEqual(JSON.parse(inspected.stdout),{schema:'tdmp/v1',parts:2,total_plaintext_size:3,verified:true,encrypted:false});
  assert.equal(fs.existsSync(f.output),false);
  const result=f.invoke('--output',f.output);
  assert.equal(result.status,0,result.stderr);
  assert.equal(fs.readFileSync(f.output,'utf8'),'abc');
  if(process.platform!=='win32') assert.equal(fs.statSync(f.output).mode&0o777,0o600);
  fs.writeFileSync(f.output,'foreign');
  assert.notEqual(f.invoke('--output',f.output).status,0);
  assert.equal(fs.readFileSync(f.output,'utf8'),'foreign');
});
test('missing, truncated and same-length corrupt exports never publish a partial recovery', t => {
  for(const mode of ['missing','short','corrupt']) {
    const f=fixture(t); const p=path.join(f.root,f.index.documents[1].filename);
    if(mode==='missing') fs.unlinkSync(p); else fs.writeFileSync(p,mode==='short'?'':'x');
    fail(f);
  }
});
test('manifest and recorded export order, identities, markers and total digest are required',t => {
  for(const change of [f=>f.manifest.parts.reverse(), f=>f.manifest.parts[1].message_id=101, f=>f.manifest.parts[1].message_id=100, f=>f.index.documents[0].caption='file', f=>f.index.documents.reverse(), f=>f.manifest.full_sha256='a'.repeat(64), f=>f.index.documents[0].filename='../outside', f=>f.index.documents.push({...f.index.documents[0]})]) {
    const f=fixture(t); change(f);f.save();fail(f);
  }
});
test('strict JSON rejects duplicate, coerced, unknown, overflow and invalid UTF-8 fields',t => {
  for(const mutate of [s=>s.replace('"schema":','"schema":"tdmp/v1","schema":'),s=>s.replace('"part_size":2','"part_size":2e0'),s=>s.replace('"part_size":2','"part_size":-2'),s=>s.replace('"total_plaintext_size":3','"total_plaintext_size":243200000001'),s=>s.replace('"encrypted":false','"encrypted":0'),s=>s.slice(0,-1)+',"extra":1}',s=>Buffer.from([0xff]),s=>'\ufeff'+s]) {
    const f=fixture(t);fs.writeFileSync(path.join(f.root,f.uuid+'.tdpart.json'),mutate(JSON.stringify(f.manifest)));fail(f);
  }
});
test('unsafe names, symlinks and protected payloads are refused without plaintext output',t => {
  for(const name of ['../escape','a\\b','..','CON','name.','x\u202eexe']) {
    const f=fixture(t);f.manifest.original_name=name;f.save();fail(f);
  }
  const protectedFile=fixture(t);fs.writeFileSync(path.join(protectedFile.root,protectedFile.uuid+'.tdpart.json'),'TDENC2untrusted');
  assert.match(fail(protectedFile).stderr,/PROTECTED_RECOVERY_UNAVAILABLE/);
  if(process.platform!=='win32') { const f=fixture(t);const p=path.join(f.root,f.index.documents[0].filename);fs.unlinkSync(p);fs.symlinkSync('/etc/hosts',p);fail(f); }
});
test('a failed private write removes staging without publishing a destination', {skip:process.platform==='win32'},t => {
  const f=fixture(t);
  const wrapper='import resource,signal,runpy,sys;resource.setrlimit(resource.RLIMIT_FSIZE,(1,1));signal.signal(signal.SIGXFSZ,signal.SIG_IGN);sys.argv=sys.argv[1:];runpy.run_path(sys.argv[0],run_name="__main__")';
  const result=spawnSync('python3',['-c',wrapper,script,'--manifest',path.join(f.root,f.uuid+'.tdpart.json'),'--index',path.join(f.root,'export-index.json'),'--parts',f.root,'--output',f.output],{encoding:'utf8'});
  assert.notEqual(result.status,0);
  assert.equal(fs.existsSync(f.output),false);
  assert.deepEqual(fs.readdirSync(f.root).filter(name=>name.startsWith('.tdmp-')),[]);
});
test('cancelling an in-progress assembly removes its private stage', {skip:process.platform==='win32'},async t => {
  const {spawn}=require('node:child_process');
  const f=fixture(t);
  const bytes=Buffer.alloc(32*1024*1024,0x71);
  f.manifest.part_size=bytes.length;f.manifest.total_plaintext_size=bytes.length*2;
  f.manifest.full_sha256=crypto.createHash('sha256').update(bytes).update(bytes).digest('hex');
  for(let i=0;i<2;i++) {
    fs.writeFileSync(path.join(f.root,f.index.documents[i].filename),bytes);
    Object.assign(f.manifest.parts[i],{plaintext_size:bytes.length,ciphertext_size:bytes.length,sha256:hash(bytes)});
  }
  f.save();
  const child=spawn('python3',[script,'--manifest',path.join(f.root,f.uuid+'.tdpart.json'),'--index',path.join(f.root,'export-index.json'),'--parts',f.root,'--output',f.output],{stdio:'pipe'});
  t.after(()=>child.kill('SIGKILL'));
  let stderr='';child.stderr.on('data',v=>stderr+=v);
  const closed=new Promise((resolve,reject)=>{child.once('error',reject);child.once('close',resolve);});
  let observed=false;
  for(let i=0;i<5000;i++) {
    if(fs.readdirSync(f.root).some(name=>name.startsWith('.tdmp-'))) {observed=true;child.kill('SIGTERM');break;}
    if(child.exitCode!==null) break;
    await new Promise(resolve=>setTimeout(resolve,1));
  }
  assert.ok(observed,'private staging lifecycle must be exercised');
  const code=await closed;
  assert.equal(code,1,stderr);
  assert.match(stderr,/RECOVERY_INTERRUPTED/);
  assert.equal(fs.existsSync(f.output),false);
  assert.deepEqual(fs.readdirSync(f.root).filter(name=>name.startsWith('.tdmp-')),[]);
});
