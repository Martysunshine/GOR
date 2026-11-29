<#
.SYNOPSIS
  Runs the whole product story through the real desktop UI on a fresh temporary profile folder,
  then checks the UI's run digests against `gor-headless run-manifest` on the manifests the UI wrote.
.DESCRIPTION
  Collects <OutDir>/*.png, the dump-state JSON files, gor.log and the exit code. Exit code 0 only if
  the script passed and both parity checks (Baseline, After storm) agree.
.EXAMPLE
  powershell -File crates\gor-app\scripts\run_full_story.ps1
#>
[CmdletBinding()]
param(
    [string]$OutDir = "out/full-story",
    [switch]$NoBuild,
    [int]$TimeoutSecs = 400,
    [string]$Worker = "",
    [string]$TargetDir = "target-app",
    # An unpacked release package (gor.exe, gor-headless.exe, gor-view3d.exe, selftestull_story.script). Implies -NoBuild.
    [string]$PackageDir = ""
)

$ErrorActionPreference = "Stop"
$repo = (Resolve-Path (Join-Path $PSScriptRoot "../../..")).Path
Set-Location $repo
$env:CARGO_TARGET_DIR = $TargetDir
if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = "2" }
if ($PackageDir) { $NoBuild = $true }
if (-not $NoBuild) {
    & cargo build -p gor-app -p gor-cli --offline
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}
$bin = Join-Path $repo "$TargetDir/debug"
$storyScript = Join-Path $PSScriptRoot "full_story.script"
if ($PackageDir) {
    $bin = (Resolve-Path $PackageDir).Path
    $storyScript = Join-Path $bin "selftest/full_story.script"
    Write-Host "   using the PACKAGE in $bin"
}
$gor = Join-Path $bin "gor.exe"
$headless = Join-Path $bin "gor-headless.exe"
$out = Join-Path $repo $OutDir
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $out | Out-Null
$profile = Join-Path ([IO.Path]::GetTempPath()) ("gor-story-" + [guid]::NewGuid().ToString("N").Substring(0, 8))
New-Item -ItemType Directory -Force $profile | Out-Null
Remove-Item Env:GOR_HOME -ErrorAction SilentlyContinue

$gorArgs = @("--ui-script", $storyScript, "--capture-dir", $out,
             "--auto-exit-secs", "$TimeoutSecs", "--profile-dir", $profile)
if ($Worker) { $gorArgs += @("--worker", $Worker) }
$log = Join-Path $out "gor.log"
$proc = Start-Process -FilePath $gor -ArgumentList $gorArgs -PassThru -NoNewWindow `
    -RedirectStandardError $log -RedirectStandardOutput (Join-Path $out "gor.out")
$null = $proc.Handle
$exited = $proc.WaitForExit(($TimeoutSecs + 30) * 1000)
if (-not $exited) { Write-Host "!! gor.exe did not exit in time; killing it"; try { $proc.Kill($true) } catch { } }
if ($exited) { $proc.WaitForExit() }
$code = if ($exited) { $proc.ExitCode } else { 124 }
Get-Process -Name "gor", "gor-view3d" -ErrorAction SilentlyContinue | Where-Object {
    $_.Path -and (($_.Path -like "$repo*") -or ($PackageDir -and $_.Path -like "$bin*")) -and $_.Id -ne $PID
} | ForEach-Object { Write-Host "!! killing leftover $($_.Name) $($_.Id)"; try { $_.Kill($true) } catch { } }
Get-Content $log -ErrorAction SilentlyContinue | Where-Object { $_ -match "^\[script\] (FAIL|finished)|^script:" } | ForEach-Object { Write-Host "   $_" }
Write-Host "   gor.exe exit code: $code"
$failures = @()
if ($code -ne 0) { $failures += "the story script failed (exit code $code); see $log" }

# --- parity: the manifests the UI wrote, run by gor-headless ---------------------------------------
foreach ($name in "run-baseline", "run-after-storm") {
    $path = Join-Path $out "$name.json"
    if (-not (Test-Path $path)) { $failures += "missing $name.json"; continue }
    $s = Get-Content $path -Raw | ConvertFrom-Json
    $r = $s.run
    $manifest = $r.manifest_path
    $text = & $headless --profile-dir $profile run-manifest $manifest --no-store 2>&1
    $line = ($text | Where-Object { $_ -match "^event digest" } | Select-Object -First 1)
    $headlessDigest = if ($line) { ($line -replace "^event digest\s+", "").Trim() } else { "(none) $text" }
    $ok = $headlessDigest -eq $r.event_digest
    Write-Host ("   {0,-16} UI digest {1}" -f $name, $r.event_digest)
    Write-Host ("   {0,-16} headless  {1}   {2}" -f "", $headlessDigest, $(if ($ok) { "== UI" } else { "!= UI" }))
    if (-not $ok) { $failures += "$name : event digest differs between the UI and gor-headless" }
}
Get-ChildItem $out -Filter *.png | ForEach-Object { Write-Host ("   capture {0} ({1:N0} bytes)" -f $_.Name, $_.Length) }
Write-Host "   profile folder: $profile"
if ($failures.Count -gt 0) { Write-Host "== FAILED"; $failures | ForEach-Object { Write-Host "   - $_" }; exit 1 }
Write-Host "== PASSED"
exit 0
