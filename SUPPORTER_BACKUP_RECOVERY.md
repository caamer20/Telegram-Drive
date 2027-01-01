# Supporter D1 Backup and Recovery

The `Supporter D1 Backup` workflow is designed to export production D1 once daily. It runs `scripts/supporter-backup.cjs`, restores the export into private disposable SQLite, compresses it, uploads a SHA-256 sidecar and downloads both objects again. It verifies the downloaded digest, integrity, foreign keys, migration ledger, complete application schema, webhook columns and matching snapshot row counts before reporting success. Successful scheduled operation and current private archive availability require separate operator evidence. Backup objects use this layout:

```text
d1/telegram-drive-supporter/YYYY/MM/DD/telegram-drive-supporter-YYYYMMDDTHHMMSSZ.sql.gz
d1/telegram-drive-supporter/YYYY/MM/DD/telegram-drive-supporter-YYYYMMDDTHHMMSSZ.sql.gz.sha256
```

Cloudflare D1 Time Travel remains the fastest recovery option for a recent accidental write. The R2 SQL exports provide independent, longer-term recovery from a bad migration, dropped table, or incident outside the Time Travel retention window.

## Runtime separation and initial setup status

This independent backup workflow was introduced with v3.5.0. Earlier releases did not run it, which is why missing backup credentials did not previously appear as a GitHub Actions failure.

The scheduled job intentionally validates all required GitHub secrets before it contacts production D1. If configuration is missing, it exits with an error before exporting, uploading, or modifying supporter data. The failure means that a new independent R2 recovery copy was not created; it does **not** mean that checkout, license activation, entitlement refresh, recovery codes, ad removal, the live Worker, or production D1 stopped working.

Backup health must never become a runtime dependency of the $5 lifetime supporter flow. Do not disable or mark this job successful merely to hide missing disaster-recovery configuration. Either complete the one-time private R2 setup below or make an explicit repository-owner decision to remove this backup strategy and accept the reduced recovery protection.

## One-time setup

Confirm that R2 is enabled on the account hosting D1. Create a dedicated private [R2 bucket](https://developers.cloudflare.com/r2/buckets/create-buckets/). Leave public access disabled. Create a separate [R2 token](https://developers.cloudflare.com/r2/api/tokens/) with Object Read & Write limited to this bucket. Use its S3 access key pair. Configure the following GitHub Actions repository secrets without surrounding spaces or line breaks.

- `CLOUDFLARE_BACKUP_API_TOKEN` — use a dedicated token limited to the supporter account. Cloudflare's [D1 export endpoint](https://developers.cloudflare.com/api/d1/methods/export/) requires D1 Write even for an export. Grant no Worker deployment rights. Keep the token separate from the deployment and R2 credentials. Wrangler receives it as `CLOUDFLARE_API_TOKEN`.
- `CLOUDFLARE_ACCOUNT_ID`
- `R2_ACCESS_KEY_ID`
- `R2_SECRET_ACCESS_KEY`
- `R2_BACKUP_BUCKET` — the private bucket name

Cloudflare may briefly pause queries during an export. Choose a quiet window for the first run. After the owner authorizes setup, verify the exact workflow on protected `main`, run it manually and confirm the private archive and checksum. Record two consecutive successful scheduled runs and a private restore drill. Enable Actions failure notifications for the operator and alert independently when the latest verified object is older than the agreed recovery interval. A workflow run failure emits a generic annotation. No automated notification proves the last restore date. Verify both backup age and restore-drill age operationally. Configure an R2 lifecycle rule appropriate for the project's recovery policy; 90 days is the minimum recommended starting point. Protect or replicate the bucket separately if the threat model includes account-wide Cloudflare loss.

## Local recovery rehearsal

From `supporter-service/`, run `node --test tests/e2e/restore-drill.mjs` after installing the locked dependencies. The drill creates synthetic purchases, exports local D1 SQL, checks a gzip archive against its SHA-256 sidecar, stops the source Worker, and imports into a fresh local D1. It compares schema and row contents, then exercises receipt delivery, refresh, device recovery, the three-device limit, pending checkout and refund redelivery. Key material and the database archive occupy separate, private temporary directories that are deleted after the drill.

The owner confirmed the production entitlement signing JWK, recovery lookup key and recovery encryption key exist only in Cloudflare Worker Secrets. No separate offline copies are currently available. D1 exports and Time Travel cannot recover those secrets after full-account loss. The owner accepted this reduced posture. Preserve the current keys and identifiers. Any change to custody requires a separately approved plan. For in-place recovery, an authorized custodian must retain access to the existing Worker secret store. Record who can restore them and where the access procedure is kept. Verify the signing public key against the one in the candidate, and exercise the restored keys on a dedicated test account. Keep secrets and recovery codes out of evidence and logs. Record the result of the real backup and signed-upgrade exercises separately.

### Rehearsal on 2026-11-19

The local drill restored the SQL archive into a fresh D1 and verified receipt delivery, refresh, device limits, pending checkout, and refusal of a refunded purchase using separately recovered synthetic keys. On an Android 36 emulator with WebView 133, the prior and candidate applications verified the same device-bound entitlement before and after a signed in-place upgrade and relaunch with networking disabled. Those builds shared a disposable signing certificate. A separate offline upgrade of the original distribution-signed Android 4.1.0 and 4.1.3 APKs on Android 7 preserved package identity, installation time, application data and permission.

PayPal was simulated. Production archive availability, custodian access to production keys, physical devices, and desktop signed-upgrade acceptance require their own evidence.

## Quarterly restore drill

Perform restore drills against a new D1 database. Never use the production database as a test target.

1. Select an archive and its matching `.sha256` object from R2.
2. Download both with an S3-compatible client using the R2 endpoint `https://<ACCOUNT_ID>.r2.cloudflarestorage.com`.
3. Run `sha256sum -c <archive>.sha256` from the directory containing both files.
4. Decompress the archive with `gzip -dc <archive>.sql.gz > supporter-restore.sql`.
5. Create a temporary D1 database, then import the SQL with `npx wrangler d1 execute <temporary-database> --remote --file=supporter-restore.sql`.
6. Check the restored migration ledger. Compare row counts with the record for that snapshot, including zero counts for empty tables. Check `checkout_claims`, `entitlements`, `entitlement_devices`, `activation_challenges` and `webhook_events`. Include `payment_revocations` for every snapshot with `0002_webhook_recovery.sql` applied.
7. Confirm active and revoked entitlements, device bindings, PayPal order/capture IDs, and recovery lookup hashes are present. Do not attempt to decrypt recovery-code ciphertext during a drill.
8. Delete the temporary drill database only after recording the date, selected backup key, checksum result, row counts, and operator.

## Production recovery

Recovery changes live payment state and must use a reviewed incident plan.

1. Stop supporter-service deployment and migration jobs, record the incident time, and take a fresh export if the database is still readable.
2. Prefer D1 Time Travel for a recent, precisely bounded bad write. Record the pre-restore bookmark so the operation can be undone.
3. For R2 recovery, verify the checksum and import into a newly created D1 database as described above. Do not import over the damaged production database.
4. Validate schema, row counts, representative active/revoked records, and foreign-key relationships in the new database.
5. Update the Worker's D1 binding to the new database ID, deploy, and run `/health`, checkout-status, activation, refresh, and revocation smoke tests before reopening payment traffic.
6. Retain the damaged database and incident artifacts until the recovery has been reviewed and the retention requirement has passed.

The exports contain payment identifiers, entitlement records, cryptographic device identifiers, and encrypted recovery-code material. Keep the R2 bucket private, scope credentials narrowly, and never publish backup artifacts as GitHub Actions artifacts or commit them to the repository.

## Private process boundaries

Dependency installation runs without Cloudflare or R2 credentials. Only the backup step receives them. The wrapper builds separate child environments so Wrangler never receives R2 credentials and AWS CLI never receives the Cloudflare token. It disables Wrangler metrics, redirects child output into captured memory, limits output and time, and keeps logs, SQL, restored copies and user configuration in a mode-0700 temporary directory with mode-0600 files. Success prints only UTC, digest and generic verification status. Failure prints only the stage. Never enable shell tracing, publish raw child logs, upload backup artifacts to Actions or copy a signed export URL into a ticket. Wrangler may print a one-hour download URL, so suppressing only SQL output is insufficient.

The wrapper restores the same exported snapshot before upload and after download. Counts prove that snapshot survived the object-store round trip. They do not assert that live row counts remained unchanged during export. A deliberate pre-change production backup must compare live evidence during its authorized quiet window and follow the documented retry/abort rule. Scheduled backup status remains independent of Worker deployment and all runtime operations.

The local process suite uses a fake exporter and a filesystem object store. Run `node --test scripts/e2e/backup.e2e.cjs`. It verifies successful recovery, output canaries on both streams, separate credential scopes, cleanup, corruption, truncation, missing objects, schema, migration and foreign-key rejection. This suite does not contact Cloudflare or R2. The existing local workerd restore drill separately exercises entitlement behavior.

## Deployment rehearsal and receipt reconciliation

The manual Supporter Service workflow verifies the Worker and can rehearse local packaging without credentials. A request with `deploy=true` fails explicitly before any live operation and points to the operator runbook. The former unconditional migration and plain deployment path did not enforce the TD-020 safeguards. Re-enable automated production writes only after a reviewed operator-controlled workflow reproduces them and its protected environment is actually configured.

For a separately authorized staging rehearsal, record the current source with `node scripts/verify-supporter-deployment.cjs --source-summary`. Use a dedicated `telegram-drive-supporter-staging` target with synthetic purchase data and independent staging keys. Give the private receipt a `recordedAt` UTC timestamp and reconcile it within one hour. Collect before and after secret names, ordered migration names, sole-traffic version IDs, health responses, the source fingerprint, restore-verified backup digest and counts, schema/webhook verification and a fresh Time Travel bookmark. Keep these records in private storage. Never put secret values in the receipt.

In `backup.sourceCounts` and `backup.restoredCounts`, record exactly the application tables listed in step 6 of the [quarterly restore drill](#quarterly-restore-drill) for the ledger in `before.ledger`. Record each count as a nonnegative integer. Both inventories must match even when a migration will add a table during deployment.

Reconcile the private receipt using `node scripts/verify-supporter-deployment.cjs --receipt PRIVATE_FILE --origin STAGING_HTTPS_ORIGIN --public-key STAGING_PUBLIC_KEY`. The verifier accepts staging targets only. It compares the checked-out source, exact eight-name inventories, contiguous initial ledger and full final ledger, matching archive digests and counts, schema checks, unchanged public contract, `keepVars`, `workersDev` and 100% traffic on the intended before/after version. It validates supplied evidence and makes no service request. The process E2E contains the receipt format and failure cases. Source summary fingerprints include service source, migrations, package manifests, lockfile and configuration. Never equate this receipt check with independently observing a live deployment.

A future authorized production change must still collect its own private backup, integrity and schema evidence, names-only secret inventory and source fingerprint before writing. Apply only the expected migration, deploy with `--keep-vars`, then verify all eight secret names, full ledger/schema, sole traffic and the exact health contract. Abort before mutation on mismatches. On a post-deploy regression, follow the verified previous-Worker traffic rollback and recheck health. Database recovery needs its own reviewed plan because rewinding payment state can discard newer purchases. Scheduled backup health cannot gate this operator path.
