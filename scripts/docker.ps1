<#
.SYNOPSIS
  Builds the headless container image and runs the headless checks in it with NO network. Exits non-zero on failure.
.DESCRIPTION
  docker build -f docker/Dockerfile -t gor-headless:<version> .
  docker run --rm --network none gor-headless:<version>  smoke | pack verify | golden check | state --tick 100 --format json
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
