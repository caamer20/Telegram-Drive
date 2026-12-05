// Lexical guard for Rust source. No cfg or inline comment bypasses these rules.
// Array checks cover literal integer arithmetic, not named constants or macro expansion.
const fs = require('node:fs');
const path = require('node:path');

const fixtures = new Set(['native_e2e.rs', 'sync_engine/native_fixture.rs', 'startup_smoke.rs']);
const renameOwners = new Set(['atomic_fs.rs', 'commands/download_destination.rs']);

// Keep line numbers and separate tokens even across nested comments, raw
// strings, escaped quotes and character literals. Lifetimes are not quotes.
function tokenize(source) {
  const token = /\s+|\/\/[^\n]*|\/\*|[bc]?r(#*)"[\s\S]*?"\1|[bc]?"(?:\\[\s\S]|[^"\\])*"|b?'(?:[^'\\\n]|\\(?:x[\da-fA-F]{2}|u\{[\da-fA-F_]+\}|.))'|(?:r#)?[\p{ID_Continue}]+|<<|>>|./guy;
  const comments = /\/\*|\*\//g;
  const words = [];
  const lines = [];
  let line = 1;
  let match;
  while ((match = token.exec(source))) {
    const word = match[0];
    if (word === '/*') {
      comments.lastIndex = token.lastIndex;
      let depth = 1;
      while (depth) {
        const part = comments.exec(source);
        if (!part) throw new Error('unterminated comment on line ' + line);
        depth += part[0] === '/*' ? 1 : -1;
      }
      token.lastIndex = comments.lastIndex;
    } else if (!word.startsWith('//') && !/^\s/.test(word)) {
      words.push(word.replace(/^r#/, ''));
      lines.push(line);
    }
    for (let i = match.index; i < token.lastIndex; i++) {
      if (source[i] === '\n') line++;
    }
  }
  return { words, lines };
}

// Never evaluate source as JS. Unrecognized expressions require a compiler.
function arraySize(words, cursor) {
  const precedence = new Map([['<<', 1], ['>>', 1], ['+', 2], ['-', 2], ['*', 3], ['/', 3]]);
  function expression(minimum) {
    let value;
    if (words[cursor] === '(') {
      cursor++;
      value = expression(1);
      if (value === null || words[cursor++] !== ')') return null;
    } else {
      const literal = (words[cursor++] ?? '').replace(/_/g, '');
      const digits = /^(0x[\da-fA-F]+|0b[01]+|0o[0-7]+|\d+)(?:usize)?$/.exec(literal);
      if (!digits) return null;
      value = BigInt(digits[1]);
    }
    while ((precedence.get(words[cursor]) ?? 0) >= minimum) {
      const op = words[cursor++];
      const next = expression(precedence.get(op) + 1);
      if (next === null || (op === '/' && next === 0n)) return null;
      if ((op === '<<' || op === '>>') && (next < 0n || next > 127n)) return null;
      if (op === '*') value *= next;
      if (op === '/') value /= next;
      if (op === '+') value += next;
      if (op === '-') value -= next;
      if (op === '<<') value <<= next;
      if (op === '>>') value >>= next;
    }
    return value;
  }
  const size = expression(1);
  return words[cursor] === ']' ? size : null;
}

function inspect(file, source) {
  const { words, lines } = tokenize(source);
  let violations = 0;
  function report(i, message) {
    console.error(file + ':' + lines[i] + ': ' + message);
    violations++;
  }
  for (let i = 0; i < words.length; i++) {
    const word = words[i];
    if (word === 'MoveFileExW' && !renameOwners.has(file)) {
      report(i, 'MoveFileExW must stay in atomic_fs.rs or commands/download_destination.rs');
    }
    if (words[i + 1] === '!' && ['panic', 'todo', 'unimplemented'].includes(word)) {
      report(i, word + '! is forbidden in production');
    }
    if (words[i - 1] === '.' && ['lock', 'read', 'write'].includes(word) &&
        words.slice(i + 1, i + 7).join(' ') === '( ) . unwrap ( )') {
      report(i, '.' + word + '().unwrap() must handle poisoned locks');
    }
    if (word === '[' && /^0_*u8$/.test(words[i + 1]) && words[i + 2] === ';') {
      if (words[i - 2] === 'vec' && words[i - 1] === '!') continue;
      const size = arraySize(words, i + 3);
      if (size !== null && size > 65536n) report(i, 'stack array of ' + size + ' bytes exceeds 65536');
    }
  }
  return violations;
}

function main(root) {
  let count = 0;
  let violations = 0;
  function visit(prefix) {
    for (const entry of fs.readdirSync(path.join(root, prefix), { withFileTypes: true })) {
      const file = prefix + entry.name;
      if (entry.isSymbolicLink()) throw new Error('cannot verify symlink ' + file);
      if (entry.isDirectory() && file !== 'native_e2e') visit(file + '/');
      if (entry.isFile() && file.endsWith('.rs') && !fixtures.has(file)) {
        count++;
        violations += inspect(file, fs.readFileSync(path.join(root, file), 'utf8'));
      }
    }
  }
  visit('');
  if (!count) throw new Error('no production Rust files in ' + root);
  console.log('[rust-hygiene] Checked ' + count + ' production files, ' + violations + ' violations.');
  if (violations) process.exitCode = 1;
}

try {
  if (process.argv.length > 3) throw new Error('Usage: node scripts/check-rust-hygiene.cjs [source-root]');
  main(process.argv[2] ?? path.resolve(__dirname, '../app/src-tauri/src'));
} catch (error) {
  console.error('[rust-hygiene]', error.message);
  process.exitCode = 1;
}
