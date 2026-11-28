<#
.SYNOPSIS
  Builds release and assembles dist/gor-<version>-windows-x64/ plus its .zip and SHA-256.
.DESCRIPTION
  Layout:  gor.exe  gor-view3d.exe  gor-headless.exe  mujoco.dll  [VC++ runtime DLLs only if an import audit says they are needed]
           assets/ (byte-exact copy)  fixtures/golden/stage3/  docs/  LICENSES/  selftest/  README.md  SHA256SUMS
  After assembling it audits the PE imports of every exe/dll (scripts/pe_imports.py, `python -I`), reports which
  DLLs are system, app-local or missing, and whether the Visual C++ runtime is required. If it is, the redist DLLs
  are copied app-locally from the MSVC redist directory (found with vswhere), so a clean Windows needs no installer.
  The zip's SHA-256 is written to dist/<name>.zip.sha256 and release/package-info.json.
  Exits non-zero on any failure (including a missing doc or a byte mismatch in assets/).
.EXAMPLE
  pwsh scripts/package.ps1            # builds release first
  pwsh scripts/package.ps1 -SkipBuild # reuse an existing release build
#>
[CmdletBinding()]
param([switch]$SkipBuild, [string]$OutDir = 'dist')
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/_common.ps1"

function Get-VcRedistDir {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
    if (-not (Test-Path $vswhere)) { return $null }
    $inst = (& $vswhere -latest -products '*' -property installationPath) | Select-Object -First 1
    if (-not $inst) { return $null }
    $c = Get-ChildItem (Join-Path $inst 'VC/Redist/MSVC') -Directory -ErrorAction SilentlyContinue |
        Sort-Object Name -Descending | ForEach-Object {
            Get-ChildItem (Join-Path $_.FullName 'x64') -Directory -Filter 'Microsoft.VC*.CRT' -ErrorAction SilentlyContinue
        } | Select-Object -First 1
    if ($c) { return $c.FullName }
    return $null
}

function Invoke-ImportAudit([string]$Dir) {
    $files = Get-ChildItem $Dir -File | Where-Object { $_.Extension -in '.exe', '.dll' } | ForEach-Object FullName
    $py = Invoke-Native python (@('-I', (Join-Path $PSScriptRoot 'pe_imports.py'), '--json') + $files) -Quiet
    $json = ($py.Output -join "`n") | ConvertFrom-Json
    $sys32 = Join-Path $env:SystemRoot 'System32'
    $rows = @()
    foreach ($e in $json) {
        foreach ($d in (@($e.imports) + @($e.delay_imports))) {
            $l = $d.ToLowerInvariant()
            $kind = if (Test-Path (Join-Path $Dir $d)) { 'app-local' }
                    elseif ($l -match '^(vcruntime140|vcruntime140_1|msvcp140.*|concrt140|vcomp140)\.dll$') { 'vc-runtime' }
                    elseif ($l -match '^(api-ms-win-crt-.*|ucrtbase)\.dll$') { 'ucrt' }
                    elseif ($l -like 'api-ms-win-*' -or (Test-Path (Join-Path $sys32 $d))) { 'system' }
                    else { 'MISSING' }
            $rows += [pscustomobject]@{ file = (Split-Path -Leaf $e.file); dll = $d; kind = $kind }
        }
    }
    return $rows
}

Invoke-Main {
    Set-Location $script:RepoRoot
    $ver = Get-GorVersion
    $name = "gor-$ver-windows-x64"
    $profileBin = Join-Path (Get-TargetDir) 'release'

    if (-not $SkipBuild) { & "$PSScriptRoot/build.ps1" -Release; if ($LASTEXITCODE -ne 0) { throw 'build.ps1 -Release failed' } }
    foreach ($exe in 'gor.exe', 'gor-view3d.exe', 'gor-headless.exe') {
        if (-not (Test-Path (Join-Path $profileBin $exe))) { throw "missing $profileBin\$exe (build first, or drop -SkipBuild)" }
    }

    $dist = Join-Path $script:RepoRoot $OutDir
    $pkg = Join-Path $dist $name
    $zip = Join-Path $dist "$name.zip"
    Write-Step "assemble $pkg"
    if (Test-Path $pkg) { Remove-Item -Recurse -Force $pkg }
    if (Test-Path $zip) { Remove-Item -Force $zip }
    New-Item -ItemType Directory -Force $pkg | Out-Null

    foreach ($exe in 'gor.exe', 'gor-view3d.exe', 'gor-headless.exe') { Copy-Item (Join-Path $profileBin $exe) $pkg }
    $mj = Join-Path $script:RepoRoot 'third_party/mujoco-3.17.0/bin/mujoco.dll'
    if (-not (Test-Path $mj)) { throw "missing $mj (run scripts/setup.ps1)" }
    Copy-Item $mj $pkg

    # assets: byte-exact copy, then verified file by file against the source.
    Copy-Item (Join-Path $script:RepoRoot 'assets') (Join-Path $pkg 'assets') -Recurse
    Get-ChildItem (Join-Path $script:RepoRoot 'assets') -Recurse -File | ForEach-Object {
        $rel = $_.FullName.Substring((Join-Path $script:RepoRoot 'assets').Length).TrimStart('\', '/')
        $copy = Join-Path $pkg "assets/$rel"
        if ((Get-FileHash $_.FullName -Algorithm SHA256).Hash -ne (Get-FileHash $copy -Algorithm SHA256).Hash) { throw "assets/$rel differs after copy" }
    }
    $golden = Join-Path $script:RepoRoot 'fixtures/golden/stage3'
    if (-not (Test-Path $golden)) { throw "missing $golden" }
    New-Item -ItemType Directory -Force (Join-Path $pkg 'fixtures/golden') | Out-Null
    Copy-Item $golden (Join-Path $pkg 'fixtures/golden/stage3') -Recurse

    # docs
    $docs = Join-Path $pkg 'docs'; New-Item -ItemType Directory -Force $docs | Out-Null
    foreach ($d in 'INSTALL.md', 'WALKTHROUGH.md', 'KNOWN_LIMITS.md', 'RELEASE_NOTES.md', 'DECISIONS.md') {
        $src = Join-Path $script:RepoRoot "docs/$d"
        if (-not (Test-Path $src)) { throw "missing docs/$d" }
        Copy-Item $src $docs
    }
    Copy-Item (Join-Path $script:RepoRoot 'THIRD_PARTY.md') (Join-Path $docs 'THIRD_PARTY.md')
    Copy-Item (Join-Path $script:RepoRoot 'README.md') $pkg

    # licences
    $lic = Join-Path $pkg 'LICENSES'; New-Item -ItemType Directory -Force $lic | Out-Null
    foreach ($pair in @(@('LICENSE', 'MuJoCo-LICENSE-Apache-2.0.txt'), @('THIRD_PARTY_NOTICES.txt', 'MuJoCo-THIRD_PARTY_NOTICES.txt'))) {
        $src = Join-Path $script:RepoRoot "third_party/mujoco-3.17.0/$($pair[0])"
        if (-not (Test-Path $src)) { throw "missing $src" }
        Copy-Item $src (Join-Path $lic $pair[1])
    }
    Copy-Item (Join-Path $script:RepoRoot 'assets/atlas/ukraine-region/ATTRIBUTION.md') (Join-Path $lic 'Atlas-data-ATTRIBUTION.md')

    # self-test scripts (so verify_package can drive the packaged app)
    $st = Join-Path $pkg 'selftest'; New-Item -ItemType Directory -Force $st | Out-Null
    Get-ChildItem (Join-Path $script:RepoRoot 'crates/gor-app/scripts') -Filter *.script | Copy-Item -Destination $st

    # --- runtime dependency audit ---
    Write-Step 'PE import audit (python -I scripts/pe_imports.py)'
    $rows = Invoke-ImportAudit $pkg
    $needsVc = @($rows | Where-Object kind -eq 'vc-runtime')
    $vcCopied = @()
    $vcNote = ''
    if ($needsVc.Count) {
        # mujoco.dll (built with a recent MSVC) fails to initialise (0xC0000142) when an OLDER vcruntime140/msvcp140 sits
        # next to it, so app-local copies are only shipped when the redist is new enough (>= 14.40). Otherwise the
        # package lists the Visual C++ Redistributable as an install requirement (docs/INSTALL.md).
        $minVc = [version]'14.40'
        $redist = Get-VcRedistDir
        $redistVer = $null
        if ($redist) { $redistVer = [version](((Get-Item (Join-Path $redist 'vcruntime140.dll')).VersionInfo.FileVersion -split ' ')[0]) }
        if ($redistVer -and $redistVer -ge $minVc) {
            Write-Host "  VC++ runtime is needed; copying app-locally from $redist ($redistVer)"
            foreach ($dll in ($needsVc.dll | Sort-Object -Unique)) {
                $src = Join-Path $redist $dll
                if (-not (Test-Path $src)) { throw "$dll not in $redist" }
                Copy-Item $src $pkg; $vcCopied += $dll
            }
            $rows = Invoke-ImportAudit $pkg
        } else {
            $have = if ($redistVer) { "$redistVer in $redist" } else { 'no MSVC redist directory found' }
            $vcNote = "The VC++ runtime is required but NOT shipped app-locally ($have is older than $minVc, which breaks mujoco.dll). Users must install the Microsoft Visual C++ Redistributable (x64, $minVc or newer)."
            Write-Host "  WARNING: $vcNote" -ForegroundColor Yellow
        }
    }
    $missing = @($rows | Where-Object kind -eq 'MISSING')
    $audit = $rows | Sort-Object file, dll | ForEach-Object { '{0,-16} imports {1,-34} [{2}]' -f $_.file, $_.dll, $_.kind }
    $audit | ForEach-Object { Write-Host "  $_" }
    New-Item -ItemType Directory -Force $dist | Out-Null
    $auditFile = Join-Path $dist "$name.pe-imports.txt"
    $audit | Set-Content -Encoding utf8 $auditFile
    if ($missing.Count) { throw ("unresolvable imports: " + (($missing | ForEach-Object { "$($_.file)->$($_.dll)" }) -join ', ')) }

    # --- checksums ---
    Write-Step 'SHA256SUMS'
    $lines = Get-ChildItem $pkg -Recurse -File | Where-Object { $_.Name -ne 'SHA256SUMS' } | Sort-Object FullName | ForEach-Object {
        $rel = $_.FullName.Substring($pkg.Length).TrimStart('\', '/').Replace('\', '/')
        '{0}  {1}' -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant(), $rel
    }
    [IO.File]::WriteAllText((Join-Path $pkg 'SHA256SUMS'), (($lines -join "`n") + "`n"), (New-Object Text.UTF8Encoding $false))
    Write-Host "  $($lines.Count) files listed"

    # --- zip ---
    Write-Step "zip $zip"
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::CreateFromDirectory($pkg, $zip, [IO.Compression.CompressionLevel]::Optimal, $true)
    $zipHash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    "$zipHash  $name.zip" | Set-Content -Encoding ascii (Join-Path $dist "$name.zip.sha256")
    $zipSize = (Get-Item $zip).Length
    $unpacked = (Get-ChildItem $pkg -Recurse -File | Measure-Object Length -Sum).Sum

    $info = [ordered]@{
        name = $name; version = $ver; zip = "$OutDir/$name.zip"; zip_bytes = $zipSize; zip_sha256 = $zipHash
        unpacked_bytes = $unpacked; files = $lines.Count + 1
        built_utc = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
        vc_runtime_needed = [bool]$needsVc.Count; vc_runtime_shipped_app_local = $vcCopied; vc_runtime_note = $vcNote
        pe_imports = $audit
    }
    New-Item -ItemType Directory -Force (Join-Path $script:RepoRoot 'release') | Out-Null
    $info | ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8 (Join-Path $script:RepoRoot 'release/package-info.json')

    Write-Host ''
    Write-Host ("PACKAGE OK  {0}  {1:N1} MiB zip ({2:N1} MiB unpacked)" -f $zip, ($zipSize / 1MB), ($unpacked / 1MB)) -ForegroundColor Green
    Write-Host "SHA-256     $zipHash"
}
exit 0
