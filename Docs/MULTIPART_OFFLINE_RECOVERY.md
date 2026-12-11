# Recover a plain multipart export offline

Use Python 3.9 or newer and the local `scripts/recover-multipart.py` command to inspect or assemble a plain TDMP1 v1 export. It uses the standard library and streams each slice through SHA-256. It does not contact Telegram or change the original files.

Preserve the original Telegram messages and export the manifest and every referenced slice as original files from the same account and peer. Keep the exact filenames, message IDs and captions from that peer. Filenames alone cannot establish completeness. A plaintext manifest and its digests detect corruption. They cannot authenticate a manifest replaced together with its slices.

Place the original `UUID.tdpart.json` manifest and its `UUID.part0000.tdpart`, `UUID.part0001.tdpart` and later slices in a private directory. Write a separate export index using the actual recorded IDs. The index has this exact shape. Its document array follows the manifest order.

```json
{
  "schema": "tdmp-export/v1",
  "manifest_message_id": 100,
  "documents": [
    {
      "message_id": 101,
      "filename": "d8238c04-bc0a-4846-b880-eebcf88d17c0.part0000.tdpart",
      "caption": "TDMP1_PART"
    },
    {
      "message_id": 102,
      "filename": "d8238c04-bc0a-4846-b880-eebcf88d17c0.part0001.tdpart",
      "caption": "TDMP1_PART"
    }
  ]
}
```

The index records your original export context. The tool cannot independently query or authenticate that context. Keep account information and credentials out of the index. Choose local paths that remain under your control for the entire command.

Inspect and fully hash every exported slice without creating a recovery file.

```bash
python3 scripts/recover-multipart.py \
  --manifest /private/export/d8238c04-bc0a-4846-b880-eebcf88d17c0.tdpart.json \
  --index /private/export/export-index.json \
  --parts /private/export \
  --inspect
```

For recovery, replace `--inspect` with `--output` and a new destination filename. Choose a destination on a filesystem supporting hard links. The parent directory must already exist. The original name in the manifest is never used as an automatic destination path.

```bash
python3 scripts/recover-multipart.py \
  --manifest /private/export/d8238c04-bc0a-4846-b880-eebcf88d17c0.tdpart.json \
  --index /private/export/export-index.json \
  --parts /private/export \
  --output /private/restored/example.txt
```

A successful command exits zero and prints a small JSON receipt with verified part count and total size. Each part must match the manifest's ordinal, message ID, exact filename, marker, size and digest. The whole file must match its length and digest. The reader rejects duplicate or unexpected JSON fields, numeric coercion, malformed Unicode, unsafe names, symlinks and non-regular files. These destination safety rules are deliberately conservative across supported desktop platforms.

Assembly writes into a unique private file on the destination volume. On Unix it uses permissions `0600`. It checks all bytes before linking that file atomically to the requested name. A destination that exists, including a symlink, is preserved. A destination created by another process wins. Unsupported hard-link filesystems fail without a published destination. Caught write errors and cancellation remove staging. A forced kill or host crash can leave an unverified `.tdmp-` staging file in the destination directory. Preserve original exports and remove such abandoned staging only after checking that no recovery command owns it.

Protected manifests and slices return `PROTECTED_RECOVERY_UNAVAILABLE`. This command does not decrypt TDENC2, accept passwords or recovery keys, or concatenate encrypted envelopes. Use the existing application recovery path and the original credentials for protected content. A future standalone authenticated reader must verify each header binding, tag, final record and full digest under the frozen [TDENC2 format](TDENC2_FORMAT.md) and [TDMP1 format](TDMP1_FORMAT.md) before it can publish protected recovery bytes.

The process regression suite runs with `node --test scripts/e2e/multipart-recovery.e2e.cjs`. It covers correct assembly, inspection, collisions, missing and corrupt slices, malformed manifests, identity and marker mismatches, symlinks and refusal of protected input. Unix-only journeys interrupt a large in-progress assembly and impose a process file-size limit to exercise write-failure cleanup. The latter models an operating-system write error. It does not establish physical disk-full behavior. Installed Windows filesystem behavior and real exported Telegram data require separate acceptance.
