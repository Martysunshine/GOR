# One-time setup: fetch the pinned MuJoCo native library.
# This is the only build step that needs the network. Exits non-zero on failure.
#
#   pwsh scripts/setup.ps1
#
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$Version = '3.17.0'
$Archive = "mujoco-$Version-windows-x86_64.zip"
$Url     = "https://github.com/google-deepmind/mujoco/releases/download/$Version/$Archive"
# Pinned here, not fetched: a changed upstream archive must fail loudly.
$Sha256  = '84d92054e767d0b24b7a8a5c7f3e34e883eb8e4bf7e8eefd7604dd09d999a517'

$Root   = Split-Path -Parent $PSScriptRoot
$Third  = Join-Path $Root 'third_party'
$Dest   = Join-Path $Third "mujoco-$Version"
$LibDir = Join-Path $Dest 'lib'

if (Test-Path (Join-Path $LibDir 'mujoco.lib')) {
    Write-Host "MuJoCo $Version already present at $Dest"
    exit 0
}

New-Item -ItemType Directory -Force $Third | Out-Null
$Zip = Join-Path $Third $Archive

Write-Host "Downloading $Url"
Invoke-WebRequest -Uri $Url -OutFile $Zip -UseBasicParsing

$Actual = (Get-FileHash -Algorithm SHA256 $Zip).Hash.ToLowerInvariant()
if ($Actual -ne $Sha256) {
    Remove-Item -Force $Zip
    Write-Error "SHA-256 mismatch for $Archive.`n  expected $Sha256`n  actual   $Actual`nThe download was deleted. Nothing was installed."
    exit 1
}

if (Test-Path $Dest) { Remove-Item -Recurse -Force $Dest }
Expand-Archive -Path $Zip -DestinationPath $Dest
Remove-Item -Force $Zip

if (-not (Test-Path (Join-Path $LibDir 'mujoco.lib'))) {
    Write-Error "Archive extracted but $LibDir\mujoco.lib is missing. Unexpected archive layout."
    exit 1
}

Write-Host "MuJoCo $Version installed at $Dest (sha256 verified)"
exit 0
