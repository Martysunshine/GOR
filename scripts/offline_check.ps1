<#
.SYNOPSIS
  Evidence that GOR is offline by construction. Exits non-zero on any failure.
.DESCRIPTION
  1. `cargo tree` audit of gor-app and gor-cli against the D-20 network deny-list.
  2. Import audit: no packaged exe/dll imports winhttp.dll / wininet.dll (ws2_32.dll is reported only: Rust's std links it).
  3. Runs the packaged `gor-headless smoke` with HTTP_PROXY / HTTPS_PROXY / ALL_PROXY pointing at a dead local port
     (127.0.0.1:9) and NO_PROXY cleared; it must still pass. (A program that never opens a socket cannot be hurt by this;
     the point is that it does not try.)
  NOT done here (manual, see docs/INSTALL.md): physically disabling the laptop's network.
     Checklist item:  "Turn Wi-Fi/Ethernet OFF, run gor.exe from the unzipped folder, open Ridge Road, run, export a bundle."
  -Package  the unpacked package folder (default: dist/gor-<version>-windows-x64) - or, if that does not exist,
            the release build folder of CARGO_TARGET_DIR.
.EXAMPLE
  pwsh scripts/offline_check.ps1
#>
[CmdletBinding()]
param([string]$Package)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/_common.ps1"

Invoke-Main {
    Set-Location $script:RepoRoot
    if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = '2' }
    $failures = @()

    Write-Step '1. dependency audit (D-20 deny-list)'
    $deny = @('reqwest', 'ureq', 'hyper', 'curl', 'isahc', 'attohttpc', 'surf', 'tungstenite', 'tokio-tungstenite', 'native-tls', 'rustls', 'openssl')
    foreach ($pkgName in 'gor-app', 'gor-cli') {
        $r = Invoke-Native cargo @('tree', '-p', $pkgName, '-e', 'normal,build', '--target', 'all', '--prefix', 'none', '--offline') -Quiet
        $names = $r.Output | ForEach-Object { ($_ -split '\s+')[0] } | Where-Object { $_ } | Sort-Object -Unique
        $hit = @($names | Where-Object { $deny -contains $_ })
        if ($hit.Count) { $failures += "$pkgName depends on: $($hit -join ', ')"; Write-Host "  FAIL $pkgName : $($hit -join ', ')" -ForegroundColor Red }
        else { Write-Host "  PASS $pkgName : $($names.Count) crates, none on the deny-list ($($deny -join ', '))" -ForegroundColor Green }
    }

    Write-Step '2. packaged programs'
    if (-not $Package) {
        $cand = Join-Path $script:RepoRoot "dist/gor-$(Get-GorVersion)-windows-x64"
        $Package = if (Test-Path $cand) { $cand } else { Join-Path (Get-TargetDir) 'release' }
    }
    $Package = (Resolve-Path $Package).Path
    Write-Host "  using $Package"
    $files = Get-ChildItem $Package -File | Where-Object { $_.Extension -in '.exe', '.dll' } | ForEach-Object FullName
    $py = Invoke-Native python (@('-I', (Join-Path $PSScriptRoot 'pe_imports.py'), '--json') + $files) -Quiet
    $imp = ($py.Output -join "`n") | ConvertFrom-Json
    foreach ($e in $imp) {
        $all = @($e.imports) + @($e.delay_imports) | ForEach-Object { $_.ToLowerInvariant() }
        $web = @($all | Where-Object { $_ -in 'winhttp.dll', 'wininet.dll', 'urlmon.dll' })
        $ws = @($all | Where-Object { $_ -eq 'ws2_32.dll' })
        $leaf = Split-Path -Leaf $e.file
        if ($web.Count) { $failures += "$leaf imports $($web -join ', ')"; Write-Host "  FAIL $leaf imports $($web -join ', ')" -ForegroundColor Red }
        elseif ($ws.Count) { Write-Host "  info $leaf imports ws2_32.dll (Rust std links Winsock; not a network client by itself)" }
        else { Write-Host "  PASS $leaf : no HTTP-stack import" -ForegroundColor Green }
    }

    Write-Step '3. smoke with a dead proxy'
    $headless = Join-Path $Package 'gor-headless.exe'
    if (-not (Test-Path $headless)) { throw "missing $headless" }
    $home_ = Join-Path ([IO.Path]::GetTempPath()) ("gor-offline-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
    New-Item -ItemType Directory $home_ | Out-Null
    $saved = @{}
    $proxyVars = 'HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'http_proxy', 'https_proxy', 'all_proxy'
    foreach ($v in $proxyVars + @('NO_PROXY', 'no_proxy', 'GOR_HOME')) { $saved[$v] = [Environment]::GetEnvironmentVariable($v) }
    try {
        foreach ($v in $proxyVars) { [Environment]::SetEnvironmentVariable($v, 'http://127.0.0.1:9') }
        foreach ($v in 'NO_PROXY', 'no_proxy') { [Environment]::SetEnvironmentVariable($v, $null) }
        $env:GOR_HOME = $home_
        $r = Invoke-Native $headless @('smoke') -AllowFailure
        if ($r.ExitCode -eq 0) { Write-Host '  PASS smoke passed with HTTP(S)_PROXY=http://127.0.0.1:9 (nothing listens there)' -ForegroundColor Green }
        else { $failures += "smoke exit $($r.ExitCode) with a dead proxy"; Write-Host "  FAIL smoke exit $($r.ExitCode)" -ForegroundColor Red }
    } finally {
        foreach ($k in $saved.Keys) { [Environment]::SetEnvironmentVariable($k, $saved[$k]) }
        Remove-Item -Recurse -Force $home_ -ErrorAction SilentlyContinue
    }

    Write-Host ''
    Write-Host 'MANUAL (not done by this script): disable the laptop network, run gor.exe from the unzipped folder, open Ridge Road, run, export and re-import a bundle.' -ForegroundColor Yellow
    if ($failures.Count) { throw ("offline check failed: " + ($failures -join '; ')) }
    Write-Host 'OFFLINE CHECK PASSED (automated parts only)' -ForegroundColor Green
}
exit 0
