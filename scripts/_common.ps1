# Shared helpers for the GOR release scripts. Dot-source it:  . "$PSScriptRoot\_common.ps1"
# Every script that uses it sets $ErrorActionPreference='Stop' itself and exits non-zero on failure.

$script:RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path

function Get-GorVersion {
    # The workspace version: the first `version = "x.y.z"` under [workspace.package].
    $toml = Get-Content -Raw (Join-Path $script:RepoRoot 'Cargo.toml')
    if ($toml -match '(?ms)\[workspace\.package\].*?^\s*version\s*=\s*"([^"]+)"') { return $Matches[1] }
    throw 'Cannot read [workspace.package] version from Cargo.toml'
}

function Get-TargetDir {
    # Honour CARGO_TARGET_DIR (relative paths are relative to the repository root); default `target`.
    $t = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
    if ([IO.Path]::IsPathRooted($t)) { return $t }
    return (Join-Path $script:RepoRoot $t)
}

function Write-Step([string]$Text) { Write-Host "== $Text" -ForegroundColor Cyan }

function Invoke-Native {
    <#
      Runs a native command, echoes the command line, streams its output, checks the exit code.
      Returns @{ ExitCode; Output } and throws unless -AllowFailure is given.
    #>
    param(
        [Parameter(Mandatory)][string]$File,
        [string[]]$Arguments = @(),
        [switch]$AllowFailure,
        [switch]$Quiet
    )
    Write-Host ('$ ' + $File + ' ' + ($Arguments -join ' ')) -ForegroundColor DarkGray
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'   # native stderr must not become a terminating error
    try {
        $lines = & $File @Arguments 2>&1 | ForEach-Object {
            $s = "$_"
            if (-not $Quiet) { Write-Host $s }
            $s
        }
        $code = $LASTEXITCODE
    } finally { $ErrorActionPreference = $prev }
    if ($null -eq $code) { $code = 0 }
    if ($code -ne 0 -and -not $AllowFailure) { throw "'$File $($Arguments -join ' ')' failed with exit code $code" }
    return @{ ExitCode = $code; Output = @($lines) }
}

function Assert-MuJoCo {
    $lib = Join-Path $script:RepoRoot 'third_party/mujoco-3.17.0/lib/mujoco.lib'
    if (-not (Test-Path $lib)) { throw "MuJoCo 3.17.0 is missing ($lib). Run:  pwsh scripts/setup.ps1   (needs the network once)" }
}

function Invoke-Main([scriptblock]$Body) {
    # Runs $Body; any exception prints a one-line error and the process exits 1.
    try { & $Body } catch {
        Write-Host ("FAILED: " + $_.Exception.Message) -ForegroundColor Red
        exit 1
    }
}
