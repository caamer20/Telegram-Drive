// Static publication guard: Android project and source files stay local.
//
// Inspects every tracked file and every commit that a push would publish.
// Only compiled Android binaries are published, as assets of the separate
// Android release, never as repository content. See AGENTS.md.
//
// Usage: node scripts/check-android-publication.cjs [--repo DIR] [--staged | --range BASE..TIP | --tracked-only | --pre-push REMOTE] [--strict]
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const args = process.argv.slice(2);
function option(name) {
  const index = args.indexOf(name);
  return index === -1 ? undefined : args[index + 1];
}
const repository = path.resolve(option('--repo') || path.resolve(__dirname, '..'));
const reviewFile = option('--review-file') || path.join(repository, 'dependency-policy', 'android-publication-review.json');
const trackedOnly = args.includes('--tracked-only');
const strict = args.includes('--strict');

function git(...parameters) {
  const result = spawnSync('git', ['-C', repository, ...parameters], { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 });
  if (result.error) throw result.error;
  return result;
}
function output(...parameters) {
  const result = git(...parameters);
  if (result.status !== 0) throw new Error(result.stderr.trim() || 'Git inspection failed.');
  return result.stdout;
}
function paths(...parameters) {
  return output(...parameters).split('\0').filter(Boolean);
}

// Android project, build, source and signing material. Never publishable.
const forbidden = [
  [/^app\/src-tauri\/src\/jni_cache(?:\.rs$|\/)/i, 'private JNI cache'],
  [/^app\/scripts\/[^/]*android[^/]*$/i, 'private Android tooling'],
  [/^scripts\/generate-gradle-sbom\.cjs$/i, 'private Gradle tooling'],
  [/(^|\/)(build|settings)\.gradle(\.kts)?$/, 'Gradle build configuration'],
  [/(^|\/)gradle\.properties$/, 'Gradle properties'],
  [/(^|\/)gradlew(\.bat)?$/, 'Gradle wrapper'],
  [/(^|\/)gradle\/wrapper\//, 'Gradle wrapper'],
  [/(^|\/)\.gradle\//, 'Gradle cache'],
  [/(^|\/)local\.properties$/, 'Android SDK location'],
  [/(^|\/)keystore\.properties$/, 'signing configuration'],
  [/(^|\/)AndroidManifest\.xml$/, 'Android manifest'],
  [/(^|\/)proguard-rules\.pro$/, 'R8 configuration'],
  [/\.(kt|kts|java)$/, 'Android source'],
  [/\.(keystore|jks|p12|pfx)$/, 'signing key store'],
  [/\.(apk|aab|aar|dex)$/, 'Android binary (publish as a release asset, not repository content)'],
  [/^android\//, 'Android project folder'],
  [/^app\/(?:android-e2e|android-release)\//, 'private Android build or verification material'],
  [/^app\/src-tauri\/tauri\.android\.conf\.json$/, 'private Android platform configuration'],
  [/^\.github\/workflows\/android\.ya?ml$/, 'local-only Android build workflow'],
  [/^app\/android-overrides\//, 'Android project overrides'],
  [/^app\/src-tauri\/gen\/android\//, 'generated Android project'],
  [/^app\/src-tauri\/src-android\//, 'Android native source'],
  [/^app\/src-tauri\/icons\/android\//, 'generated Android resources'],
  [/(^|\/)src\/(androidTest|main\/(java|kotlin|res|jniLibs))\//, 'Android project layout'],
];
// Anything else that names Android needs an explicit decision.
const androidNamed = /android|gradle|(^|\/)jni|(^|\/)mobile[./]/i;

const review = fs.existsSync(reviewFile) ? JSON.parse(fs.readFileSync(reviewFile, 'utf8')) : {};
const permitted = new Set(review.permitted_shared_files || []);
const pending = new Set(review.pending_owner_review || []);

const problems = new Set();
const awaiting = new Set();
function inspectPaths(files, origin, changed) {
  for (const file of files) {
    const match = forbidden.find(([pattern]) => pattern.test(file));
    if (match) problems.add(`${file}: ${match[1]} in ${origin}`);
    else if (androidNamed.test(file) && !permitted.has(file)) {
      if (pending.has(file) && !changed && !strict) awaiting.add(file);
      else problems.add(`${file}: Android-related path without publication approval in ${origin}`);
    }
  }
}

// Path checks alone miss native/mobile changes inside shared files. Detect recognizable
// additions without printing contents. A maintainer still reviews the complete outgoing diffs.
const privateCode = /cmd_android_|android_library|android_video_upload|android-overrides|tauri\.android\.conf|(?:target_os\s*=\s*"android"|\bjni::|\bandroid\.(?:app|os|content)\.|Java_com_)/i;
// TD-025 removed the private cache. Allow only the target guard in that
// exact lib.rs transition (both full Git blob IDs), paired with deletion
// of the cache. No other additions or later edits get this exception.
const cacheRemoval = 'index 7222fabe67a18d0cbf0afce1b650d348c27a076f..d4a7146cbf0e57ab824ca83353670b88c6be8196 100644';
// A reviewed no-ff merge also shows the public base to final aggregate edge.
// Its IDs alone never authorize it. The original transition must be in this
// same outgoing ancestry, and the merge may introduce no tree changes.
const aggregateRemoval = 'index a4ccd92b00ab48e29e21d594ec1d16ddd05b5f2f..d4a7146cbf0e57ab824ca83353670b88c6be8196 100644';
function inspectDelta(diff, origin, proveMerge = () => false) {
  let paired = false;
  let originalEdge = false;
  const options = [...diff, '--no-renames', '--diff-filter=ACMT'];
  inspectPaths(paths(...options, '--name-only', '-z', '--'), origin, true);
  const patch = output(...options, '--no-ext-diff', '--no-textconv', '--full-index', '--unified=0', '--',
    'app/src', 'app/src-tauri', 'app/scripts', 'app/tests', 'app/vite.config.ts', 'app/package.json', '.github/workflows');
  let file = '';
  let removingCache = false;
  let inHunk = false;
  for (const line of patch.split('\n')) {
    if (line.startsWith('diff --git ')) {
      file = '';
      inHunk = false;
      removingCache = false;
    } else if (!inHunk && (line === cacheRemoval || (line === aggregateRemoval && proveMerge()))) {
      originalEdge = line === cacheRemoval;
      removingCache = paths(...diff, '--no-renames', '--diff-filter=D', '--name-only', '-z',
        '--', 'app/src-tauri/src/jni_cache.rs').includes('app/src-tauri/src/jni_cache.rs');
    } else if (!inHunk && line.startsWith('+++ ')) {
      file = line.slice(4).replace(/^b\//, '');
    } else if (line.startsWith('@@ ')) {
      inHunk = true;
    } else if (file && line.startsWith('+') && privateCode.test(line)) {
      if (removingCache && file === 'app/src-tauri/src/lib.rs' && line === '+#[cfg(target_os = "android")]') {
        paired = originalEdge;
        continue;
      }
      problems.add(`${file}: added Android implementation in ${origin}`);
    }
  }
  return paired;
}

function commitId(ref) {
  return output('rev-parse', '--verify', '--end-of-options', ref + '^{commit}').trim();
}
const inspected = new Set();
function inspectCommits(revisions) {
  const commits = output('rev-list', '--reverse', '--topo-order', '--parents', ...revisions, '--').trim().split('\n').filter(Boolean);
  const removals = new Set();
  for (const row of commits) {
    const [commit, ...parents] = row.split(' ');
    inspected.add(commit);
    const origin = commit.slice(0, 12);
    // Never combine parents. A deletion on another edge proves nothing.
    if (!parents.length) inspectDelta(['diff-tree', '--no-commit-id', '--root', '-r', commit], origin);
    for (const parent of parents) {
      const proveMerge = () => parents.length === 2 && parent === parents[0]
        && git('merge-base', '--is-ancestor', parent, parents[1]).status === 0
        && output('rev-parse', commit + '^{tree}') === output('rev-parse', parents[1] + '^{tree}')
        && output('rev-list', parent + '..' + parents[1], '--').split('\n').some(id => removals.has(id));
      const paired = inspectDelta(['diff-tree', '--no-commit-id', '-r', parent, commit], origin, proveMerge);
      if (paired && parents.length === 1) removals.add(commit);
    }
  }
}

function inspectTip(commit) {
  inspectPaths(paths('ls-tree', '-r', '-z', '--name-only', commit), 'candidate tree', false);
}
function checkPush(remote) {
  if (!remote || !/^[\w./-]+$/.test(remote) || remote.startsWith('-')) throw new Error('Expected a named Git remote.');
  const updates = fs.readFileSync(0, 'utf8').trim();
  for (const update of updates ? updates.split('\n') : []) {
    const fields = update.split(/\s+/);
    if (fields.length !== 4) throw new Error('Invalid Git pre-push update.');
    const [, local, , previous] = fields;
    if (!/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(local) || !/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(previous)) throw new Error('Expected Git object IDs.');
    if (/^0+$/.test(local)) continue;
    const tip = commitId(local);
    inspectTip(tip);
    inspectCommits(/^0+$/.test(previous) ? [tip, '--not', '--remotes=' + remote] : [commitId(previous) + '..' + tip]);
  }
}

try {
  if (args.includes('--staged')) {
    inspectDelta(['diff', '--cached'], 'staged changes');
  } else if (args.includes('--pre-push')) {
    checkPush(option('--pre-push'));
  } else {
    inspectPaths(paths('ls-files', '-z'), 'tracked index', false);
    if (!trackedOnly) {
      let range = option('--range');
      if (!range) {
        const upstream = git('rev-parse', '--abbrev-ref', '--symbolic-full-name', '@{upstream}');
        if (upstream.status === 0) range = upstream.stdout.trim() + '..HEAD';
        else if (git('rev-parse', '--verify', '--quiet', 'origin/main').status === 0) range = 'origin/main..HEAD';
      }
      if (range) {
        const refs = /^([^.]\S*?)\.\.([^.].*)$/.exec(range);
        if (!refs) throw new Error('Expected a two-dot BASE..TIP commit range.');
        const tip = commitId(refs[2]);
        inspectTip(tip);
        inspectCommits([commitId(refs[1]) + '..' + tip]);
      } else inspectCommits([commitId('HEAD')]);
    }
  }
  if (awaiting.size) console.warn(`[android-publication] ${awaiting.size} unchanged historical paths await owner review. See dependency-policy/android-publication-review.json.`);
  if (problems.size) {
    for (const problem of problems) console.error('[android-publication] ' + problem);
    process.exitCode = 1;
  } else {
    console.log(`[android-publication] Checks passed (${inspected.size} outgoing commits inspected). Review all shared-file diffs before a push.`);
  }
} catch (error) {
  console.error('[android-publication] Unable to verify publication inputs: ' + error.message);
  process.exitCode = 2;
}
