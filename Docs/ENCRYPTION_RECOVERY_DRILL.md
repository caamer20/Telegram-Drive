# Encryption recovery drill

Status: native fixture recovery journeys PASS locally; real-device drill UNRUN. Use expendable test files and a separate backup of the existing encrypted vault before replacing anything. Supporter activation recovery is a separate system and is not changed by this drill.

1. Create/unlock a test vault in Settings → Encryption. Upload a plain control file and protected files with and without protected names, including a Folder Sync file with a nested relative path. Keep original plaintext hashes outside the app. Expected: protected downloads match; the nested path restores correctly. Failure means transfer or metadata placement is not ready.
2. Export a recovery bundle with a distinct strong recovery passphrase. Store the bundle and passphrase separately. Verify it in the current unlocked vault. Expected: verification covers the current master key and all profile keys. Re-export after changing any supported encryption material. The native fixture separately adds a profile key and proves an older bundle reports incomplete coverage; profile creation has no production UI, so that substep is fixture-only. Failure risks losing newer keys.
3. Lock, restart and unlock. Change the vault passphrase using the current passphrase. Try an incorrect current passphrase first. Expected: rejection leaves the existing passphrase and file intact; the correct change preserves protected downloads after restart. Failure means authentication or persistence is unsafe.
4. On a separate private test installation, restore the bundle with the recovery passphrase and a new vault passphrase. When replacing an existing vault, read the replacement warning and confirm deliberately; preserve the original vault backup. Expected: restored identity/profile coverage matches, downloads authenticate, and restart unlocks using the new vault passphrase. Failure blocks release acceptance.
5. Try a wrong recovery passphrase and a truncated bundle. Expected: rejection creates no partial replacement; the prior vault remains usable. Cancel/lock during a derivation. Expected: no late unlock or file commit. Failure is a release blocker.
6. Test an interrupted protected upload larger than 10 MiB and resume after restart with unchanged source and credentials. Expected: it continues the envelope, publishes once and decrypts to the original hash. Change the source in a separate test. Expected: a fresh upload rather than reused ciphertext. Failure risks integrity or nonce reuse.
7. If recovery replacement was mistaken, quit the app and restore the saved original encrypted vault or the newest replacement archive in the private application-data directory. Restart and use its original passphrase. Expected: the original identity and files are recoverable. Do not delete archives until verified. Record the exact paths privately; do not publish secrets in acceptance evidence.

Record OS, installed version, fixture file hashes, each result and any sanitized error in `RELEASE_ACCEPTANCE.md`. Loss of the vault keys and recovery bundle makes vault-only encrypted files unrecoverable. A separate file-passphrase slot still requires its file passphrase. Exporting a bundle is not proof until a restore and authenticated download succeed.

## Independent review of local recovery

Review the unchanged TDENC2 reader contract alongside the new signed-out desktop recovery entry point. Record the source revision, package hash, platform and reviewer for each result.

| Review area | Evidence to collect |
| --- | --- |
| Recoverability | Recover the retained v3.9.8 envelope with the retained bundle on a clean profile with networking off. Match the known 1,048,593-byte plaintext and its SHA-256. Repeat using an independently prepared file with its own passphrase. |
| Key handling | Trace both passphrase paths. Confirm recovery can read the required key material without installing a vault, replacing the current vault, or recording the passphrase in logs or preferences. |
| Output integrity | Check authentication and output publication order. Verify wrong or unavailable recovery material leaves the original and any existing destination intact. Check that a protected export retains the original encrypted bytes and uses a neutral filename. |
| Copies and manifests | Identify what each digest establishes for a direct copy, a previously fingerprinted offline pack and an older pack without a source digest. Verify that file results convey missing, changed and unverifiable input separately. |
| Interrupted operations | Review owner and destination scoping, source-version and prefix validation, durable staging cleanup and preservation of foreign replacement files. Assess actual Windows, macOS and Linux filesystem behavior. |
| Portable organization | Review the separate versioned organization format, authenticated owner and reference identities, reader bounds and transactional conflict and undo behavior. Compare the independent v1 fixture with a new writer output. |

An independent reviewer should record findings, affected versions and release disposition. Local E2Es and fixture generation have their own evidence. [Frozen encrypted file format](TDENC2_FORMAT.md) · [Archive vectors](../app/src-tauri/test-support/crypto-vectors/manifest.json) · [Organization format](WORKSPACE_PORTABILITY.md) · [Independent organization fixture](../app/src-tauri/test-support/organization-v1/README.md)
