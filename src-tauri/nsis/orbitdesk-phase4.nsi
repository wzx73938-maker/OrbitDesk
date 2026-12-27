; OrbitDesk Phase 4 Unified Windows NSIS Installer
; Installs pure-Rust `orbitdesk.exe`, `orbitdesk-guard.exe`, and on-demand `orbitdesk-settings.exe`
; side-by-side in `$LOCALAPPDATA\OrbitDesk` (currentUser, zero UAC required).

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "hooks.nsh"

!ifndef PRODUCT_VERSION
  !define PRODUCT_VERSION "0.2.2"
!endif

!ifndef PRODUCT_NAME
  !define PRODUCT_NAME "OrbitDesk"
!endif

!ifndef PRODUCT_PUBLISHER
  !define PRODUCT_PUBLISHER "OrbitDesk Team"
!endif

!ifndef ORBITDESK_EXE
  !define ORBITDESK_EXE "..\..\crates\orbitdesk-native\target\release\orbitdesk.exe"
!endif

!ifndef GUARD_EXE
  !define GUARD_EXE "..\..\crates\orbitdesk-native\target\release\orbitdesk-guard.exe"
!endif

!ifndef SETTINGS_EXE
  !define SETTINGS_EXE "..\target\release\orbitdesk-settings.exe"
!endif

!ifndef ICON_FILE
  !define ICON_FILE "..\icons\icon.ico"
!endif

!ifndef OUTFILE
  !define OUTFILE "..\..\dist-installer\OrbitDesk_${PRODUCT_VERSION}_x64-setup.exe"
!endif

!define UNINST_REG_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCT_NAME}"

Name "${PRODUCT_NAME} ${PRODUCT_VERSION}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\${PRODUCT_NAME}"
InstallDirRegKey HKCU "${UNINST_REG_KEY}" "InstallLocation"
RequestExecutionLevel user
BrandingText "${PRODUCT_NAME} ${PRODUCT_VERSION} — Pure-Rust Native Desktop Engine"

; MUI2 Configuration
!define MUI_ICON "${ICON_FILE}"
!define MUI_UNICON "${ICON_FILE}"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\orbitdesk.exe"
!define MUI_FINISHPAGE_RUN_TEXT "立即启动 OrbitDesk 物理桌面空间"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

Section "OrbitDesk Core (Required)" SecCore
  SectionIn RO

  !insertmacro NSIS_HOOK_PREINSTALL
  SetOutPath "$INSTDIR"

  ; Install all three Phase 4 binaries side-by-side in $INSTDIR
  File "/oname=orbitdesk.exe" "${ORBITDESK_EXE}"
  File "/oname=orbitdesk-guard.exe" "${GUARD_EXE}"
  File "/oname=orbitdesk-settings.exe" "${SETTINGS_EXE}"

  ; Write Uninstaller
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Start Menu Shortcuts (Primary Entry = pure-Rust orbitdesk.exe)
  CreateDirectory "$SMPROGRAMS\${PRODUCT_NAME}"
  CreateShortcut "$SMPROGRAMS\${PRODUCT_NAME}\${PRODUCT_NAME}.lnk" "$INSTDIR\orbitdesk.exe" "" "$INSTDIR\orbitdesk.exe" 0
  CreateShortcut "$SMPROGRAMS\${PRODUCT_NAME}\OrbitDesk 控制中心.lnk" "$INSTDIR\orbitdesk-settings.exe" "" "$INSTDIR\orbitdesk-settings.exe" 0
  CreateShortcut "$SMPROGRAMS\${PRODUCT_NAME}\恢复原生桌面.lnk" "$INSTDIR\orbitdesk.exe" "--restore-all" "$INSTDIR\orbitdesk.exe" 0
  CreateShortcut "$SMPROGRAMS\${PRODUCT_NAME}\卸载 OrbitDesk.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\Uninstall.exe" 0

  ; Desktop Shortcut (Primary Entry = pure-Rust orbitdesk.exe)
  CreateShortcut "$DESKTOP\${PRODUCT_NAME}.lnk" "$INSTDIR\orbitdesk.exe" "" "$INSTDIR\orbitdesk.exe" 0

  ; Compute installed size in KB for Add/Remove Programs
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0

  ; Register Add/Remove Programs under HKCU
  WriteRegStr HKCU "${UNINST_REG_KEY}" "DisplayName" "${PRODUCT_NAME}"
  WriteRegStr HKCU "${UNINST_REG_KEY}" "DisplayVersion" "${PRODUCT_VERSION}"
  WriteRegStr HKCU "${UNINST_REG_KEY}" "Publisher" "${PRODUCT_PUBLISHER}"
  WriteRegStr HKCU "${UNINST_REG_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_REG_KEY}" "DisplayIcon" "$INSTDIR\orbitdesk.exe,0"
  WriteRegStr HKCU "${UNINST_REG_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINST_REG_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_REG_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_REG_KEY}" "NoRepair" 1
  WriteRegDWORD HKCU "${UNINST_REG_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "Uninstall"
  !insertmacro NSIS_HOOK_PREUNINSTALL
  ; Remove Shortcuts
  Delete "$DESKTOP\${PRODUCT_NAME}.lnk"
  Delete "$SMPROGRAMS\${PRODUCT_NAME}\${PRODUCT_NAME}.lnk"
  Delete "$SMPROGRAMS\${PRODUCT_NAME}\OrbitDesk 控制中心.lnk"
  Delete "$SMPROGRAMS\${PRODUCT_NAME}\恢复原生桌面.lnk"
  Delete "$SMPROGRAMS\${PRODUCT_NAME}\卸载 OrbitDesk.lnk"
  RMDir "$SMPROGRAMS\${PRODUCT_NAME}"

  ; Remove Installed Binaries & Uninstaller
  Delete "$INSTDIR\orbitdesk.exe"
  Delete "$INSTDIR\orbitdesk-guard.exe"
  Delete "$INSTDIR\orbitdesk-settings.exe"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  ; Remove Uninstall Registry Entry
  DeleteRegKey HKCU "${UNINST_REG_KEY}"
SectionEnd
