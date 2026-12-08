[CmdletBinding()]
param(
  [Parameter(Mandatory)]
  [ValidateSet('PreparePayloads', 'InstallSignedApp', 'VerifySignedInstaller')]
  [string]$Action
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$tauri = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../app/src-tauri'))
$release = Join-Path $tauri 'target/release'
$app = Join-Path $release 'app.exe'
$inputDir = Join-Path $env:RUNNER_TEMP 'signpath-input'
$signedAppDir = Join-Path $env:RUNNER_TEMP 'signpath-signed-app'
$signedSetupDir = Join-Path $env:RUNNER_TEMP 'signpath-signed-installer'
$config = Get-Content -LiteralPath (Join-Path $tauri 'tauri.conf.json') -Raw | ConvertFrom-Json
$setupName = "$($config.productName)_$($config.version)_x64-setup.exe"
$setupDirectory = Join-Path $release 'bundle/nsis'
$setup = Join-Path $setupDirectory $setupName

function Assert-ArtifactFiles([string]$Directory, [string[]]$Names) {
  $root = Get-Item -Force -LiteralPath $Directory
  $children = @(Get-ChildItem -LiteralPath $Directory -Force)
  if (-not $root.PSIsContainer -or ($root.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
      $children.Count -ne $Names.Count) {
    throw "Expected exactly $($Names -join ', ') in $Directory"
  }
  foreach ($child in $children) {
    if ($child.PSIsContainer -or ($child.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $child.Name -cnotin $Names -or $child.Length -eq 0) {
      throw "Unexpected signing artifact: $($child.FullName)"
    }
  }
}

function Assert-SingleSetup {
  $setups = @(Get-ChildItem -LiteralPath $setupDirectory -File -Force -Filter '*-setup.exe')
  if ($setups.Count -ne 1 -or $setups[0].Name -cne $setupName) {
    throw "Expected one $setupName in $setupDirectory"
  }
}

function Get-Signer([string]$Path) {
  $signature = Get-AuthenticodeSignature -LiteralPath $Path
  if ($signature.Status -ne 'Valid' -or $signature.SignatureType -ne 'Authenticode' -or
      -not $signature.SignerCertificate -or -not $signature.TimeStamperCertificate) {
    throw "Expected a valid timestamped embedded Authenticode signature on $Path"
  }
  return $signature.SignerCertificate
}

function Assert-SameFile([string]$First, [string]$Second) {
  if ((Get-FileHash -LiteralPath $First).Hash -ne (Get-FileHash -LiteralPath $Second).Hash) {
    throw "File contents differ: $First and $Second"
  }
}

# A signature appends the aligned certificate table, and updates the PE checksum
# and certificate directory. Compare every other byte of the submitted artifact.
function Get-PeContentHash([string]$Path, [bool]$Signed) {
  $bytes = [IO.File]::ReadAllBytes($Path)
  $pe = [BitConverter]::ToInt32($bytes, 0x3c)
  if ($pe -lt 64 -or $pe -gt $bytes.Length - 192 -or [BitConverter]::ToUInt32($bytes, $pe) -ne 0x4550) {
    throw "Invalid PE header in $Path"
  }
  $optional = $pe + 24
  $directory = switch ([BitConverter]::ToUInt16($bytes, $optional)) {
    0x10b { $optional + 96 }
    0x20b { $optional + 112 }
    default { throw "Invalid PE optional header in $Path" }
  }
  $security = $directory + 4 * 8
  $certStart = [long][BitConverter]::ToUInt32($bytes, $security)
  $certBytes = [long][BitConverter]::ToUInt32($bytes, $security + 4)
  $count = $bytes.Length
  if ($Signed) {
    if ($certStart -le $security + 8 -or $certStart % 8 -ne 0 -or $certBytes -le 0 -or $certStart + $certBytes -ne $count) {
      throw "Unexpected PE certificate table in $Path"
    }
    $count = [int]$certStart
  } elseif ($certStart -ne 0 -or $certBytes -ne 0) {
    throw "Expected an unsigned signing input: $Path"
  }
  [Array]::Clear($bytes, $optional + 64, 4)
  [Array]::Clear($bytes, $security, 8)
  $digest = [Security.Cryptography.IncrementalHash]::CreateHash('SHA256')
  try {
    $digest.AppendData($bytes, 0, $count)
    $digest.AppendData([byte[]]::new((8 - $count % 8) % 8))
    return [Convert]::ToHexString($digest.GetHashAndReset())
  } finally { $digest.Dispose() }
}

function Assert-SignedCopy([string]$Unsigned, [string]$Signed) {
  if ((Get-PeContentHash $Unsigned $false) -ne (Get-PeContentHash $Signed $true)) {
    throw "The signed result contains different program bytes from $Unsigned"
  }
}

function Get-ExtractedFile([string]$Directory, [string]$Name) {
  $files = @(Get-ChildItem -LiteralPath $Directory -Filter $Name -File -Force -Recurse)
  if ($files.Count -ne 1) { throw "Expected exactly one packaged $Name, found $($files.Count)" }
  return $files[0].FullName
}

function Read-SetupPayloads([string]$Installer, [string]$Directory) {
  $command = Get-Command 7z.exe -CommandType Application -ErrorAction SilentlyContinue
  $sevenZip = if ($command) { $command.Source } else { Join-Path $env:ProgramFiles '7-Zip/7z.exe' }
  & $sevenZip x -y "-o$Directory" '-ir!app.exe' '-ir!uninstall.exe' '-ir!vc_redist.x64.exe' '-ir!MicrosoftEdgeWebview2Setup.exe' -- $Installer | Out-Host
  if ($LASTEXITCODE -ne 0) { throw "7-Zip extraction failed for $Installer" }
  foreach ($name in @('vc_redist.x64.exe', 'MicrosoftEdgeWebview2Setup.exe')) {
    $file = Get-ExtractedFile $Directory $name
    $publisher = Get-Signer $file
    # Compare the certificate's actual organization RDN, including its OID.
    $organizations = @($publisher.SubjectName.EnumerateRelativeDistinguishedNames() | Where-Object {
      -not $_.HasMultipleElements -and $_.GetSingleElementType().Value -eq '2.5.4.10'
    })
    if ($organizations.Count -ne 1 -or $organizations[0].GetSingleElementValue() -cne 'Microsoft Corporation') {
      throw "Unexpected publisher on packaged $name"
    }
  }
  return Get-ExtractedFile $Directory 'app.exe'
}

if ($Action -eq 'InstallSignedApp') {
  Assert-ArtifactFiles $signedAppDir @('app.exe', 'uninstall.exe')
  $applicationSigner = Get-Signer (Join-Path $signedAppDir 'app.exe')
  $uninstallerSigner = Get-Signer (Join-Path $signedAppDir 'uninstall.exe')
  if ($applicationSigner.Thumbprint -ne $uninstallerSigner.Thumbprint) { throw 'App and uninstaller have different signers.' }
  foreach ($name in @('app.exe', 'uninstall.exe')) {
    Assert-SignedCopy (Join-Path $inputDir $name) (Join-Path $signedAppDir $name)
  }
  Copy-Item -LiteralPath (Join-Path $signedAppDir 'app.exe') -Destination $app -Force
  return
}

Assert-SingleSetup
$scratch = Join-Path $env:RUNNER_TEMP ('signpath-inspect-' + [guid]::NewGuid().ToString('N'))
[void](New-Item -Path $scratch -ItemType Directory)
try {
  if ($Action -eq 'PreparePayloads') {
    $packagedApp = Read-SetupPayloads $setup $scratch
    # Tauri 2.12.4 restores target/release/app.exe after each bundle. Reproduce
    # its first marker replacement in memory to identify the exact packaged PE.
    $expected = [IO.File]::ReadAllBytes($app)
    $offset = [Text.Encoding]::ASCII.GetString($expected).IndexOf('__TAURI_BUNDLE_TYPE_VAR_UNK', [StringComparison]::Ordinal)
    if ($offset -lt 0) { throw 'Missing Tauri bundle marker in the original build.' }
    [Text.Encoding]::ASCII.GetBytes('__TAURI_BUNDLE_TYPE_VAR_NSS').CopyTo($expected, $offset)
    if ([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($expected)) -ne (Get-FileHash -LiteralPath $packagedApp).Hash) {
      throw 'The NSIS application differs from the expected patched Cargo executable.'
    }
    [void](New-Item -Path $inputDir -ItemType Directory)
    Copy-Item -LiteralPath $packagedApp -Destination (Join-Path $inputDir 'app.exe')
    $captured = Join-Path $env:RUNNER_TEMP 'signpath-unsigned-uninstall.exe'
    Assert-SameFile (Get-ExtractedFile $scratch 'uninstall.exe') $captured
    Copy-Item -LiteralPath $captured -Destination (Join-Path $inputDir 'uninstall.exe')
    Assert-ArtifactFiles $inputDir @('app.exe', 'uninstall.exe')
    Remove-Item -LiteralPath $setup
    return
  }

  Assert-ArtifactFiles $signedSetupDir @($setupName)
  Assert-ArtifactFiles $signedAppDir @('app.exe', 'uninstall.exe')
  $signedSetup = Join-Path $signedSetupDir $setupName
  $installerSigner = Get-Signer $signedSetup
  Assert-SignedCopy $setup $signedSetup
  $packagedApp = Read-SetupPayloads $signedSetup $scratch
  $applicationSigner = Get-Signer $packagedApp
  $packagedUninstaller = Get-ExtractedFile $scratch 'uninstall.exe'
  $uninstallerSigner = Get-Signer $packagedUninstaller
  Assert-SameFile $packagedUninstaller (Join-Path $signedAppDir 'uninstall.exe')
  if ($applicationSigner.Thumbprint -ne $installerSigner.Thumbprint -or $uninstallerSigner.Thumbprint -ne $installerSigner.Thumbprint) {
    throw 'Installer and payload publisher certificates differ.'
  }
  Assert-SameFile $packagedApp (Join-Path $signedAppDir 'app.exe')
  Assert-SameFile $packagedApp $app
  Copy-Item -LiteralPath $signedSetup -Destination $setup -Force
  Assert-SameFile $signedSetup $setup
} finally {
  Remove-Item -LiteralPath $scratch -Recurse -Force
}
