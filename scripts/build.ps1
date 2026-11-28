<#
.SYNOPSIS
  Builds the three shipped programs: gor.exe (gor-app), gor-view3d.exe (gor-view3d), gor-headless.exe (gor-cli).
.DESCRIPTION
  -Release builds with --release and --locked (Cargo.lock must exist and be current; commit it).
  The toolchain is pinned by rust-toolchain.toml (1.99.1). MuJoCo must have been fetched once by
  scripts/setup.ps1. Honours CARGO_TARGET_DIR. Exits non-zero if anything fails.
.EXAMPLE
  pwsh scripts/build.ps1 -Release
#>
[CmdletBinding()]
param([switch]$Release)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/_common.ps1"

Invoke-Main {
    Set-Location $script:RepoRoot
    Assert-MuJoCo
    if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = '2' }
    $profileDir = if ($Release) { 'release' } else { 'debug' }

    Write-Step 'toolchain'
    Invoke-Native cargo @('--version') | Out-Null
    Invoke-Native rustc @('--version') | Out-Null

    Write-Step "cargo build ($profileDir)"
    $cargoArgs = @('build', '-p', 'gor-app', '-p', 'gor-view3d', '-p', 'gor-cli')
    if ($Release) { $cargoArgs += @('--release', '--locked') }
    Invoke-Native cargo $cargoArgs | Out-Null

    $bin = Join-Path (Get-TargetDir) $profileDir
    foreach ($exe in 'gor.exe', 'gor-view3d.exe', 'gor-headless.exe') {
        $p = Join-Path $bin $exe
        if (-not (Test-Path $p)) { throw "build reported success but $p is missing" }
        Write-Host ('  {0,-18} {1,8:N1} MiB' -f $exe, ((Get-Item $p).Length / 1MB))
    }
    Write-Host "BUILD OK ($profileDir) -> $bin" -ForegroundColor Green
}
exit 0
