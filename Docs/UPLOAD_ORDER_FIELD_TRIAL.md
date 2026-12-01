# Windows 10 interrupted upload trial

Use a disposable Telegram account and a private test channel. Record the Windows build, Telegram Drive version, previous installed version and input method. Run the signed 4.2.0 upgrade case separately. [Issue 251](https://github.com/caamer20/Telegram-Drive/issues/251)

1. Run `node scripts/prepare-upload-order-trial.cjs NEW_DIRECTORY --vp9` on the test machine, with FFmpeg on PATH. The generator writes 18 numbered inputs with identical file timestamps, including a 32 MiB interruptible file and a short synthetic VP9 clip. Omitting `--vp9` gives a text-only control with the same interruptible file.
2. Set upload concurrency to one and enable strict publication order. Record the current weekly allowance usage. Enqueue only the files inside `inputs` by multi-select. In a fresh channel, repeat by drag-and-drop.
3. Capture the actual enqueue ordinals and the Transfer Center order under both sort directions. While the large file is uploading, disconnect for approximately ten minutes, reconnect, resume and restart the app. Record the observed restart point and timing.
4. Inspect the actual channel posts. Compare their ordinal sequence to the recorded enqueue sequence, count duplicates and compare the weekly usage change to successfully charged payloads. The VP9 sample exercises delayed media publication. An item whose send state cannot be confirmed requires inspection of the destination before retry.
5. Fill the run rows in `field-evidence.json`. Keep account IDs, channel IDs, personal paths, payment details and credentials out of the shared result. A local generator run establishes the corpus only. Close the field report after the expected live channel behavior is observed.
