# TDMP1 multi-part files

**Proposal for owner review under DECISION-UPG-001.** No writer or reader may ship against this draft. After approval, changes to the meaning of any field, bound or marker require a new schema. [TDENC2](TDENC2_FORMAT.md) remains frozen.

One logical file consists of one manifest and an ordered set of Telegram documents in the **same account and peer**. Only the manifest is a visible file. Its Telegram message ID is the file's public ID. A bare message ID is never a global identifier. The manifest contains no peer identifiers, paths, URLs or key material.

## Remote objects

Generate a random UUIDv4 in canonical lowercase hyphenated form for each upload. Below, `U` is that UUID and `IIII` is a zero-based decimal ordinal padded to four digits, from `0000` through `0127`.

| Object | Telegram filename | Exact caption | Telegram MIME type |
|---|---|---|---|
| Plain manifest | `U.tdpart.json` | `TDMP1` | `application/json` |
| Protected manifest | `U.tdpart.json.tdenc` | `TDMP1` | `application/octet-stream` |
| Plain slice | `U.partIIII.tdpart` | `TDMP1_PART` | `application/octet-stream` |
| Protected slice | `U.partIIII.tdenc` | `TDMP1_PART` | `application/octet-stream` |

Send documents without media conversion, source filenames, thumbnails, previews or user captions. Protection applies to **every slice and the entire manifest**. Each is a complete, independent TDENC2 envelope with fresh randomness, its own envelope UUID and the selected key-slot policy. Use opaque per-object names even inside optional TDENC2 metadata. Keep the original name, MIME type and digests inside the manifest payload. A protected upload reveals the grouping UUID, ordinal, object lengths, destination and timing. It must never publish a plaintext manifest, even if ordinary metadata protection is off.

Classify reserved markers and filename patterns before ordinary file or TDENC2 handling. A slice caption, a `.tdpart` suffix or the exact protected slice pattern is sufficient to withhold an object from ordinary browsing. A manifest caption or manifest suffix reserves a potential manifest. Inconsistent markers, unknown schemas and malformed objects produce a recoverable error or a locked placeholder. They never authorize opening a raw slice, treating protected bytes as plaintext, or deleting anything. Keep an explicit recovery route for quarantine and incomplete uploads.

## Manifest payload

UTF-8 JSON without a byte-order mark, at most 65,536 bytes after decryption. Writers use compact JSON in the order below. Readers accept insignificant whitespace and any field order. Reject duplicate keys, missing, unknown or null fields, trailing data, invalid Unicode and numeric coercions. Integers use decimal digits with no sign, exponent or fractional part. Reject overflow before allocating or doing offset arithmetic.

| Field | Meaning |
|---|---|
| `schema` | Exactly `"tdmp/v1"` |
| `file_uuid` | UUID matching the remote names |
| `original_name` | Nonempty basename, at most 255 UTF-8 bytes. Reject control characters, slashes, backslashes, NUL, `.` and `..`. Apply destination-specific filename safety checks separately. |
| `mime_type` | Lowercase ASCII type/subtype without parameters, at most 255 bytes. Use `application/octet-stream` if unknown. Treat as untrusted display metadata. |
| `total_plaintext_size` | Positive byte count, equal to the sum of slice plaintext lengths |
| `full_sha256` | SHA-256 of the concatenated plaintext bytes, 64 lowercase hexadecimal digits |
| `part_size` | Positive nominal plaintext slice length in bytes, at most `PART_SIZE` |
| `encrypted` | JSON boolean matching the manifest wrapper and every slice |
| `parts` | Array in ascending contiguous index order. Length equals `ceil(total_plaintext_size / part_size)`, from 2 through `MAX_PARTS`. |

Each entry contains the first five fields below. The sixth is mandatory for protected files and forbidden for plain files.

| Field | Meaning |
|---|---|
| `index` | Integer equal to the zero-based array position |
| `message_id` | Positive signed 32-bit Telegram ID in the manifest's peer. Unique in the array and different from the manifest ID. |
| `plaintext_size` | Equal to `part_size` except for the last slice, which is 1 through `part_size` bytes |
| `ciphertext_size` | Exact remote document length, including all envelope bytes. Equals `plaintext_size` when unprotected. |
| `sha256` | SHA-256 of this slice's plaintext, 64 lowercase hexadecimal digits |
| `envelope_header_sha256` | SHA-256 of the complete encoded TDENC2 slice header, 64 lowercase hexadecimal digits. Protected files only. |

A deliberately small example reconstructs the ASCII bytes `abc` from `ab` and `c`. The file and slice digests cover bytes only, with no separators or newline.

```json
{
  "schema": "tdmp/v1",
  "file_uuid": "d8238c04-bc0a-4846-b880-eebcf88d17c0",
  "original_name": "example.txt",
  "mime_type": "text/plain",
  "total_plaintext_size": 3,
  "full_sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
  "part_size": 2,
  "encrypted": false,
  "parts": [
    {"index":0,"message_id":101,"plaintext_size":2,"ciphertext_size":2,"sha256":"fb8e20fc2e4c3f248c60c39bd652f3c1347298bb977b8b4d5903b85055620603"},
    {"index":1,"message_id":102,"plaintext_size":1,"ciphertext_size":1,"sha256":"2e7d2c03a9507ae265ecf5b5356885a53393a2029d241394997265a1a25aefc6"}
  ]
}
```

## Bounds and integrity

`PART_SIZE = 1_900_000_000` and `MAX_PARTS = 128`. The **stored** size of each object must fit within `PART_SIZE`. The plaintext ceiling is 243,200,000,000 bytes. Use a regular document when its encoded size fits the application's single-object limit of 2,000,000,000 bytes. Smaller multi-part files remain readable for fixtures and recovery.

For a protected object of plaintext length `P`, complete header length `H` and chunk size `C`, the exact stored length is

```text
H + P + 16 × ceil(P / C) + 68
```

The 68 bytes include the final record and its tag. With the current 1,048,576-byte writer chunk and maximal 65,536-byte header, use at most **1,899,905,404 plaintext bytes per slice**. This gives a conservative encrypted total of 243,187,891,712 bytes. Recompute the exact bound for each header and chunk size. Bound a protected manifest before reading to at most 131,156 bytes, using the minimum TDENC2 chunk size. Validate authenticated lengths, protection mode and actual Telegram sizes independently.

Resolve every ID in the captured account and peer. Require exact filename, caption, document kind and size and retain the resolved document identity during the operation. Reject missing, repeated, reordered, mixed-protection or replaced documents. Authenticate and fully verify the protected manifest first. For each protected slice, hash exactly the first H bytes, including the header authenticator, slots and encrypted metadata. Compare with envelope_header_sha256 and authenticate that header before any plaintext release. Verify every content tag and the final record. Verify every slice digest and length, then the whole length and digest. A plaintext digest detects corruption but cannot authenticate a manifest replaced together with its contents.

## Publication, restart and removal

1. Capture the owner, peer, stable source identity, protection policy and logical UUID. Stream bounded slices while computing both digests. Reserve and account for actual transferred bytes. Keep a private, account-bound journal of committed document/message IDs, sizes, integrity evidence and pending requests. Protect sensitive metadata for protected files.
2. After a crash, reconcile uncertain sends before retrying. Check current source bytes, credentials and all acknowledged remote identities. Recompute the cumulative digest in source order. Reuse a TDENC2 session only for identical plaintext under the frozen resume rules. On any uncertainty, stop or start a fresh upload with new randomness.
3. Publish the manifest **last**. Verify its remote identity and all references before marking the transfer complete. Never expose a partial file as complete.
4. For a move, forward the slices to the target peer, verify each mapped message and publish a new manifest with the target IDs and the same logical UUID. Re-encrypt a changed manifest with fresh randomness. Verify the target before removing the source. A copy follows the same procedure and leaves the source intact.
5. For removal, validate ownership and the exact object set, save a durable cleanup journal, delete the **manifest first**, verify its absence, then delete only the identified slices. Retry interrupted cleanup by identity. An unresolved source deletion after a move leaves a recoverable duplicate.

Telegram offers no transaction across messages. Preserve the source on failure before target verification. Never infer permission to delete from a filename, an untrusted manifest or an incomplete scan. Require a trusted publication record or explicit owner confirmation of the verified objects, and rule out references from other manifests. Keep ambiguous or shared slices. Clean abandoned uploads only from a matched journal after ruling out a successful manifest send. Never automatically remove unknown orphans.

## Reading and application behavior

For a full download or personal export, write to a private staging file. Release the requested destination atomically under the existing collision policy only after all integrity checks pass. Discard staging on cancellation, account change, lock, truncation or mismatch. Register only the published file.

For a valid inclusive HTTP range `[a,b]`, intersect it with each covering slice's half-open plaintext interval, subtract the slice start and send the intersections in order. Use checked 64-bit arithmetic, `206` and the logical `Content-Range`. Return `416` for an unsatisfiable range. For protected reads, verify the header binding above before authenticating the requested chunks in RAM. This prevents substitution of another valid envelope of equal length. For plain reads, verify each covering slice against its digest before the first range is served for that document identity. Invalidate that proof on any change of identity or manifest. Range playback alone cannot establish the whole-file digest or the hash of a partially read slice. Never treat a partial read as a verified download. Bind any cache to owner, peer, message and document identity, and protected reads to the unlock session. Drop plaintext and revoke access on lock or account change.

| Surface | Required behavior |
|---|---|
| Inventory and search | Show one item for the manifest, with virtual size and part count when readable. Show a locked placeholder without decrypted fields otherwise. Hide all raw slices. |
| Folder Sync | Skip slices and manifests, including protected variants, with `multipart_skipped`. Exclude them from baselines, deletion comparisons, missing-file counts and mass-deletion guards. Never interpret a skipped item as a local deletion. |
| Offline Packs | Refuse virtual items with `MULTIPART_OFFLINE_UNAVAILABLE`. Never pack raw slices. |
| Cleanup | Hide raw slices. Schedule only the logical file under the existing grace period. Restore cancels the entire removal. After expiry use manifest-first removal. |
| WebDAV and REST | Hide slices from listings and refuse direct slice access by ID. Expose only supported logical operations. Preserve encrypted-file access restrictions. Return an explicit unsupported result if reassembly is unavailable. |
| Sharing | Refuse raw slices, direct manifest bytes and protected files. A supported plain share serves the logical file only. |

## Standalone recovery

1. Preserve the original messages. Export the manifest and all referenced documents as original files from the same peer. Record message IDs and filenames before changing anything.
2. For protected content, use a compatible TDENC2 reader and the original vault or passphrase to verify and decrypt the manifest locally. Check the schema and all bounds above. A recovery bundle can restore vault keys under the frozen recovery procedure.
3. Resolve documents by message ID and check the expected UUID, ordinal and stored size. Match its protected header digest before decrypting each protected document independently. Check its final record, plaintext size and SHA-256. Never concatenate ciphertext envelopes.
4. Append verified plaintext in numeric index order to a fresh private destination. Compare the total length and SHA-256 against the manifest before renaming it. Choose a safe local filename. Keep all remote originals until recovery is confirmed.
5. If a slice or manifest is missing, preserve the remaining objects and any journal. Filename order alone cannot prove completeness or authenticity. Report incomplete recovery and do not publish it as verified.

No standalone recovery executable is supplied by this proposal.
