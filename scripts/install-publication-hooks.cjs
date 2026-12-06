// Install only for this working tree. Preserve and chain the previously configured
// hooks; the private checkout and the public release worktree share a Git directory.
const fs = require('node:fs');
const path = require('node:path');
const { execFileSync, spawnSync } = require('node:child_process');

function git(...args) {
  return execFileSync('git', args, { encoding: 'utf8' }).trim();
}

function dispatch(hook, previous, args) {
  const push = hook === 'pre-push';
  const input = push ? fs.readFileSync(0) : undefined;
  // An earlier user hook may modify the index. Inspect its final state.
  function run(command, argv) {
    const result = spawnSync(command, argv, {
      input, stdio: [push ? 'pipe' : 'inherit', 'inherit', 'inherit'],
    });
    if (result.error) throw result.error;
    if (result.status !== 0) process.exit(result.status ?? 1);
  }
  if (fs.existsSync(previous) && (fs.statSync(previous).mode & 0o111)) run(previous, args);
  const checker = path.join(git('rev-parse', '--show-toplevel'), 'scripts/check-android-publication.cjs');
  run(process.execPath, [checker, '--strict', ...(push ? ['--pre-push', args[0]] : ['--staged'])]);
}

function install() {
  // Enabling this repository extension implicitly can alter bare/worktree config
  // semantics. Require the existing per-worktree config capability.
  if (git('config', '--bool', '--get', 'extensions.worktreeConfig') !== 'true') {
    throw Error('Enable Git per-worktree configuration before installing these hooks.');
  }
  const gitDir = git('rev-parse', '--absolute-git-dir');
  const original = git('rev-parse', '--path-format=absolute', '--git-path', 'hooks');
  const target = path.join(gitDir, 'telegram-drive-publication-hooks');
  if (original === target) {
    console.log('Publication hooks already installed for this worktree.');
    return;
  }
  // Refuse to overwrite an older installation or an unrecognized directory.
  fs.mkdirSync(target, { mode: 0o700 });
  const previousNames = fs.existsSync(original) ? fs.readdirSync(original) : [];
  const names = new Set([...previousNames.map(name => name.replace(/\.sample$/, '')),
    'pre-commit', 'pre-push', 'post-checkout', 'post-merge', 'post-commit', 'post-rewrite',
    'post-index-change', 'reference-transaction', 'post-applypatch', 'push-to-checkout',
    'pre-auto-gc', 'post-update', 'post-receive', 'pre-receive', 'proc-receive']);
  for (const name of names) {
    if (name === 'pre-commit' || name === 'pre-push') {
      const code = '#!/usr/bin/env node\n' +
        `require(${JSON.stringify(__filename)}).dispatch(${JSON.stringify(name)}, ${JSON.stringify(path.join(original, name))}, process.argv.slice(2));\n`;
      fs.writeFileSync(path.join(target, name), code, { flag: 'wx', mode: 0o700 });
    } else {
      fs.symlinkSync(path.join(original, name), path.join(target, name));
    }
  }
  git('config', '--worktree', 'core.hooksPath', target);
  console.log('Publication hooks installed for this worktree. Previous hook directory: ' + original);
}

if (require.main === module) install();
module.exports = { dispatch };
