# Desktop 4.7.1 installed acceptance

Use disposable profiles and independent copies of known data. Keep the original installation, vault, recovery material and account data intact. Record the operator, date, commit, tree, artifact, checksum, signature, provenance, OS, architecture, WebView and sanitized result for each run. Repeat affected rows when the bytes or identity change.

| Target | Fresh install | Populated 4.7.0 upgrade | Folder and transfer checks | Offline restart and reconnect |
| --- | --- | --- | --- | --- |
| Windows x64 NSIS | UNRUN | UNRUN | UNRUN | UNRUN |
| macOS Apple silicon DMG | UNRUN | UNRUN | UNRUN | UNRUN |
| macOS Intel DMG | UNRUN | UNRUN | UNRUN | UNRUN |
| Linux x64 AppImage | UNRUN | UNRUN | UNRUN | UNRUN |
| Linux x64 DEB | UNRUN | UNRUN | UNRUN | UNRUN |
| Linux x64 RPM | UNRUN | UNRUN | UNRUN | UNRUN |
| Linux x64 Arch | UNRUN | UNRUN | UNRUN | UNRUN |

Repeat the [4.7.0 platform checks, older upgrade paths and full acceptance checklist](RELEASE_ACCEPTANCE_4.7.0.md) on the new packages. Obtain separate authorization for live services or payments. Never require another purchase. Check [release authorization](RELEASE_AUTHORIZATION.md) independently.

## Folder opening and protected files

1. On Windows, record the WebView2 version. From Recents, open a channel folder containing ordinary and protected test files. Repeat after restart, after locking and unlocking the original vault, and while rapidly changing folders. The window must stay responsive and show only the latest folder.
2. Scan folders, inspect file details and open a known file. Check that a different vault with the same password cannot unlock it. Compare a verified download with the original. Cancel a transfer and an export, then retry. Check uploads from disk and URL, a multi-file export and account switching during a load.
3. Check queued jobs, Telegram waits, saved accounts, vault access and lifetime supporter activation across the upgrade. Avoid downgrades with unresolved downloads or waits. If a window closes, record the version, step, faulting module and exception code if available. Keep personal paths and file names private.

The packaged smoke journey sends seven commands from a signed-out WebView and checks for the expected account errors and a final response. It exercises native dispatch without a live account. It cannot establish an installed upgrade, real Telegram access, decryption of a particular file or confirmation on the reporter's computer.
