[CmdletBinding()]
param(
  [string]$OutputPath,
  [ValidatePattern('\A[0-9a-fA-F]{64}\z')]
  [string]$ExpectedSha256
)

$ErrorActionPreference = "Stop"
$downloadUrl = "https://aka.ms/vc14/vc_redist.x64.exe"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

# Apply the same publisher and optional digest checks to both sources.
function Get-VerifiedRuntimeHash([string]$Path) {
  $file = Get-Item -LiteralPath $Path
  if ($file.PSIsContainer -or $file.Length -lt 1MB) { return $null }

  # Valid requires Windows Authenticode trust verification, including the chain.
  $signature = Get-AuthenticodeSignature -LiteralPath $Path
  if ($signature.Status -ne [System.Management.Automation.SignatureStatus]::Valid) {
    return $null
  }
  $signer = $signature.SignerCertificate
  if (!$signer -or $signer.Subject -cnotmatch '\ACN=Microsoft Corporation(?:,|\z)') {
    return $null
  }

  $digest = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
  if ($ExpectedSha256 -and $digest -ine $ExpectedSha256) {
    throw "The runtime does not match the expected SHA-256 digest."
  }
  return $digest
}

if ([string]::IsNullOrWhiteSpace($OutputPath)) {
  $OutputPath = Join-Path $PSScriptRoot "../src-tauri/resources/vc_redist.x64.exe"
}

$resolvedOutputPath = [System.IO.Path]::GetFullPath($OutputPath)
$outputDirectory = Split-Path -Parent $resolvedOutputPath
New-Item -ItemType Directory -Path $outputDirectory -Force | Out-Null

if (Test-Path -LiteralPath $resolvedOutputPath -PathType Container) {
  throw "The runtime output path must be a file."
}
if (Test-Path -LiteralPath $resolvedOutputPath) {
  $digest = Get-VerifiedRuntimeHash $resolvedOutputPath
  if ($digest) {
    Write-Host "Using verified Microsoft-signed runtime: $resolvedOutputPath"
    Write-Host "SHA256: $digest"
    return
  }
  Write-Host "The cached Windows runtime is invalid. Downloading a verified replacement."
}

# Stage beside the destination. Never replace it with an unverified download.
$temporaryFile = Join-Path $outputDirectory ("vc-redist-{0}.exe" -f [guid]::NewGuid())
try {
  Write-Host "Downloading the Microsoft Visual C++ v14 x64 Redistributable..."
  $options = @{}
  if ($PSVersionTable.PSVersion.Major -ge 6) {
    # PowerShell Core uses HttpClient instead of ServicePointManager.
    $options.SslProtocol = 'Tls12'
  }
  Invoke-WebRequest -Uri $downloadUrl -OutFile $temporaryFile -UseBasicParsing @options
  $digest = Get-VerifiedRuntimeHash $temporaryFile
  if (!$digest) {
    throw "The download is too small or lacks a valid Microsoft Corporation signature."
  }

  Move-Item -LiteralPath $temporaryFile -Destination $resolvedOutputPath -Force
  Write-Host "Verified Microsoft-signed runtime: $resolvedOutputPath"
  Write-Host "SHA256: $digest"
}
finally {
  if (Test-Path -LiteralPath $temporaryFile) {
    Remove-Item -LiteralPath $temporaryFile -Force
  }
}
