# Contributing to Telegram Drive

Read [AGENTS.md](AGENTS.md) before making changes. Use [Discussions](https://github.com/caamer20/Telegram-Drive/discussions) for questions. For a vulnerability or suspected credential exposure, follow [SECURITY.md](SECURITY.md) to arrange private disclosure. Keep credentials, personal data and recovery material out of issues, patches and logs.

## Set up a desktop checkout

Start from a verified public desktop baseline in an isolated checkout without the private Android project or its platform configuration. Never copy a mixed development index. Android sources, build files, tests and signing material stay local. Only compiled Android binaries may be published as separate Android release assets.

Use Node 22.20 or newer on the 22.x line and the pinned Rust 1.93.1 toolchain with Clippy and rustfmt. Install the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/), FFmpeg and OpenSSL. Run commands from the desktop checkout so Cargo reads the SQLite FTS5 settings.

```sh
npm ci --prefix app
npm ci --prefix supporter-service
cd app
npx playwright install chromium
cd ..
```

## Protect existing users

- Add a failing end-to-end journey before fixing a behavioral bug. Exercise the browser, native process, local Worker and D1, or device boundary. Do not add unit suites or inline Rust tests. Preserve static checks, bundle budgets and platform builds.
- Preserve account isolation, transfer behavior and recovery. Keep the [TDENC2 wire format](Docs/TDENC2_FORMAT.md) frozen.
- Before changing payments, entitlements, ads, release configuration, secure storage or the Worker, read the [supporter invariants](SUPPORTER_LICENSE_INVARIANTS.md) and [service guide](SUPPORTER_SERVICE.md). One verified $5.00 USD payment grants lifetime ad removal on up to three active devices. Preserve offline grace, recovery and activation across updates. Never ask an existing purchaser to pay again, restrict free features or tie entitlement to backup health.
- Changes to the supporter contract require owner approval and a reviewed migration plan. Never make live payments, deploy, change production D1, revoke entitlements or rotate signing keys without explicit owner authorization.

## Verify the change

See [TESTING.md](TESTING.md) for prerequisites and individual suites. On headless Linux, install Xvfb and xauth and prefix a standalone native test command with `xvfb-run -a`.

```sh
node scripts/check-test-policy.cjs
node scripts/check-app-security.cjs
node scripts/check-workflow-pins.cjs
node scripts/check-rust-formatting.cjs
node scripts/check-android-publication.cjs --tracked-only
npm run i18n:check --prefix app
npm run build:verify --prefix app
npm run check --prefix supporter-service
cargo fmt --manifest-path app/src-tauri/Cargo.toml --all -- --check
cargo clippy --locked --manifest-path app/src-tauri/Cargo.toml --features native-e2e --lib --all-targets -- -D warnings
node scripts/run-e2e.cjs
```

The host runner stops at the first failure. To run a suite separately, use the relevant command below.

```sh
npm run test:e2e --prefix app
cargo test --locked --manifest-path app/src-tauri/Cargo.toml --features native-e2e --test native_e2e
npm run test:e2e --prefix supporter-service
node --test scripts/e2e/supporter-token.e2e.mjs
```

For supporter changes, also run `npx wrangler deploy --dry-run` from `supporter-service/`. Report actual results, simulated boundaries and unrun checks in the pull request. Installed-app, device and PayPal sandbox acceptance remain separate [release requirements](Docs/RELEASE_ACCEPTANCE.md).

## Review what leaves your checkout

Before each commit, review the staged diff and run `node scripts/check-android-publication.cjs --staged`. Before pushing, refresh the destination's remote-tracking refs. Replace `BASE` and `TIP` below with the actual public base and candidate. Read every outgoing patch, including shared files and merge changes.

```sh
git log -p -m --no-renames BASE..TIP
node scripts/check-android-publication.cjs --range BASE..TIP
```

Historical paths awaiting owner review have no approval for new changes. Only the owner may change publication policy.
