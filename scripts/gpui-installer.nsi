; momsory GPUI NSIS installer.
;
; Compiled by scripts\build-gpui-installer.ps1, which copies this file next to
; a generated gpui-config.nsi defining VERSION, SOURCE_EXE, OUT_FILE and
; ICON_FILE. Installs per user into %LOCALAPPDATA%\Programs\momsory-gpui so it
; never collides with the legacy Tauri install (%LOCALAPPDATA%\momsory) or
; with the GPUI config/data folder (%LOCALAPPDATA%\momsory-gpui).
;
; Command line:
;   /S            silent (standard NSIS)
;   /D=<dir>      install directory (standard NSIS, must be the last argument)
;   /P            passive: run silent (used by the in-app updater)
;   /UPDATE       update an existing install in place: reuse the registered
;                 InstallDir, keep shortcuts, and relaunch the app when /P was
;                 also passed (the updater flow exits the app before spawning
;                 the installer).

!include "gpui-config.nsi"

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma
Name "momsory"
Caption "momsory ${VERSION} 설치"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\momsory-gpui"
InstallDirRegKey HKCU "Software\momsory-gpui" "InstallDir"
RequestExecutionLevel user
BrandingText "momsory ${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "momsory"
VIAddVersionKey "CompanyName" "momsory"
VIAddVersionKey "FileDescription" "momsory ${VERSION} installer"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "MIT"
Icon "${ICON_FILE}"
UninstallIcon "${ICON_FILE}"

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!define MUI_ICON "${ICON_FILE}"
!define MUI_UNICON "${ICON_FILE}"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\momsory-gpui.exe"
!define MUI_FINISHPAGE_RUN_TEXT "momsory 실행"
!define MUI_FINISHPAGE_LINK "momsory GitHub 릴리스"
!define MUI_FINISHPAGE_LINK_LOCATION "https://github.com/zagk/momsory/releases"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Korean"

Var UpdateMode
Var PassiveMode

Function .onInit
  StrCpy $UpdateMode "0"
  StrCpy $PassiveMode "0"
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/UPDATE" $R1
  ${IfNot} ${Errors}
    StrCpy $UpdateMode "1"
  ${EndIf}
  ClearErrors
  ${GetOptions} $R0 "/P" $R1
  ${IfNot} ${Errors}
    StrCpy $PassiveMode "1"
    SetSilent silent
  ${EndIf}
  ${If} $UpdateMode == "1"
    ReadRegStr $R1 HKCU "Software\momsory-gpui" "InstallDir"
    ${If} $R1 != ""
      StrCpy $INSTDIR $R1
    ${EndIf}
  ${EndIf}
FunctionEnd

Section "momsory" SecMain
  ; The updater exits the app right after spawning this installer; a manual
  ; install can run while momsory is open. Wait briefly for the window titled
  ; "momsory" to disappear, then force-stop the process so the exe is unlocked.
  StrCpy $R9 0
  wait_for_app:
    FindWindow $0 "" "momsory"
    IntCmp $0 0 app_closed
    IntOp $R9 $R9 + 1
    IntCmp $R9 8 kill_app
    Sleep 1000
    Goto wait_for_app
  kill_app:
    ExecWait '"$SYSDIR\taskkill.exe" /F /IM momsory-gpui.exe' $0
    Sleep 500
  app_closed:

  SetOutPath "$INSTDIR"
  File "/oname=momsory-gpui.exe" "${SOURCE_EXE}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "Software\momsory-gpui" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\momsory-gpui" "Version" "${VERSION}"

  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\momsory-gpui" "DisplayName" "momsory"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\momsory-gpui" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\momsory-gpui" "Publisher" "momsory"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\momsory-gpui" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\momsory-gpui" "DisplayIcon" "$INSTDIR\momsory-gpui.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\momsory-gpui" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\momsory-gpui" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\momsory-gpui" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\momsory-gpui" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $1 $2 $3
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\momsory-gpui" "EstimatedSize" $1

  ${If} $UpdateMode != "1"
    CreateShortcut "$SMPROGRAMS\momsory.lnk" "$INSTDIR\momsory-gpui.exe" "" "$INSTDIR\momsory-gpui.exe" 0
    CreateShortcut "$DESKTOP\momsory.lnk" "$INSTDIR\momsory-gpui.exe" "" "$INSTDIR\momsory-gpui.exe" 0
  ${EndIf}

  ; Updater flow (/P /UPDATE): the app exited before spawning us, reopen it.
  ${If} $UpdateMode == "1"
  ${AndIf} $PassiveMode == "1"
    ExecShell "open" "$INSTDIR\momsory-gpui.exe"
  ${EndIf}
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\momsory-gpui.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\momsory.lnk"
  Delete "$DESKTOP\momsory.lnk"

  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\momsory-gpui"
  DeleteRegKey HKCU "Software\momsory-gpui"
SectionEnd
