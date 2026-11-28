# Packaged-folder check: copy exactly the three files of a release into a fresh folder, run the host
# from a *different* working directory with a PATH that contains no MuJoCo and no Cargo directories,
# and let it do an unattended run. Proves g0-host finds g0-worker next to itself and g0-worker
# finds mujoco.dll next to itself, nothing else.
#
#   pwsh -File scripts\package_test.ps1
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$rel = Join-Path $root "target\release"
$pkg = Join-Path $root "out\pkg"
Remove-Item -Recurse -Force $pkg -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $pkg | Out-Null
foreach ($f in "g0-host.exe", "g0-worker.exe", "mujoco.dll") { Copy-Item (Join-Path $rel $f) $pkg }
Write-Output ("package folder {0}: {1}" -f $pkg, ((Get-ChildItem $pkg | ForEach-Object { "{0} ({1:N1} MiB)" -f $_.Name, ($_.Length / 1MB) }) -join ", "))

$cwd = Join-Path $root "out\pkg_cwd"
New-Item -ItemType Directory -Force $cwd | Out-Null
$cleanPath = (($env:PATH -split ";") | Where-Object { $_ -and -not (Test-Path (Join-Path $_ "mujoco.dll")) -and $_ -notmatch "cargo|target" }) -join ";"

$psi = New-Object Diagnostics.ProcessStartInfo
$psi.FileName = Join-Path $pkg "g0-host.exe"
$psi.Arguments = "--auto 2 --bench-only --idle 0 --tag pkg --out `"$cwd`""
$psi.WorkingDirectory = $cwd
$psi.UseShellExecute = $false
$psi.RedirectStandardError = $true
$psi.Environment["PATH"] = $cleanPath
$p = [Diagnostics.Process]::Start($psi)
$err = $p.StandardError.ReadToEndAsync()
if (-not $p.WaitForExit(120000)) { $p.Kill(); throw "packaged host timed out" }
$lines = ($err.Result -split "`n") | Where-Object { $_ -match "^\[auto\]|^\[host\]" }
$lines | ForEach-Object { Write-Output $_.TrimEnd() }
Write-Output ("packaged host exit code: {0}" -f $p.ExitCode)
Write-Output ("report: {0}" -f (Join-Path $cwd "g0_report_pkg.json"))
Remove-Item -Recurse -Force $pkg -ErrorAction SilentlyContinue
if ($p.ExitCode -ne 0) { exit 1 }
