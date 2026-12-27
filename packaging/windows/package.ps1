# Adapted from ReasonCraft (https://github.com/Extreme-Hunt/ReasonCraft, packaging/windows/package.ps1 at da8fcf6),
# itself adapted from WordCraft (https://github.com/storytold/wordcraft), used under MIT OR Apache-2.0;
# changed: no Authenticode signing, the version from crates/prismatic, and also the
# standalone exe, which the in-app updater replaces in place.

<#
.SYNOPSIS
  Build and package Prismatic for Windows.

.DESCRIPTION
  Produces, in $env:DIST (default: dist\release):
    prismatic-<version>-windows-<arch>.msi             installer (WiX 5), one dual-scope package: for
                                                       the current user by default (no admin rights),
                                                       "Everyone" per machine on request
    prismatic-<version>-windows-<arch>-standalone.exe  the app, to run from any folder
    prismatic-<version>-windows-<arch>-portable.zip    the same exe with the licences

  The exe links the C runtime statically (+crt-static), so none needs the Visual C++
  redistributable; pe-checks.ps1 refuses an exe for another machine, a console exe or one that
  imports the C runtime.

  Environment: DIST, CARGO_TARGET_DIR.

  Needs: Rust (the MSVC toolchain), the Visual Studio Build Tools with the Windows SDK, and WiX 5.0.2
  with its UI and Util extensions (install-wix.ps1).

.EXAMPLE
  pwsh packaging/windows/package.ps1 -Arch x64
  pwsh packaging/windows/package.ps1 -Arch arm64    # needs the MSVC ARM64 build tools
#>
param(
  [ValidateSet('x64', 'x86', 'arm64')] [string] $Arch = 'x64',
  [switch] $SkipBuild
)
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

$Target = switch ($Arch) { 'x64' { 'x86_64-pc-windows-msvc' } 'x86' { 'i686-pc-windows-msvc' } 'arm64' { 'aarch64-pc-windows-msvc' } }
$Dist = if ($env:DIST) { $env:DIST } else { Join-Path $Root 'dist\release' }
New-Item -ItemType Directory -Force -Path $Dist | Out-Null
$Dist = (Resolve-Path $Dist).Path
$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root 'target' }
if (-not [IO.Path]::IsPathRooted($TargetDir)) { $TargetDir = Join-Path $Root $TargetDir }

Write-Output "Prismatic $Version for Windows $Arch ($Target)"
Push-Location $Root
try {
  if (-not $SkipBuild) {
    Invoke-Native "rustup target add $Target" { rustup target add $Target }
    # Static CRT: no VC++ redistributable needed. Scoped to the target, so build scripts and proc
    # macros are unaffected.
    $flagVar = 'CARGO_TARGET_' + ($Target.ToUpper() -replace '-', '_') + '_RUSTFLAGS'
    $oldFlags = [Environment]::GetEnvironmentVariable($flagVar)
    [Environment]::SetEnvironmentVariable($flagVar, '-C target-feature=+crt-static')
    try { Invoke-Native "cargo build ($Target)" { cargo build --release --locked -p prismatic --target $Target } }
    finally { [Environment]::SetEnvironmentVariable($flagVar, $oldFlags) }
  }
  $Exe = Join-Path $TargetDir "$Target\release\prismatic.exe"
  Assert-ReleaseExe $Exe $Arch

  $Stage = Join-Path $TargetDir "windows-package\$Arch"
  Remove-Item -Recurse -Force $Stage -ErrorAction SilentlyContinue
  New-Item -ItemType Directory -Force -Path $Stage | Out-Null
  Copy-Item $Exe $Stage

  $AppNotices = Join-Path $Stage 'app-notices'
  New-Item -ItemType Directory -Force -Path $AppNotices | Out-Null
  Copy-Item (Join-Path $Root 'LICENSE') (Join-Path $AppNotices 'LICENSE.txt')
  Copy-Item (Join-Path $Root 'crates\prismatic\assets\licenses\rust-crates.txt') (Join-Path $AppNotices 'THIRD-PARTY.txt')

  $Msi = Join-Path $Dist "prismatic-$Version-windows-$Arch.msi"
  Invoke-Native 'wix build' {
    wix build (Join-Path $PSScriptRoot 'prismatic.wxs') -arch $Arch `
      -ext WixToolset.UI.wixext -ext WixToolset.Util.wixext `
      -d "Version=$MsiVersion" -d "BinDir=$Stage" -d "IconPath=$(Join-Path $Root 'packaging\icons\icon.ico')" `
      -d "LicenseRtf=$(Join-Path $PSScriptRoot 'licence.rtf')" -d "ArtDir=$PSScriptRoot" `
      -d "AppNoticesDir=$AppNotices" -pdbtype none -o $Msi
  }
  # Check the compiled scope, path and registration contract.
  & (Join-Path $PSScriptRoot 'check-install-policy.ps1') -MsiPath $Msi

  $Standalone = Join-Path $Dist "prismatic-$Version-windows-$Arch-standalone.exe"
  Copy-Item $Exe $Standalone

  $Portable = Join-Path $TargetDir "windows-package\prismatic-$Version-windows-$Arch-portable"
  Remove-Item -Recurse -Force $Portable -ErrorAction SilentlyContinue
  New-Item -ItemType Directory -Force -Path $Portable | Out-Null
  Copy-Item $Exe, (Join-Path $AppNotices '*') $Portable
  $Zip = Join-Path $Dist "prismatic-$Version-windows-$Arch-portable.zip"
  Compress-Archive -Path $Portable -DestinationPath $Zip -Force
  Get-Item $Msi, $Standalone, $Zip | Format-Table Name, Length
} finally {
  Pop-Location
}
