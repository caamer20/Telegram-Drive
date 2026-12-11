// Exercise the checker as a CLI against real synthetic Git DAGs. Only the three
// audited lib.rs blob IDs are substituted, so a shallow checkout needs no private files.
const test = require('node:test');
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

test('strict publication proves the paired removal before accepting an identical-tree PR merge', t => {
  const cwd = fs.mkdtempSync(path.join(os.tmpdir(), 'td-merge-'));
  t.after(() => fs.rmSync(cwd, { recursive: true, force: true }));
  const git = (...args) => {
    const result = spawnSync('git', ['-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid', ...args], { cwd, encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr);
    return result.stdout.trim();
  };
  git('init', '-q');
  const dir = path.join(cwd, 'app/src-tauri/src');
  fs.mkdirSync(dir, { recursive: true });
  const lib = path.join(dir, 'lib.rs');
  const cache = path.join(dir, 'jni_cache.rs');
  const tree = () => { git('add', '-A', '--', 'app'); return git('write-tree'); };
  const commit = (root, ...parents) => git('commit-tree', root, ...parents.flatMap(id => ['-p', id]), '-m', 'fixture');
  const blob = () => git('hash-object', lib);
  fs.writeFileSync(lib, 'mod original;\n');
  fs.writeFileSync(cache, 'fixture\n');
  const before = blob();
  const base = commit(tree());
  fs.writeFileSync(lib, 'mod intermediate;\n');
  const middle = blob();
  const prior = commit(tree(), base);
  fs.writeFileSync(lib, '#[cfg(target_os = "android")]\nmod intermediate;\n');
  const after = blob();
  const retained = tree();
  fs.unlinkSync(cache);
  const clean = tree();
  const removed = commit(clean, prior);
  const merge = commit(clean, base, removed);
  git('update-ref', 'refs/remotes/fixture/main', base);
  const checker = path.join(cwd, 'checker.cjs');
  const source = fs.readFileSync(path.resolve(__dirname, '../check-android-publication.cjs'), 'utf8');
  fs.writeFileSync(checker, source
    .replaceAll('a4ccd92b00ab48e29e21d594ec1d16ddd05b5f2f', before)
    .replaceAll('7222fabe67a18d0cbf0afce1b650d348c27a076f', middle)
    .replaceAll('d4a7146cbf0e57ab824ca83353670b88c6be8196', after));
  const check = (expected, args, input = '') => {
    const result = spawnSync(process.execPath, [checker, '--repo', cwd, '--strict', ...args], { cwd, input, encoding: 'utf8' });
    assert.equal(result.status, expected, result.stderr + result.stdout);
  };
  const range = (tip, status, from = base) => check(status, ['--range', from + '..' + tip]);
  range(removed, 0);
  range(merge, 0);
  const squash = commit(clean, base);
  range(squash, 1);
  for (const previous of ['0'.repeat(40), base]) {
    for (const [tip, status] of [[merge, 0], [squash, 1]]) {
      check(status, ['--pre-push', 'fixture'], 'refs/heads/check ' + tip + ' refs/heads/check ' + previous + '\n');
    }
  }
  range(commit(clean, base, prior, removed), 1);
  range(commit(clean, base, squash), 1);
  range(commit(clean, base, commit(clean, prior, removed)), 1, removed);
  const noDeletion = commit(retained, prior);
  range(commit(clean, base, noDeletion), 1);
  const changed = commit(clean, base, prior);
  range(changed, 1);
  git('update-ref', 'HEAD', base);
  check(1, ['--staged']);
  fs.appendFileSync(lib, 'mod extra;\n');
  range(commit(tree(), base, removed), 1);
  fs.writeFileSync(lib, '#[cfg(target_os = "android")]\nmod intermediate;\n');
  fs.writeFileSync(path.join(dir, 'Other.java'), 'fixture');
  const privateAddition = commit(tree(), removed);
  const reverted = commit(clean, privateAddition);
  range(commit(clean, base, reverted), 1);
  // A deletion against another parent cannot prove the edge that adds the guard.
  fs.unlinkSync(path.join(dir, 'Other.java'));
  fs.writeFileSync(lib, 'mod intermediate;\n');
  const alreadyDeleted = commit(tree(), prior);
  range(commit(clean, alreadyDeleted, base), 1);
});
