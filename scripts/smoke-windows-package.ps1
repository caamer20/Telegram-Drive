[CmdletBinding()]
param([string]$BundleDirectory = 'app/src-tauri/target/release/bundle/nsis')
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'Run installer smoke only in a disposable Windows CI user/VM.' }
$installers = @(Get-ChildItem -Path $BundleDirectory -Filter '*-setup.exe' -File)
if ($installers.Count -eq 0) { throw 'No packaged NSIS installer found.' }
$upgrade = $env:GITHUB_EVENT_NAME -eq 'pull_request'
$version = (Get-Content -LiteralPath (Join-Path $PSScriptRoot '../app/package.json') -Raw | ConvertFrom-Json).version
foreach ($installer in $installers) {
  $installRoot = if ($upgrade) {
    Join-Path $env:RUNNER_TEMP 'telegram-drive-upgrade-control'
  } else {
    Join-Path $env:TEMP ('telegram-drive-installer-smoke-' + [guid]::NewGuid().ToString('N'))
  }
  if ($upgrade -and !(Test-Path -LiteralPath (Join-Path $installRoot 'app.exe') -PathType Leaf)) {
    throw 'Missing the in-place Windows upgrade control'
  }
  $startupFailure = $null
  try {
    # NSIS requires /D last and without surrounding quotes. This generated TEMP
    # path is not accepted from untrusted caller input.
    $installation = Start-Process -FilePath $installer.FullName -ArgumentList @('/S', "/D=$installRoot") -PassThru
    if (-not $installation.WaitForExit(120000)) { Stop-Process -Id $installation.Id -Force; throw 'Installer smoke timed out.' }
    if ($installation.ExitCode -ne 0) { throw "Installer failed: $($installation.ExitCode)" }
    $applications = @(Get-ChildItem -Path $installRoot -Filter '*.exe' -File | Where-Object { $_.Name -notmatch 'uninstall|vc_redist' })
    if ($applications.Count -ne 1) { throw "Expected one installed application, found $($applications.Count)" }
    $actual = $applications[0].VersionInfo
    if ("$($actual.FileMajorPart).$($actual.FileMinorPart).$($actual.FileBuildPart)" -ne $version) {
      throw "The installed application does not match the candidate $version"
    }
    if ($env:WINDOWS_SIGNING_PROVIDER -eq 'signpath') {
      $signedDir = Join-Path $env:RUNNER_TEMP 'signpath-signed-app'
      foreach ($name in @('app.exe', 'uninstall.exe')) {
        $installed = Join-Path $installRoot $name
        $expected = Join-Path $signedDir $name
        if ((Get-FileHash -LiteralPath $installed).Hash -ne (Get-FileHash -LiteralPath $expected).Hash) {
          throw "Installed $name differs from the verified SignPath payload."
        }
      }
    }
    $token = & node -e 'process.stdout.write("0" + require("node:crypto").randomBytes(16).toString("hex").slice(1))'
    if ($LASTEXITCODE -ne 0) { throw 'Could not generate private smoke nonce.' }
    & node (Join-Path $PSScriptRoot 'packaged-startup-smoke.cjs') --disposable-user --executable $applications[0].FullName --run-token $token --expected-bundle-type nsis
    if ($LASTEXITCODE -ne 0) { throw 'Packaged Windows startup readiness failed.' }
    $mode = if ($upgrade) { 'upgrade' } else { 'fresh' }
    & node (Join-Path $PSScriptRoot 'smoke-windows-interaction.cjs') $applications[0].FullName $version $mode
    if ($LASTEXITCODE -ne 0) { throw 'Installed Windows interaction or restart failed.' }
  } catch { $startupFailure = $_; throw }
  finally {
    try { if (Test-Path $installRoot) { Remove-Item -Recurse -Force $installRoot } }
    catch { if ($null -eq $startupFailure) { throw }; Write-Warning "Installer cleanup also failed: $_" }
  }
}
# Registry/shortcuts/keyring effects are confined to the disposable CI VM, not
# considered isolated by /D or environment-variable overrides alone.
