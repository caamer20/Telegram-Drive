# Desktop 5.0.0 installed acceptance

**HOLD · Unreleased · Target date 1 January 2027**

The target date does not authorize a tag or publication. Prepare every desktop platform. Checks performed on Mac or Linux can verify Windows package rules and updater metadata. They cannot establish Windows installation or runtime behavior. The existing release workflow and stable updater require the complete platform inventory. Keep the stable channel unchanged until the required approvals and checks are complete.

## Evidence available on 28 December 2026

The local candidate was based on [4.7.2](https://github.com/caamer20/Telegram-Drive/tree/1326a3edc9d9098b4505df1f350c226cc32f06dd). These results describe that rehearsal. Repeat the relevant checks on the final source and packages.

| Local check | Observed result | Still open |
| --- | --- | --- |
| [Host suites](../TESTING.md) on Intel macOS | 1,091 passes and zero failures. Four Windows-only checks were skipped. | Final candidate CI, installed packages and live providers |
| Direct upgrades from 4.6.0, 4.7.0 and 4.7.2 | Disposable profiles retained vaults, interrupted work and activation. The browser upgrades preserved all 77 existing settings. | In-place updates with the actual OS credential store and encrypted settings sync |
| Layout and navigation | Chromium and WebKit exercised all 24 supported languages. The 180-visit runs released the tracked panels after idle. | Installed accessibility and visible-window memory use. The hidden Mac WebView showed increased memory use during repeated navigation. |
| Packaging | Unsigned Intel and Apple silicon Mac packages were inspected. The debug Mac bundle excluded both native test helpers. | Signed installer, updater, launch, upgrade and provenance checks |

## Installed package matrix

Each cell starts **UNRUN**. Windows installation and launch require a Windows environment and remain unverified. Record a result only against the exact package tested. Record the operator, date, OS and architecture, WebView version, starting version, commit, tree, artifact name, SHA-256, signing identity, provenance and sanitized evidence for each run. Repeat affected checks if the artifact or identity changes.

| Package | Fresh install | From 4.6.0 | From 4.7.0 | From 4.7.2 | Offline restart and reconnect |
| --- | --- | --- | --- | --- | --- |
| macOS Apple silicon DMG | UNRUN | UNRUN | UNRUN | UNRUN | UNRUN |
| macOS Intel DMG | UNRUN | UNRUN | UNRUN | UNRUN | UNRUN |
| Linux x64 AppImage | UNRUN | UNRUN | UNRUN | UNRUN | UNRUN |
| Linux x64 DEB | UNRUN | UNRUN | UNRUN | UNRUN | UNRUN |
| Linux x64 RPM | UNRUN | UNRUN | UNRUN | UNRUN | UNRUN |
| Linux x64 Arch | UNRUN | UNRUN | UNRUN | UNRUN | UNRUN |
| Windows x64 NSIS | UNRUN | UNRUN | UNRUN | UNRUN | UNRUN |

Use a disposable OS account or VM for each independent path. Keep the same OS identity and populated profile through each upgrade. Retain independent backups and the original working installation. Keep credentials, recovery codes, QR data, filenames and user paths out of the record. Obtain separate authorization for live services and payment tests.

- [ ] On each Mac architecture, verify native launch, Gatekeeper, the signature and notarization ticket, Keychain continuity and the updater archive.
- [ ] Follow the [Linux packaging guide](LINUX_PACKAGING.md) for dependencies, launch, rendering, desktop integration, Secret Service and update ownership. Confirm pacman controls Arch upgrades.
- [ ] Compare fresh install, manual upgrade and the supported in-app update path. Verify the release notice once, then restart offline and reconnect. If a release candidate was installed, rehearse the same-version final installation separately.

## Existing profiles and data

- [ ] Repeat the applicable [4.7.2 compatibility checks](RELEASE_ACCEPTANCE_4.7.2.md#desktop-compatibility) on each package in scope. Verify QR and phone sign-in, two-step verification and restored sessions. Switch accounts during listings, searches, playback and transfers with matching folder and message numbers. Reject stale results and actions.
- [ ] Check Saved Messages, channel folders, links, favorites, collections, grid and list views. Verify that loading, incomplete and failed listings stay distinct from empty folders. After an upload, refresh and confirm a single matching message and file.
- [ ] Compare the original settings, custom themes, bandwidth limits, proxy and opt-ins after upgrade. Cancel a layout edit, reset only the layout and retry a failed save. On authorized test devices, check a declined restore, a failed restore and an encrypted settings transfer. Only the 39 portable preferences may transfer. The other 38 existing fields and local layout settings stay with the recipient.
- [ ] Verify ordinary and protected transfers, strict ordering, Telegram waits, interrupted multipart resume, cancellation and retries. Confirm the expected byte counts and one publication. Check the [vault recovery drill](ENCRYPTION_RECOVERY_DRILL.md), [offline exports](VERIFIED_FILE_EXPORTS.md), sync conflicts, local sharing, REST, WebDAV and the CLI. Preserve the originals throughout.

## Eight-upgrade walkthrough

Repeat with Classic and a customized layout. Check keyboard focus, screen readers, light and dark themes, reduced motion, zoom, long labels and both writing directions at 1000 × 700.

1. Hide Expanded and Compact with the divider. Restore each with the edge grip. Cycle all three modes with Cmd+B on macOS or Ctrl+B on Linux. Restart in Hidden and check that the width and current visible preference return.
2. Keep Recents as the initial default. Choose Home, arrange its sections, restart and return to the original file selection.
3. Preview and edit a smart folder. Reopen a relative-date rule and check that unavailable sources are identified.
4. Open a captioned video from Gallery, leave the preview and verify selection, playback position and return focus.
5. Open Notifications, review a failed transfer and verify that clearing one reviewed entry preserves unrelated history.
6. Compare measured local storage with indexed estimates. Cancel cleanup and verify that every selected file remains.
7. Open Commands with Cmd+K or Ctrl+K, find an existing setting and verify that an active dialog retains keyboard control.
8. Use contextual Help, return to the same setting and replay the tour. Preserve unfinished drafts and earlier onboarding choices.

Repeat the [large-library measurements](LARGE_LIBRARY_MEASUREMENTS.md) and compare 4.7.2 with the visible installed candidate. Record memory at startup, after 60 and 180 visits and after idle. Track renderer and host separately. Investigate sustained growth with normal motion and Performance Mode before sign-off.

## Lifetime activation and sponsors

- [ ] Check the [supporter contract](../SUPPORTER_LICENSE_INVARIANTS.md) against the release service origin, public key, terms, $5.00 USD one-time price and three-device allowance. Preserve the existing activation, pending receipt, recovery path and credential identifiers. Verify restart, offline grace, refresh on reconnect and restoration without repurchase.
- [ ] Follow the [service verification steps](../SUPPORTER_SERVICE.md#operational-checks) with approved sandbox identities. Verify the existing checkout, recovery, fourth-device refusal and refund behavior. Keep backup health independent of checkout, activation and ad removal.
- [ ] Follow [sponsor acceptance](SPONSOR_ACCEPTANCE.md). Verify no sponsor while loading, active or in offline grace. Confirm the eligible free profile retains all features, placement, dismissal and the 15-minute return interval across navigation and transfer dock changes. Verify that pending checkout and previously activated profiles see the license action without a new purchase prompt.

## Release decision

- [ ] Record the exact final source and package results, open issues, reviewer and owner decision. Check [release authorization](RELEASE_AUTHORIZATION.md), the [signing policy](CODE_SIGNING.md), required CI, checksums, attestations, software bills of materials and the complete updater inventory. Verify download links and both updater endpoints after an authorized publication.
- [ ] Keep any unresolved regression on hold. Follow the [incident runbook](INCIDENT_AND_RELEASE_RECOVERY.md) and preserve profiles, transfer queues, vaults and activation during recovery. Avoid downgrading a profile with unresolved work.
