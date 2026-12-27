# OrbitDesk QA Benchmark: Isolated Process Tree Memory (Private + WorkingSet), Canvas Bounds & GPU Check

$ErrorActionPreference = 'Continue'

$roots = Get-Process -Name 'orbitdesk','orbitdesk-guard' -ErrorAction SilentlyContinue
if (-not $roots) {
    Write-Host '[INFO] No running OrbitDesk process found. Launch OrbitDesk first to measure live telemetry.' -ForegroundColor Yellow
    exit 0
}

$allCim = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name
$ownedPids = New-Object 'System.Collections.Generic.HashSet[int]'
foreach ($r in $roots) { [void]$ownedPids.Add([int]$r.Id) }

$added = $true
while ($added) {
    $added = $false
    foreach ($p in $allCim) {
        if ($ownedPids.Contains([int]$p.ParentProcessId) -and (-not $ownedPids.Contains([int]$p.ProcessId))) {
            [void]$ownedPids.Add([int]$p.ProcessId)
            $added = $true
        }
    }
}

$procs = @()
foreach ($pidVal in $ownedPids) {
    $gp = Get-Process -Id $pidVal -ErrorAction SilentlyContinue
    if ($gp) { $procs += $gp }
}

$totalWsMb = [Math]::Round(($procs | Measure-Object -Property WorkingSet64 -Sum).Sum / 1MB, 2)
$totalPrivMb = [Math]::Round(($procs | Measure-Object -Property PrivateMemorySize64 -Sum).Sum / 1MB, 2)
Write-Host "=== OrbitDesk Isolated Process Tree (Count: $($procs.Count) | Private: $totalPrivMb MB | WorkingSet: $totalWsMb MB) ===" -ForegroundColor Cyan
$procs | Select-Object Name, Id,
    @{N='Private_MB';E={[Math]::Round($_.PrivateMemorySize64/1MB,2)}},
    @{N='WorkingSet_MB';E={[Math]::Round($_.WorkingSet64/1MB,2)}},
    @{N='CPU_s';E={[Math]::Round($_.CPU,2)}} | Format-Table -AutoSize

# Inspect live OrbitDesk Canvas & Black Hole HWND physical pixel sizes
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class WinRectProbe {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern IntPtr FindWindowW(string lpClassName, string lpWindowName);
    [DllImport("user32.dll")]
    public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
}
"@ -ErrorAction SilentlyContinue

foreach ($title in @('OrbitDesk Canvas', 'OrbitDesk Black Hole')) {
    $h = [WinRectProbe]::FindWindowW($null, $title)
    if ($h -ne [IntPtr]::Zero) {
        $rect = New-Object WinRectProbe+RECT
        if ([WinRectProbe]::GetWindowRect($h, [ref]$rect)) {
            $w = $rect.Right - $rect.Left
            $hPx = $rect.Bottom - $rect.Top
            Write-Host "Window [$title] physical bounds: ${w}x${hPx} px at ($($rect.Left), $($rect.Top))" -ForegroundColor Green
        }
    }
}

if (Get-Command 'nvidia-smi' -ErrorAction SilentlyContinue) {
    $nv = & nvidia-smi --query-compute-apps=pid,process_name --format=csv,noheader 2>$null
    $nvGfx = & nvidia-smi --query-apps=pid,process_name --format=csv,noheader 2>$null
    $hits = @()
    foreach ($line in (@($nv) + @($nvGfx))) {
        if ($line -match '^\s*(\d+),') {
            $nvPid = [int]$Matches[1]
            if ($ownedPids.Contains($nvPid)) {
                $hits += $line
            }
        }
    }
    Write-Host "NVIDIA RTX 5060 processes owned by OrbitDesk: $($hits.Count)" -ForegroundColor Cyan
    if ($hits.Count -gt 0) { $hits | ForEach-Object { Write-Host "  $_" } }
}
exit 0
