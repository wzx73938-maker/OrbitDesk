# Default / -SafeOnly: offline tests and build, no OrbitDesk processes.
# -IsolatedSession [-FullSoak]: disposable Windows user session only. Changes
# Explorer icon visibility, taskbar auto-hide and mouse position, kills test host.
param([switch]$SafeOnly, [switch]$IsolatedSession, [switch]$FullSoak)

$ErrorActionPreference = 'Stop'
if (($SafeOnly -and $IsolatedSession) -or ($FullSoak -and -not $IsolatedSession)) {
    throw 'Use -SafeOnly or -IsolatedSession [-FullSoak].'
}
$repoRoot = Split-Path -Parent $PSScriptRoot
$nativeDir = Join-Path $repoRoot 'crates\orbitdesk-native'
$settingsDir = Join-Path $repoRoot 'src-tauri'
$soakCycles = if ($FullSoak) { 200 } else { 40 }
$results = @()

function Invoke-QaCommand([string]$Directory, [string]$Command, [string[]]$Arguments) {
    Push-Location -LiteralPath $Directory
    $roaming = $env:APPDATA
    $local = $env:LOCALAPPDATA
    $temp = $env:TEMP
    $tmp = $env:TMP
    $sandbox = $null
    $code = $null
    try {
        # Config rollback tests also write logs. Isolate those and every desktop test.
        if (($Command -eq 'cargo' -and $Arguments[0] -eq 'test') -or $Arguments -contains '-IsolatedSession') {
            $sandbox = Join-Path ([IO.Path]::GetTempPath()) ("orbitdesk-qa-" + [guid]::NewGuid())
            $env:APPDATA = Join-Path $sandbox 'Roaming'
            $env:LOCALAPPDATA = Join-Path $sandbox 'Local'
            $env:TEMP = $env:TMP = Join-Path $sandbox 'Temp'
            New-Item -ItemType Directory -Path $env:APPDATA,$env:LOCALAPPDATA,$env:TEMP | Out-Null
        }
        & $Command @Arguments | Out-Host
        $code = $LASTEXITCODE
        return @{ Passed = ($code -eq 0); Detail = "$Command exit $code" }
    } finally {
        Pop-Location
        $env:APPDATA = $roaming
        $env:TEMP = $temp
        $env:TMP = $tmp
        $env:LOCALAPPDATA = $local
        if ($sandbox -and (Test-Path -LiteralPath $sandbox)) {
            if ($code -ne 0 -and (Test-Path -LiteralPath "$sandbox\Local\OrbitDesk\state\session-guard.json")) {
                Write-Warning "Preserved failed desktop test profile: $sandbox"
            } elseif ((Resolve-Path -LiteralPath $sandbox).Path -eq $sandbox -and
                      (Split-Path -Leaf $sandbox) -match '^orbitdesk-qa-[0-9a-f-]{36}$') {
                Remove-Item -LiteralPath $sandbox -Recurse -Force
            }
        }
    }
}

function Invoke-QaGate([int]$Index, [string]$Name, [scriptblock]$Action, [string]$Skip) {
    if ($Skip) {
        $status = 'SKIP'
        $detail = $Skip
    } else {
        Write-Host "[GATE $Index/9] $Name"
        try {
            $outcome = & $Action
            if ($outcome -isnot [hashtable] -or $outcome.Passed -isnot [bool]) {
                throw 'Expected one result with a Boolean Passed field'
            }
            $status = if ($outcome.Passed) { 'PASS' } else { 'FAIL' }
            $detail = $outcome.Detail
        } catch {
            $status = 'FAIL'
            $detail = $_.Exception.Message
        }
    }
    Write-Host "[$status] Gate $Index - $Name - $detail"
    [PSCustomObject]@{ Gate = "$Index/9"; Status = $status; Name = $Name; Detail = $detail }
}

$test = @('test', '--lib', '--locked', '--offline')
$scriptArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File')
$results += Invoke-QaGate 1 'Native library tests' {
    Invoke-QaCommand $nativeDir cargo $test
}
$results += Invoke-QaGate 2 'TypeScript + Vite build' {
    Invoke-QaCommand $repoRoot npm.cmd @('--offline', 'run', 'build')
}
$results += Invoke-QaGate 3 'Deletion API pattern scan' {
    Invoke-QaCommand $repoRoot powershell.exe ($scriptArgs + "$PSScriptRoot\audit-no-perm-delete.ps1")
}
$results += Invoke-QaGate 4 'Settings library tests' {
    Invoke-QaCommand $settingsDir cargo $test
}

# Pin the output path even when CARGO_TARGET_DIR or build.target is configured.
$build = @('build', '--locked', '--offline', '--release', '--bins', '--target-dir', 'target', '--target', 'x86_64-pc-windows-msvc')
$skip = if (-not $IsolatedSession) { 'Safe mode' } elseif ($results.Status -contains 'FAIL') { 'Prerequisite failed' }
$results += Invoke-QaGate 5 'Build native host + guard' {
    Invoke-QaCommand $nativeDir cargo $build
} $skip
$results += Invoke-QaGate 6 'Build settings' {
    Invoke-QaCommand $settingsDir cargo ($build + @('--features', 'tauri/custom-protocol'))
} $skip

foreach ($item in @(
    @{ Name='Single instance'; Script='test-single-instance.ps1' },
    @{ Name='Crash recovery'; Script='test-crash-recovery.ps1' },
    @{ Name="Soak ($soakCycles cycles)"; Script='test-soak-200cycles.ps1'; Extra=@('-Cycles', $soakCycles) }
)) {
    if ($results.Status -contains 'FAIL') { $skip = 'Prerequisite failed' }
    $results += Invoke-QaGate ($results.Count + 1) $item.Name {
        $arguments = $scriptArgs + @("$PSScriptRoot\$($item.Script)", '-IsolatedSession')
        if ($item.Extra) { $arguments += $item.Extra }
        Invoke-QaCommand $repoRoot powershell.exe $arguments
    } $skip
}

$pass = @($results | Where-Object Status -eq PASS).Count
$fail = @($results | Where-Object Status -eq FAIL).Count
$skipped = @($results | Where-Object Status -eq SKIP).Count
$results | Format-Table Gate,Status,Name,Detail -AutoSize | Out-Host
Write-Host "Summary: $pass PASSED | $fail FAILED | $skipped SKIPPED"
if ($fail -or ($IsolatedSession -and $skipped)) { exit 1 }
exit 0
