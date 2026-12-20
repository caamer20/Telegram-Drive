# Issue 263 verification

**Local desktop work, 19 December 2026.** The public baseline is [v4.6.0](https://github.com/caamer20/Telegram-Drive/tree/e73f676f09a9e8ad6c406050ecdedb63770557d5) at `e73f676f09a9e8ad6c406050ecdedb63770557d5`. The changes were prepared in an isolated checkout on Intel macOS 15.7.9. No release, installation over an existing profile, or live service changes were performed.

**Scope of this record.** The results and hashes below describe the Issue #263 development builds before the desktop version changed to 4.7.0. They do not identify the 4.7.0 packages or establish installed upgrade acceptance. The subsequent desktop changes preserve the public baseline’s platform-specific publication behavior and reject a protected selection that becomes plain while the save dialog is open.

## What the evidence establishes

The two symptoms in [issue 263](https://github.com/caamer20/Telegram-Drive/issues/263) require separate confirmation. An open vault could give the wrong access indication for an encrypted file. A wait from Telegram could be missed, shortened or forgotten. The reporter's original upload response and original key material are unavailable. This work cannot establish a universal transfer threshold, the state of the reporter's messages, or whether their particular files are recoverable. See the [safe recovery and transfer guide](TRANSFER_AND_VAULT_TROUBLESHOOTING.md).

All regression evidence below uses synthetic accounts, disposable stores and controlled remote replies. Native tests exercise application processes, SQLite, disk writes, HTTP or a WebView. Browser tests use the mounted application with controlled desktop IPC. The local Worker tests use a disposable D1 database and simulated PayPal responses.

| Boundary | Failure reproduced before the relevant fix | Evidence after the fix |
| --- | --- | --- |
| Ordinary encrypted files | A new vault made with the old password could give a green badge. Metadata errors and delayed probes were ambiguous. | A 220-file folder with two independent vaults exposes only verified names. A delayed probe preserves the per-file and per-scan bounds. Unsupported, mismatched and unreadable metadata states receive distinct guidance. |
| Downloads | A late lock could overwrite an existing destination. A queued selection could accept a plaintext replacement or another authentic file in the same vault. | The download compares the selected document, protection and header, checks revocation at publication and preserves existing bytes on failure. Damaged bodies and changed accounts are rejected. |
| Credentials | Numeric handles lost precision in JavaScript. Stale prompts and absent alternate credentials left downloads stuck. | A hidden native WebView used full-width handles for a production queued upload and direct download. The encrypted part sink supplied the same posted bytes to the controlled download. The original 10,485,791 bytes matched. Separate checks cover malformed and reused input, batch credentials and alternate credential selection. |
| Recovery and deletion | A local group removal was ambiguous. A pending recovery confirmation could survive a vault change. | Group removal preserves unassigned folders and files across restart. Channel deletion requires a separate named confirmation. Recovery checks include old and current bundles, wrong credentials, a truncated encrypted document, refusal to overwrite, and a late verification after replacement. |
| Interrupted recovery | A killed process left plaintext behind after retry. Replacing the staged file could publish unrelated bytes. An intermediate fix still accepted an in-place edit and let Folder Sync see an interrupted restore. | Signed-out recovery uses the export journal in a separate namespace. The process-death checks cover both sides of publication. The final file must still have its original identity and match the authenticated bytes. Full and incremental Folder Sync must ignore the entire staging directory. |
| Media and sync | Hidden metadata could remain stale. An inaccessible envelope could be remembered as having no sync path. | Browser playback of a synthetic MP4 after unlock supports seeking and closes on auto-lock. Sync ignores the ambiguous v1 absence hints. Incomplete scans cannot produce a reconciliation plan. |
| Wait scope | Shortened long waits, premature retries and a shorter first reply could lose a later restriction. | A 99,999-second response survives profile changes. Both sides of the deadline are checked with a controlled clock. Concurrent 610- and 950-second responses keep the longer wait. Network retry, account, media direction and chat scope are distinct. |
| Publication and charging | An explicit refusal could be charged. A lost acknowledgement could be replayed. Interruption after acceptance could lose the charge. | Multipart refusal, cancellation and process termination preserve one charge for an accepted payload. REST and WebDAV do not automatically resend an unconfirmed publication. |
| Cross-feature recovery | Retry state could disappear when a sibling job was cleared. An expired credential could be reported as a permanent failure. | With a valid checkpoint the combined journey retained the confirmed prefix and publication ID across restart and account changes. Each run verified one encrypted publication, one charge and byte-identical reads with either credential. |
| Privacy and feedback | A network retry could be attributed to Telegram, a private notification could include a filename, and temporary reservations were counted as committed usage. | Protected notification names stay hidden with ordinary filename display enabled. The diagnostic preview allowlists reason codes and effective retry times. Weekly committed usage, reservations, remaining balance, Monday reset and unreadable accounting have separate presentations. |

### Protected transfers across restarts

The native suite ran the protected upload in ordinary and strict order from the first part. A third run turned on strict order during the wait. A separate 1,048,593-byte download matched the original before the upload deadline. The second account could complete its own upload. Its queue, Activity and startup views contained no files from the first account, and attempts to resume or retry the first account's upload were rejected.

On returning to the original account, the upload required a fresh credential. In ordinary order the following upload could proceed. In strict order it stayed pending. In a fourth run, the simulated Telegram service discarded a confirmed part during shutdown and refused the resumed publication. The app restarted with a new remote file ID and envelope while preserving the queued publication ID. Only the accepted payload was charged.

A separate storage check kept the source unchanged and aged a persisted upload record. It remained eligible at 11 hours. At 12 hours and one second the app discarded it, created a fresh envelope and produced a byte-identical file. All eight focused journeys passed. The final architecture review found no remaining material issue in these changes. The combined transfer journeys run on Unix hosts.

## Compatibility and rollback

The original v4.6.0 child-process binary and the updated reader each ran on copies of a synthetic profile. The fixture included an active transfer, a manual pause, a legacy cooldown, a pending publication and a matching 4,096-byte accounting receipt. The receipt was seeded in the established on-disk format. A separate copy of the public historical recovery bundle was retained and verified.

The original control, upgrade and older-reader rollback kept queue order, original protection, publication identity, deadline, charge and vault bytes. The interrupted active job became paused for review. Each reader produced the same 1,048,593-byte output with SHA-256 `f4bf9b8dec6e3e28b2ec33266145d244fe97a6bce1ec054ace053bab67d2ef9a`. Historical TDENC2 test vectors were unchanged.

In the reverse direction, the candidate queued a paused protected download and two uploads. Simulated responses established separate chat and upload deadlines. Both uploads displayed the later applicable restriction while the journal kept both expiries. The earlier reader opened a disposable copy without changing the rows. After a simulated connection failure made it rewrite the download, both deadlines, publication IDs and protection mode remained, but the selected document identity was gone. The same rewrite by the candidate retained the identity. Neither older-reader check sent a request to Telegram.

**Hold downgrades while any wait or unresolved download remains.** v4.6.0 cannot enforce independent scoped deadlines or preserve the selected document on a rewritten download. Preserve the original profile and use a reviewed forward fix. Never clear the queue, vault or accounting files to make a downgrade work.

### Recovery limits

An abrupt stop may leave temporary plaintext in the private destination until the next authenticated attempt in the same folder with the same application data. Recovery checks the journal, marker and file identities. Foreign replacements and files moved by the owner are left alone. A filesystem that cannot provide stable identities cannot support this cleanup safely. Choose a private, unsynced local destination. These checks do not guarantee removal of copies on external backup services.

## Verification record

See [testing instructions](../TESTING.md) for the host runner and prerequisites. The initial browser pass had one Spanish sign-in failure while the shared provider was being edited. The isolated retry and subsequent complete browser pass succeeded. The initial bundle rejected an oversized Thai catalog. Word segmentation during build preserved the original strings under the existing ceilings, with the production catalog journey checking all 24 locales. No threshold or visual baseline was changed.

The locked development dependencies in the desktop and Worker projects triggered [GHSA-rfgr-cjwv-66j6](https://github.com/advisories/GHSA-rfgr-cjwv-66j6). Only the transitive `semver` lock entries changed, to 6.3.2 and 7.8.6 respectively. Both npm audits match their reviewed policies. Rust advisory, license, ban and source checks passed with duplicate-version warnings. No advisory exemptions were added.

### Final checks

The full host entry point completed successfully. The browser and native suites were then checked with the final additional cases. Counts below use the last complete run of each suite, without adding overlapping reruns.

| Local check | Outcome |
| --- | --- |
| Browser, production language catalogs, accessibility and visual baselines | 333 passed |
| Native child processes, profile stores, loopback HTTP and hidden WebView | 447 passed, none ignored |
| CLI | 9 passed |
| Worker with local D1 | 34 passed |
| Application and Worker entitlement interoperability | 1 passed |
| Release assurance, authorization, backup, recovery, public downloads, package and startup harnesses | 56 passed, 4 Windows checks skipped |
| Production frontend build and budgets, localization and Worker type check | Passed |
| Rust formatting, Clippy with warnings denied, regular Intel host build and unsigned Intel and Apple Silicon debug packages | Passed |
| Test policy, WebView and REST configuration, dependency baseline expiry and publication safeguards | Passed |

Across these runs, 880 checks passed and four Windows-only checks were skipped. The follow-up checks covered the initial six review findings and the network-retry display. A later Telegram restriction can extend the displayed countdown without changing the network retry budget. The recovery review added in-place editing, Folder Sync exclusion and explicit WebView fixture profile isolation. Windows execution remains unverified.

A later complete native run caught an intermittent 42-second wait regression. The capped jitter fell below the existing 46,200 ms effective minimum on 24 of 60 independent writes to a disposable queue. The correction caps the lower and upper jitter endpoints separately and preserves deadlines already on disk. In 60 fresh responses the measured range was 46,210 to 47,991 ms. The original E2E assertion is intact and the journey now also checks 32 additional saved responses.

### Reproducing the saved-wait checks

The older binary's failure mapper handled a simulated 1,800-second response with an effective delay of 2,025,117 ms including the old jitter. On opening the profile the candidate copied the original expiry into the independent account journal. The control, candidate and rollback copies all retained it. A preliminary synthetic fixture had manually combined the newer marker with a missing journal, which the older mapper does not produce. The final check used the original mapper and verified the saved journal row directly.

The following values are simulated milliseconds since the Unix epoch, measured through the real queue with the native test clock. Production does not use this clock.

| Controlled reply | First request | Earliest permitted follow-up including jitter | Observed dispatch |
| --- | ---: | ---: | ---: |
| Media direction wait, 600 seconds | 1900000000000 | 1900000605892 | 1900000605892 |
| Repeat wait, 17 seconds | 1900000605892 | 1900000624693 | 1900000624693 |
| Account wait, 99,999 seconds, initiating row cleared and application restarted | 1900000000000 | 1900100004211 | 1900100004211 |

Each check included an observation one millisecond before expiry. No early request was seen. During the media wait, an unrelated download completed. The separate queued replacement check preserved the existing destination. The native harness also tests short waits using real elapsed time.

### Build identity

| Local artifact | SHA-256 |
| --- | --- |
| v4.6.0 baseline native test driver | `80bb7a9fb32e43a59b69a2d3129312bddc43207756210b9fd3e944583a14e7d5` |
| Candidate native test driver used for compatibility | `21dd15c5182389ea22d29ededadf28408b29499a98b45b4734674612c419ef9a` |
| Production frontend manifest | `adacb0ee1456e27a600b38b996d780f348683990719a6ceba1d12afab371735a` |
| Unsigned Intel debug app executable | `792b54b0d94e4b11f3a42f0ad01ce24e77b2ee756652006101b80f43516cc3e6` |
| Unsigned Intel debug updater archive | `0ad8d04842652a95080a210fce4340bbd5f32fee675afd7608059930d73f802f` |
| Unsigned Intel debug disk image | `ca06a17a5b77d70376b3dc184a020ce763a70dd58cc08c9d7d088773de11238b` |
| Unsigned Apple Silicon debug app executable | `15a5a2ed7a7ce3871714dbf071ac228f802408b3b81cb1ad1342239ac20cbc12` |
| Unsigned Apple Silicon debug updater archive | `64d343dd05db27dccf9b3d13e982579b13f25f19d4eca8d60d644a5e595c6888` |
| Unsigned Apple Silicon debug disk image | `96904f8c6fb5cffe06cd362c71b022b8e456c284743a6a637838cbaea1d5710b` |
| Unsigned Windows x64 GNU debug app before packaging | `8b1e775403f9111e54327670453909f8255f87da5653bdbf366e5359742cc3f2` |
| Windows x64 GNU debug app inside NSIS | `9e0de9ef093da5f1d5969ecde7bb5badca4bd401f095a6b4dee87671704ec8d5` |
| Unsigned Windows x64 GNU debug NSIS installer | `3801bf0a1c90779d91a34e48c8920753cb8aa9b57ccd18184fef6479516a5aed` |

Both local Tauri builds used the verified production frontend and debug mode with signing disabled. The Apple Silicon build used an isolated copy of the pinned toolchain on the Intel host. Each disk image passed hdiutil verification. We mounted the images read-only and compared all regular files, metadata and executable architecture with the app bundles and compressed updater archives. These are local test artifacts. They were never installed or distributed. Visual inspection covered the recovery dialog and English and Arabic transfer views at 1220 × 820. Translation quality still needs native-speaker review.

The Windows check and debug build used the pinned Rust toolchain targeting `x86_64-pc-windows-gnu` on Intel macOS. Tauri produced a local NSIS installer with the configured WebView2 bootstrapper. A read-only archive test verified all nine entries. The embedded loader and bootstrapper matched their input hashes. Comparing the application bytes showed only Tauri's expected three-byte bundle marker change from `UNK` to `NSS`. No Windows software was launched.

The Windows package is for local verification only. It uses the debug configuration and has no release signature or bundled release-only Visual C++ redistributable. The normal Windows MSVC release job, redistributable signature check and installed tests remain required before distribution.

## Before distribution

The [installed desktop checklist](RELEASE_ACCEPTANCE_4.7.0.md) and [real-device recovery drill](ENCRYPTION_RECOVERY_DRILL.md) remain open. Exercise clean installs and populated upgrades from v4.6.0 and the checklist’s v4.2.1 baseline in disposable environments, including Windows NSIS and WebView2, both Mac architectures and supported Linux packages. Check credential stores, existing supporter activation and recovery, physical sleep and reconnect, media and backup restoration. The four Windows-only startup harness cases are skipped on this Mac. No live Telegram account, live payment, physical mobile device or installed package was exercised. Obtain explicit authorization for live service checks. Avoid deliberately triggering rate limits or another purchase.
