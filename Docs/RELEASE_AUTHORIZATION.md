# Desktop release authorization

The desktop source branch can be reviewed and pushed while the release hold remains active. A version tag starts the release workflow. An RC tag can publish a public prerelease. Source publication does not authorize either action.

## Owner controls before a release

Configure a GitHub environment named `desktop-release-approval` with actual required reviewers and selected release-tag deployment rules. Protect version tags against unauthorized creation, movement and deletion. Choose an approval arrangement the maintainer can use. A single maintainer may require self-approval to remain possible. Verify the actual environment and tag settings through GitHub before relying on them. [GitHub environment controls](https://docs.github.com/en/actions/reference/workflows-and-actions/deployments-and-environments)

After reviewing the source and acceptance evidence, set these environment variables for the intended operation.

| Variable | Required value |
| --- | --- |
| `RELEASE_HOLD` | `lifted`, only after the owner explicitly approves the named release or a scoped RC exception |
| `RELEASE_APPROVED_SHA` | Full 40-character commit SHA |
| `RELEASE_APPROVED_TREE` | Exact Git tree SHA for that commit |
| `RELEASE_APPROVED_TAG` | Exact version tag, including any RC suffix |

Missing values fail closed. Leave the hold active until approval. The private owner hold record remains the authoritative decision history. These workflow inputs enforce the disposition for a particular Git revision. Changing an input does not by itself constitute owner approval. Clear the approved values or restore the hold after the authorized operation.

The common authorization job runs before release creation, artifact builds and signing-secret access. It requires the public repository, a protected tag, the exact approved commit and tree, main ancestry, matching application versions and changelog, and a real environment with reviewers and selected deployment rules. It checks the environment through GitHub's read-only API. Fixture environment files are refused inside GitHub Actions. The publication job requests approval again and repeats the source check before it downloads and verifies the final assets.

The production Worker, live payments, secret provisioning and private Android release remain separate operations. The release controls do not change supporter identifiers, signing keys, lifetime terms or the three-device allowance.

## Final artifact evidence

Every platform uploads its own packages and signatures to the same draft. Keep `includeUpdaterJson: false` on the Tauri matrix. Concurrent jobs that replace a shared `latest.json` can invalidate another job's download or drop its platform entries.

After all builds finish, release assurance stops if the draft already contains an updater index. It verifies all six updater payload signatures against the configured minisign public key and creates one ten-platform `latest.json` locally from the final files, validated tag and reviewed changelog. Where configured, the SignPath check verifies the final Windows installer without changing that index. Only after the full 18-file inventory passes verification does assurance upload the index once, without overwriting any existing asset. The checksum and three Sigstore bundles bring the final inventory to 22 files.

`node scripts/finalize-release-updater.cjs RELEASE_DIRECTORY` reconstructs the updater map only after all payloads and sidecars verify. `node scripts/verify-release-assets.cjs RELEASE_DIRECTORY` independently checks the inventory, every updater target and signature, version, URL and source SBOM revision. Add `--final` to require all checksums and attestation bundle files. The final publication job downloads again, verifies all digests and updater signatures, and calls `gh attestation verify` bound to the source ref, SHA and release workflow. Provenance uses the default SLSA predicate. Source and Arch SBOM verification explicitly requires `--predicate-type https://cyclonedx.org/bom`, matching the pinned attestation action. The source ref is the full `refs/tags/<tag>` value. No stale platform map is accepted.

The local process tests use synthetic payloads, a disposable Ed25519 key and loopback GitHub fixtures. Run `node --test scripts/e2e/release-authorization.e2e.cjs`. The existing SignPath and Windows updater journeys remain required. Passing local fixtures does not establish actual provider approval, signing, notarization, installer acceptance or hosted provenance.

## Reruns and recovery

A draft carries a source, workflow-run and attempt marker in its body. Reusing an empty draft from that same attempt is allowed. A populated draft or a draft from another revision, run or attempt requires owner reconciliation. Never automatically delete its assets or reuse earlier signatures. A failed matrix can leave a partial draft. Stop and inspect it before choosing a new authorized attempt.

Before any publication approve the exact final source, signing results, source and runtime SBOMs, checksums, attestations, updater map and installed-upgrade evidence. Check RC-to-stable behavior because both builds use the same numeric application version. Preserve the lifetime supporter activation and offline-grace behavior.

For an incident, stop further publication and follow the reviewed recovery runbook. Published tags and release assets must retain their identity. A corrective application release normally needs a higher version. Worker traffic rollback and database restoration require separate operator evidence and authorization.
