# Desktop 4.2.1 release verification

## Uploads and folder preferences

The upload-order regression was reproduced with the earlier build. Browser journeys cover bulk selection and drag-and-drop with equal timestamps. A native fixture accepts a Telegram request and drops the reply before restarting Drive. It checks the stored send ID, final channel post IDs, ordering and duplicate count. Another fixture completes a delayed video after its source is removed and verifies a single bandwidth charge.

The first Windows CI run found a stack overflow in the native test process. The upload-order journey reproduced it with a 768 KiB main-thread stack on the macOS test host. The corrected build passed the same journey under that limit. In a debug build on that host, the upload task’s compiled poll frame decreased from 2,984,624 to 42,528 bytes. The transfer continues in the same account and publication scope. [Initial Windows check](https://github.com/caamer20/Telegram-Drive/actions/runs/46298722100)

The folder-tip switch was exercised against the compiled desktop frontend with a simulated native bridge. It preserves the saved choice after reload, restores the collapsed help, and allows folder creation and synchronization while hidden. A cold start with the guide disabled made zero requests for the help component. All 24 language catalogs contain the label and description.

The reporter’s Windows 10 disconnect case has not been verified against a real Telegram channel. Uploads already interrupted on 4.2.0 need the existing destination check before resuming. A crash between committing local bandwidth usage and saving the recovery checkpoint can still cause local usage to be counted again.

## Supporter and updater compatibility

The production health check on 2026-11-29 matched the release public key, the accepted terms, USD 5.00 and three devices. The application identifier, updater endpoints, updater verification key, secure credential identifiers, Worker and migrations match v4.2.0.

A disposable fixture compared ed25519-dalek 2.2.0 with 3.0.0. The same synthetic device seed produced identical public keys, entitlement signatures and refresh proofs. Each implementation verified the other’s signatures and rejected altered data. The local Worker checkout suite used a disposable D1 database and simulated PayPal. A live PayPal sandbox transaction and an installed upgrade of an activated purchaser device were not run for this version.

## Rust dependency review

Codex reviewed the release lockfile on 2026-11-29 using cargo-deny 0.18.7 and RustSec revision `ea5dfbd1213db9152043a034f2838f9cbf7a2585`. The SHA-256 of the release lockfile is `035126f402fb6ee2d75524abc4c534814ada3ae989dd8730904931148bad7021`.

The initial scan rejected curve25519-dalek 4.1.3. The affected backend requires nightly Rust on x86, while the release builds on stable Rust 1.92.0. The final lockfile resolves curve25519-dalek 5.1.0 through ed25519-dalek 3.0.0. Advisories, bans, licenses and sources passed for both default and all features. [Upstream advisory](https://rustsec.org/advisories/RUSTSEC-2026-0620.html)

The existing exceptions expire on 2026-12-30. Reviewing the final graph against the advisory database with the exceptions removed reproduced the five existing advisory IDs and the two accepted yanked versions. [Exception register](../dependency-policy/rust-advisory-baseline.json)

| Dependency | Decision and follow-up |
| --- | --- |
| GTK 0.18.2 → glib 0.18.5 | Retain the exception for RUSTSEC-2024-0429. The app does not call the affected iterator. Re-evaluate with a compatible GTK stack. |
| actix-http 3.21.3 → h2 0.3.27 | Retain the exception for RUSTSEC-2026-0258. The local HTTP services use plain listeners. Re-evaluate when the upstream HTTP stack accepts the fixed line. |
| dav-server 0.11.0 → lru 0.16.4 | Retain the exception for RUSTSEC-2026-0253. The cache uses path keys. A fixed LRU version requires a compatible DAV dependency update. |
| plist 1.9.0 and wayland-scanner 0.31.10 → quick-xml 0.39.4 | Retain RUSTSEC-2026-0194 and RUSTSEC-2026-0195 for the metadata and build-time inputs. Verify the upstream upgrade candidates with packaging and Linux builds. |
| chacha20 0.10.0 and glass_pumpkin 1.10.0 | Retain the exact yanked versions under the existing baseline. Test the replacement versions against transfers and Telegram session restoration in a dependency update. |

The scan also warned about the previously reported yanked async-executor and clipboard-win versions. The tagged workflow repeats dependency checks, builds and tests desktop packages, and verifies attestations before publication. [Hosted release run](https://github.com/caamer20/Telegram-Drive/actions/workflows/release.yml?query=branch%3Av4.2.1)
