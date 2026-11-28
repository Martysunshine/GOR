<#
.SYNOPSIS
  One command to build (incrementally) and launch the whole GOR desktop app.
.DESCRIPTION
  Builds gor.exe, gor-view3d.exe (3D worker) and gor-headless.exe in debug mode, then starts gor.exe.
  Re-running is fast when nothing changed.
.EXAMPLE
  .\dev.cmd              # build + launch
  .\dev.cmd -No3d        # launch without the 3D view
  .\dev.cmd -Release     # optimised build (slower to build, faster to run)
  .\dev.cmd -Smoke       # headless smoke test instead of the GUI
  .\dev.cmd -SkipBuild   # launch whatever was built last
#>
[CmdletBinding()]
param(
    [switch]$Release,
    [switch]$No3d,
    [switch]$Smoke,
    [switch]$SkipBuild
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$profileDir = if ($Release) { 'release' } else { 'debug' }
if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = '2' }

if (-not (Test-Path (Join-Path $root 'third_party/mujoco-3.17.0'))) {
    Write-Host 'MuJoCo missing - running scripts/setup.ps1 (one-time, needs network)...' -ForegroundColor Yellow
    & pwsh -NoProfile -File (Join-Path $PSScriptRoot 'setup.ps1')
    if ($LASTEXITCODE -ne 0) { throw 'setup failed' }
}

if (-not $SkipBuild) {
    $args = @('build', '-p', 'gor-app', '-p', 'gor-view3d', '-p', 'gor-cli')
    if ($Release) { $args += '--release' }
    Write-Host "==> cargo $($args -join ' ')" -ForegroundColor Cyan
    & cargo @args
    if ($LASTEXITCODE -ne 0) { Write-Host 'BUILD FAILED' -ForegroundColor Red; exit 1 }
}

$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$bin = Join-Path $targetDir $profileDir

if ($Smoke) {
    Write-Host '==> gor-headless smoke' -ForegroundColor Cyan
    & (Join-Path $bin 'gor-headless.exe') smoke
    exit $LASTEXITCODE
}

$gorArgs = @()
if ($No3d) { $gorArgs += '--no-3d' }
Write-Host "==> starting gor.exe $($gorArgs -join ' ')" -ForegroundColor Green
& (Join-Path $bin 'gor.exe') @gorArgs
exit $LASTEXITCODE
