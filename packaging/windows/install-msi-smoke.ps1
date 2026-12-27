# Adapted from ReasonCraft (https://github.com/Extreme-Hunt/ReasonCraft, packaging/windows/install-msi-smoke.ps1
# at da8fcf6), used under MIT OR Apache-2.0; changed: also updates as the in-app updater does, and
# the copies left by Prismatic 1.0.0 (x64 only, as 1.0.0 was).

<#
.SYNOPSIS
  Install, run, update and uninstall an MSI, for one user and over a stand-in for 1.0.0.

.DESCRIPTION
  1. Per user: installs with the updater's arguments, runs the installed exe with --version, fails an
     update on purpose (the old version stays), updates it the same way (one product stays
     registered, the app is started again) and uninstalls.
  2. Per machine: x64 over the 1.0.0 MSI (test-v1.wxs, per machine), where a per-user install is
     refused and one with ALLUSERS=1 replaces 1.0.0 in the same folder; the others afresh. Then
     uninstalls.
  3. With a copy from 1.0.0's setup program registered: refused.

  It changes the machine it runs on, so it runs only in GitHub Actions or with -AllowInstall (a test
  VM), as an administrator, and never over an existing copy. The runners have no UAC prompts, so a
  pass does not show which installs ask for an administrator.
#>
param(
  [Parameter(Mandatory = $true)] [string] $Msi,
  # A second build of the package (each has its own product code), to update to.
  [Parameter(Mandatory = $true)] [string] $UpdateMsi,
  # Neither must take itself for the installed copy beside it.
  [Parameter(Mandatory = $true)] [string] $Standalone,
  [Parameter(Mandatory = $true)] [string] $Portable,
  [Parameter(Mandatory = $true)] [ValidateSet('x64', 'x86', 'arm64')] [string] $Arch,
  [switch] $AllowInstall
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if ($env:GITHUB_ACTIONS -ne 'true' -and -not $AllowInstall) {
  throw 'This check installs and uninstalls Prismatic: it runs in GitHub Actions, or with -AllowInstall on a machine meant for it.'
}
$Msi = (Resolve-Path -LiteralPath $Msi).Path
$UpdateMsi = (Resolve-Path -LiteralPath $UpdateMsi).Path
$userDir = Join-Path $env:LOCALAPPDATA 'Programs\Prismatic'
# An x86 package goes into Program Files (x86) and the 32-bit view of the registry.
$machineDir = Join-Path $(if ($Arch -eq 'x86') { ${env:ProgramFiles(x86)} } else { $env:ProgramFiles }) 'Prismatic'
$machineKey = if ($Arch -eq 'x86') { 'HKLM:\Software\WOW6432Node\Prismatic' } else { 'HKLM:\Software\Prismatic' }
$setupKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Prismatic'
foreach ($existing in $userDir, $machineDir, $setupKey) {
  if (Test-Path -LiteralPath $existing) { throw "$existing exists already: this check must not touch an installed copy." }
}
# As crates/prismatic/src/updater passes them.
$perUser = 'ALLUSERS=2 MSIINSTALLPERUSER=1 AUTOLAUNCHAPP=1'
$perMachine = 'ALLUSERS=1 AUTOLAUNCHAPP=1'

$work = Join-Path ([IO.Path]::GetTempPath()) "prismatic-msi-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path $work | Out-Null

# Runs msiexec with a verbose log ($work\<What>.log) and a time limit; returns its exit code, where
# 3010 and 1641 (a restart wanted) count as 0.
function Invoke-Msiexec([string] $What, [string] $Arguments, [int] $Expected = 0) {
  $log = Join-Path $work "$What.log"
  $process = Start-Process -FilePath 'msiexec.exe' -ArgumentList "$Arguments /qn /norestart /l*v `"$log`"" -PassThru
  $null = $process.Handle
  if (-not $process.WaitForExit(300000)) { $process.Kill(); throw "msiexec ($What) did not finish within five minutes." }
  # The relaunched app would keep its exe in use.
  Get-Process prismatic -ErrorAction SilentlyContinue | Stop-Process -Force
  $code = if ($process.ExitCode -in 1641, 3010) { 0 } else { $process.ExitCode }
  if ($code -ne $Expected) {
    # The cause stands before the first action that returned 3; the log's end only lists properties.
    Select-String -LiteralPath $log -Pattern 'Return value 3' -Context 40, 5 | Select-Object -First 1 | Out-String -Width 250 | Write-Host
    throw "msiexec ($What) exited $($process.ExitCode), expected $Expected."
  }
}
function Get-InstalledVersions {
  $installer = New-Object -ComObject WindowsInstaller.Installer
  @($installer.RelatedProducts('{53D511D8-45B5-5BBA-B5C7-C1399E477853}') |
    ForEach-Object { $installer.ProductInfo($_, 'VersionString') })
}
function Assert-Log([string] $What, [string] $Pattern, [string] $Message) {
  if (-not (Select-String -LiteralPath (Join-Path $work "$What.log") -Pattern $Pattern -Quiet)) { throw $Message }
}
# A copy of an MSI that fails at the end of the installation: custom action type 19 is an error.
function New-FailingMsi([string] $Source, [string] $Destination) {
  Copy-Item -LiteralPath $Source -Destination $Destination
  $installer = New-Object -ComObject WindowsInstaller.Installer
  $database = $installer.OpenDatabase($Destination, 1)
  foreach ($sql in
    'INSERT INTO `CustomAction` (`Action`, `Type`, `Target`) VALUES (''SmokeFail'', 19, ''Failed on purpose.'')',
    'INSERT INTO `InstallExecuteSequence` (`Action`, `Sequence`) VALUES (''SmokeFail'', 6599)') {
    $view = $database.OpenView($sql)
    [void]$view.Execute()
    [void]$view.Close()
    [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($view)
  }
  [void]$database.Commit()
  # msiexec can't open the file while the database is.
  [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($database)
  [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($installer)
}
# Runs --version and checks how the app says it was installed.
function Assert-Runs([string] $Exe, [string] $Installed) {
  $out = Join-Path $work 'stdout.txt'
  $process = Start-Process -FilePath $Exe -ArgumentList '--version' -PassThru -NoNewWindow -RedirectStandardOutput $out
  $null = $process.Handle
  if (-not $process.WaitForExit(60000)) { $process.Kill(); throw 'prismatic.exe --version did not exit within a minute.' }
  $line = "$(Get-Content -Raw -LiteralPath $out)".Trim()
  if ($process.ExitCode -ne 0 -or $line -notmatch "^Prismatic \d+\.\d+\.\d+\S* \($Installed\)`$") { throw "prismatic.exe --version exited $($process.ExitCode): '$line'." }
  Write-Output "  ${Exe}: $line"
}

$v1 = Join-Path $work 'v1.msi'
try {
  Write-Output '== per user'
  Invoke-Msiexec 'install' "/i `"$Msi`" $perUser"
  Assert-Runs (Resolve-Path -LiteralPath $Standalone).Path 'standalone exe'
  Expand-Archive -LiteralPath $Portable -DestinationPath (Join-Path $work 'portable')
  Assert-Runs (Get-Item (Join-Path $work 'portable\*\prismatic.exe')).FullName 'standalone exe'
  Assert-Runs (Join-Path $userDir 'prismatic.exe') 'installed with the MSI for one user'
  if (Test-Path $machineKey) { throw 'A per-user install must not register under HKLM (the app would take itself for per-machine).' }
  $failing = Join-Path $work 'failing.msi'
  New-FailingMsi $UpdateMsi $failing
  Invoke-Msiexec 'failed-update' "/i `"$failing`" $perUser" 1603
  Assert-Log 'failed-update' 'Doing action: RemoveExistingProducts' 'The failing update never got to replacing the old version.'
  Assert-Log 'failed-update' 'Failed on purpose' 'The update failed for another reason than the one planned.'
  Assert-Runs (Join-Path $userDir 'prismatic.exe') 'installed with the MSI for one user'
  if (@(Get-InstalledVersions).Count -ne 1) { throw 'Expected the old version to stay registered after a failed update.' }
  Invoke-Msiexec 'update' "/i `"$UpdateMsi`" $perUser"
  Assert-Runs (Join-Path $userDir 'prismatic.exe') 'installed with the MSI for one user'
  if (@(Get-InstalledVersions).Count -ne 1) { throw 'Expected one registered product after the update.' }
  Assert-Log 'update' 'Doing action: RelaunchPrismatic' 'The update did not start Prismatic again (AUTOLAUNCHAPP).'
  Invoke-Msiexec 'uninstall' "/x `"$UpdateMsi`""
  if (Test-Path -LiteralPath $userDir) { throw "Uninstalling left $userDir behind." }

  if ($Arch -eq 'x64') {
    Write-Output '== over the 1.0.0 MSI'
    # With 1.0.0's file version: Windows Installer keeps an exe that is newer than the package's.
    $v1Source = Join-Path $work 'v1.cs'
    $v1Exe = Join-Path $work 'v1.exe'
    Set-Content -LiteralPath $v1Source -Value '[assembly: System.Reflection.AssemblyFileVersion("1.0.0.0")] class V1 { static void Main() { } }'
    & (Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe') /nologo "/out:$v1Exe" $v1Source
    if ($LASTEXITCODE -ne 0) { throw 'Building the 1.0.0 stand-in exe failed.' }
    wix build (Join-Path $PSScriptRoot 'test-v1.wxs') -arch x64 -d "Exe=$v1Exe" -pdbtype none -o $v1
    if ($LASTEXITCODE -ne 0) { throw 'Building the 1.0.0 stand-in failed.' }
    Invoke-Msiexec 'v1' "/i `"$v1`""
    Invoke-Msiexec 'v1-per-user' "/i `"$Msi`" $perUser" 1603
    Assert-Log 'v1-per-user' 'already installed for everyone' 'The per-user install beside 1.0.0 was refused for another reason.'
  } else {
    Write-Output '== per machine'
  }
  Invoke-Msiexec 'machine' "/i `"$Msi`" $perMachine"
  $versions = @(Get-InstalledVersions)
  if ($versions.Count -ne 1 -or $versions[0] -eq '1.0.0') { throw "Expected only the new version, found: $($versions -join ', ')." }
  Assert-Runs (Join-Path $machineDir 'prismatic.exe') 'installed with the MSI for everyone'
  if (-not (Get-ItemProperty $machineKey).InstallDir) { throw 'A per-machine install must record InstallDir under HKLM (the app reads it).' }
  Invoke-Msiexec 'machine-uninstall' "/x `"$Msi`""
  if (Test-Path -LiteralPath $machineDir) { throw "Uninstalling left $machineDir behind." }

  Write-Output "== beside 1.0.0's setup program"
  New-Item -Path $setupKey -Force | Out-Null
  Set-ItemProperty -Path $setupKey -Name UninstallString -Value '"C:\none\uninstall.exe"'
  Invoke-Msiexec 'setup' "/i `"$Msi`" $perUser" 1603
  Assert-Log 'setup' 'installed with its setup program' 'The install beside the setup program was refused for another reason.'
  Write-Output "PASS $(Split-Path -Leaf $Msi)"
} finally {
  Remove-Item -LiteralPath $setupKey -Recurse -Force -ErrorAction SilentlyContinue
  foreach ($package in $Msi, $UpdateMsi, $v1) {
    if (Test-Path -LiteralPath $package) { Start-Process msiexec.exe -ArgumentList "/x `"$package`" /qn /norestart" -Wait }
  }
  Remove-Item -Recurse -Force -LiteralPath $work -ErrorAction SilentlyContinue
}
