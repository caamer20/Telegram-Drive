# Desktop 4.2.2 candidate

This local candidate starts from public v4.2.1 revision `4d2bc55ae43332f29db38e203d3fc89930a42420`. The version checker accepted the rehearsal name `v4.2.2-rc.1`. The desktop version, lockfiles, changelog, README links and Tauri configuration agree. The candidate remains on hold.

## Changes under test

The native accounting fixture exposed a second 4,096-byte charge on restart after the first charge committed and before the finalization checkpoint was written. Receipts bind each charge to the verified account, queued publication identity and reservation number. A second fixture gave two accounts the same publication number. The original candidate undercounted their combined usage by 4,096 bytes and exposed internal receipts in the usage response. Both the interrupted finalization and two-owner journeys passed on the integrated driver. A separate Sunday-to-Monday interruption reproduced an additional 4,096-byte charge in the new week. The follow-up makes confirmed receipts survive weekly counter resets until the queue durably finalizes and clears them at the next safe checkpoint. Independent candidate verification is pending. The live Windows 10 trial from issue #251 requires a disposable channel and a test machine.

An installed Ubuntu 4.2.1 restart and an upgrade to the first 4.2.2 build both erased the saved API ID when Telegram was unreachable. The original API hash remained in Secret Service. The fix preserves the saved setup and sends the user to sign-in after a failed restore. Three browser journeys reproduced loss after a startup-health, connection or session-check error. A fourth confirmed that an unauthorized session stayed signed out. All four passed after the repair, alongside the existing phone, code and two-factor authentication journeys. The working test credentials were synthetic.

The archive dependency is sevenz-rust2 0.21.6 with Rust 1.93.1. ZIP and solid 7z extraction passed against the migrated archive graph. The advisory, ban, license and source checks also passed. The release workflows pin the compiler used by this migration. [RustSec archive advisory](https://rustsec.org/advisories/RUSTSEC-2026-0624)

The supporter-service development emulator pinned ws 8.21.0. The December 1 registry check detected a new high-severity advisory. A scoped Miniflare override moved that dependency to 8.23.0. The candidate passed the configured npm audit, license check, TypeScript check, 27 local Worker HTTP/D1 journeys with simulated PayPal and the Wrangler packaging dry run. The Worker source, D1 schema and signing configuration match the public desktop baseline. The read-only production health check matched the candidate public key, terms, price and three-device limit. [Published ws fix](https://github.com/advisories/GHSA-37g9-w4hg-h9qr)

## Local verification and release holds

| Check | Observed result |
| --- | --- |
| Frontend production build and bundle budgets | Passed unchanged limits. Startup JavaScript measured 507,039 of 513,000 bytes, locale data 1,991,592 of 1,991,592 bytes, and desktop route 311,659 of 311,753 bytes. |
| App security and E2E-only policy | Passed. |
| Android publication check on tracked paths | Passed with the 27 historical paths still awaiting owner disposition. Review the staged candidate and complete outgoing patches separately. |
| Dependency review calendar | Both reviewed policies expire December 30. The release preflight rejects the candidate within its 30-day review window. Existing exception dates and scope are intact. |
| Field and installed acceptance | Windows 10 live-channel validation, signed installed updates on the supported desktop platforms and a physical Android upgrade remain open. No hosted CI or artifact attestation has been recorded for this local commit. |

The account-isolation, package and hardware gates remain independent. The [release acceptance guide](RELEASE_ACCEPTANCE.md) describes the evidence required for a public release.

## Field and updater preparation

The field generator produced 18 inputs with identical timestamps and 33,767,069 bytes in total, including a 32 MiB interruption sample. Every source digest matched the evidence template. FFprobe identified the four-second synthetic clip as 640 × 360 VP9. Local FFmpeg decoded a frame while preserving the source digest. Windows decoding, a physical network interruption and channel post order remain unrun. [Field procedure](UPLOAD_ORDER_FIELD_TRIAL.md)

The public 4.2.1 Intel updater archive matched both its release checksum and its GitHub asset digest, `758d1eda8db038794cd2d5bacf9be3378d845273901a1d3f864a49f214e6044b`. The candidate's configured Minisign public key verified the archive signature. GitHub verified a SLSA provenance statement containing the same digest. Inspection found an x86_64 executable, bundle version 4.2.1 and the stable application identifier. macOS code-signature verification reported an unsigned app in this archive. These checks establish the source artifact for an installed-upgrade trial. The trial itself requires an isolated OS user or VM, and purchaser continuity requires an already activated test installation. [Public release](https://github.com/caamer20/Telegram-Drive/releases/tag/v4.2.1)
