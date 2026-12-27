param([switch]$IsolatedSession)
. "$PSScriptRoot\desktop-session.ps1"

$first = $second = $guard = $null
try {
    $first = Start-Process -FilePath $exe -PassThru
    $guard = Wait-QaHost $first
    $second = [Diagnostics.Process]::Start($exe)
    if (-not $second.WaitForExit(3000) -or $second.ExitCode -ne 0) {
        throw 'Second instance did not exit with code 0 within 3 seconds'
    }
    if ($first.HasExited -or $guard.HasExited -or [DesktopQa]::Canvas($first.Id) -eq [IntPtr]::Zero) {
        throw 'Original host and guard did not remain active'
    }
} finally {
    if ($second -and -not $second.HasExited) { $second.Kill() }
    Stop-QaHost $first $guard
}
exit 0
