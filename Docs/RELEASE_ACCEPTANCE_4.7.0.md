# Desktop 4.7.0 installed acceptance

Every installed check starts **UNRUN**. Keep the [4.6.0 record](RELEASE_ACCEPTANCE_4.6.0.md) and the [Issue #263 development evidence](ISSUE_263_VERIFICATION.md) separate. Automated journeys, cross-compilation and inspection of unsigned debug packages cannot establish an installed result.

Use disposable profiles, independent backups and known test files. Preserve the working installation, original vault, recovery material and account data. Obtain owner authorization for live-service or payment exercises. Never require a second purchase. Record the date, operator, exact commit and tree, version, artifact, SHA-256, signature and provenance, OS, architecture, WebView, result and sanitized evidence. Repeat affected rows whenever the bytes or signing identity change.

| Target | Fresh install | Populated 4.6.0 upgrade | 4.2.1 upgrade | Offline restart and reconnect | Platform checks |
| --- | --- | --- | --- | --- | --- |
| Windows x64 | UNRUN | UNRUN | UNRUN | UNRUN | MSVC NSIS installer, bundled VC++ runtime, WebView2, Credential Manager, publisher prompt |
| macOS Apple silicon | UNRUN | UNRUN | UNRUN | UNRUN | Native DMG, Gatekeeper, WKWebView, Keychain |
| macOS Intel | UNRUN | UNRUN | UNRUN | UNRUN | Intel DMG on Intel hardware, Gatekeeper, WKWebView, Keychain |
| Linux x64 AppImage | UNRUN | UNRUN | UNRUN | UNRUN | WebKitGTK, Secret Service, rendering, updater |
| Linux x64 DEB | UNRUN | UNRUN | UNRUN | UNRUN | Dependencies, launch, upgrade and desktop integration |
| Linux x64 RPM | UNRUN | UNRUN | UNRUN | UNRUN | Dependencies, launch, upgrade and desktop integration |
| Linux x64 Arch | UNRUN | UNRUN | UNRUN | UNRUN | pacman ownership and upgrade, no in-app replacement |

## Checks on every target

- [ ] Verify the artifact against the checksum file, repository attestation, [signing policy](CODE_SIGNING.md) and updater signature where applicable. Stop on a mismatch. Validate the installed version and the identity of the application opening the profile.
- [ ] Check existing accounts, sessions, settings, collections, saved searches, files, vaults and transfer queues. Exercise phone and QR sign-in, two-factor retry, remote sign-out and denied secure storage. Switch A → B → A during a search, listing, preview, protected stream and transfer. Check for leaked names, content or actions.
- [ ] Confirm existing lifetime activation, no sponsor display during loading or offline grace, refresh after reconnect and recovery without repurchase. Preserve the three-device allowance and full free functionality. Verify the configured release public key, service health, terms and $5.00 USD price under the [supporter contract](../SUPPORTER_LICENSE_INVARIANTS.md).
- [ ] Compare files protected by two independent vaults created with the same password. Check locked, verifying, mismatched, verified and damaged files. Try a separate file passphrase and both ways of opening a dual-mode file. Compare downloaded bytes against independent originals.
- [ ] Try a protected-to-plain replacement while choosing a destination for one file and for a batch. Change a document after queueing. Lock or switch accounts during transfer. The changed item must not overwrite the destination. Confirm ordinary downloads, valid batch items and collision choices still work.
- [ ] Follow the [recovery drill](ENCRYPTION_RECOVERY_DRILL.md) using copies. Interrupt recovery in a private, unsynced destination and retry there. Verify cleanup and refusal to overwrite unrelated files. Remove a local group and verify the folders and messages survive restart. Cancel the separate channel deletion prompt.
- [ ] Check pause, restart, network loss, sleep, reconnect and the [Windows disconnect case](https://github.com/caamer20/Telegram-Drive/issues/251) where applicable. Verify ordinary and strict order, no duplicate publication, and a single charge for confirmed bytes. Distinguish committed usage, temporary reservations, local Monday reset and Telegram waits. Use controlled replies for long waits. Never try to provoke a live limit.
- [ ] Transfer a known 2.3 GB TDMP1 file, interrupt and resume it, compare SHA-256, seek across a boundary and reject missing or changed parts. Exercise Folder Sync conflicts, pending receipts, mass deletion protection, oversized file skipping, exclusion of recovery staging and a second idle pass.
- [ ] Exercise direct and adaptive playback, failure and retry, keyboard navigation, focus return and reconnection. Verify the protected WebDAV default on a fresh profile, retention of the user's prior opt-in, eligible read-only access, revocation on lock and refusal of multipart reads. Check REST and CLI transfers.
- [ ] Verify an independently authorized RC stays off latest. Confirm the RC-to-stable route when numeric versions match. Check the final stable updater inventory against the primary and Pages manifests.

**Hold downgrades while any wait or unresolved download remains.** An older reader can lose the selected document on rewrite or miss an independent wait. Keep the original profile, queue, receipts and vault intact. Follow the [incident runbook](INCIDENT_AND_RELEASE_RECOVERY.md) and prefer a reviewed forward fix. Keep personal data out of public reports.

The [release authorization requirements](RELEASE_AUTHORIZATION.md) apply separately to a tag, a prerelease and a stable release. These checks do not authorize publication.
