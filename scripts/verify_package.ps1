<#
.SYNOPSIS
  Verifies a built package the way a second person would first meet it. Exits non-zero on any failure.
.DESCRIPTION
  Takes a .zip or an unpacked folder, copies/unzips it into a FRESH EMPTY directory, then:
    1. checks every file against SHA256SUMS (and that no file is unlisted);
    2. runs, from a DIFFERENT working directory, with a STRIPPED PATH (only %SystemRoot%\System32 and %SystemRoot%)
       and a FRESH temporary profile (GOR_HOME), with the build-tree variables removed:
         gor-headless pack verify | gor-headless smoke | gor-view3d --self-test
         gor.exe --ui-script selftest\first_milestone.script --no-3d
         gor.exe --ui-script selftest\first_milestone.script          (with 3D; reports ready/unavailable)
  Windows 11 Home has no Windows Sandbox, so "fresh install" is approximated by a clean directory + a fresh profile
  + a stripped PATH. It is NOT a clean machine: the registry, installed runtimes and GPU drivers are the host's.
  -Skip3d       skip the 3D worker self-test and the with-3D app run (e.g. a host with no usable OpenGL)
  -Require3d    fail if the with-3D run ends with the 3D view "unavailable" (default: reported, not failed;
                the 2D fallback is what the no-3D run proves)
.EXAMPLE
  pwsh scripts/verify_package.ps1 dist/gor-0.1.0-windows-x64.zip
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory, Position = 0)][string]$Package,
    [switch]$Skip3d,
    [switch]$Require3d,
    [int]$AppTimeoutSecs = 150,
    [int]$AppAttempts = 3
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/_common.ps1"

$results = New-Object System.Collections.Generic.List[object]
function Add-Check($Name, $Ok, $Detail) {
    $results.Add([pscustomobject]@{ check = $Name; status = $(if ($Ok) { 'PASS' } else { 'FAIL' }); detail = $Detail })
    Write-Host ("  {0}: {1} {2}" -f $(if ($Ok) { 'PASS' } else { 'FAIL' }), $Name, $Detail) -ForegroundColor $(if ($Ok) { 'Green' } else { 'Red' })
}

function Invoke-Isolated {
    # Starts a process with a stripped PATH, a given cwd and a given profile dir; returns exit code + output.
    param([string]$Exe, [string[]]$ProcArgs, [string]$Cwd, [string]$Home_, [hashtable]$ExtraEnv = @{}, [int]$TimeoutSecs = 300)
    Write-Host ('$ ' + (Split-Path -Leaf $Exe) + ' ' + ($ProcArgs -join ' ')) -ForegroundColor DarkGray
    $psi = New-Object Diagnostics.ProcessStartInfo
    $psi.FileName = $Exe
    foreach ($a in $ProcArgs) { $psi.ArgumentList.Add($a) }
    $psi.WorkingDirectory = $Cwd
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    # Keep the host's ordinary Windows variables (graphics drivers fail to initialise without SystemDrive, ProgramData...),
    # but strip PATH to the system folders and remove every build-tree / GOR variable.
    $sysroot = $env:SystemRoot
    foreach ($k in @($psi.Environment.Keys)) {
        if ($k -match '^(CARGO|RUST|MUJOCO|GOR_|PYTHON|VIRTUAL_ENV|CONDA)') { [void]$psi.Environment.Remove($k) }
    }
    $psi.Environment['PATH'] = "$sysroot\System32;$sysroot"
    $psi.Environment['GOR_HOME'] = $Home_
    foreach ($k in $ExtraEnv.Keys) { $psi.Environment[$k] = $ExtraEnv[$k] }
    $p = $null
    for ($try = 1; $try -le 4 -and -not $p; $try++) {
        # A freshly unpacked exe can be briefly locked by real-time antivirus scanning ("Access is denied").
        try { $p = [Diagnostics.Process]::Start($psi) } catch { if ($try -eq 4) { throw }; Write-Host "  start failed ($($_.Exception.InnerException.Message)); retrying in 10 s"; Start-Sleep -Seconds 10 }
    }
    $so = $p.StandardOutput.ReadToEndAsync(); $se = $p.StandardError.ReadToEndAsync()
    if (-not $p.WaitForExit($TimeoutSecs * 1000)) { $p.Kill($true); return @{ Code = -999; Out = "TIMEOUT after ${TimeoutSecs}s"; Err = '' } }
    $p.WaitForExit()
    return @{ Code = $p.ExitCode; Out = $so.Result; Err = $se.Result }
}

Invoke-Main {
    $src = (Resolve-Path $Package).Path
    $work = Join-Path ([IO.Path]::GetTempPath()) ("gor-verify-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
    $install = Join-Path $work 'install'      # fresh, empty
    $cwd = Join-Path $work 'elsewhere'        # a different working directory
    $profileDir = Join-Path $work 'profile'   # fresh GOR_HOME
    $caps = Join-Path $work 'captures'
    foreach ($d in $install, $cwd, $caps) { New-Item -ItemType Directory -Force $d | Out-Null }
    if (@(Get-ChildItem $install -Force).Count) { throw 'install dir is not empty' }
    Write-Host "work dir $work"

    Write-Step 'unpack into a fresh directory'
    if ((Get-Item $src).PSIsContainer) { Copy-Item (Join-Path $src '*') $install -Recurse }
    else {
        Expand-Archive -Path $src -DestinationPath $install
        $inner = @(Get-ChildItem $install -Directory)
        if ($inner.Count -eq 1 -and -not (Test-Path (Join-Path $install 'SHA256SUMS'))) { $install = $inner[0].FullName }
    }
    if (-not (Test-Path (Join-Path $install 'SHA256SUMS'))) { throw "no SHA256SUMS in the package ($install)" }
    Add-Check 'unpacked' $true $install

    Write-Step 'SHA256SUMS'
    $listed = @{}
    $bad = @()
    foreach ($line in Get-Content (Join-Path $install 'SHA256SUMS')) {
        if (-not $line.Trim()) { continue }
        $h, $rel = $line -split '  ', 2
        $listed[$rel] = $true
        $f = Join-Path $install $rel
        if (-not (Test-Path $f)) { $bad += "missing: $rel"; continue }
        if ((Get-FileHash $f -Algorithm SHA256).Hash.ToLowerInvariant() -ne $h) { $bad += "hash mismatch: $rel" }
    }
    $unlisted = Get-ChildItem $install -Recurse -File | ForEach-Object { $_.FullName.Substring($install.Length).TrimStart('\', '/').Replace('\', '/') } |
        Where-Object { $_ -ne 'SHA256SUMS' -and -not $listed.ContainsKey($_) }
    $bad += @($unlisted | ForEach-Object { "unlisted file: $_" })
    $badText = (($bad | Select-Object -First 5) -join '; ')
    Add-Check "SHA256SUMS ($($listed.Count) files)" ($bad.Count -eq 0) $badText

    $headless = Join-Path $install 'gor-headless.exe'
    $view3d = Join-Path $install 'gor-view3d.exe'
    $gor = Join-Path $install 'gor.exe'
    foreach ($e in $headless, $view3d, $gor) { if (-not (Test-Path $e)) { throw "package lacks $(Split-Path -Leaf $e)" } }

    Write-Step 'headless checks (stripped PATH, other cwd, fresh GOR_HOME)'
    foreach ($c in @(@('pack', 'verify'), @('smoke'), @('golden', 'check'))) {
        $r = Invoke-Isolated $headless $c $cwd $profileDir
        $last = ((($r.Out + $r.Err) -split "`r?`n") | Where-Object { $_.Trim() } | Select-Object -Last 1)
        Add-Check ("gor-headless " + ($c -join ' ')) ($r.Code -eq 0) "exit $($r.Code): $last"
    }

    if (-not $Skip3d) {
        Write-Step '3D worker self-test'
        $r = Invoke-Isolated $view3d @('--self-test') $cwd $profileDir
        $last = ((($r.Out + $r.Err) -split "`r?`n") | Where-Object { $_.Trim() } | Select-Object -Last 1)
        Add-Check 'gor-view3d --self-test' ($r.Code -eq 0) "exit $($r.Code): $last"
    }

    $script = Join-Path $install 'selftest/first_milestone.script'
    if (-not (Test-Path $script)) { throw "package lacks selftest/first_milestone.script" }
    $variants = @(@{ Name = 'no-3d'; Extra = @('--no-3d') })
    if (-not $Skip3d) { $variants += @{ Name = 'with-3d'; Extra = @() } }
    foreach ($v in $variants) {
        Write-Step "gor.exe --ui-script first_milestone ($($v.Name))"
        $cap = Join-Path $caps $v.Name
        New-Item -ItemType Directory -Force $cap | Out-Null
        $useScript = $script
        if ($v.Name -eq 'no-3d') {
            # wait-3d fails by design when 3D is switched off, so the no-3d variant runs the same script minus those lines.
            $useScript = Join-Path $work 'first_milestone.no3d.script'
            (Get-Content $script | Where-Object { $_ -notmatch '^\s*wait-3d' }) | Set-Content -Encoding utf8 $useScript
        }
        $appArgs = @('--ui-script', $useScript, '--capture-dir', $cap, '--auto-exit-secs', "$AppTimeoutSecs", '--profile-dir', (Join-Path $work "profile-$($v.Name)")) + $v.Extra
        # A scripted click can be lost when another window takes the foreground or the CPU is saturated by other work
        # (seen: 'Resume' not registering). Retry up to $AppAttempts times with a fresh profile; every attempt is reported.
        $attempt = 0
        do {
            $attempt++
            $r = Invoke-Isolated $gor $appArgs $cwd $profileDir -TimeoutSecs ($AppTimeoutSecs + 60)
            if ($r.Code -ne 0) {
                Write-Host "    attempt $attempt failed (exit $($r.Code))" -ForegroundColor Yellow
                ($r.Err -split "`r?`n" | Select-Object -Last 8) | ForEach-Object { Write-Host "    $_" }
                $pd = Join-Path $work "profile-$($v.Name)"; if (Test-Path $pd) { Remove-Item -Recurse -Force $pd -ErrorAction SilentlyContinue }
                Get-ChildItem $cap -File -ErrorAction SilentlyContinue | Remove-Item -Force
            }
        } while ($r.Code -ne 0 -and $attempt -lt $AppAttempts)
        $detail = "exit $($r.Code); attempt $attempt of $AppAttempts"
        $ok = ($r.Code -eq 0)
        $state = Join-Path $cap 'state.json'
        if ($ok -and -not (Test-Path $state)) { $ok = $false; $detail += '; state.json not written' }
        if ($ok) {
            $st = Get-Content -Raw $state | ConvertFrom-Json
            $detail += "; tick $($st.tick), 3D status: $($st.view3d.status)"
            if ($v.Name -eq 'no-3d' -and $st.view3d.status -eq 'ready') { $ok = $false; $detail += ' (3D was ready under --no-3d!)' }
            if ($v.Name -eq 'with-3d') {
                if ($st.view3d.status -eq 'ready' -and -not $st.view3d.matches_snapshot) { $ok = $false; $detail += ' (3D read-back differs from the snapshot)' }
                if ($st.view3d.status -ne 'ready' -and $Require3d) { $ok = $false; $detail += ' (-Require3d)' }
                if ($st.view3d.status -ne 'ready') { $detail += " [3D NOT VERIFIED here: $($st.view3d.reason); 2D fallback worked]" }
            }
        }
        Add-Check "gor.exe first milestone ($($v.Name))" $ok $detail
    }

    Write-Host ''
    $results | Format-Table check, status, detail -AutoSize -Wrap | Out-String | Write-Host
    $failed = @($results | Where-Object status -eq 'FAIL').Count
    New-Item -ItemType Directory -Force (Join-Path $script:RepoRoot 'release') | Out-Null
    [ordered]@{ generated_utc = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ'); package = $src; failed = $failed; checks = $results } |
        ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8 (Join-Path $script:RepoRoot 'release/verify-summary.json')
    Write-Host "captures: $caps"
    if ($failed) { throw "$failed check(s) failed" }
    Write-Host 'PACKAGE VERIFIED (fresh directory + fresh profile + stripped PATH; not a clean machine)' -ForegroundColor Green
    Remove-Item -Recurse -Force $install, $profileDir -ErrorAction SilentlyContinue
}
exit 0
