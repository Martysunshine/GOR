# Idle cost of the host + worker when nothing changes (and, with -Fly, the same measurement while
# the scripted flight renders continuously, as the control that proves the counters work).
#
#   pwsh -File scripts\idle_cost.ps1                       # idle, wrapper backend, 10 s
#   pwsh -File scripts\idle_cost.ps1 -Backend raw
#   pwsh -File scripts\idle_cost.ps1 -Fly                  # control: continuous rendering
#
# CPU: process CPU time delta over the window, as a percentage of ONE logical core.
# GPU: Windows "GPU Engine" performance counters, summed over all engines of the process
#      (3D + copy + video ...), percent of the engine's time.
param(
    [string]$Backend = "wrapper",
    [int]$Seconds = 10,
    [switch]$Fly
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$hostExe = Join-Path $root "target\release\g0-host.exe"
if (-not (Test-Path $hostExe)) { throw "build first: cargo build --release" }

$hostArgs = @("--backend", $Backend, "--window", "800x500", "--size", "1280x800")  # fixed size: no panel-driven worker restart
if (-not $Fly) { $hostArgs += "--no-fly" }
Remove-Item Env:GOR_3D_FAULT -ErrorAction SilentlyContinue

$hostProc = Start-Process -FilePath $hostExe -ArgumentList $hostArgs -PassThru
$workerPid = $null
try {
    $deadline = (Get-Date).AddSeconds(60)
    while (-not $workerPid -and (Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 100
        $child = Get-CimInstance Win32_Process -Filter "ParentProcessId=$($hostProc.Id) AND Name='g0-worker.exe'" |
            Select-Object -First 1
        if ($child) { $workerPid = [int]$child.ProcessId }
    }
    if (-not $workerPid) { throw "the host never started a worker" }
    Start-Sleep -Seconds 4   # let the first frame, window creation and shader compilation settle

    $h = Get-Process -Id $hostProc.Id
    $w = Get-Process -Id $workerPid
    $cpu0 = @($h.TotalProcessorTime.TotalSeconds, $w.TotalProcessorTime.TotalSeconds)
    $t0 = Get-Date

    $gpuHost = 0.0; $gpuWorker = 0.0; $gpuOther = 0.0; $gpuSamples = 0; $gpuNote = ""
    try {
        $samples = Get-Counter -Counter "\GPU Engine(*)\Utilization Percentage" -SampleInterval 1 -MaxSamples $Seconds
        foreach ($s in $samples) {
            $gpuSamples++
            foreach ($c in $s.CounterSamples) {
                if ($c.InstanceName -match "^pid_(\d+)_") {
                    $procId = [int]$Matches[1]
                    if ($procId -eq $hostProc.Id) { $gpuHost += $c.CookedValue }
                    elseif ($procId -eq $workerPid) { $gpuWorker += $c.CookedValue }
                }
            }
        }
    } catch {
        $gpuNote = "GPU Engine counters unavailable: $($_.Exception.Message)"
        $left = $Seconds - ((Get-Date) - $t0).TotalSeconds
        if ($left -gt 0) { Start-Sleep -Seconds ([int][Math]::Ceiling($left)) }
    }

    $elapsed = ((Get-Date) - $t0).TotalSeconds
    $h.Refresh(); $w.Refresh()
    $cpu1 = @($h.TotalProcessorTime.TotalSeconds, $w.TotalProcessorTime.TotalSeconds)
    $mem = [math]::Round($w.WorkingSet64 / 1MB, 1)
    Write-Output ("mode: {0}, backend: {1}, window: {2:N1} s" -f ($(if ($Fly) { "FLYING (control)" } else { "IDLE" })), $Backend, $elapsed)
    Write-Output ("host   pid {0}: CPU {1:N2} % of one core" -f $hostProc.Id, (($cpu1[0] - $cpu0[0]) / $elapsed * 100))
    Write-Output ("worker pid {0}: CPU {1:N2} % of one core, working set {2} MiB" -f $workerPid, (($cpu1[1] - $cpu0[1]) / $elapsed * 100), $mem)
    if ($gpuNote) { Write-Output $gpuNote }
    else {
        Write-Output ("host   GPU (all engines, mean of {0} samples): {1:N2} %" -f $gpuSamples, ($gpuHost / [Math]::Max(1, $gpuSamples)))
        Write-Output ("worker GPU (all engines, mean of {0} samples): {1:N2} %" -f $gpuSamples, ($gpuWorker / [Math]::Max(1, $gpuSamples)))
    }
}
finally {
    if (Get-Process -Id $hostProc.Id -ErrorAction SilentlyContinue) { Stop-Process -Id $hostProc.Id -Force }
    if ($workerPid -and (Get-Process -Id $workerPid -ErrorAction SilentlyContinue)) { Stop-Process -Id $workerPid -Force }
}
