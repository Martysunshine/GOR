# Does spawning the worker (hidden OpenGL window) ever flash a window, steal focus or show up in the
# taskbar? Starts an unattended host run (which respawns the worker several times: a fault + Retry,
# or the per-size restarts of the wrapper backend) and polls every few milliseconds, from outside,
# for any top-level window owned by a g0-worker process that is visible, and for the worker ever
# owning the foreground window.
#
#   pwsh -File scripts\window_watch.ps1                       # wrapper backend, full run (6 worker starts)
#   pwsh -File scripts\window_watch.ps1 -Backend raw
#   pwsh -File scripts\window_watch.ps1 -Fault abort          # fault + Retry (2 starts)
param(
    [string]$Backend = "wrapper",
    [string]$Fault = ""
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$hostExe = Join-Path $root "target\release\g0-host.exe"

Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;

public static class WorkerWatch {
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc proc, IntPtr lparam);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    [DllImport("user32.dll", EntryPoint = "GetWindowLongW")] static extern int GetWindowLong(IntPtr hwnd, int index);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr hwnd, out RECT r);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd, StringBuilder s, int max);

    public static HashSet<uint> WorkerPids = new HashSet<uint>();
    public static int Polls, PollsWithWorker, VisibleWindowSightings, ForegroundWasWorker;
    public static List<string> Sightings = new List<string>();

    public static void Poll() {
        Polls++;
        var pids = new HashSet<uint>();
        foreach (var p in Process.GetProcessesByName("g0-worker")) {
            pids.Add((uint)p.Id);
            WorkerPids.Add((uint)p.Id);
            p.Dispose();
        }
        if (pids.Count == 0) return;
        PollsWithWorker++;
        uint fg;
        GetWindowThreadProcessId(GetForegroundWindow(), out fg);
        if (pids.Contains(fg)) ForegroundWasWorker++;
        EnumWindows((h, l) => {
            uint pid;
            GetWindowThreadProcessId(h, out pid);
            if (pids.Contains(pid) && IsWindowVisible(h)) {
                VisibleWindowSightings++;
                var sb = new StringBuilder(128);
                GetClassName(h, sb, 128);
                RECT r; GetWindowRect(h, out r);
                string what = "pid " + pid + " class '" + sb + "' " + (r.R - r.L) + "x" + (r.B - r.T) + " style 0x" + GetWindowLong(h, -16).ToString("X") + " exstyle 0x" + GetWindowLong(h, -20).ToString("X");
                if (Sightings.Count < 20 && !Sightings.Contains(what)) Sightings.Add(what);
            }
            return true;
        }, IntPtr.Zero);
    }
}
"@

if ($Fault) { $env:GOR_3D_FAULT = $Fault } else { Remove-Item Env:GOR_3D_FAULT -ErrorAction SilentlyContinue }
$hostArgs = @("--auto", "2", "--backend", $Backend, "--idle", "0", "--tag", "window_watch")
$hostProc = Start-Process -FilePath $hostExe -ArgumentList $hostArgs -PassThru -WindowStyle Normal
try {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while (-not $hostProc.HasExited -and $sw.Elapsed.TotalSeconds -lt 180) {
        [WorkerWatch]::Poll()
        Start-Sleep -Milliseconds 3
    }
    if (-not $hostProc.HasExited) { Stop-Process -Id $hostProc.Id -Force; throw "host timed out" }
    Write-Output ("host exit code {0} after {1:N1} s" -f $hostProc.ExitCode, $sw.Elapsed.TotalSeconds)
    Write-Output ("polls: {0}, polls with a live worker: {1}, distinct worker processes seen: {2}" -f [WorkerWatch]::Polls, [WorkerWatch]::PollsWithWorker, [WorkerWatch]::WorkerPids.Count)
    Write-Output ("visible worker windows ever seen: {0}" -f [WorkerWatch]::VisibleWindowSightings)
    [WorkerWatch]::Sightings | ForEach-Object { Write-Output ("   " + $_) }
    Write-Output ("worker owned the foreground window in {0} polls" -f [WorkerWatch]::ForegroundWasWorker)
}
finally {
    if (Get-Process -Id $hostProc.Id -ErrorAction SilentlyContinue) { Stop-Process -Id $hostProc.Id -Force }
    foreach ($workerPid in [WorkerWatch]::WorkerPids) {
        if (Get-Process -Id $workerPid -ErrorAction SilentlyContinue) { Stop-Process -Id $workerPid -Force }
    }
    Remove-Item Env:GOR_3D_FAULT -ErrorAction SilentlyContinue
}
