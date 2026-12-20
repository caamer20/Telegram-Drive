# Keep and open a verified file copy

## Make a copy

1. Open **Your library**, select the files you want and choose **Prepare offline pack**. To copy files that are already available in a trip pack, open its entry under **Offline packs**.
2. Use the numbered selection to check which files you are copying. **Export file copies** shows the estimated size. Duplicate names receive separate numeric prefixes. Protected files use a numbered `.tdenc` name.
3. Choose a directory you control, such as a folder on an external drive. Leave enough free space for the estimate and the manifest. Keep the destination connected until the result appears.
4. Review each row. **Verified** means the copy matched the digest recorded for those bytes. **Skipped** refers to the numbered selection. Missing, changed or unverifiable items need attention. Keep the original files and rerun the export for those items.
5. Copy the **whole output folder** together, including `telegram-drive-export.json`. A later export creates a separate folder. Expiry of the original trip pack leaves your exported folder in place.

A verified copy can include ordinary files and original encrypted envelopes. The manifest records filenames of ordinary copies, byte counts and SHA-256 digests. An older trip pack may lack a digest from its original download. Its new manifest can check future changes to the exported copy. Store the folder according to the privacy of its contents. Someone who can replace both an ordinary file and its manifest can generate a matching digest.

## Check the copy without signing in

1. On a desktop with Telegram Drive installed, open **Offline files** on the sign-in screen.
2. Choose **Verify an export manifest** and select `telegram-drive-export.json`. Keep the other exported files beside it.
3. **Changed** indicates a different digest. **Missing** indicates a missing file. **Could not verify** indicates the file could not be read or checked. Use another known-good copy to replace damaged or missing data.
4. Use **Open** on a verified row. The app checks the bytes again. It displays supported small UTF-8 text files and PNG or JPEG images. For other types, it shows the file in its enclosing folder.

## Recover an encrypted file

1. In **Offline files**, choose **Choose encrypted file** and locate the numbered `.tdenc` envelope.
2. For a file protected by its own passphrase, enter that passphrase. For a vault-protected file, choose the matching recovery bundle and enter the recovery bundle's passphrase.
3. Choose **Recover an encrypted file** and a new output filename. Recovery authenticates the encrypted contents before publishing the recovered file. Keep the original envelope and recovery material afterward.

Use a private folder outside any synced location with space for the entire plaintext file. If the process stops during recovery, temporary plaintext can remain in a staging directory. Retry with the same installation and destination folder. After the credentials are verified, the app uses its local recovery record to remove only the temporary files it can identify. It leaves any published destination and unrelated files alone. If a completed file is present, verify it and choose a different name for another recovery. Avoid sharing the directory or uninstalling the app while recovery is unfinished.

Test a small export on a second desktop before depending on it for travel or disaster recovery. Keep a separate secure copy of the recovery material for protected files. The original protection mode determines which keys can decrypt a particular file. [Encryption format](TDENC2_FORMAT.md) · [Recovery drill](ENCRYPTION_RECOVERY_DRILL.md)
