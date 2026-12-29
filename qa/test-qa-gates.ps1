# No desktop processes. Only an empty repository and mock commands are used.
$ErrorActionPreference = 'Stop'
$runner = Join-Path $PSScriptRoot 'run-all-qa.ps1'
$ast = [Management.Automation.Language.Parser]::ParseFile($runner, [ref]$null, [ref]$null)
$gate = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Invoke-QaGate' }, $true)
. ([scriptblock]::Create($gate.Extent.Text))
foreach ($action in @(
    { 'log line 1'; 'log line 2'; @{Passed=$false} },
    { @{Passed='false'} }, { @{Passed=$true}; @{Passed=$true} },
    { }, { throw 'injected exception' }
)) {
    if ((Invoke-QaGate 1 'invalid result' $action 6>$null).Status -ne 'FAIL') {
        throw "Invalid result accepted: $action"
    }
}

# A failed Win32 process query must not appear as zero handle growth.
$soak = [Management.Automation.Language.Parser]::ParseFile("$PSScriptRoot\test-soak-200cycles.ps1", [ref]$null, [ref]$null)
$sample = $soak.Find({param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Sample-HostTelemetry'}, $true)
. ([scriptblock]::Create($sample.Extent.Text))
Add-Type -TypeDefinition @"
using System;
public static class SoakWin32 {
    public const uint PROCESS_QUERY_LIMITED_INFORMATION = 4096;
    public static IntPtr OpenProcess(uint access, bool inherit, int pid) { return IntPtr.Zero; }
}
"@
$rejected = $false
try { $null = Sample-HostTelemetry -HostPid $PID -GuardPid $PID }
catch { if ($_.Exception.Message -ne 'Cannot read GUI resource counters') { throw }; $rejected = $true }
if (-not $rejected) { throw 'Missing GUI resource counters accepted' }

# Every external call gets real multiline stdout and a controllable exit code.
$root = Join-Path ([IO.Path]::GetTempPath()) ("orbitdesk-mock-" + [guid]::NewGuid())
try {
    New-Item -ItemType Directory -Path "$root\qa","$root\crates\orbitdesk-native","$root\src-tauri" | Out-Null
    Copy-Item -LiteralPath $runner -Destination "$root\qa"
    Copy-Item -LiteralPath "$PSScriptRoot\desktop-session.ps1" -Destination "$root\qa"
    # A partial x64 build must fail on the missing guard, before invoking NSIS.
    $release = "$root\crates\orbitdesk-native\target\x86_64-pc-windows-msvc\release"
    New-Item -ItemType Directory -Path "$root\scripts",$release | Out-Null
    Copy-Item -LiteralPath "$PSScriptRoot\..\scripts\build-phase4-installer.ps1" -Destination "$root\scripts"
    New-Item -ItemType File -Path "$release\orbitdesk.exe" | Out-Null
    # An old guard must never fill a gap in the current set.
    New-Item -ItemType File -Force -Path "$root\crates\orbitdesk-native\target\release\orbitdesk-guard.exe" | Out-Null
    $originalPath = $env:PATH
    try {
        & "$root\scripts\build-phase4-installer.ps1" -SkipBuild
        throw 'Incomplete build accepted'
    } catch {
        if ($_.Exception.Message -ne "Missing required release binary: $release\orbitdesk-guard.exe") { throw }
    } finally { $env:PATH = $originalPath }

    $mock = Join-Path $root 'mock.ps1'
    @'
param([int]$FailGate, [switch]$SafeOnly)
$originalTemp = $env:TEMP
$originalTmp = $env:TMP
function Invoke-MockCommand([int]$Number) {
    $code = if ($Number -eq $FailGate) { 101 } else { 0 }
    & "$env:SystemRoot\System32\cmd.exe" /d /c "echo mock-$Number & echo line-two & exit /b $code"
}
function cargo {
    if ($args[0] -eq 'test') {
        if ($env:TEMP -ne $env:TMP -or $env:TMP -ne (Join-Path (Split-Path $env:APPDATA) 'Temp')) {
            throw 'Test scratch directory is not isolated'
        }
        Set-Content -LiteralPath (Join-Path $env:TMP 'scratch.txt') -Value 'test'
        Add-Content -LiteralPath "$PSScriptRoot\scratch-paths.txt" -Value $env:TMP
        if ($PWD.Path.EndsWith('src-tauri')) { Invoke-MockCommand 4 } else { Invoke-MockCommand 1 }
    } elseif ($PWD.Path.EndsWith('src-tauri')) { Invoke-MockCommand 6 } else { Invoke-MockCommand 5 }
}
function npm.cmd { Invoke-MockCommand 2 }
function powershell.exe {
    if ($args -contains '-IsolatedSession') {
        # Run the real profile guard, then stop at the simulated busy desktop.
        function Get-Process { return $true }
        $IsolatedSession = $true
        try {
            & "$PSScriptRoot\qa\desktop-session.ps1"
            throw 'Busy desktop accepted'
        }
        catch { if ($_.Exception.Message -notlike 'Another OrbitDesk instance*') { throw } }
        $savedTemp = $env:TEMP
        try {
            $env:TEMP = $originalTemp
            & "$PSScriptRoot\qa\desktop-session.ps1"
            throw 'Accepted a non-isolated TEMP'
        } catch {
            if ($_.Exception.Message -notlike 'Use run-all-qa.ps1*') { throw }
        } finally { $env:TEMP = $savedTemp }
        Add-Content -LiteralPath "$PSScriptRoot\scratch-paths.txt" -Value $env:TMP
    }
    switch -Wildcard ($args -join ' ') {
        '*audit-no-perm-delete.ps1*' { Invoke-MockCommand 3 }
        '*test-single-instance.ps1*' { Invoke-MockCommand 7 }
        '*test-crash-recovery.ps1*' { Invoke-MockCommand 8 }
        '*test-soak-200cycles.ps1*' { Invoke-MockCommand 9 }
        default { throw 'Unexpected script' }
    }
}
function Start-Process { throw 'Unexpected launch' }
& "$PSScriptRoot\qa\run-all-qa.ps1" -SafeOnly:$SafeOnly -IsolatedSession:(-not $SafeOnly)
if ($env:TEMP -ne $originalTemp -or $env:TMP -ne $originalTmp) { throw 'Temp paths not restored' }
exit $LASTEXITCODE
'@ | Set-Content -LiteralPath $mock -Encoding UTF8
    foreach ($i in 0..10) {
        $options = @()
        if ($i -eq 10) { $options += '-SafeOnly' }
        $log = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $mock $i @options
        $code = $LASTEXITCODE
        $log = $log -join [Environment]::NewLine
        $ok = switch ($i) {
            0  { $code -eq 0 -and $log -match '9 PASSED.*0 FAILED.*0 SKIPPED' }
            10 { $code -eq 0 -and $log -match '4 PASSED.*0 FAILED.*5 SKIPPED' -and $log -notmatch 'mock-[5-9]' }
            default {
                $code -eq 1 -and $log -match "\[FAIL\] Gate $i\b.*101" -and
                    $log -match "(?m)^\s*$i/9\s+FAIL\b" -and $log -match '1 FAILED'
            }
        }
        if (-not $ok) { throw "Mock case $i failed, exit $code. $log" }
        foreach ($dir in Get-Content -LiteralPath "$root\scratch-paths.txt") {
            if (Test-Path -LiteralPath $dir) { throw "Test directory leaked: $dir" }
        }
    }
    Write-Host '[PASS] 5 invalid results, inaccessible counters, 9 failure injections, full and safe controls, profile isolation and incomplete x64 build.'
} finally {
    if ((Test-Path -LiteralPath $root) -and (Resolve-Path -LiteralPath $root).Path -eq $root -and
        (Split-Path -Leaf $root) -match '^orbitdesk-mock-[0-9a-f-]{36}$') {
        Remove-Item -LiteralPath $root -Recurse -Force
    }
}
