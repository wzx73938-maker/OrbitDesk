param([switch]$IsolatedSession)
$CrashTest = $true
. "$PSScriptRoot\desktop-session.ps1"

# Verify actual Explorer windows and auto-hide independently of the journal.
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class ShellProbe {
    [StructLayout(LayoutKind.Sequential)]
    struct BarData { public int size; public IntPtr hwnd; public uint msg, edge; public int l,t,r,b; public IntPtr param; }
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr FindWindowW(string name, string title);
    [DllImport("shell32.dll")] static extern UIntPtr SHAppBarMessage(uint msg, ref BarData data);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr FindWindowExW(IntPtr p, IntPtr prev, string name, string title);
    public static bool IsHidden(bool expected) {
        var bar = new BarData { size = Marshal.SizeOf(typeof(BarData)), hwnd = FindWindowW("Shell_TrayWnd", null) };
        if (bar.hwnd == IntPtr.Zero || (((SHAppBarMessage(4, ref bar).ToUInt64() & 1) != 0) != expected)) return false;
        foreach (var cls in new [] {"Progman","WorkerW"}) {
            var top = IntPtr.Zero;
            while ((top = FindWindowExW(IntPtr.Zero, top, cls, null)) != IntPtr.Zero) {
                var view = FindWindowExW(top, IntPtr.Zero,"SHELLDLL_DefView",null);
                if (view == IntPtr.Zero) continue;
                var list = FindWindowExW(view, IntPtr.Zero, "SysListView32", null);
                if (list != IntPtr.Zero) return IsWindowVisible(list) != expected;
            }
        }
        return false;
    }
}
"@

if (-not [ShellProbe]::IsHidden($false)) { throw 'Need visible desktop icons and auto-hide off in a disposable Explorer session' }
$proc = $guard = $null
try {
    $proc = Start-Process -FilePath $exe -PassThru
    $guard = Wait-QaHost $proc
    $before = Get-Content -LiteralPath $guardFile -Raw -Encoding UTF8 | ConvertFrom-Json
    if (-not $before.nativeIconsHiddenByApp -or -not $before.taskbarModifiedByApp -or -not [ShellProbe]::IsHidden($true)) {
        throw 'Test fixture failed to change both Explorer states'
    }
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $proc.Kill()
    if (-not $guard.WaitForExit(2000) -or $guard.ExitCode -ne 0 -or -not [ShellProbe]::IsHidden($false)) {
        throw 'Guard failed to restore actual desktop icons or taskbar'
    }
    $after = Get-Content -LiteralPath $guardFile -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($after.sessionId -ne $before.sessionId -or $after.dirty -ne $false) { throw 'Unexpected recovery journal' }
    Write-Host "Recovery verified at $($watch.ElapsedMilliseconds) ms"
    $cli = Start-Process -FilePath $exe -ArgumentList '--restore-all' -PassThru -Wait
    if ($cli.ExitCode -ne 0 -or -not [ShellProbe]::IsHidden($false)) { throw 'Emergency recovery failed' }
} finally {
    try { Stop-QaHost $proc $guard } finally {
        if (-not [ShellProbe]::IsHidden($false)) {
            Start-Process -FilePath $exe -ArgumentList '--restore-all' -Wait
        }
    }
}
exit 0
