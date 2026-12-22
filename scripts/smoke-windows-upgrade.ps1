[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:GITHUB_EVENT_NAME -ne 'pull_request') {
  throw 'Historical installers run only on disposable, hosted Windows PR runners.'
}

# Hold the same OS account and NSIS destination across the update. Historical
# programs are never launched by the signing or publication workflow.
$installRoot = Join-Path $env:RUNNER_TEMP 'telegram-drive-upgrade-control'
if (Test-Path -LiteralPath $installRoot) { throw 'Expected a clean installer destination.' }
$controls = [ordered]@{
  '4.6.0' = '4c2120ba4d4a77bdc0bbf89893ef5dafa99587a399d366da055caf24d5f6e841'
  '4.7.0' = '78aea8e7f7cd4b14656a00988c52a2092ae4d22fcc46d2c934134af0bb2af3f1'
}
foreach ($version in $controls.Keys) {
  $name = "Telegram.Drive_${version}_x64-setup.exe"
  $installer = Join-Path $env:RUNNER_TEMP $name
  Invoke-WebRequest -Uri "https://github.com/caamer20/Telegram-Drive/releases/download/v$version/$name" -OutFile $installer
  if ((Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash -ne $controls[$version]) {
    throw "Historical installer digest mismatch for $version"
  }
  $installation = Start-Process -FilePath $installer -ArgumentList @('/S', "/D=$installRoot") -PassThru
  if (-not $installation.WaitForExit(120000)) { Stop-Process -Id $installation.Id -Force; throw "Install timed out for $version" }
  if ($installation.ExitCode -ne 0) { throw "Install failed for $version" }
  $app = Get-Item -LiteralPath (Join-Path $installRoot 'app.exe')
  $actual = $app.VersionInfo
  if ("$($actual.FileMajorPart).$($actual.FileMinorPart).$($actual.FileBuildPart)" -ne $version) {
    throw "Installed historical version does not match $version"
  }
  $mode = if ($version -eq '4.6.0') { 'fresh' } else { 'upgrade' }
  & node (Join-Path $PSScriptRoot 'smoke-windows-interaction.cjs') $app.FullName $version $mode
  if ($LASTEXITCODE -ne 0) { throw "Windows comparison could not complete for $version" }
}
