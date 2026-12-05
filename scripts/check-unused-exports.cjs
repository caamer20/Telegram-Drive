// Conservative, dependency-free check for unreferenced named declarations.
// Include type references, re-exports, dynamic imports and string keys. A
// name shared with another module can have false negatives. tsc also checks
// for unused locals. Default exports have no stable consumer-side name.
const fs = require('node:fs');
const path = require('node:path');
const root = path.resolve(__dirname, '..');
const sources = new Map();
const references = new Map();
const review = require('../dependency-policy/android-publication-review.json');
const protectedPaths = new Set(review.pending_owner_review);

function walk(dir) {
  for (const entry of fs.readdirSync(path.join(root, dir), { withFileTypes: true })) {
    const file = dir + '/' + entry.name;
    if (entry.isDirectory()) walk(file);
    else if (entry.isFile() && /\.[cm]?[tj]sx?$/.test(file)) {
      const source = fs.readFileSync(path.join(root, file), 'utf8');
      sources.set(file, source);
      for (const name of new Set(source.match(/[\w$]+/g))) {
        references.set(name, (references.get(name) ?? 0) + 1);
      }
    }
  }
}

for (const dir of ['app/src', 'app/tests', 'app/dev']) {
  if (fs.existsSync(path.join(root, dir))) walk(dir);
}
let count = 0;
let failed = 0;
for (const [file, source] of sources) {
  if (!file.startsWith('app/src/') || protectedPaths.has(file) ||
      /\/dev\/|\/main\.tsx$|\.d\.ts$/.test(file)) continue;
  const declaration = /^export\s+(?:(?:async|abstract|declare)\s+)?(?:function\*?|class|interface|type|const(?:\s+enum)?|let|var|enum)\s+([\w$]+)/gm;
  for (const match of source.matchAll(declaration)) {
    count++;
    const name = match[1];
    if (references.get(name) > 1) continue;
    const line = source.slice(0, match.index).split('\n').length;
    console.error(file + ':' + line + ' unused export ' + name);
    failed++;
  }
}
console.log('[unused-exports] Checked ' + count + ' named exports, ' + failed + ' unused.');
if (!count || failed) process.exitCode = 1;
