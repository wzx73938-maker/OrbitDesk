# OrbitDesk Phase 3.5 — Automated 4-Scenario Real-Machine Memory, CPU & GPU Benchmark
# Scenarios:
#   1. Daily Office Work (other app foreground for 10s -> triggers 3s TrySuspend + WS trim)
#   2. Desktop Idle (Progman foreground, no pointer near widgets for 10s -> 0 FPS + WebGL2 loseContext + 8s suspend)
#   3. Active High-Frequency Interaction (cursor sweeps top rope + Black Hole -> live wake + WebGL2 + physics)
#   4. Return to Idle (11s after interaction -> verifies memory & GPU drop back to Scenario 2, zero leak)

$ErrorActionPreference = 'Continue'

Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class BenchWin32 {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
    [DllImport("user32.dll")] public static extern IntPtr GetShellWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string lpClassName, string lpWindowName);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
}
"@ -ErrorAction SilentlyContinue

function Get-OrbitTreePids {
    $roots = Get-Process -Name 'orbitdesk','orbitdesk-guard' -ErrorAction SilentlyContinue
    $owned = New-Object 'System.Collections.Generic.HashSet[int]'
    foreach ($r in $roots) { [void]$owned.Add([int]$r.Id) }
    $allCim = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId
    $added = $true
    while ($added) {
        $added = $false
        foreach ($p in $allCim) {
            if ($owned.Contains([int]$p.ParentProcessId) -and (-not $owned.Contains([int]$p.ProcessId))) {
                [void]$owned.Add([int]$p.ProcessId)
                $added = $true
            }
        }
    }
    return $owned
}

function Sample-Scenario([string]$Name) {
    $owned1 = Get-OrbitTreePids
    $cpu1 = 0.0
    foreach ($pidVal in $owned1) {
        $gp = Get-Process -Id $pidVal -ErrorAction SilentlyContinue
        if ($gp -and $gp.CPU) { $cpu1 += $gp.CPU }
    }
    $t1 = Get-Date
    Start-Sleep -Seconds 2
    $t2 = Get-Date
    $elapsed = ($t2 - $t1).TotalSeconds
    $cores = [Environment]::ProcessorCount

    $owned = Get-OrbitTreePids
    $procs = @()
    $cpu2 = 0.0
    foreach ($pidVal in $owned) {
        $gp = Get-Process -Id $pidVal -ErrorAction SilentlyContinue
        if ($gp) {
            $procs += $gp
            if ($gp.CPU) { $cpu2 += $gp.CPU }
        }
    }

    $cpuPct = [Math]::Round([Math]::Max(0, (($cpu2 - $cpu1) / ($elapsed * $cores)) * 100.0), 2)
    $privMb = [Math]::Round(($procs | Measure-Object -Property PrivateMemorySize64 -Sum).Sum / 1MB, 2)
    $wsMb = [Math]::Round(($procs | Measure-Object -Property WorkingSet64 -Sum).Sum / 1MB, 2)

    $rustPriv = [Math]::Round((($procs | Where-Object { $_.Name -eq 'orbitdesk' } | Measure-Object -Property PrivateMemorySize64 -Sum).Sum) / 1MB, 2)
    $wvProcs = $procs | Where-Object { $_.Name -eq 'msedgewebview2' }
    $wvPriv = [Math]::Round(($wvProcs | Measure-Object -Property PrivateMemorySize64 -Sum).Sum / 1MB, 2)
    $wvWs = [Math]::Round(($wvProcs | Measure-Object -Property WorkingSet64 -Sum).Sum / 1MB, 2)

    $nvCount = 0
    $nvMemMb = 0
    if (Get-Command 'nvidia-smi' -ErrorAction SilentlyContinue) {
        $nvLines = @(& nvidia-smi --query-compute-apps=pid,used_gpu_memory --format=csv,noheader,nounits 2>$null) +
                   @(& nvidia-smi --query-apps=pid,used_gpu_memory --format=csv,noheader,nounits 2>$null)
        $seenNv = New-Object 'System.Collections.Generic.HashSet[int]'
        foreach ($line in $nvLines) {
            if ($line -match '^\s*(\d+),\s*(\d+|[A-Za-z\[\]\s]+)') {
                $nvPid = [int]$Matches[1]
                if ($owned.Contains($nvPid) -and (-not $seenNv.Contains($nvPid))) {
                    [void]$seenNv.Add($nvPid)
                    $nvCount++
                    if ($Matches[2] -match '^\d+$') { $nvMemMb += [int]$Matches[2] }
                }
            }
        }
    }

    Write-Host "`n[$Name]" -ForegroundColor Cyan
    Write-Host ("  Procs={0} | Total Private={1} MB (Rust={2} MB, WebView2={3} MB) | Total WS={4} MB (WebView2={5} MB) | CPU={6}% | dGPU PIDs={7} (VRAM={8} MB)" -f `
        $procs.Count, $privMb, $rustPriv, $wvPriv, $wsMb, $wvWs, $cpuPct, $nvCount, $nvMemMb) -ForegroundColor White

    return [PSCustomObject]@{
        Scenario      = $Name
        Procs         = $procs.Count
        PrivateMB     = $privMb
        RustPrivateMB = $rustPriv
        WVPrivateMB   = $wvPriv
        WorkingSetMB  = $wsMb
        CpuPct        = $cpuPct
        DgpuPids      = $nvCount
        VramMB        = $nvMemMb
    }
}

$cfgPath = "$env:APPDATA\OrbitDesk\orbitdesk.config.json"
$backup = $null
$appProc = $null
$officeProc = $null

try {
    if (Test-Path $cfgPath) {
        $backup = [System.IO.File]::ReadAllText($cfgPath, [System.Text.Encoding]::UTF8)
        $cfgObj = $backup | ConvertFrom-Json
        $cfgObj.desktop.onboardingCompleted = $true
        $cfgObj.desktop.nativeIconsHidden = $false
        $cfgObj.performance | Add-Member -NotePropertyName compactCanvasBounds -NotePropertyValue $true -Force
        $cfgObj.performance | Add-Member -NotePropertyName lowMemoryWebView -NotePropertyValue $true -Force
        $cfgObj.performance | Add-Member -NotePropertyName pauseOnFullscreen -NotePropertyValue $true -Force
        $json = $cfgObj | ConvertTo-Json -Depth 12
        [System.IO.File]::WriteAllText($cfgPath, $json, (New-Object System.Text.UTF8Encoding($false)))
    }

    $exe = Join-Path $PSScriptRoot '..\src-tauri\target\release\orbitdesk.exe'
    $appProc = Start-Process -FilePath $exe -PassThru
    Start-Sleep -Seconds 3

    # Query actual window bounds for sweeps
    $bhRect = New-Object BenchWin32+RECT
    $bhHwnd = [BenchWin32]::FindWindowW($null, 'OrbitDesk Black Hole')
    $hasBh = ($bhHwnd -ne [IntPtr]::Zero) -and ([BenchWin32]::GetWindowRect($bhHwnd, [ref]$bhRect))
    $cvRect = New-Object BenchWin32+RECT
    $cvHwnd = [BenchWin32]::FindWindowW($null, 'OrbitDesk Canvas')
    $hasCv = ($cvHwnd -ne [IntPtr]::Zero) -and ([BenchWin32]::GetWindowRect($cvHwnd, [ref]$cvRect))
    if ($hasCv) { Write-Host "Canvas bounds: $($cvRect.Right - $cvRect.Left)x$($cvRect.Bottom - $cvRect.Top) at ($($cvRect.Left),$($cvRect.Top))" -ForegroundColor Green }
    if ($hasBh) { Write-Host "BlackHole bounds: $($bhRect.Right - $bhRect.Left)x$($bhRect.Bottom - $bhRect.Top) at ($($bhRect.Left),$($bhRect.Top))" -ForegroundColor Green }

    # Scenario 1: Daily Office Work (real foreground Win32 app window for 10s -> triggers 3s auto-suspend + WS trim)
    [BenchWin32]::SetCursorPos(600, 600) | Out-Null
    $officeProc = Start-Process -FilePath 'powershell.exe' -ArgumentList '-NoProfile','-Command','Add-Type -AssemblyName System.Windows.Forms; $f = New-Object System.Windows.Forms.Form; $f.Text = "OrbitDesk Bench Office App"; $f.Width = 900; $f.Height = 600; $f.StartPosition = "CenterScreen"; $f.TopMost = $true; $f.Show(); $f.Activate(); [System.Windows.Forms.Application]::Run($f)' -PassThru
    Start-Sleep -Seconds 2
    $officeHwnd = [BenchWin32]::FindWindowW($null, 'OrbitDesk Bench Office App')
    if ($officeHwnd -ne [IntPtr]::Zero) {
        [BenchWin32]::SetForegroundWindow($officeHwnd) | Out-Null
    }
    Start-Sleep -Seconds 8
    $r1 = Sample-Scenario 'Scenario 1: Daily Office (Other App Foreground 10s -> Auto-Suspend)'

    # Close Notepad and return to Desktop
    if ($officeProc -and (-not $officeProc.HasExited)) {
        Stop-Process -Id $officeProc.Id -Force -ErrorAction SilentlyContinue
        $officeProc = $null
    }
    $shellHwnd = [BenchWin32]::GetShellWindow()
    if ($shellHwnd -ne [IntPtr]::Zero) { [BenchWin32]::SetForegroundWindow($shellHwnd) | Out-Null }

    # Scenario 2: Desktop Idle (10s without touching widgets -> 0 FPS + WebGL2 released + 8s suspend)
    [BenchWin32]::SetCursorPos(12, 12) | Out-Null
    Start-Sleep -Seconds 10
    $r2 = Sample-Scenario 'Scenario 2: Desktop Idle (10s No Interaction -> 0 FPS + No WebGL2 + Suspend)'

    # Scenario 3: Active High-Frequency Interaction (sweep rope & enter Black Hole to wake WebGL2 + physics)
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    if ($hasCv) {
        $midY = [int](($cvRect.Top + $cvRect.Bottom) / 2)
        for ($step = 0; $step -le 18; $step++) {
            $x = [int]($cvRect.Left + ($cvRect.Right - $cvRect.Left) * ($step / 18.0))
            [BenchWin32]::SetCursorPos($x, $midY) | Out-Null
            Start-Sleep -Milliseconds 60
        }
    }
    if ($hasBh) {
        $bhX = [int](($bhRect.Left + $bhRect.Right) / 2)
        $bhY = [int](($bhRect.Top + $bhRect.Bottom) / 2)
        [BenchWin32]::SetCursorPos($bhX, $bhY) | Out-Null
        Start-Sleep -Milliseconds 600
    }
    $sw.Stop()
    $r3 = Sample-Scenario 'Scenario 3: Active Interaction (Rope Sweep + Black Hole WebGL2 Awake)'

    # Scenario 4: Return to Idle (park cursor away for 11s -> 3s WebGL2 teardown + 8s suspend -> verify no leak)
    [BenchWin32]::SetCursorPos(12, 12) | Out-Null
    Start-Sleep -Seconds 11
    $r4 = Sample-Scenario 'Scenario 4: Return to Idle (11s Post-Interaction -> Leak & Recovery Check)'

    Write-Host "`n=== SUMMARY TABLE ===" -ForegroundColor Yellow
    @($r1, $r2, $r3, $r4) | Format-Table Scenario, PrivateMB, RustPrivateMB, WVPrivateMB, WorkingSetMB, CpuPct, DgpuPids -AutoSize
}
finally {
    if ($officeProc -and (-not $officeProc.HasExited)) { Stop-Process -Id $officeProc.Id -Force -ErrorAction SilentlyContinue }
    if ($appProc -and (-not $appProc.HasExited)) { Stop-Process -Id $appProc.Id -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Seconds 1
    if ($null -ne $backup) {
        [System.IO.File]::WriteAllText($cfgPath, $backup, (New-Object System.Text.UTF8Encoding($false)))
    }
}
