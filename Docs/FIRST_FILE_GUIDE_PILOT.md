# First-file guide pilot

This checklist is for human acceptance on a desktop build with a dedicated Telegram test account and non-sensitive test files. Automated browser fixtures cover the app workflow; they do not exercise Telegram, native file pickers, vault behavior, or a real device.

## Setup

- Use a disposable Telegram account with one writable destination folder/channel and no private data.
- Prepare a small image, a PDF, and a file with a non-ASCII filename.
- Record the app build, OS, locale, destination folder, and whether vault protection is enabled. Do not record account credentials or file contents.

## Journey

1. Sign in as a new account. Confirm the guide explains upload, download, and open in the selected locale.
2. Choose **Do this later**, navigate around, then reopen **Help & FAQ** and resume the guide.
3. Upload the image through the guide. Confirm it marks upload complete only after the transfer succeeds and the Telegram message is available.
4. Download from the guide. Confirm the save-location and overwrite/collision prompts are understandable, cancel safely once, then retry and save the same Telegram file.
5. Open from the guide. Confirm the viewer opens that same file and the completion state appears.
6. Sign out and sign in to a second account. Confirm the first account’s checklist and file reference do not appear; return to the first account and verify its progress remains.

## Recovery and variants

- Cause an upload and a download to fail or cancel. Confirm the guide points to Transfers, permits retry, and does not advance on failure or cancellation.
- Repeat with a PDF and a media file; check viewer controls and return navigation.
- Repeat with a protected upload after unlocking the vault, and with a passphrase-protected file if supported by the pilot configuration. Check lock, prompt, and recovery paths; never use production secrets.
- Switch folders and views while the guide is deferred, then resume. Confirm the guide still targets the original uploaded Telegram message.
- Check keyboard focus, Escape behavior, screen-reader labels, and narrow-window layout in English and at least one translated locale.

## Acceptance record

For each step, record **Pass**, **Fail**, or **Not run**, with OS/build/locale and a short observation. Do not include credentials, private filenames, message contents, or screenshots containing account data. Live Telegram and human/device acceptance remain unrun until a pilot operator completes this checklist.
