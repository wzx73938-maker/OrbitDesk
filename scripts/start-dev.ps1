# Start OrbitDesk in hot-reload dev mode (Vite + Tauri v2)
$ErrorActionPreference = 'Stop'
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
Set-Location (Join-Path $PSScriptRoot '..')
cmd /c "npx tauri dev"
