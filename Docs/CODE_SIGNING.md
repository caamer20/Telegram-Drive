# Desktop Code Signing

## Code Signing Policy

Telegram Drive has selected SignPath Foundation as its primary Windows Authenticode provider. Foundation approval, credential provisioning and a real signed release are pending. For v4.2.1 and other existing downloads, use the release notes and the signatures of the actual files to identify the publisher. The Foundation program uses a hardware security module to hold the signing key. [Foundation program](https://signpath.org/) · [Conditions for open-source projects](https://signpath.org/terms)

### Who may sign a release

| Role | Member | Responsibility |
| --- | --- | --- |
| Committer | [Cameron Amer (`caamer20`)](https://github.com/caamer20) | Maintains the public source and release workflow and merges reviewed changes. |
| Reviewer | Cameron Amer | Reviews contributions from other authors, including dependency, build-script and workflow changes, before merging. |
| Approver | Cameron Amer | Manually checks the release commit, tag, workflow run and intended files, then approves each signing request in SignPath. |

Members must use multi-factor authentication on GitHub and SignPath. The workflow token may submit requests. Approval belongs to the human approver.

GitHub ruleset **28923662** protects `main` against deletion and force pushes. Its seven required checks are `Browser journeys and bundle assurance`, `native-e2e`, `supporter-service / verify`, `npm advisories and licenses (supporter-service)`, `Release assurance CLI end-to-end`, `Rust advisories, licenses, bans, and sources` and `i18n-check`. [Main ruleset](https://github.com/caamer20/Telegram-Drive/rules/28923662)

Sign only from the public repository's release workflow on GitHub-hosted runners, with third-party Actions pinned to full commit SHAs. Configure a separate GitHub tag ruleset for release tags before enabling SignPath. Restrict tag creation to release maintainers and protect tags against movement and deletion. The signing job requires a protected version tag and a commit reachable from `main`. Configure the SignPath trusted build system for this repository and workflow. Verify the exact tag, commit and artifact IDs at approval. [Release workflow](../.github/workflows/release.yml) · [SignPath GitHub integration](https://docs.signpath.io/trusted-build-systems/github)

### Software, privacy and support

The project's application code is open source under `GPL-3.0-only`. The desktop build has removed UnRAR. The Foundation signing scope covers project-built executables from public source. The Windows installer also carries open-source installer components and two Microsoft redistributables, the Visual C++ runtime installer (`vc_redist.x64.exe`) and the WebView2 bootstrapper. Preserve the Microsoft signatures and third-party licenses. Disclose the redistributables to the Foundation for review under its system-library provisions. [Project license](../LICENSE) · [Windows bundle configuration](../app/src-tauri/tauri.windows.release.conf.json)

Files and authentication go directly to Telegram over MTProto. The desktop client has no always-on first-party usage telemetry or file-activity tracking. Crash reporting requires opt-in and is off by default. Telegram Drive sends no file activity to advertisers. A free build can load a labeled sponsor banner whose provider receives network and browser information and may receive WebView cookies. A verified one-time **$5.00 USD** supporter purchase removes ads for life on up to three supported devices. Every feature is available free. [Privacy Policy](../PRIVACY.md) · [Security Policy and private reporting](../SECURITY.md) · [Supporter Terms](../SUPPORTER_TERMS.md)

The Foundation requires installation-time privacy disclosure and disable controls for applicable data transfers. Tell the Foundation how free-tier sponsor requests work and show the actual installer during review. The current NSIS configuration provides no dedicated privacy page or sponsor opt-out at installation. Address applicable requirements with the Foundation before signing. Third-party services publish their own policies. [Telegram](https://telegram.org/privacy) · [Adsterra](https://adsterra.com/privacy-policy-managed/) · [PayPal](https://www.paypal.com/us/legalhub/paypal/privacy-full) · [Cloudflare](https://www.cloudflare.com/privacypolicy/)

After Foundation approval and the first verified signed release, add the following linked credit and a **Code Signing Policy** link to the README, product download page (`Docs/Telegram-Drive.html`) and release notes. Use the wording “Free code signing provided by SignPath.io, certificate by SignPath Foundation.” Use the [SignPath.io](https://signpath.io/) and [SignPath Foundation](https://signpath.org/) destinations for those names.

## Verify an unsigned desktop download

Download the installer and `SHA256SUMS.txt` from the same desktop release. On macOS run `shasum -a 256 ./ARTIFACT`, on Linux run `sha256sum ./ARTIFACT`, or on Windows run `Get-FileHash .\ARTIFACT -Algorithm SHA256`. Substitute the installer filename and compare the entire digest with its entry in the manifest.

Use GitHub CLI to verify the build provenance against the release workflow and exact tag. Replace `ARTIFACT` with the filename and `TAG` with the matching release tag.

```bash
gh attestation verify ./ARTIFACT --repo caamer20/Telegram-Drive \
  --signer-workflow caamer20/Telegram-Drive/.github/workflows/release.yml \
  --source-ref refs/tags/TAG
```

Proceed only when the digest matches and the attestation verifies. OS publisher signing and macOS notarization have separate acceptance steps below.

## macOS: Developer ID and notarization

Requires an Apple Developer Program membership.

| Setting | Kind | Value |
| :--- | :--- | :--- |
| `APPLE_CERTIFICATE` | Secret | Base64 of the exported Developer ID Application certificate (`.p12`) |
| `APPLE_CERTIFICATE_PASSWORD` | Secret | Password chosen when exporting the `.p12` |
| `APPLE_SIGNING_IDENTITY` | Secret | For example `Developer ID Application: Name (TEAMID)` |
| `APPLE_API_ISSUER` | Secret | App Store Connect API issuer ID |
| `APPLE_API_KEY` | Secret | App Store Connect API key ID |
| `APPLE_API_KEY_P8` | Secret | Contents of the `AuthKey_<key id>.p8` file |

The build signs with the hardened runtime and the existing `entitlements.plist`, submits the application for notarization, and staples the ticket. A later step fails the release unless `codesign --verify`, `stapler validate`, and Gatekeeper assessment all accept the application and its identifier is unchanged.

## Windows signing configuration

Set up **one** provider. A partial provider configuration or simultaneous SignPath and Azure configuration fails the Windows build. With neither configured, the workflow warns and permits an unsigned build during the transition. Azure is an alternative selected by configuration. A failed signing request stops that build. The Tauri updater key verifies application updates. The application continues to use its existing identifier and supporter credential service, `com.cameronamer.telegramdrive` and `com.cameronamer.telegramdrive.supporter` respectively.

### SignPath Foundation

After approval, set the following under the repository's **Settings → Secrets and variables → Actions**. Grant the API token only submitter access to the approved project and policy. Set manual approval for both requests.

| Setting | Kind | Value |
| --- | --- | --- |
| `SIGNPATH_API_TOKEN` | Secret | SignPath submitter API token |
| `SIGNPATH_ORG_ID` | Variable | SignPath organization ID |
| `SIGNPATH_PROJECT_SLUG` | Variable | Approved project slug |
| `SIGNPATH_POLICY_SLUG` | Variable | Signing policy slug requiring an approver |
| `SIGNPATH_APP_ARTIFACT_CONFIG` | Optional variable | Defaults to `windows-app-exe` |
| `SIGNPATH_INSTALLER_ARTIFACT_CONFIG` | Optional variable | Defaults to `windows-nsis-installer` |

Configure these two artifacts in the SignPath dashboard. GitHub uploads a ZIP for each request. Use a `<zip-file>` root, explicit project-owned `<pe-file>` entries and `<authenticode-sign/>`. Both requests supply the validated application version from `app/package.json` as the SignPath `version` string parameter. On enrollment, inspect `(Get-Item -LiteralPath $file).VersionInfo | Select-Object ProductName, ProductVersion` for each PE below. Configure each entry’s `product-name` and `product-version` restrictions to enforce the project identity (configured as `Telegram Drive`) and that exact build version. Confirm how each Windows version resource formats the number, including any trailing zero. Resolve mismatches before approval. Limit permitted paths to the entries in the table. SignPath documents ZIP as a composite format and PE files as individual signing targets. Its reference lists no NSIS format for signing inside a finished installer. [Artifact configuration reference](https://docs.signpath.io/artifact-configuration/reference)

| Configuration | ZIP entries to sign |
| --- | --- |
| `windows-app-exe` | `app.exe` and the NSIS-generated `uninstall.exe` |
| `windows-nsis-installer` | The unsigned setup entry `Telegram Drive_<version>_x64-setup.exe`. The distributed asset is `Telegram.Drive_<version>_x64-setup.exe` |

1. Build the Windows release executable and prepare a local NSIS bundle. Take the application bytes that NSIS will actually install, and capture the generated uninstaller using `!uninstfinalize`. Submit both as the first artifact and wait for approval. [NSIS uninstaller signing](https://nsis.sourceforge.io/Signing_an_Uninstaller_externally)
2. Verify valid Authenticode signatures and timestamps on both returned executables. Bundle the signed app and uninstaller with `tauri bundle --no-binary-patching --no-sign`. Submit the installer as the second artifact. After signing, check the final setup executable and the app extracted from it with 7-Zip for valid Authenticode signatures and timestamps. Check the uninstaller actually written by the setup program during the Windows installation smoke test.
3. Generate the Tauri updater signature from the final signed installer. Upload those exact bytes and matching `.sig` to the draft. After all platform jobs finish, use the final assets for `latest.json`, `SHA256SUMS.txt` and the provenance attestations.

### Azure Artifact Signing

Requires an Azure Artifact Signing (formerly Trusted Signing) account with a certificate profile, and an app registration that has the certificate profile signer role. The workflow installs `artifact-signing-cli` 0.11.0, which calls `signtool` on the runner.

| Setting | Kind | Value |
| :--- | :--- | :--- |
| `AZURE_CLIENT_ID` | Secret | App registration client ID |
| `AZURE_CLIENT_SECRET` | Secret | App registration client secret |
| `AZURE_TENANT_ID` | Secret | Directory (tenant) ID |
| `AZURE_TRUSTED_SIGNING_ENDPOINT` | Variable | For example `https://eus.codesigning.azure.net` |
| `AZURE_TRUSTED_SIGNING_ACCOUNT` | Variable | Signing account name |
| `AZURE_TRUSTED_SIGNING_PROFILE` | Variable | Certificate profile name |

The application executable and the installer are signed and timestamped. A later step fails the release unless both carry a valid, timestamped Authenticode signature. An OV or EV certificate held on a hardware token cannot be used from a hosted runner; it needs a different sign command.

## First signed release: required acceptance

Run these on real machines before publishing the first signed release. They are not automated.

1. **Update from the last unsigned release.** Install the previous release, sign in, then update in the app. The session, settings, encryption vault, and folder layout must be unchanged.
2. **Supporter activation survives the update.** On a machine with an active $5 lifetime activation, update and confirm the supporter status is still active and no sponsor placement appears. On macOS the first signed build has a new code identity, so the system may ask once for permission to read the existing Keychain items.
   - Choosing **Always Allow** must restore the activation with no further prompts.
   - Choosing **Deny**, or dismissing the prompt, must not show advertisements or a purchase prompt to an existing purchaser. The stored entitlement token still verifies without the Keychain; only refresh and recovery-code display need it.
   - If either case fails, do not publish. Existing purchasers must never be asked to pay again.
3. **Recovery code.** Restore the activation with its recovery code on a second machine running the signed build.
4. **Windows 11 Smart App Control.** Use the proposed first SignPath-signed candidate, `v4.6.0-rc.1`, on a clean device with Smart App Control **On**. Download via a browser. Check the publisher and timestamp on the setup executable, installed app and uninstaller. Exercise a clean install and launch, an upgrade from the previous installation and its first launch, and uninstallation. Record any block and the affected filename. Record browser/SmartScreen reputation prompts separately. Complete the supporter and recovery checks above before requiring signing on stable tags. [Microsoft’s Smart App Control test guide](https://learn.microsoft.com/windows/apps/develop/smart-app-control/test-your-app-with-smart-app-control)
5. **macOS Gatekeeper.** Download the notarized candidate with a browser on a clean Mac. Gatekeeper must allow opening it without the unidentified-developer dialog.

## Rehearsal

Local assurance exercises configuration and artifact handling with synthetic inputs. Foundation approval and an owner-authorized, protected public RC tag are prerequisites for the first real SignPath run. Keep the release hold active pending installed-device and supporter acceptance.
