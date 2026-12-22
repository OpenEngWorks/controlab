; ControLAB per-user installer. Built by `cargo xtask installers nsis`, which defines:
;   VERSION     X.Y.Z
;   SOURCE_DIR  native bundle produced by `cargo xtask package`
;   ICON        application .ico
;   LICENSE     license text shown by the installer
;   OUTFILE     installer path
;
; Native updater integration flags (all optional, standard UAC preserved):
;   /WAITPID=<pid>  wait up to 15 seconds for the previous ControLAB process to exit
;   /RELAUNCH       automatically launch ControLAB after installation completes (even with /S)
Unicode true
SetCompressor /SOLID lzma
ManifestDPIAware true

!include "MUI2.nsh"
!include "FileFunc.nsh"

!define APP_NAME "ControLAB"
!define APP_EXE "controlab.exe"
!define PUBLISHER "Enthony Araujo"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\ControLAB"

Name "${APP_NAME} ${VERSION}"
OutFile "${OUTFILE}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\ControLAB"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
BrandingText "${APP_NAME} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=0 "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=0 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "FileDescription" "${APP_NAME} Setup"
VIAddVersionKey /LANG=0 "CompanyName" "${PUBLISHER}"
VIAddVersionKey /LANG=0 "LegalCopyright" "MIT License"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${LICENSE}"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "PortugueseBR"
!insertmacro MUI_LANGUAGE "English"

Var WaitPid
Var ShouldRelaunch

Function .onInit
  StrCpy $WaitPid ""
  StrCpy $ShouldRelaunch "0"
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/WAITPID=" $WaitPid
  ClearErrors
  ${GetOptions} $R0 "/RELAUNCH" $R1
  IfErrors +2 0
    StrCpy $ShouldRelaunch "1"
FunctionEnd

Function WaitForPreviousInstance
  StrCmp $WaitPid "" done
  ; Wait up to 15 seconds (30 * 500ms) for the previous process PID to exit cleanly.
  ; SYNCHRONIZE (0x00100000) handle allows WaitForSingleObject without elevating privileges.
  StrCpy $2 $WaitPid
  System::Call 'kernel32::OpenProcess(i 0x00100000, i 0, i r2) p .r0'
  IntCmp $0 0 done
  System::Call 'kernel32::WaitForSingleObject(p r0, i 15000) i .r1'
  System::Call 'kernel32::CloseHandle(p r0)'
  IntCmp $1 0 done
  ; Timeout or failed wait. Keep the running installation intact.
  SetErrorLevel 1
  Abort
done:
FunctionEnd

Section "ControLAB" SecMain
  SectionIn RO
  SetShellVarContext current
  Call WaitForPreviousInstance
  ; Replace the previous engine so files removed between versions do not linger.
  ; User preferences in %APPDATA%\controlab-native and user scripts are untouched.
  RMDir /r "$INSTDIR\engine"
  SetOutPath "$INSTDIR"
  File /r "${SOURCE_DIR}\*"
  File "/oname=controlab.ico" "${ICON}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortCut "$SMPROGRAMS\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\controlab.ico"
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\controlab.ico"

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "https://github.com/enthonyaraujo/controLAB"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\controlab.ico"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  SectionGetSize ${SecMain} $0
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" $0
SectionEnd

Function .onInstSuccess
  ; In silent update mode (/S /RELAUNCH), relaunch ControLAB automatically.
  ; In interactive mode, MUI_FINISHPAGE_RUN lets the user launch from the finish page.
  IfSilent 0 done
  StrCmp $ShouldRelaunch "1" 0 done
  Exec '"$INSTDIR\${APP_EXE}"'
done:
FunctionEnd

Section "Uninstall"
  SetShellVarContext current
  Delete "$SMPROGRAMS\${APP_NAME}.lnk"
  Delete "$DESKTOP\${APP_NAME}.lnk"
  ; Remove only what the installer wrote: the folder may have been chosen by the user.
  RMDir /r "$INSTDIR\engine"
  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\bundle.json"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\controlab.ico"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd
