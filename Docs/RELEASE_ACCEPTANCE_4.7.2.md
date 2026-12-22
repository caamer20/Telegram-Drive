# Desktop 4.7.2 installed acceptance

Record results against each exact installer. **UNRUN** means the installed journey still needs evidence. Keep CI probes, fixture results, clean installs and populated upgrades separate. Repeat affected checks if the artifact or its signing identity changes.

Use disposable profiles and independent copies of known test files. Record the date, operator, commit, tree, package name, SHA-256, signature and provenance, OS, architecture, WebView version and sanitized result. Preserve the original profile, vault and recovery material. Obtain separate authorization for live services or payment tests.

| Package | Fresh install | Populated 4.6.0 upgrade | Populated 4.7.0 upgrade | Offline restart and reconnect |
| --- | --- | --- | --- | --- |
| Windows x64 NSIS | UNRUN | UNRUN | UNRUN | UNRUN |
| macOS Apple silicon DMG | UNRUN | UNRUN | UNRUN | UNRUN |
| macOS Intel DMG | UNRUN | UNRUN | UNRUN | UNRUN |
| Linux x64 AppImage | UNRUN | UNRUN | UNRUN | UNRUN |
| Linux x64 DEB | UNRUN | UNRUN | UNRUN | UNRUN |
| Linux x64 RPM | UNRUN | UNRUN | UNRUN | UNRUN |
| Linux x64 Arch | UNRUN | UNRUN | UNRUN | UNRUN |

## Windows first interaction and folder opening

1. On Windows 11 x64, verify the version of the installed executable and its main-thread stack reserve. Establish a working 4.6.0 control and reproduce the upgrade to 4.7.0 on a separate snapshot. Use a fresh snapshot for each 4.7.2 path. Record whether the original [first-click behavior](https://github.com/caamer20/Telegram-Drive/issues/268) reproduces.
2. Allow one launch to sit idle. On independent launches, move the pointer, restore focus, click a blank area and use the keyboard. Check immediately and after startup settles. Confirm the original window stays visible and responsive by opening and closing Settings, then invoking a native action. A process that survives with a hidden or unresponsive window fails this check.
3. On a restored test profile, open Saved Messages, a channel folder and a known file. Repeat after locking and unlocking the original vault, during a folder scan, on rapid folder changes and after reconnecting. Check that the latest folder appears and a previous account's data stays private.
4. If the window disappears, record whether the process exited, the window hid in the tray or the WebView stopped responding. Capture the failing stage and any exit code, exception code and faulting module before cleanup. Keep dumps, filenames and account information out of public issues.

## Desktop compatibility

- [ ] Repeat the [platform and recovery checklist](RELEASE_ACCEPTANCE_4.7.0.md) and [folder and transfer checks](RELEASE_ACCEPTANCE_4.7.1.md). Preserve accounts, queues, wait times, vault access, sync pairs, settings and custom themes across an update.
- [ ] Start and refresh QR sign-in, switch to phone, exercise two-step verification and reopen a restored session. Compare the [Saved Messages links cases](../TESTING.md#saved-messages-links) with Telegram on an authorized test account. Keep QR images and credentials private.
- [ ] Confirm independent file and link views, filter and scroll restoration, favorite changes on matching message numbers in different folders, keyboard navigation, long folder menus and thumbnail zoom. Check light and dark themes and a right-to-left language at the minimum desktop window size.
- [ ] Verify playback, ordinary and protected downloads, upload retry and cancellation. Check transfer details in the dock, Activity and the redacted report before and after restart. Use controlled waits and verify private transfer metadata stays out of the report.
- [ ] With a controlled sponsor fixture, verify the free account's sponsor, dismissal timing and $5 offer alongside expanded and collapsed transfers. Open the license panel without starting checkout. Confirm no sponsor during loading, active entitlement or offline grace. Verify update persistence and recovery without repurchase under the [supporter contract](../SUPPORTER_LICENSE_INVARIANTS.md).
- [ ] Follow [release authorization](RELEASE_AUTHORIZATION.md) and the [signing policy](CODE_SIGNING.md). Verify the final packages, checksums, signatures, attestations and complete updater inventory. After publication, verify both updater endpoints and repeat the Windows upgrade with the public installer. Record reporter confirmation separately.
