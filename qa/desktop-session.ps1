# Dot-source only from the isolated child scripts of run-all-qa.ps1.
$ErrorActionPreference = 'Stop'
$profileDir = Split-Path -Parent $env:APPDATA
if (-not $IsolatedSession -or (Split-Path -Parent $profileDir) -ne [IO.Path]::GetTempPath().TrimEnd('\') -or
    (Split-Path -Leaf $profileDir) -notmatch '^orbitdesk-qa-[0-9a-f-]{36}$' -or
    $env:APPDATA -ne "$profileDir\Roaming" -or $env:LOCALAPPDATA -ne "$profileDir\Local") {
    throw 'Use run-all-qa.ps1 -IsolatedSession in a disposable Windows user session.'
}
if (Get-Process -Name orbitdesk,orbitdesk-guard,orbitdesk-settings -ErrorAction SilentlyContinue) {
    throw 'Another OrbitDesk instance exists. No process was stopped.'
}
$repoRoot = Split-Path -Parent $PSScriptRoot
$release = 'target\x86_64-pc-windows-msvc\release'
$exe = "$repoRoot\crates\orbitdesk-native\$release\orbitdesk.exe"
$guardExe = "$repoRoot\crates\orbitdesk-native\$release\orbitdesk-guard.exe"
$settingsExe = "$repoRoot\src-tauri\$release\orbitdesk-settings.exe"
$guardFile = "$env:LOCALAPPDATA\OrbitDesk\state\session-guard.json"
foreach ($file in $exe,$guardExe,$settingsExe) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing build output: $file" }
}

# Explicit first-run fixture. No reads or writes to the user's OrbitDesk config.
$config = @'
{
  "schemaVersion":1, "updatedAt":"2026-01-01T00:00:00Z",
  "desktop":{"nativeIconsHidden":false,"onboardingCompleted":true,"restoreIconsOnExit":true},
  "systemBar":{"enabled":false,"mode":"native","tintColor":"#0c1222","opacity":0.8},
  "performance":{"targetFps":"auto","pauseOnFullscreen":true,"pauseOnBattery":false,"reduceMotion":false},
  "theme":{"activeThemeId":"deep-space","glassOpacity":0.72},
  "blackHole":{"enabled":true,"radius":74,"gravityStrength":1,"showDropHud":true,
    "position":{"monitorId":"primary","xRatio":0.9,"yRatio":0.86,"offsetX":0,"offsetY":0,"snapEdge":"bottom-right"}},
  "anchors":[]
}
'@ | ConvertFrom-Json
if ($CrashTest) {
    $config.desktop.nativeIconsHidden = $true
    $config.systemBar.enabled = $true
    $config.systemBar.mode = 'auto-hide'
}
New-Item -ItemType Directory -Path "$env:APPDATA\OrbitDesk" | Out-Null
[IO.File]::WriteAllText("$env:APPDATA\OrbitDesk\orbitdesk.config.json", ($config | ConvertTo-Json -Depth 8))

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class DesktopQa {
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    public static extern IntPtr FindWindowW(string cls, string title);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
    public static IntPtr Canvas(int id) {
        var hwnd = FindWindowW("OrbitDeskNativeCanvas", "OrbitDesk Canvas");
        uint pid;
        return GetWindowThreadProcessId(hwnd, out pid) != 0 && pid == id ? hwnd : IntPtr.Zero;
    }
}
'@

function Wait-QaHost($Process) {
    for ($i = 0; $i -lt 100; $i++) {
        if ($Process.HasExited) { throw "Host exited early: $($Process.ExitCode)" }
        if ([DesktopQa]::Canvas($Process.Id) -ne [IntPtr]::Zero -and (Test-Path -LiteralPath $guardFile)) {
            $state = Get-Content -LiteralPath $guardFile -Raw -Encoding UTF8 | ConvertFrom-Json
            if ($state.pid -eq $Process.Id -and $state.sessionId -and $state.guardStarted -gt 0) {
                $guard = Get-Process -Id $state.guardPid
                if ($guard.Path -ne $guardExe) { throw 'Wrong watchdog path' }
                $null = $guard.Handle
                return $guard
            }
        }
        Start-Sleep -Milliseconds 100
    }
    throw 'Host canvas or guard handshake missing'
}

function Stop-QaHost($Process, $Guard) {
    if ($Process -and -not $Process.HasExited) {
        $hwnd = [DesktopQa]::Canvas($Process.Id)
        if ($hwnd -ne [IntPtr]::Zero) {
            [void][DesktopQa]::PostMessageW($hwnd, 16, [IntPtr]::Zero, [IntPtr]::Zero)
        }
        if (-not $Process.WaitForExit(5000)) {
            $Process.Kill()
            throw 'Test host did not close normally'
        }
        if ($Process.ExitCode -ne 0) { throw "Host exited with code $($Process.ExitCode)" }
    }
    if ($Guard -and (-not $Guard.WaitForExit(5000) -or $Guard.ExitCode -ne 0)) {
        throw 'Guard did not exit cleanly'
    }
}
