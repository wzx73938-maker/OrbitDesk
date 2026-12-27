# Checks named patterns only. No claim about all deletion paths.
$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$auditRoots = @(
    (Join-Path $repoRoot 'crates\orbitdesk-native\src'),
    (Join-Path $repoRoot 'src-tauri\src'),
    (Join-Path $repoRoot 'crates\shared')
)

# Never force-stop other copies during installation, removal or settings exit.
$setupSources = @("$repoRoot\src-tauri\nsis\orbitdesk-phase4.nsi", "$repoRoot\src-tauri\nsis\hooks.nsh")
if (Select-String -LiteralPath $setupSources -Pattern '\btaskkill\b') {
    throw 'Installer must not force-stop processes by name'
}

$forbiddenPatterns = @(
    'TerminateProcess',
    'DeleteFileW',
    'DeleteFileA',
    'RemoveDirectoryW',
    'RemoveDirectoryA',
    'fs::remove_file',
    'fs::remove_dir',
    'fs::remove_dir_all',
    'std::fs::remove_file',
    'std::fs::remove_dir',
    'std::fs::remove_dir_all'
)

$violations = @()
$allFiles = @()

foreach ($root in $auditRoots) {
    if (-not (Test-Path -LiteralPath $root)) {
        Write-Host "[FAIL] Required Rust source directory not found: $root" -ForegroundColor Red
        exit 1
    }
    $rootFiles = @(Get-ChildItem -Path $root -Recurse -Filter '*.rs')
    if (-not $rootFiles.Count) { throw "No Rust files found in $root" }
    Write-Host "[AUDIT] Scanning $($rootFiles.Count) Rust files in $root" -ForegroundColor Cyan
    $allFiles += $rootFiles
}

foreach ($file in $allFiles) {
    $lines = @(Get-Content -LiteralPath $file.FullName -Encoding UTF8)
    for ($i = 0; $i -lt $lines.Count; $i++) {
        $line = $lines[$i]
        # Skip pure single-line comments
        if ($line.TrimStart().StartsWith('//')) { continue }
        foreach ($pattern in $forbiddenPatterns) {
            if ($line -match [regex]::Escape($pattern)) {
                $violations += [PSCustomObject]@{
                    File    = $file.FullName
                    Line    = $i + 1
                    Pattern = $pattern
                    Text    = $line.Trim()
                }
            }
        }
    }
}

if ($violations.Count -gt 0) {
    Write-Host '[FAIL] Forbidden deletion or process termination API detected:' -ForegroundColor Red
    $violations | Format-Table -AutoSize
    exit 1
}

Write-Host "[PASS] No matching deletion or forced termination patterns in $($allFiles.Count) Rust source files." -ForegroundColor Green
exit 0
