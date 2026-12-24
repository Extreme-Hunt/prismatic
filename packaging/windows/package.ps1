# Adapted from ReasonCraft (https://github.com/Extreme-Hunt/ReasonCraft, packaging/windows/package.ps1 at da8fcf6),
# itself adapted from WordCraft (https://github.com/storytold/wordcraft), used under MIT OR Apache-2.0;
# changed: x64 only, no Authenticode signing, the version from crates/prismatic, the install-type
# marker, and the standalone exe (which the in-app updater replaces in place) instead of a zip.

<#
.SYNOPSIS
  Build and package Prismatic for Windows.

.DESCRIPTION
  Produces, in $env:DIST (default: dist\release):
    prismatic-<version>-windows-x64.msi             installer (WiX 5), one dual-scope package: for the
                                                    current user by default (no admin rights),
                                                    "Everyone" per machine on request
    prismatic-<version>-windows-x64-standalone.exe  the app, to run from any folder

  The exe links the C runtime statically (+crt-static), so neither needs the Visual C++
  redistributable; pe-checks.ps1 refuses an exe for another machine, a console exe or one that
  imports the C runtime.

  Environment: DIST, CARGO_TARGET_DIR.

  Needs: Rust (the MSVC toolchain), the Visual Studio Build Tools with the Windows SDK, and WiX 5.0.2
  with its UI and Util extensions (install-wix.ps1).

.EXAMPLE
  pwsh packaging/windows/package.ps1
#>
param([switch] $SkipBuild)
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
. (Join-Path $PSScriptRoot 'pe-checks.ps1')

function Invoke-Native([string] $What, [scriptblock] $Block) {
  Write-Output "==> $What"
  & $Block
  if ($LASTEXITCODE -ne 0) { throw "$What failed with exit code $LASTEXITCODE" }
}

# The version lives in one place: crates/prismatic/Cargo.toml.
$Version = (Select-String -LiteralPath (Join-Path $Root 'crates\prismatic\Cargo.toml') -Pattern '^version = "([^"]+)"' |
  Select-Object -First 1).Matches.Groups[1].Value
# MSI ProductVersion is numeric (major.minor.build); pre-release tags are dropped there, and the MSI
# allows same-version upgrades. Windows Installer compares only major and minor (<= 255) and build
# (<= 65535); a larger number would not upgrade reliably, so it is refused here.
$MsiVersion = ($Version -split '-')[0]
if ($MsiVersion -notmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') {
  throw "Version '$Version' is not X.Y.Z or X.Y.Z-pre."
}
if ([long]$Matches[1] -gt 255 -or [long]$Matches[2] -gt 255 -or [long]$Matches[3] -gt 65535) {
  throw "Version '$Version' does not fit an MSI ProductVersion (major and minor at most 255, patch at most 65535)."
}

$Target = 'x86_64-pc-windows-msvc'
$Dist = if ($env:DIST) { $env:DIST } else { Join-Path $Root 'dist\release' }
New-Item -ItemType Directory -Force -Path $Dist | Out-Null
$Dist = (Resolve-Path $Dist).Path
$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root 'target' }
if (-not [IO.Path]::IsPathRooted($TargetDir)) { $TargetDir = Join-Path $Root $TargetDir }

Write-Output "Prismatic $Version for Windows x64 ($Target)"
Push-Location $Root
try {
  if (-not $SkipBuild) {
    # Static CRT: no VC++ redistributable needed. This variable replaces the flags in
    # .cargo/config.toml, so it repeats them. Unset again: the xtask below needs no static CRT.
    $flagVar = 'CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS'
    $oldFlags = [Environment]::GetEnvironmentVariable($flagVar)
    [Environment]::SetEnvironmentVariable($flagVar, '-C target-feature=+aes,+sse2,+crt-static')
    try { Invoke-Native "cargo build ($Target)" { cargo build --release --locked -p prismatic --target $Target } }
    finally { [Environment]::SetEnvironmentVariable($flagVar, $oldFlags) }
  }
  $Exe = Join-Path $TargetDir "$Target\release\prismatic.exe"
  Assert-ReleaseExe $Exe 'x64'

  $Stage = Join-Path $TargetDir 'windows-package'
  Remove-Item -Recurse -Force $Stage -ErrorAction SilentlyContinue
  New-Item -ItemType Directory -Force -Path $Stage | Out-Null
  Copy-Item $Exe $Stage
  # Tells the updater that this copy came from the MSI. The standalone exe keeps no marker.
  Invoke-Native 'cargo xtask stamp MSI' { cargo xtask stamp MSI (Join-Path $Stage 'prismatic.exe') }

  $AppNotices = Join-Path $Stage 'app-notices'
  New-Item -ItemType Directory -Force -Path $AppNotices | Out-Null
  Copy-Item (Join-Path $Root 'LICENSE') (Join-Path $AppNotices 'LICENSE.txt')
  Copy-Item (Join-Path $Root 'crates\prismatic\assets\licenses\rust-crates.txt') (Join-Path $AppNotices 'THIRD-PARTY.txt')

  $Msi = Join-Path $Dist "prismatic-$Version-windows-x64.msi"
  Invoke-Native 'wix build' {
    wix build (Join-Path $PSScriptRoot 'prismatic.wxs') -arch x64 `
      -ext WixToolset.UI.wixext -ext WixToolset.Util.wixext `
      -d "Version=$MsiVersion" -d "BinDir=$Stage" -d "IconPath=$(Join-Path $Root 'packaging\icons\icon.ico')" `
      -d "LicenseRtf=$(Join-Path $PSScriptRoot 'licence.rtf')" -d "ArtDir=$PSScriptRoot" `
      -d "AppNoticesDir=$AppNotices" -pdbtype none -o $Msi
  }
  # Check the compiled scope, path and registration contract.
  & (Join-Path $PSScriptRoot 'check-install-policy.ps1') -MsiPath $Msi

  $Standalone = Join-Path $Dist "prismatic-$Version-windows-x64-standalone.exe"
  Copy-Item $Exe $Standalone
  Get-Item $Msi, $Standalone | Format-Table Name, Length
} finally {
  Pop-Location
}
