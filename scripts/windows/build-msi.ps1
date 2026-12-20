param(
  [string]$BinDir = "target/x86_64-pc-windows-msvc/release",
  [string]$DriverDir = "",
  [string]$OutDir = "target/msi",
  [string]$ProductVersion = "0.1.0",
  [switch]$IncludeDriver,
  [string]$SignThumbprint = $env:VOXID_WIN_SIGN_THUMBPRINT
)

$ErrorActionPreference = "Stop"

# Build VoxidSetup.msi via WiX Toolset v4/v5 (root ADR 0202).
if (-not (Get-Command wix -ErrorAction SilentlyContinue)) {
  Write-Warning "WiX Toolset ('wix') not found; skipping MSI build."
  exit 0
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$msiOut = Join-Path $OutDir "VoxidSetup.msi"
$includeDriverVal = if ($IncludeDriver.IsPresent) { "1" } else { "0" }

$args = @(
  "build",
  "packaging/windows/VoxidSetup.wxs",
  "-d", "ProductVersion=$ProductVersion",
  "-d", "BinDir=$BinDir",
  "-d", "DriverDir=$DriverDir",
  "-d", "IncludeDriver=$includeDriverVal",
  "-o", $msiOut
)

& wix @args
if ($LASTEXITCODE -ne 0) {
  exit $LASTEXITCODE
}

if (-not [string]::IsNullOrWhiteSpace($SignThumbprint)) {
  if (Get-Command signtool -ErrorAction SilentlyContinue) {
    & signtool sign /sha1 $SignThumbprint /tr http://timestamp.digicert.com /td sha256 /fd sha256 $msiOut
    if ($LASTEXITCODE -ne 0) {
      exit $LASTEXITCODE
    }
  } else {
    Write-Warning "signtool not found; MSI left unsigned."
  }
}

Write-Host "Built: $msiOut"
