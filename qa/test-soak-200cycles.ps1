# Run only from run-all-qa.ps1 in a disposable Windows session.
param([ValidateRange(2,2000)][int]$Cycles = 200, [switch]$IsolatedSession)
. "$PSScriptRoot\desktop-session.ps1"
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class SoakWin32 {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
    [DllImport("user32.dll")] public static extern IntPtr GetShellWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string lpClassName, string lpWindowName);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
    [DllImport("user32.dll")] public static extern uint GetGuiResources(IntPtr hProcess, uint uiFlags);
    [DllImport("kernel32.dll", SetLastError = true)] public static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    public const uint GR_GDIOBJECTS = 0;
    public const uint GR_USEROBJECTS = 1;
    public const uint PROCESS_QUERY_LIMITED_INFORMATION = 0x1000;
}
"@ -ErrorAction Stop

function Sample-HostTelemetry([int]$HostPid, [int]$GuardPid) {
    $hp = Get-Process -Id $HostPid -ErrorAction SilentlyContinue
    $gp = if ($GuardPid -gt 0) { Get-Process -Id $GuardPid -ErrorAction SilentlyContinue } else { $null }
    if (-not $hp -or -not $gp) { throw 'Test host or guard exited' }
    $hp.Refresh()
    if ($gp) { $gp.Refresh() }

    $privHost = [Math]::Round($hp.PrivateMemorySize64 / 1MB, 2)
    $privGuard = if ($gp) { [Math]::Round($gp.PrivateMemorySize64 / 1MB, 2) } else { 0.0 }
    $wsTotal = [Math]::Round((($hp.WorkingSet64 + $(if ($gp) { $gp.WorkingSet64 } else { 0 })) / 1MB), 2)

    $hProc = [SoakWin32]::OpenProcess([SoakWin32]::PROCESS_QUERY_LIMITED_INFORMATION, $false, $HostPid)
    if ($hProc -eq [IntPtr]::Zero) { throw 'Cannot read GUI resource counters' }
    try {
        $gdi = [SoakWin32]::GetGuiResources($hProc, [SoakWin32]::GR_GDIOBJECTS)
        $user = [SoakWin32]::GetGuiResources($hProc, [SoakWin32]::GR_USEROBJECTS)
        if (-not $gdi -or -not $user -or $hp.HandleCount -le 0) { throw 'Cannot read GUI resource counters' }
    } finally {
        [SoakWin32]::CloseHandle($hProc) | Out-Null
    }

    return [PSCustomObject]@{
        PrivateTotalMB = [Math]::Round($privHost + $privGuard, 2)
        HostPrivateMB  = $privHost
        WorkingSetMB   = $wsTotal
        GdiObjects     = [int]$gdi
        UserObjects    = [int]$user
        Handles        = [int]$hp.HandleCount
    }
}

$guardProc = $appProc = $settingsProc = $null
try {
    $appProc = Start-Process -FilePath $exe -PassThru
    $guardProc = Wait-QaHost $appProc
    $cvRect = New-Object SoakWin32+RECT
    $bhRect = New-Object SoakWin32+RECT
    for ($w = 0; $w -lt 20; $w++) {
        Start-Sleep -Milliseconds 250
        $cvHwnd = [SoakWin32]::FindWindowW('OrbitDeskNativeCanvas', 'OrbitDesk Canvas')
        $bhHwnd = [SoakWin32]::FindWindowW('OrbitDeskNativeBlackHole', 'OrbitDesk Black Hole')
        if (($cvHwnd -ne [IntPtr]::Zero) -and ($bhHwnd -ne [IntPtr]::Zero)) {
            if (-not [SoakWin32]::GetWindowRect($cvHwnd, [ref]$cvRect)) { throw 'Desktop interaction failed' }
            if (-not [SoakWin32]::GetWindowRect($bhHwnd, [ref]$bhRect)) { throw 'Desktop interaction failed' }
            break
        }
    }

    if ($cvHwnd -eq [IntPtr]::Zero -or $bhHwnd -eq [IntPtr]::Zero) { throw 'Missing test windows' }
    $guardPid = $guardProc.Id

    $shellHwnd = [SoakWin32]::GetShellWindow()
    if ($shellHwnd -ne [IntPtr]::Zero) { [SoakWin32]::SetForegroundWindow($shellHwnd) | Out-Null }

    Write-Host "Starting $Cycles-cycle Soak Test on PID=$($appProc.Id) | Compact Canvas=$($cvRect.Right - $cvRect.Left)x$($cvRect.Bottom - $cvRect.Top) | BlackHole=$($bhRect.Right - $bhRect.Left)x$($bhRect.Bottom - $bhRect.Top)" -ForegroundColor Cyan

    $snapshots = @()
    $peakActivePriv = 0.0
    $peakGdi = 0
    $peakUser = 0
    $peakHandles = 0

    for ($c = 1; $c -le $Cycles; $c++) {
        # Active sweep over compact canvas & black hole
        $cvHwndNow = [SoakWin32]::FindWindowW('OrbitDeskNativeCanvas', 'OrbitDesk Canvas')
        if ($cvHwndNow -ne [IntPtr]::Zero) {
            if (-not [SoakWin32]::GetWindowRect($cvHwndNow, [ref]$cvRect)) { throw 'Desktop interaction failed' }
        }
        $midX = [int](($cvRect.Left + $cvRect.Right) / 2)
        $midY = [int]($cvRect.Top + [Math]::Min(75, [Math]::Max(20, ($cvRect.Bottom - $cvRect.Top) / 2)))
        if (-not [SoakWin32]::SetCursorPos($midX - 120, $midY)) { throw 'Desktop interaction failed' }
        Start-Sleep -Milliseconds 35
        if (-not [SoakWin32]::SetCursorPos($midX, $midY)) { throw 'Desktop interaction failed' }
        Start-Sleep -Milliseconds 85  # Trigger 70ms hover intent
        if (-not [SoakWin32]::SetCursorPos($midX + 120, $midY)) { throw 'Desktop interaction failed' }
        Start-Sleep -Milliseconds 35

        # Hover Black Hole briefly
        $bhX = [int](($bhRect.Left + $bhRect.Right) / 2)
        $bhY = [int](($bhRect.Top + $bhRect.Bottom) / 2)
        if (-not [SoakWin32]::SetCursorPos($bhX, $bhY)) { throw 'Desktop interaction failed' }
        Start-Sleep -Milliseconds 45

        $activeSample = Sample-HostTelemetry -HostPid $appProc.Id -GuardPid $guardPid
        if ($activeSample) {
            if ($activeSample.PrivateTotalMB -gt $peakActivePriv) { $peakActivePriv = $activeSample.PrivateTotalMB }
            if ($activeSample.GdiObjects -gt $peakGdi) { $peakGdi = $activeSample.GdiObjects }
            if ($activeSample.UserObjects -gt $peakUser) { $peakUser = $activeSample.UserObjects }
            if ($activeSample.Handles -gt $peakHandles) { $peakHandles = $activeSample.Handles }
        }

        # Park cursor away briefly
        if (-not [SoakWin32]::SetCursorPos(10, 10)) { throw 'Desktop interaction failed' }
        Start-Sleep -Milliseconds 30

        # Every 50 cycles: exercise on-demand settings launch/close + wait 9s for deep sleep snapshot
        if ($c -eq 1 -or $c -eq $Cycles -or ($c % 50 -eq 0)) {
            if ($c -eq $Cycles -or ($c % 50 -eq 0)) {
                $settingsProc = Start-Process -FilePath $settingsExe -PassThru
                $null = $settingsProc.Handle
                $deadline = [Diagnostics.Stopwatch]::StartNew()
                do {
                    Start-Sleep -Milliseconds 200
                    $settingsProc.Refresh()
                    if ($settingsProc.HasExited) { throw "Settings exited during startup, code $($settingsProc.ExitCode)" }
                } while ($settingsProc.MainWindowTitle -notlike 'OrbitDesk *' -and $deadline.Elapsed.TotalSeconds -lt 25)
                if ($settingsProc.MainWindowTitle -notlike 'OrbitDesk *') { throw "Settings window did not appear, got '$($settingsProc.MainWindowTitle)'" }
                Write-Host "Settings window ready after $($deadline.ElapsedMilliseconds) ms"
                if (-not $settingsProc.CloseMainWindow()) { throw 'Settings refused normal close' }
                if (-not $settingsProc.WaitForExit(15000)) {
                    $settingsProc.Refresh()
                    throw "Settings normal close timed out, window '$($settingsProc.MainWindowTitle)', responding=$($settingsProc.Responding)"
                }
                if ($settingsProc.ExitCode -ne 0) { throw "Settings exited with code $($settingsProc.ExitCode)" }
                $settingsProc = $null
                Start-Sleep -Milliseconds 800
            }
            if ($shellHwnd -ne [IntPtr]::Zero) { [SoakWin32]::SetForegroundWindow($shellHwnd) | Out-Null }
            if (-not [SoakWin32]::SetCursorPos(10, 10)) { throw 'Desktop interaction failed' }
            Start-Sleep -Seconds 9
            $sleepSample = Sample-HostTelemetry -HostPid $appProc.Id -GuardPid $guardPid
            if ($sleepSample) {
                $row = [PSCustomObject]@{
                    Cycle          = $c
                    ActivePeakMB   = $peakActivePriv
                    SleepPrivateMB = $sleepSample.PrivateTotalMB
                    SleepWsMB      = $sleepSample.WorkingSetMB
                    GdiObjects     = $sleepSample.GdiObjects
                    UserObjects    = $sleepSample.UserObjects
                    Handles        = $sleepSample.Handles
                }
                $snapshots += $row
                Write-Host ("  [Cycle {0,3}/{1}] SleepPriv={2} MB | SleepWS={3} MB | ActivePeak={4} MB | GDI={5} | USER={6} | Handles={7}" -f `
                    $c, $Cycles, $row.SleepPrivateMB, $row.SleepWsMB, $row.ActivePeakMB, $row.GdiObjects, $row.UserObjects, $row.Handles) -ForegroundColor Green
            }
        }
    }

    Write-Host "`n=== $Cycles-CYCLE SOAK TEST SUMMARY ===" -ForegroundColor Yellow
    $snapshots | Format-Table -AutoSize
    Write-Host ("Peak Active Private={0} MB | Peak GDI={1} | Peak USER={2} | Peak Handles={3}" -f `
        $peakActivePriv, $peakGdi, $peakUser, $peakHandles) -ForegroundColor Cyan

    # Leak & Target assertions
    if ($snapshots.Count -lt 2) { throw 'Incomplete telemetry' }
    $first = $snapshots[0]
    $last  = $snapshots[$snapshots.Count - 1]
    $privDrift = [Math]::Round($last.SleepPrivateMB - $first.SleepPrivateMB, 2)
    $gdiDrift  = $last.GdiObjects - $first.GdiObjects
    $userDrift = $last.UserObjects - $first.UserObjects
    $hdlDrift  = $last.Handles - $first.Handles
    Write-Host ("Drift (Cycle {0} -> {1}): Private={2:+#0.00;-#0.00;0.00} MB | GDI={3:+#;-#;0} | USER={4:+#;-#;0} | Handles={5:+#;-#;0}" -f `
        $first.Cycle, $last.Cycle, $privDrift, $gdiDrift, $userDrift, $hdlDrift) -ForegroundColor White

    $failed = $false
    if ($last.SleepPrivateMB -gt 6.5) { Write-Host "[WARN] Sleep Private $($last.SleepPrivateMB) MB > 6.5 MB" -ForegroundColor Yellow }
    if ($peakActivePriv -gt 18.5) { Write-Host "[WARN] Active Peak Private $peakActivePriv MB > 18.5 MB" -ForegroundColor Yellow }
    if ($gdiDrift -gt 5)  { Write-Host "[FAIL] GDI object leak detected (+$gdiDrift)!" -ForegroundColor Red; $failed = $true }
    if ($userDrift -gt 5) { Write-Host "[FAIL] USER object leak detected (+$userDrift)!" -ForegroundColor Red; $failed = $true }
    if ($hdlDrift -gt 15) { Write-Host "[FAIL] Handle leak detected (+$hdlDrift)!" -ForegroundColor Red; $failed = $true }
    if ($failed) { throw 'Handle growth exceeded test tolerances' }
    Write-Host "[PASS] $Cycles sweeps, GDI/USER/handle growth within 5/5/15."
} finally {
    if ($settingsProc -and -not $settingsProc.HasExited) { $settingsProc.Kill() }
    Stop-QaHost $appProc $guardProc
}
exit 0
