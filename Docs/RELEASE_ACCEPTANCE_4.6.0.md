# Desktop 4.6.0 installed acceptance

All rows start **UNRUN**. CI, Chromium, simulated Telegram and PayPal, and local builds do not fill in these rows. The [older checklist](RELEASE_ACCEPTANCE.md) records the 4.0.0 decision only. Android and Google TV have a separate binary distribution and device process.

Use disposable profiles, test files and an existing authorized supporter activation. Back up the prior installation privately. Never require another purchase to test an upgrade. Obtain owner authorization before live-service work, PayPal sandbox payments or public release actions.

For every result record the date, operator, source revision, exact version and tag, OS and architecture, WebView/runtime, artifact filename, SHA-256, signature status, provenance and sanitized evidence. Mark missing coverage **UNRUN**. Recheck the affected rows if the bytes or signing identity change.

| Target | Fresh install | Upgrade from published 4.2.1 | Offline restart and reconnect | Platform boundary |
| --- | --- | --- | --- | --- |
| Windows x64 | UNRUN | UNRUN | UNRUN | NSIS, WebView2, VC++ runtime, Credential Manager and publisher prompt |
| macOS Apple Silicon | UNRUN | UNRUN | UNRUN | Native DMG, Gatekeeper, Keychain prompts and WKWebView |
| macOS Intel | UNRUN | UNRUN | UNRUN | Intel DMG on Intel hardware, Gatekeeper, Keychain and WKWebView |
| Linux x64 AppImage | UNRUN | UNRUN | UNRUN | WebKitGTK, Secret Service, rendering and updater |
| Debian and RPM | UNRUN | UNRUN | UNRUN | Test each package separately, including dependencies, launch and upgrade path |
| Arch x64 | UNRUN | UNRUN | UNRUN | pacman ownership, upgrade and no in-app replacement |

## Evidence per target

- [ ] Compare the installer hash with the same release's checksum file. Verify provenance using `gh attestation verify ARTIFACT --repo caamer20/Telegram-Drive`. Check updater signatures and expected OS signing status against the [code signing policy](CODE_SIGNING.md). A signature mismatch stops acceptance.
- [ ] Start with a populated 4.2.1 profile. Retain account identity, settings, session, vault, interrupted jobs and lifetime activation across upgrade. Restart offline and confirm ad suppression during loading and offline grace. Reconnect and refresh without repurchase. Exercise recovery and the three-device limit separately under the [supporter contract](../SUPPORTER_LICENSE_INVARIANTS.md).
- [ ] Verify phone and QR sign-in with two-factor retry, remote sign-out and secure-store denial. Switch A → B → A while previews, protected streams, searches, uploads and listings are pending. No stale files, names, tokens, queued actions or plaintext may cross accounts. Verify lock revocation and existing TDENC2 recovery with independent copies.
- [ ] Upload a known 2.3 GB file manually as TDMP1, interrupt, resume and compare downloaded SHA-256. Seek across a part boundary. Confirm missing or changed slices prevent publishing a partial result. Verify Folder Sync still skips oversized files and pauses mass deletions. Exercise a sync conflict, pending receipt restart and a second idle pass.
- [ ] Verify WebDAV protected reads are off after upgrade. Opt in, read an eligible unlocked document, deny writes, lock during a range read, and confirm access stops. Inspect any copies retained by the test client. Confirm multipart reads are refused.
- [ ] Open a direct and adaptive video, reject stream startup, retry, navigate by keyboard and exit. Check focus return, native codec behavior and playback after reconnect. Exercise account and vault changes while starting a stream.
- [ ] For a separately authorized RC, verify the RC stays off latest and document the explicit RC-to-stable install route when both carry the same numeric version. Verify the primary and Pages manifests agree with the final published stable inventory.

Keep sensitive details private. Report failures to the [incident owner](INCIDENT_AND_RELEASE_RECOVERY.md) with the failed step and sanitized evidence. Preserve originals. A failed migration may need a higher-version fix. Never assume that a prior binary can read newer data. Test evidence by itself does not authorize a tag, deployment or release.
