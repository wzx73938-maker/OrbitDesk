; Probe only existing binaries under $INSTDIR. OPEN_EXISTING never creates or
; truncates a file. A running image cannot be opened for exclusive writing.
!macro OrbitDeskCheckFile TAG EXE
  orbit_retry_${TAG}:
    IfFileExists "$INSTDIR\${EXE}" 0 orbit_done_${TAG}
    System::Call 'kernel32::CreateFileW(w "$INSTDIR\${EXE}", i 0x40000000, i 0, p 0, i 3, i 0, p 0) p.r0'
    StrCmp $0 -1 orbit_busy_${TAG}
    System::Call 'kernel32::CloseHandle(p r0)'
    Goto orbit_done_${TAG}
  orbit_busy_${TAG}:
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "请先正常退出此目录的 OrbitDesk 和控制中心，确认文件可写后重试。$\r$\n$INSTDIR\${EXE}" /SD IDCANCEL IDRETRY orbit_retry_${TAG}
    SetErrorLevel 1
    Abort
  orbit_done_${TAG}:
!macroend

!macro NSIS_HOOK_PREINSTALL
  Push $0
  !insertmacro OrbitDeskCheckFile host "orbitdesk.exe"
  !insertmacro OrbitDeskCheckFile settings "orbitdesk-settings.exe"
  !insertmacro OrbitDeskCheckFile guard "orbitdesk-guard.exe"
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro NSIS_HOOK_PREINSTALL
  Push $0
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "OrbitDesk"
  StrCmp $0 '"$INSTDIR\orbitdesk.exe"' 0 +2
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "OrbitDesk"
  Pop $0
!macroend
