# When an upload stops or an encrypted file will not open

**Keep the originals and any working installation.** Leave the account signed in on that device. Preserve the profile, original vault, archives from any vault replacement, recovery bundles and encrypted Telegram documents privately. Avoid further resets, uninstalls, deletions or in-place replacements until you have a verified independent copy.

Never run a script, terminal command or installer offered in a support reply. Never give anyone your session, login code, passphrase, recovery material, account identifier or raw logs. If you suspect exposure, use the [private security reporting process](../SECURITY.md).

## Can you still see the documents in Telegram?

Check the original chat or channel with the official Telegram client. Removing an organizational group in Telegram Drive unassigns local folders and retains the messages. Deleting the Telegram channel requests removal of the channel and its messages. Recreating a local group cannot bring them back. If the originals are missing, look for an independent backup before doing anything else.

## The list shows “Encrypted file” or a video will not play

1. Check whether you unlocked the original vault, created a new one, or imported a recovery bundle. **Reusing a password when creating a vault creates different keys.** An open vault on earlier releases could show an open lock even when it could not verify a particular file. A verified header alone cannot prove that every byte of the video is intact.
2. If the app is still checking a header, wait for any Telegram restriction to end and refresh the folder once. If verification fails, preserve the encrypted copy. Keep the manifest and every slice together for a split file. Avoid plaintext export unless you deliberately want an unencrypted copy at that destination.
3. Test recovery on a **copy of one complete ordinary .tdenc document**, using a separate signed-out desktop installation and a new destination. Choose **Offline files → Recover an encrypted file**. Follow the [offline recovery instructions](VERIFIED_FILE_EXPORTS.md#recover-an-encrypted-file). Check the resulting file against your independent copy before changing anything else.
4. The vault passphrase opens the matching vault. The recovery passphrase opens its matching recovery bundle. A separate file passphrase can open files for which you enabled that option. Vault-only files require the original key material. Keep the [recovery drill](ENCRYPTION_RECOVERY_DRILL.md) separate from your working installation.
5. If the recovered video matches your original but playback fails, report the file type, whether seeking works, and the player error category. Keep the video private.

Keep the recovery destination private. A forced shutdown can leave temporary plaintext there. Retry with the same installation and folder so the app can clean up its own incomplete output. It will not overwrite an existing file.

## An upload or download stopped

- Check Transfers and Activity for a wait, a scheduled network retry, a credential request, a pause, or an earlier upload blocking strict order. Preserve the queue. After a lost connection check the intended Telegram chat for an existing delivery before retrying.
- [Telegram documents temporary media restrictions](https://core.telegram.org/api/files). An amount transferred alone cannot identify the cause or determine a reset time. Follow the displayed next attempt. Avoid repeated retries, large test batches and attempts to provoke a limit.
- Check **Settings → Advanced → VPN & network** for the configured weekly allowance. The app counts uploads and downloads together across accounts on this device. Temporary reservations reduce the available balance during transfers. The week begins on Monday in local time. A freshly installed profile cannot show earlier usage reliably. If accounting cannot be read or saved, preserve the profile and check disk space and write access.
- After the wait, compare a single small, harmless test document in Saved Messages using Telegram Drive and the official client. Stop if the first request may already have succeeded. A supporter purchase does not change Telegram limits.

## What to include in a public report

Give the app version, platform, action, progress, status, sanitized error name, wait duration or next attempt, and approximate weekly usage versus allowance. For recovery, say which setup action you chose, whether a separate file passphrase was configured, whether the messages remain, and whether a copy recovered. Answers alone are enough. Review any local diagnostic summary before sharing it.
