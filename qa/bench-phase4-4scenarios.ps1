# OrbitDesk Phase 4 — Automated 4-Scenario Pure-Rust Native Benchmark (+ On-Demand Settings Isolation Check)
# Measures exact Private Bytes, Working Set, Process Count, WebView2 Count, CPU%, and dGPU PIDs across:
#   1. Daily Office Work (other app foreground 10s -> 0 FPS + auto-sleep WS trim)
#   2. Desktop Idle (Progman foreground 10s -> 0 FPS + WS trim)
#   3. High-Frequency Active Interaction (rope sweep + Black Hole hover wake)
#   4. Return to Idle (11s post-interaction -> leak & recovery verification)
#   5. On-Demand Settings Isolation (launch orbitdesk-settings.exe -> close -> verify 0 WebView2 remains)

$ErrorActionPreference = 'Continue'

Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class BenchP4Win32 {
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
    $roots = Get-Process -Name 'orbitdesk','orbitdesk-guard','orbitdesk-settings' -ErrorAction SilentlyContinue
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
    $wvCount = @($procs | Where-Object { $_.Name -eq 'msedgewebview2' }).Count

    $nvCount = 0
    if (Get-Command 'nvidia-smi' -ErrorAction SilentlyContinue) {
        $nvLines = @(& nvidia-smi --query-compute-apps=pid --format=csv,noheader 2>$null) +
                   @(& nvidia-smi --query-apps=pid --format=csv,noheader 2>$null)
        $seenNv = New-Object 'System.Collections.Generic.HashSet[int]'
        foreach ($line in $nvLines) {
            if ($line -match '^\s*(\d+)') {
                $nvPid = [int]$Matches[1]
                if ($owned.Contains($nvPid) -and (-not $seenNv.Contains($nvPid))) {
                    [void]$seenNv.Add($nvPid)
                    $nvCount++
                }
            }
        }
    }

    Write-Host "`n[$Name]" -ForegroundColor Cyan
    Write-Host ("  Procs={0} (WebView2={1}) | Private={2} MB | WorkingSet={3} MB | CPU={4}% | dGPU PIDs={5}" -f `
        $procs.Count, $wvCount, $privMb, $wsMb, $cpuPct, $nvCount) -ForegroundColor White

    return [PSCustomObject]@{
        Scenario     = $Name
        Procs        = $procs.Count
        WebView2     = $wvCount
        PrivateMB    = $privMb
        WorkingSetMB = $wsMb
        CpuPct       = $cpuPct
        DgpuPids     = $nvCount
    }
}

$release = 'target\x86_64-pc-windows-msvc\release'
$nativeDir = Join-Path $PSScriptRoot '..\crates\orbitdesk-native'
$settingsDir = Join-Path $PSScriptRoot '..\src-tauri'
if (-not (Test-Path -LiteralPath "$nativeDir\$release") -and -not (Test-Path -LiteralPath "$settingsDir\$release")) {
    $release = 'target\release'
}
$exe = Join-Path $nativeDir "$release\orbitdesk.exe"
$settingsExe = Join-Path $settingsDir "$release\orbitdesk-settings.exe"
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Missing host: $exe" }

$cfgPath = "$env:APPDATA\OrbitDesk\orbitdesk.config.json"
$backup = $null
$appProc = $null
$officeProc = $null
$settingsProc = $null

try {
    if (Test-Path $cfgPath) {
        $backup = [System.IO.File]::ReadAllText($cfgPath, [System.Text.Encoding]::UTF8)
        $cfgObj = $backup | ConvertFrom-Json
        $cfgObj.desktop.onboardingCompleted = $true
        $cfgObj.desktop.nativeIconsHidden = $false
        $json = $cfgObj | ConvertTo-Json -Depth 12
        [System.IO.File]::WriteAllText($cfgPath, $json, (New-Object System.Text.UTF8Encoding($false)))
    }

    $appProc = Start-Process -FilePath $exe -PassThru
    $bhRect = New-Object BenchP4Win32+RECT
    $cvRect = New-Object BenchP4Win32+RECT
    $hasBh = $false; $hasCv = $false
    for ($w = 0; $w -lt 20; $w++) {
        Start-Sleep -Milliseconds 300
        $bhHwnd = [BenchP4Win32]::FindWindowW('OrbitDeskNativeBlackHole', 'OrbitDesk Black Hole')
        $cvHwnd = [BenchP4Win32]::FindWindowW('OrbitDeskNativeCanvas', 'OrbitDesk Canvas')
        $hasBh = ($bhHwnd -ne [IntPtr]::Zero) -and ([BenchP4Win32]::GetWindowRect($bhHwnd, [ref]$bhRect))
        $hasCv = ($cvHwnd -ne [IntPtr]::Zero) -and ([BenchP4Win32]::GetWindowRect($cvHwnd, [ref]$cvRect))
        if ($hasBh -and $hasCv) { break }
    }
    Write-Host "Native Windows Found: Canvas=$hasCv ($($cvRect.Right - $cvRect.Left)x$($cvRect.Bottom - $cvRect.Top)) | BlackHole=$hasBh ($($bhRect.Right - $bhRect.Left)x$($bhRect.Bottom - $bhRect.Top))" -ForegroundColor Green

    # Scenario 1: Daily Office Work (other foreground app for 10s -> auto-sleep + WS trim)
    [BenchP4Win32]::SetCursorPos(600, 600) | Out-Null
    $officeProc = Start-Process -FilePath 'powershell.exe' -ArgumentList '-NoProfile','-Command','Add-Type -AssemblyName System.Windows.Forms; $f = New-Object System.Windows.Forms.Form; $f.Text = "OrbitDesk Bench Office App"; $f.Width = 900; $f.Height = 600; $f.StartPosition = "CenterScreen"; $f.TopMost = $true; $f.Show(); $f.Activate(); [System.Windows.Forms.Application]::Run($f)' -PassThru
    Start-Sleep -Seconds 2
    $officeHwnd = [BenchP4Win32]::FindWindowW([NullString]::Value, 'OrbitDesk Bench Office App')
    if ($officeHwnd -ne [IntPtr]::Zero) { [BenchP4Win32]::SetForegroundWindow($officeHwnd) | Out-Null }
    Start-Sleep -Seconds 8
    $r1 = Sample-Scenario 'Scenario 1: Daily Office (Other App Foreground 10s)'

    if ($officeProc -and (-not $officeProc.HasExited)) {
        Stop-Process -Id $officeProc.Id -Force -ErrorAction SilentlyContinue
        $officeProc = $null
    }
    $shellHwnd = [BenchP4Win32]::GetShellWindow()
    if ($shellHwnd -ne [IntPtr]::Zero) { [BenchP4Win32]::SetForegroundWindow($shellHwnd) | Out-Null }

    # Scenario 2: Desktop Idle (10s no interaction)
    [BenchP4Win32]::SetCursorPos(12, 12) | Out-Null
    Start-Sleep -Seconds 10
    $r2 = Sample-Scenario 'Scenario 2: Desktop Idle (10s No Interaction)'

    # Scenario 3: Active High-Frequency Interaction (rope sweep + Black Hole hover)
    if ($hasCv) {
        $ropeY = [int]($cvRect.Top + 95)
        for ($step = 0; $step -le 18; $step++) {
            $x = [int]($cvRect.Left + ($cvRect.Right - $cvRect.Left) * (0.15 + 0.70 * ($step / 18.0)))
            [BenchP4Win32]::SetCursorPos($x, $ropeY) | Out-Null
            Start-Sleep -Milliseconds 45
        }
    }
    if ($hasBh) {
        $bhX = [int](($bhRect.Left + $bhRect.Right) / 2)
        $bhY = [int](($bhRect.Top + $bhRect.Bottom) / 2)
        [BenchP4Win32]::SetCursorPos($bhX, $bhY) | Out-Null
        Start-Sleep -Milliseconds 350
    }
    $r3 = Sample-Scenario 'Scenario 3: Active Interaction (Rope + Black Hole Live)'

    # Scenario 4: Return to Idle (11s post-interaction)
    [BenchP4Win32]::SetCursorPos(12, 12) | Out-Null
    Start-Sleep -Seconds 11
    $r4 = Sample-Scenario 'Scenario 4: Return to Idle (11s Post-Interaction)'

    # Bonus Check 5: Open on-demand orbitdesk-settings.exe -> close -> verify 0 WebView2 left!
    if (Test-Path $settingsExe) {
        $settingsProc = Start-Process -FilePath $settingsExe -PassThru
        Start-Sleep -Seconds 3
        $r5open = Sample-Scenario 'Check 5a: On-Demand Settings Open'
        Stop-Process -Id $settingsProc.Id -Force -ErrorAction SilentlyContinue
        $settingsProc = $null
        Start-Sleep -Seconds 2
        $r5closed = Sample-Scenario 'Check 5b: Settings Closed (0 WebView2 Verification)'
    }

    Write-Host "`n=== PHASE 4 SUMMARY TABLE ===" -ForegroundColor Yellow
    $rows = @($r1, $r2, $r3, $r4)
    if ($r5open) { $rows += $r5open; $rows += $r5closed }
    $rows | Format-Table Scenario, Procs, WebView2, PrivateMB, WorkingSetMB, CpuPct, DgpuPids -AutoSize
}
finally {
    if ($settingsProc -and (-not $settingsProc.HasExited)) { Stop-Process -Id $settingsProc.Id -Force -ErrorAction SilentlyContinue }
    if ($officeProc -and (-not $officeProc.HasExited)) { Stop-Process -Id $officeProc.Id -Force -ErrorAction SilentlyContinue }
    if ($appProc -and (-not $appProc.HasExited)) { Stop-Process -Id $appProc.Id -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Seconds 1
    if ($null -ne $backup) {
        [System.IO.File]::WriteAllText($cfgPath, $backup, (New-Object System.Text.UTF8Encoding($false)))
    }
}
