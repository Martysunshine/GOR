<#
.SYNOPSIS
  Builds the headless container image and runs the headless checks in it with NO network. Exits non-zero on failure.
.DESCRIPTION
  docker build -f docker/Dockerfile -t gor-headless:<version> .
  docker run --rm --network none gor-headless:<version>  smoke | pack verify | golden check | bundle export+import+rerun | state --tick 100 --format json
  The `state` output is also compared with the host's gor-headless (X-8, "UI = CLI = container") when a
  host binary is found (dist package, else CARGO_TARGET_DIR\release).
  -StartDaemon  start Docker Desktop and wait up to 3 minutes for `docker info` (it needs a lot of RAM).
  -PhysicsTests also build and run the optional `physics-tests` target (MuJoCo 3.17.0 Linux, gor-physics tests).
.EXAMPLE
  pwsh scripts/docker.ps1 -StartDaemon
#>
[CmdletBinding()]
param([switch]$StartDaemon, [switch]$PhysicsTests)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/_common.ps1"

function Test-Daemon { & docker info *> $null; return ($LASTEXITCODE -eq 0) }

Invoke-Main {
    Set-Location $script:RepoRoot
    $ver = Get-GorVersion
    $image = "gor-headless:$ver"

    Write-Step 'docker daemon'
    if (-not (Test-Daemon)) {
        if (-not $StartDaemon) { throw 'The Docker daemon is not running. Start Docker Desktop, or rerun with -StartDaemon.' }
        $dd = 'C:\Program Files\Docker\Docker\Docker Desktop.exe'
        if (-not (Test-Path $dd)) { throw "Docker Desktop not found at $dd" }
        Write-Host '  starting Docker Desktop (waiting up to 180 s)...'
        Start-Process $dd | Out-Null
        $deadline = (Get-Date).AddSeconds(180)
        while ((Get-Date) -lt $deadline -and -not (Test-Daemon)) { Start-Sleep -Seconds 5 }
        if (-not (Test-Daemon)) {
            $err = (& docker info 2>&1 | Out-String).Trim()
            throw "The Docker daemon did not come up within 180 s. docker info says: $err"
        }
    }
    Invoke-Native docker @('version', '--format', 'client {{.Client.Version}} / server {{.Server.Version}} ({{.Server.Os}}/{{.Server.Arch}})') | Out-Null

    Write-Step "build $image"
    Invoke-Native docker @('build', '-f', 'docker/Dockerfile', '-t', $image, '.') | Out-Null
    Invoke-Native docker @('image', 'ls', $image, '--format', '{{.Repository}}:{{.Tag}}  {{.Size}}') | Out-Null

    $failures = @()
    $runs = @(
        @{ Name = 'smoke'; Args = @('smoke') },
        @{ Name = 'pack verify'; Args = @('pack', 'verify') },
        @{ Name = 'golden check'; Args = @('golden', 'check') }
    )
    foreach ($r in $runs) {
        Write-Step "docker run --network none: $($r.Name)"
        $res = Invoke-Native docker (@('run', '--rm', '--network', 'none', $image) + $r.Args) -AllowFailure
        if ($res.ExitCode -ne 0) { $failures += "$($r.Name) exit $($res.ExitCode)" }
    }

    # Bundle round trip inside the container, no network: plan -> two runs -> export -> import -> rerun (A3-6d, A4-6a).
    Write-Step 'docker run --network none: bundle export / import / rerun'
    $sh = 'set -e; gor-headless revision create-after-storm >/dev/null; gor-headless plan demo --out /tmp/base.json >/dev/null; gor-headless plan demo --variant after-storm --out /tmp/storm.json >/dev/null; ' +
          'gor-headless run /tmp/base.json --run-id rb >/dev/null; gor-headless run /tmp/storm.json --run-id rs >/dev/null; ' +
          'gor-headless bundle export rb rs --out /tmp/c.gorbundle; gor-headless bundle import /tmp/c.gorbundle; gor-headless bundle rerun /tmp/c.gorbundle'
    $b = Invoke-Native docker @('run', '--rm', '--network', 'none', '--entrypoint', 'sh', $image, '-c', $sh) -AllowFailure
    $btext = $b.Output -join "`n"
    if ($b.ExitCode -ne 0 -or $btext -notmatch '(?m)^Reproduced:') { $failures += "bundle export/import/rerun in the container (exit $($b.ExitCode), no 'Reproduced')" }
    else { Write-Host '  PASS bundle exported, imported and reproduced in the container (--network none)' -ForegroundColor Green }
    # The same bundle round trip on the host must print the same run event digests (Windows == Linux).
    $hostExe2 = @((Join-Path $script:RepoRoot "dist/gor-$ver-windows-x64/gor-headless.exe"), (Join-Path (Get-TargetDir) 'release/gor-headless.exe')) | Where-Object { Test-Path $_ } | Select-Object -First 1
    if ($hostExe2 -and $b.ExitCode -eq 0) {
        $hp = Join-Path ([IO.Path]::GetTempPath()) ('gor-dockercmp-' + [guid]::NewGuid().ToString('N').Substring(0, 8)); New-Item -ItemType Directory -Force $hp | Out-Null
        & $hostExe2 --profile-dir $hp revision create-after-storm *> $null; & $hostExe2 --profile-dir $hp plan demo --out "$hp/base.json" *> $null; & $hostExe2 --profile-dir $hp plan demo --variant after-storm --out "$hp/storm.json" *> $null
        & $hostExe2 --profile-dir $hp run "$hp/base.json" --run-id rb *> $null; & $hostExe2 --profile-dir $hp run "$hp/storm.json" --run-id rs *> $null
        & $hostExe2 --profile-dir $hp bundle export rb rs --out "$hp/c.gorbundle" *> $null
        $hostImp = (& $hostExe2 --profile-dir $hp bundle import "$hp/c.gorbundle") -join "`n"
        $pick = { param($t) ([regex]::Matches($t, '(?m)^run (baseline|variant)\s.*$') | ForEach-Object { $_.Value }) -join "`n" }
        if ((& $pick $hostImp) -eq (& $pick $btext)) { Write-Host '  PASS host and container bundle import report the same manifest and event digests' -ForegroundColor Green }
        else { $failures += 'bundle run digests differ between host and container'; Write-Host '  FAIL host and container bundle digests differ' -ForegroundColor Red }
        Remove-Item -Recurse -Force $hp -ErrorAction SilentlyContinue
    }

    Write-Step 'docker run --network none: state --tick 100 --format json'
    $st = Invoke-Native docker @('run', '--rm', '--network', 'none', $image, 'state', '--tick', '100', '--format', 'json') -AllowFailure -Quiet
    if ($st.ExitCode -ne 0) { $failures += "state exit $($st.ExitCode)" }
    else {
        $inContainer = ($st.Output -join "`n").Trim()
        $cands = @((Join-Path $script:RepoRoot "dist/gor-$ver-windows-x64/gor-headless.exe"), (Join-Path (Get-TargetDir) 'release/gor-headless.exe'), (Join-Path (Get-TargetDir) 'debug/gor-headless.exe'))
        $hostExe = $cands | Where-Object { Test-Path $_ } | Select-Object -First 1
        if ($hostExe) {
            $h = Invoke-Native $hostExe @('state', '--tick', '100', '--format', 'json') -Quiet
            $onHost = ($h.Output -join "`n").Trim()
            if ($onHost -eq $inContainer) { Write-Host "  PASS state --tick 100 is identical on the host ($hostExe) and in the container" -ForegroundColor Green }
            else { $failures += 'state --tick 100 differs between host and container'; Write-Host '  FAIL host and container state differ' -ForegroundColor Red }
        } else { Write-Host '  (no host gor-headless found; container output not compared)' -ForegroundColor Yellow }
    }

    if ($PhysicsTests) {
        Write-Step 'physics-tests target (optional)'
        Invoke-Native docker @('build', '-f', 'docker/Dockerfile', '--target', 'physics-tests', '-t', "gor-physics-tests:$ver", '.') | Out-Null
        $res = Invoke-Native docker @('run', '--rm', "gor-physics-tests:$ver") -AllowFailure
        if ($res.ExitCode -ne 0) { $failures += "physics-tests exit $($res.ExitCode)" }
    }

    if ($failures.Count) { throw ('container checks failed: ' + ($failures -join '; ')) }
    Write-Host 'CONTAINER CHECKS PASSED' -ForegroundColor Green
}
exit 0
