# Proves that a g0-worker exits by itself when its host is killed (no Quit message, no cleanup).
#
#   pwsh -File scripts\kill_host_test.ps1                      # healthy worker, wrapper backend
#   pwsh -File scripts\kill_host_test.ps1 -Backend raw
#   pwsh -File scripts\kill_host_test.ps1 -Fault timeout       # worker hangs after Hello
#
# The host is started interactively (a real window appears), the worker's pid is found as its
# child, the host is killed with TerminateProcess (Stop-Process -Force, the harshest way a process
# can end) and we time how long the worker needs to disappear.
param(
    [string]$Backend = "wrapper",
    [string]$Fault = "",
    [int]$KillAfterMs = 1500
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$hostExe = Join-Path $root "target\release\g0-host.exe"
if (-not (Test-Path $hostExe)) { throw "build first: cargo build --release ($hostExe missing)" }

$hostArgs = @("--backend", $Backend, "--window", "800x500", "--size", "1280x800")  # fixed size: no panel-driven worker restart
if ($Fault) { $env:GOR_3D_FAULT = $Fault } else { Remove-Item Env:GOR_3D_FAULT -ErrorAction SilentlyContinue }

$hostProc = Start-Process -FilePath $hostExe -ArgumentList $hostArgs -PassThru
$workerPid = $null
try {
    $deadline = (Get-Date).AddSeconds(60)
    while (-not $workerPid -and (Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 50
        $child = Get-CimInstance Win32_Process -Filter "ParentProcessId=$($hostProc.Id) AND Name='g0-worker.exe'" |
            Select-Object -First 1
        if ($child) { $workerPid = [int]$child.ProcessId }
    }
    if (-not $workerPid) { throw "the host never started a worker" }
    Start-Sleep -Milliseconds $KillAfterMs
    $alive = [bool](Get-Process -Id $workerPid -ErrorAction SilentlyContinue)
    Write-Output ("host pid {0}, worker pid {1}, worker alive before the kill: {2}" -f $hostProc.Id, $workerPid, $alive)

    $t = [Diagnostics.Stopwatch]::StartNew()
    Stop-Process -Id $hostProc.Id -Force
    $hostProc.WaitForExit(5000) | Out-Null
    $hostGoneMs = $t.ElapsedMilliseconds
    while ((Get-Process -Id $workerPid -ErrorAction SilentlyContinue) -and $t.ElapsedMilliseconds -lt 15000) {
        Start-Sleep -Milliseconds 10
    }
    $stillAlive = [bool](Get-Process -Id $workerPid -ErrorAction SilentlyContinue)
    Write-Output ("host gone after {0} ms; worker still alive {1} ms after the kill: {2}" -f $hostGoneMs, $t.ElapsedMilliseconds, $stillAlive)
    if ($stillAlive) { Write-Output "RESULT: FAIL - worker survived its host"; exit 1 }
    Write-Output ("RESULT: OK - worker pid {0} exited {1} ms after the host was killed (backend={2}, fault='{3}')" -f $workerPid, $t.ElapsedMilliseconds, $Backend, $Fault)
}
finally {
    # Never leave anything running.
    if (Get-Process -Id $hostProc.Id -ErrorAction SilentlyContinue) { Stop-Process -Id $hostProc.Id -Force }
    if ($workerPid -and (Get-Process -Id $workerPid -ErrorAction SilentlyContinue)) { Stop-Process -Id $workerPid -Force }
    Remove-Item Env:GOR_3D_FAULT -ErrorAction SilentlyContinue
}
