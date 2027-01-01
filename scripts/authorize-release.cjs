#!/usr/bin/env node
// A read-only common release gate. Approval is specific to the tag, commit and tree.
const fs = require('node:fs');
const { execFileSync } = require('node:child_process');
const { verify } = require('./release-tag-policy.cjs');
function requireTrue(condition, message) { if (!condition) throw new Error(message); }
function git(...args) { return execFileSync('git', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim(); }
try {
  let environmentFile;
  if (process.argv.length > 2) {
    requireTrue(process.argv.length === 4 && process.argv[2] === '--environment-file' && process.env.GITHUB_ACTIONS !== 'true', 'Fixture environment data is local-only.');
    environmentFile = process.argv[3];
  }
  const env = process.env;
  requireTrue(env.GITHUB_REPOSITORY === 'caamer20/Telegram-Drive' && env.GITHUB_REPOSITORY_PRIVATE === 'false', 'Release requires reviewed public source.');
  requireTrue(env.RELEASE_HOLD === 'lifted', 'Release hold is active or has no explicit owner disposition.');
  requireTrue(env.GITHUB_REF_TYPE === 'tag' && env.GITHUB_REF_PROTECTED === 'true', 'Release requires a protected version tag.');
  const tag = env.GITHUB_REF_NAME;
  const sha = git('rev-parse', 'HEAD');
  const tree = git('rev-parse', 'HEAD^{tree}');
  git('diff', '--quiet');
  git('diff', '--cached', '--quiet');
  requireTrue(sha === env.GITHUB_SHA && sha === env.RELEASE_APPROVED_SHA && tree === env.RELEASE_APPROVED_TREE && tag === env.RELEASE_APPROVED_TAG, 'Owner approval does not match the exact release source.');
  requireTrue(git('rev-parse', '--verify', 'refs/tags/' + tag + '^{commit}') === sha, 'Tag does not resolve to the approved commit.');
  git('merge-base', '--is-ancestor', sha, 'refs/remotes/origin/main');
  verify({ tag, appRoot: 'app', changelog: 'CHANGELOG.md', requireFinalStableNotes: true });
  const environment = JSON.parse(environmentFile ? fs.readFileSync(environmentFile, 'utf8') : execFileSync('gh', ['api', '--hostname', 'github.com', 'repos/caamer20/Telegram-Drive/environments/desktop-release-approval'], { encoding: 'utf8', timeout: 30000, stdio: ['ignore', 'pipe', 'pipe'] }));
  requireTrue(environment.name === 'desktop-release-approval' && environment.protection_rules?.some(rule => rule.type === 'required_reviewers' && rule.reviewers?.length > 0) && environment.deployment_branch_policy?.custom_branch_policies === true, 'The release approval environment needs actual reviewers and selected tag restrictions.');
  console.log('[release-authorization] Exact tag, source, lifted hold and protected approval environment verified.');
} catch (error) {
  console.error('[release-authorization] ' + (error.message?.startsWith('Command failed:') ? 'Source ancestry or environment verification failed.' : error.message));
  process.exitCode = 1;
}
