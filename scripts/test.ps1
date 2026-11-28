<#
.SYNOPSIS
  Runs every automated suite and prints a pass/fail table. Exits non-zero if anything failed.
.DESCRIPTION
  Full:  cargo test --workspace, clippy (-D warnings), gor-headless pack verify / smoke / golden check,
         and the dependency audits (D-20 network deny-list; X-15, X-17, X-18).
  -Quick skips the slow suites: clippy, the smoke run, and integration tests (only `cargo test --workspace --lib`).
  `spikes/` is not a workspace member (see Cargo.toml `exclude`), so it is never tested here.
  The table is also written to release/test-summary.json (read by release_notes.ps1).
.EXAMPLE
  pwsh scripts/test.ps1 -Quick
#>
[CmdletBinding()]
param([switch]$Quick)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/_common.ps1"

$results = New-Object System.Collections.Generic.List[object]

function Add-Result($Suite, $Ok, $Passed, $Failed, $Detail, $Seconds) {
    $results.Add([pscustomobject]@{ suite = $Suite; status = $(if ($Ok) { 'PASS' } else { 'FAIL' })
        passed = $Passed; failed = $Failed; detail = $Detail; seconds = [math]::Round($Seconds, 1) })
}
function Add-Skipped($Suite, $Why) {
    $results.Add([pscustomobject]@{ suite = $Suite; status = 'SKIP'; passed = $null; failed = $null; detail = $Why; seconds = 0 })
}

function Invoke-Suite([string]$Suite, [scriptblock]$Body) {
    Write-Step $Suite
    $sw = [Diagnostics.Stopwatch]::StartNew()
    try {
        $r = & $Body
        Add-Result $Suite $true $r.Passed $r.Failed $r.Detail $sw.Elapsed.TotalSeconds
    } catch {
        Write-Host ("  FAIL: " + $_.Exception.Message) -ForegroundColor Red
        $p = $null; $f = $null
        if ($_.TargetObject -is [hashtable]) { $p = $_.TargetObject.Passed; $f = $_.TargetObject.Failed }
        Add-Result $Suite $false $p $f $_.Exception.Message $sw.Elapsed.TotalSeconds
    }
}

function Get-TreeNames([string]$Package) {
    $r = Invoke-Native cargo @('tree', '-p', $Package, '-e', 'normal,build', '--target', 'all', '--prefix', 'none', '--offline') -Quiet
    $r.Output | ForEach-Object { ($_ -split '\s+')[0] } | Where-Object { $_ } | Sort-Object -Unique
}

function Test-Forbidden([string]$Package, [string[]]$Forbidden) {
    $names = Get-TreeNames $Package
    $hit = @($names | Where-Object { $Forbidden -contains $_ })
    if ($hit.Count) { throw "$Package depends on forbidden crate(s): $($hit -join ', ')" }
    Write-Host "  $Package : $($names.Count) crates in tree, none of: $($Forbidden -join ', ')"
    return $names.Count
}

Set-Location $script:RepoRoot
if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = '2' }
$overall = [Diagnostics.Stopwatch]::StartNew()
Write-Host ("test.ps1 {0}" -f $(if ($Quick) { '-Quick' } else { '(full)' }))
Assert-MuJoCo

# --- unit and integration tests -------------------------------------------------------------
$testArgs = @('test', '--workspace')
if ($Quick) { $testArgs += '--lib' }
$testName = if ($Quick) { 'cargo test --workspace --lib' } else { 'cargo test --workspace' }
Invoke-Suite $testName {
    $r = Invoke-Native cargo $testArgs -AllowFailure
    $p = 0; $f = 0
    foreach ($l in $r.Output) {
        if ($l -match 'test result: \w+\. (\d+) passed; (\d+) failed') { $p += [int]$Matches[1]; $f += [int]$Matches[2] }
    }
    if ($r.ExitCode -ne 0) {
        $err = [System.Management.Automation.ErrorRecord]::new([Exception]::new("cargo test exited $($r.ExitCode) ($p passed, $f failed)"), 'T', 'NotSpecified', @{ Passed = $p; Failed = $f })
        throw $err
    }
    @{ Passed = $p; Failed = $f; Detail = "$p tests passed" }
}

# --- clippy ---------------------------------------------------------------------------------
if ($Quick) { Add-Skipped 'cargo clippy -D warnings' '-Quick' } else {
    Invoke-Suite 'cargo clippy -D warnings' {
        Invoke-Native cargo @('clippy', '--workspace', '--all-targets', '--', '-D', 'warnings') | Out-Null
        @{ Passed = $null; Failed = 0; Detail = 'no warnings' }
    }
}

# --- headless runner checks -----------------------------------------------------------------
$headless = $null
try {
    Write-Step 'build gor-headless (debug)'
    Invoke-Native cargo @('build', '-p', 'gor-cli') | Out-Null
    $headless = Join-Path (Get-TargetDir) 'debug/gor-headless.exe'
    if (-not (Test-Path $headless)) { throw "missing $headless" }
} catch {
    Write-Host ("  FAIL: " + $_.Exception.Message) -ForegroundColor Red
    Add-Result 'build gor-headless' $false $null $null $_.Exception.Message 0
}
function Invoke-Headless([string]$Suite, [string[]]$HArgs) {
    Invoke-Suite $Suite {
        if (-not $headless) { throw 'gor-headless was not built' }
        $r = Invoke-Native $headless $HArgs
        @{ Passed = $null; Failed = 0; Detail = ($r.Output | Select-Object -Last 1) }
    }
}
Invoke-Headless 'gor-headless pack verify' @('pack', 'verify')
if ($Quick) { Add-Skipped 'gor-headless smoke' '-Quick' } else { Invoke-Headless 'gor-headless smoke' @('smoke') }
Invoke-Headless 'gor-headless golden check' @('golden', 'check')

# --- dependency audits ----------------------------------------------------------------------
$network = @('reqwest', 'ureq', 'hyper', 'curl', 'isahc', 'attohttpc', 'surf', 'tungstenite', 'tokio-tungstenite', 'native-tls', 'rustls', 'openssl')
Invoke-Suite 'audit: no network crates (D-20, X-16)' {
    $n1 = Test-Forbidden 'gor-app' $network
    $n2 = Test-Forbidden 'gor-cli' $network
    @{ Passed = 2; Failed = 0; Detail = "gor-app ($n1 crates), gor-cli ($n2 crates)" }
}
Invoke-Suite 'audit: headless has no window/MuJoCo (X-15)' {
    Test-Forbidden 'gor-cli' @('winit', 'eframe', 'egui', 'mujoco-rs', 'mujoco-sys') | Out-Null
    @{ Passed = 1; Failed = 0; Detail = 'gor-cli tree clean' }
}
Invoke-Suite 'audit: gor.exe does not link MuJoCo (X-17)' {
    Test-Forbidden 'gor-app' @('mujoco-rs', 'mujoco-sys', 'gor-physics') | Out-Null
    @{ Passed = 1; Failed = 0; Detail = 'gor-app tree clean' }
}
Invoke-Suite 'audit: only gor-app uses gor-ui (X-18)' {
    $r = Invoke-Native cargo @('tree', '-i', 'gor-ui', '-e', 'normal,build', '--prefix', 'none', '--offline') -Quiet
    $users = $r.Output | ForEach-Object { ($_ -split '\s+')[0] } | Where-Object { $_ -and $_ -ne 'gor-ui' } | Sort-Object -Unique
    if (@($users | Where-Object { $_ -ne 'gor-app' }).Count) { throw "gor-ui is used by: $($users -join ', ')" }
    @{ Passed = 1; Failed = 0; Detail = "dependents: $($users -join ', ')" }
}

# --- summary --------------------------------------------------------------------------------
Write-Host ''
Write-Host ('{0,-52} {1,-5} {2,7} {3,6} {4,7}  {5}' -f 'SUITE', 'RESULT', 'PASSED', 'FAILED', 'SECONDS', 'DETAIL')
foreach ($r in $results) {
    $color = switch ($r.status) { 'PASS' { 'Green' } 'FAIL' { 'Red' } default { 'Yellow' } }
    Write-Host ('{0,-52} {1,-6} {2,7} {3,6} {4,7}  {5}' -f $r.suite, $r.status, $r.passed, $r.failed, $r.seconds, $r.detail) -ForegroundColor $color
}
$failed = @($results | Where-Object status -eq 'FAIL').Count
$summary = [ordered]@{
    generated_utc = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    mode = $(if ($Quick) { 'quick' } else { 'full' })
    failed_suites = $failed
    seconds = [math]::Round($overall.Elapsed.TotalSeconds, 1)
    suites = $results
}
New-Item -ItemType Directory -Force (Join-Path $script:RepoRoot 'release') | Out-Null
$summary | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8 (Join-Path $script:RepoRoot 'release/test-summary.json')

if ($failed -gt 0) { Write-Host "`nTEST FAILED: $failed suite(s) failed" -ForegroundColor Red; exit 1 }
Write-Host "`nALL SUITES PASSED ($($results.Count) listed, $(@($results | Where-Object status -eq 'SKIP').Count) skipped)" -ForegroundColor Green
exit 0
