<#
.SYNOPSIS
  Runs the first runnable milestone for real and checks that the 2D view, the 3D view and the
  headless runner agree on the drone's position after one step.

.DESCRIPTION
  1. builds gor.exe and gor-headless.exe if needed (cargo does nothing when they are current);
  2. runs `gor-headless state --tick 1 --format json`;
  3. opens the desktop app (it opens a window, a few seconds) with
     `gor.exe --ui-script first_milestone.script --capture-dir <OutDir>`;
  4. compares the headless position with the dump the app wrote:
       - 2D (the inspector's text, read back exactly): integer millimetres must be equal;
       - 3D (the position MuJoCo read back in the worker): within 1 mm. If the 3D view was
         unavailable the run says so plainly and 3D is reported as NOT VERIFIED
         (pass -Require3d to make that a failure).
  Exit code 0 only if the script passed and every verified position agrees.

.EXAMPLE
  powershell -File crates\gor-app\scripts\run_first_milestone.ps1
#>
[CmdletBinding()]
param(
    [string]$OutDir = "out/first-milestone",
    [switch]$NoBuild,
    [switch]$Release,
    [switch]$Require3d,
    [int]$TimeoutSecs = 150,
    [string]$Worker = ""
)

$ErrorActionPreference = "Stop"
$repo = (Resolve-Path (Join-Path $PSScriptRoot "../../..")).Path
Set-Location $repo
$profile = if ($Release) { "release" } else { "debug" }
$env:CARGO_TARGET_DIR = "target-app"
if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = "2" }

if (-not $NoBuild) {
    Write-Host "== build (a no-op when current)"
    $buildArgs = @("build", "-p", "gor-app", "-p", "gor-cli", "--offline")
    if ($Release) { $buildArgs += "--release" }
    & cargo @buildArgs
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}
$bin = Join-Path $repo "target-app/$profile"
$gor = Join-Path $bin "gor.exe"
$headless = Join-Path $bin "gor-headless.exe"
foreach ($exe in @($gor, $headless)) { if (-not (Test-Path $exe)) { throw "missing $exe (run without -NoBuild)" } }

$out = Join-Path $repo $OutDir
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $out | Out-Null

Write-Host "== headless: gor-headless state --tick 1 --format json"
$headlessJson = & $headless state --tick 1 --format json
if ($LASTEXITCODE -ne 0) { throw "gor-headless failed" }
$headlessJson | Set-Content -Encoding utf8 (Join-Path $out "headless-tick1.json")
$h = $headlessJson | ConvertFrom-Json
$hv = $h.vehicles[0]
Write-Host ("   tick {0}  {1}  x_mm {2}  y_mm {3}  z_mm {4}" -f $h.tick, $hv.id, $hv.pos.x_mm, $hv.pos.y_mm, $hv.pos.z_mm)

Write-Host "== desktop app: gor.exe --ui-script first_milestone.script"
$script = Join-Path $PSScriptRoot "first_milestone.script"
$gorArgs = @("--ui-script", $script, "--capture-dir", $out, "--auto-exit-secs", "$TimeoutSecs",
             "--profile-dir", (Join-Path $out "profile"))
if ($Worker) { $gorArgs += @("--worker", $Worker) }
$log = Join-Path $out "gor.log"
$proc = Start-Process -FilePath $gor -ArgumentList $gorArgs -PassThru -NoNewWindow `
    -RedirectStandardError $log -RedirectStandardOutput (Join-Path $out "gor.out")
$null = $proc.Handle   # keeps the handle so ExitCode is readable after a redirected run
$exited = $proc.WaitForExit(($TimeoutSecs + 30) * 1000)
if (-not $exited) {
    Write-Host "!! gor.exe did not exit in time; killing it and its worker"
    try { $proc.Kill($true) } catch { }
}
if ($exited) { $proc.WaitForExit() }
$scriptExit = if ($exited) { $proc.ExitCode } else { 124 }
# Leftovers: anything still running from this repo's build folders.
Get-Process -Name "gor", "gor-view3d" -ErrorAction SilentlyContinue | Where-Object {
    $_.Path -and ($_.Path -like "$repo*") -and $_.Id -ne $PID
} | ForEach-Object { Write-Host "!! killing leftover $($_.Name) $($_.Id)"; try { $_.Kill($true) } catch { } }

Get-Content $log -ErrorAction SilentlyContinue | Where-Object { $_ -match "^\[script\] (FAIL|finished)|^script:" } | ForEach-Object { Write-Host "   $_" }
Write-Host "   gor.exe exit code: $scriptExit"

$failures = @()
if ($scriptExit -ne 0) { $failures += "the self-test script failed (exit code $scriptExit); see $log" }

$statePath = Join-Path $out "state.json"
if (-not (Test-Path $statePath)) {
    $failures += "the app wrote no state.json"
} else {
    $s = Get-Content $statePath -Raw | ConvertFrom-Json
    $sv = $s.vehicles | Where-Object { $_.id -eq $hv.id } | Select-Object -First 1
    Write-Host "== compare (tick $($s.tick))"
    if ($s.tick -ne $h.tick) { $failures += "tick: app $($s.tick) vs headless $($h.tick)" }
    if (-not $sv) {
        $failures += "the app's snapshot has no vehicle $($hv.id)"
    } else {
        $snapOk = ($sv.x_mm -eq $hv.pos.x_mm) -and ($sv.y_mm -eq $hv.pos.y_mm) -and ($sv.z_mm -eq $hv.pos.z_mm)
        Write-Host ("   app snapshot  : x_mm {0} y_mm {1} z_mm {2}   {3}" -f $sv.x_mm, $sv.y_mm, $sv.z_mm, $(if ($snapOk) { "== headless" } else { "!= headless" }))
        if (-not $snapOk) { $failures += "snapshot position differs from the headless runner" }
    }
    if ($s.snapshot_digest) { Write-Host "   snapshot digest: $($s.snapshot_digest)" }

    # 2D: the inspector text, exactly.
    $p2 = $s.view2d.inspector_mm
    if ($null -eq $p2) {
        $failures += "2D: the inspector's position was not on screen"
    } else {
        $ok2 = ($p2.x_mm -eq $hv.pos.x_mm) -and ($p2.y_mm -eq $hv.pos.y_mm) -and ($p2.z_mm -eq $hv.pos.z_mm)
        Write-Host ("   2D inspector  : {0}   x_mm {1} y_mm {2} z_mm {3}   {4}" -f ($s.view2d.inspector_text -join " "), $p2.x_mm, $p2.y_mm, $p2.z_mm, $(if ($ok2) { "== headless (exact)" } else { "!= headless" }))
        if (-not $ok2) { $failures += "2D position differs from the headless runner" }
    }

    # 3D: MuJoCo's read-back, within 1 mm.
    $v3 = $s.view3d
    Write-Host "   3D status     : $($v3.status)"
    if ($v3.status -eq "ready" -and $v3.readback.Count -gt 0) {
        $rb = $v3.readback | Where-Object { $_.id -eq $hv.id } | Select-Object -First 1
        if (-not $rb) {
            $failures += "3D: the worker's frame has no read-back for $($hv.id)"
        } else {
            $d = @([math]::Abs($rb.x_mm - $hv.pos.x_mm), [math]::Abs($rb.y_mm - $hv.pos.y_mm), [math]::Abs($rb.z_mm - $hv.pos.z_mm)) | Measure-Object -Maximum
            $ok3 = ($d.Maximum -le 1) -and ($v3.frame_digest -eq $s.snapshot_digest) -and ($v3.frame_tick -eq $h.tick)
            Write-Host ("   3D read-back  : x_mm {0} y_mm {1} z_mm {2}   max delta {3} mm   frame digest {4}   {5}" -f $rb.x_mm, $rb.y_mm, $rb.z_mm, $d.Maximum, $(if ($v3.frame_digest -eq $s.snapshot_digest) { "== snapshot" } else { "!= snapshot" }), $(if ($ok3) { "OK (within 1 mm)" } else { "MISMATCH" }))
            if (-not $ok3) { $failures += "3D read-back differs from the headless runner by more than 1 mm (or shows another tick)" }
        }
    } else {
        Write-Host "   3D            : NOT VERIFIED - $($v3.reason)"
        if ($v3.detail) { Write-Host "                   detail: $($v3.detail -replace "`n", ' | ')" }
        if ($Require3d) { $failures += "3D was required but is unavailable: $($v3.reason)" }
    }
}

foreach ($png in "start.png", "atlas.png", "exercise.png") {
    $path = Join-Path $out $png
    if (Test-Path $path) { Write-Host ("   capture       : {0} ({1:N0} bytes)" -f $path, (Get-Item $path).Length) } else { $failures += "missing capture $png" }
}

if ($failures.Count -gt 0) {
    Write-Host "== FAILED"
    $failures | ForEach-Object { Write-Host "   - $_" }
    exit 1
}
Write-Host "== PASSED"
exit 0
