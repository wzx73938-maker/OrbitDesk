<#
.SYNOPSIS
    Builds OrbitDesk Phase 4 unified Windows NSIS installer (`OrbitDesk_0.2.2_x64-setup.exe`).
.DESCRIPTION
    Packages all three Phase 4 binaries side-by-side into a single per-user NSIS installer:
      1) orbitdesk.exe          (pure-Rust native desktop host, from crates/orbitdesk-native)
      2) orbitdesk-guard.exe    (crash recovery watchdog, from crates/orbitdesk-native)
      3) orbitdesk-settings.exe (on-demand Control Center sidecar, from src-tauri)
    Uses Tauri's cached NSIS `makensis.exe` (`%LOCALAPPDATA%\tauri\NSIS*\makensis.exe`).
#>
param(
    [switch]$SkipBuild,
    [string]$Version = '0.2.2',
    [string]$OutDir = ''
)

$ErrorActionPreference = 'Stop'
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"

$repoRoot = Split-Path -Parent $PSScriptRoot
$nativeCrateDir = Join-Path $repoRoot 'crates\orbitdesk-native'
$tauriDir = Join-Path $repoRoot 'src-tauri'
$nsisScript = Join-Path $tauriDir 'nsis\orbitdesk-phase4.nsi'
$iconFile = Join-Path $tauriDir 'icons\icon.ico'

if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $repoRoot 'dist-installer'
}
New-Item -ItemType Directory -Path $OutDir -Force | Out-Null

$outFile = Join-Path $OutDir "OrbitDesk_${Version}_x64-setup.exe"

function Find-MakeNsis {
    $candidates = @()
    $tauriCache = Join-Path $env:LOCALAPPDATA 'tauri'
    if (Test-Path -LiteralPath $tauriCache) {
        $exact = Join-Path $tauriCache 'NSIS\makensis.exe'
        if (Test-Path -LiteralPath $exact) { $candidates += $exact }
        $versioned = Get-ChildItem -Path $tauriCache -Directory -Filter 'NSIS*' -ErrorAction SilentlyContinue |
            Sort-Object Name -Descending
        foreach ($dir in $versioned) {
            $exe = Join-Path $dir.FullName 'makensis.exe'
            if (Test-Path -LiteralPath $exe) { $candidates += $exe }
        }
    }
    foreach ($pf in @(
        'C:\Program Files (x86)\NSIS\makensis.exe',
        'C:\Program Files\NSIS\makensis.exe'
    )) {
        if (Test-Path -LiteralPath $pf) { $candidates += $pf }
    }
    $cmd = Get-Command makensis.exe -ErrorAction SilentlyContinue
    if ($cmd) { $candidates += $cmd.Source }

    $unique = @($candidates | Select-Object -Unique)
    if ($unique.Count -eq 0) {
        throw 'Could not locate makensis.exe under %LOCALAPPDATA%\tauri\NSIS*, Program Files, or PATH.'
    }
    return [string]$unique[0]
}

# Match the isolated QA build, even with a custom Cargo target or output directory.
$target = 'x86_64-pc-windows-msvc'
$release = "target\$target\release"
if (-not $SkipBuild) {
    Write-Host '[1/4] Building Control Center frontend bundle (npm run build)...' -ForegroundColor Cyan
    Push-Location $repoRoot
    try {
        cmd /c 'npm run build'
        if ($LASTEXITCODE -ne 0) { throw "npm run build failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }

    Write-Host '[2/4] Building pure-Rust native binaries (orbitdesk.exe + orbitdesk-guard.exe)...' -ForegroundColor Cyan
    Push-Location $nativeCrateDir
    try {
        cargo build --locked --release --target-dir target --target $target --bin orbitdesk --bin orbitdesk-guard
        if ($LASTEXITCODE -ne 0) { throw "cargo build (orbitdesk-native) failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }

    Write-Host '[3/4] Building on-demand Control Center sidecar (orbitdesk-settings.exe)...' -ForegroundColor Cyan
    Push-Location $tauriDir
    try {
        cargo build --locked --release --target-dir target --target $target --features tauri/custom-protocol --bin orbitdesk-settings
        if ($LASTEXITCODE -ne 0) { throw "cargo build (orbitdesk-settings) failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
}

# Support prebuilt 0.2.2 binaries only when neither crate has an x64 output tree.
if ($SkipBuild -and -not (Test-Path -LiteralPath "$nativeCrateDir\$release") -and
    -not (Test-Path -LiteralPath "$tauriDir\$release")) {
    $release = 'target\release'
}
$orbitdeskExe = Join-Path $nativeCrateDir "$release\orbitdesk.exe"
$guardExe     = Join-Path $nativeCrateDir "$release\orbitdesk-guard.exe"
$settingsExe  = Join-Path $tauriDir "$release\orbitdesk-settings.exe"

foreach ($bin in @($orbitdeskExe, $guardExe, $settingsExe)) {
    if (-not (Test-Path -LiteralPath $bin -PathType Leaf)) {
        throw "Missing required release binary: $bin"
    }
}

# A dev-mode WebView can open a window even when the UI is missing.
$settingsBytes = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($settingsExe))
if ($settingsBytes -notmatch 'assets/settings-[\w-]+\.js') {
    throw 'Settings bundle missing. Build with tauri/custom-protocol after npm run build.'
}

$makensis = Find-MakeNsis
Write-Host "[4/4] Compiling NSIS installer via $makensis..." -ForegroundColor Cyan

& $makensis `
    /INPUTCHARSET UTF8 `
    "/DPRODUCT_VERSION=$Version" `
    "/DORBITDESK_EXE=$orbitdeskExe" `
    "/DGUARD_EXE=$guardExe" `
    "/DSETTINGS_EXE=$settingsExe" `
    "/DICON_FILE=$iconFile" `
    "/DOUTFILE=$outFile" `
    $nsisScript

if ($LASTEXITCODE -ne 0) {
    throw "makensis failed with exit code $LASTEXITCODE"
}

$item = Get-Item -LiteralPath $outFile
$sizeMb = [Math]::Round($item.Length / 1MB, 2)
Write-Host "[PASS] Built Phase 4 installer: $($item.FullName) ($sizeMb MB)" -ForegroundColor Green
exit 0
