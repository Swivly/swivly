; Swivly installer for Windows.
; Build: cargo build --release
;        makensis /DAPP_VERSION=0.1.0 installer\swivly.nsi
; It installs for the current user in %LOCALAPPDATA%\Programs\Swivly and
; does not need admin rights.

!ifndef APP_VERSION
  !define APP_VERSION "0.1.0"
!endif

Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user
ManifestDPIAware true
Name "Swivly"
OutFile "..\dist\Swivly-Setup-${APP_VERSION}.exe"
InstallDir "$LOCALAPPDATA\Programs\Swivly"
InstallDirRegKey HKCU "Software\Swivly" "InstallDir"
BrandingText "Swivly"

!include "MUI2.nsh"
!define MUI_ICON "..\assets\branding\swivly.ico"
!define MUI_UNICON "..\assets\branding\swivly.ico"
!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

!define REG_UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\Swivly"
!define REG_CAPS "Software\Swivly\Capabilities"
!define APP_DESC "A small, fast browser that uses the system webview."

Section "Swivly browser" SEC_MAIN
  SectionIn RO
  SetOutPath "$INSTDIR"
  SetOverwrite on
  File "..\target\release\swivly.exe"
  WriteUninstaller "$INSTDIR\SwivlyUninstall.exe"

  WriteRegStr HKCU "Software\Swivly" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${REG_UNINSTALL}" "DisplayName" "Swivly"
  WriteRegStr HKCU "${REG_UNINSTALL}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${REG_UNINSTALL}" "Publisher" "Swivly"
  WriteRegStr HKCU "${REG_UNINSTALL}" "DisplayIcon" "$INSTDIR\swivly.exe,0"
  WriteRegStr HKCU "${REG_UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${REG_UNINSTALL}" "UninstallString" '"$INSTDIR\SwivlyUninstall.exe"'
  WriteRegStr HKCU "${REG_UNINSTALL}" "QuietUninstallString" '"$INSTDIR\SwivlyUninstall.exe" /S'
  WriteRegDWORD HKCU "${REG_UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${REG_UNINSTALL}" "NoRepair" 1

  ; Let Windows list Swivly in Default apps and Default browser.
  WriteRegStr HKCU "${REG_CAPS}" "ApplicationName" "Swivly"
  WriteRegStr HKCU "${REG_CAPS}" "ApplicationDescription" "${APP_DESC}"
  WriteRegStr HKCU "${REG_CAPS}" "ApplicationIcon" "$INSTDIR\swivly.exe,0"
  WriteRegStr HKCU "${REG_CAPS}" "FileAssociations\.html" "SwivlyHTML"
  WriteRegStr HKCU "${REG_CAPS}" "UrlAssociations\http" "SwivlyURL"
  WriteRegStr HKCU "${REG_CAPS}" "UrlAssociations\https" "SwivlyURL"
  WriteRegStr HKCU "Software\RegisteredApplications" "Swivly" "Software\Swivly\Capabilities"

  WriteRegStr HKCU "Software\Classes\SwivlyHTML" "" "Swivly HTML Document"
  WriteRegStr HKCU "Software\Classes\SwivlyHTML\DefaultIcon" "" "$INSTDIR\swivly.exe,0"
  WriteRegStr HKCU "Software\Classes\SwivlyHTML\shell\open\command" "" '"$INSTDIR\swivly.exe" "%1"'
  WriteRegStr HKCU "Software\Classes\SwivlyURL" "" "Swivly URL"
  WriteRegStr HKCU "Software\Classes\SwivlyURL\DefaultIcon" "" "$INSTDIR\swivly.exe,0"
  WriteRegStr HKCU "Software\Classes\SwivlyURL\shell\open\command" "" '"$INSTDIR\swivly.exe" "%1"'
SectionEnd

Section "Start menu shortcut" SEC_START
  SetShellVarContext current
  CreateDirectory "$SMPROGRAMS\Swivly"
  CreateShortcut "$SMPROGRAMS\Swivly\Swivly.lnk" "$INSTDIR\swivly.exe" "" "$INSTDIR\swivly.exe" 0
  CreateShortcut "$SMPROGRAMS\Swivly\Uninstall Swivly.lnk" "$INSTDIR\SwivlyUninstall.exe"
SectionEnd

Section "Desktop shortcut" SEC_DESKTOP
  SetShellVarContext current
  CreateShortcut "$DESKTOP\Swivly.lnk" "$INSTDIR\swivly.exe" "" "$INSTDIR\swivly.exe" 0
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  Delete "$DESKTOP\Swivly.lnk"
  Delete "$SMPROGRAMS\Swivly\Swivly.lnk"
  Delete "$SMPROGRAMS\Swivly\Uninstall Swivly.lnk"
  RMDir "$SMPROGRAMS\Swivly"

  DeleteRegKey HKCU "${REG_UNINSTALL}"
  DeleteRegKey HKCU "${REG_CAPS}"
  DeleteRegKey HKCU "Software\Swivly"
  DeleteRegValue HKCU "Software\RegisteredApplications" "Swivly"
  DeleteRegKey HKCU "Software\Classes\SwivlyHTML"
  DeleteRegKey HKCU "Software\Classes\SwivlyURL"

  RMDir /r "$INSTDIR"

  ; Your data in %APPDATA%\Swivly (favorites, history, passwords,
  ; extensions) stays on this computer. Remove that folder yourself to
  ; delete it.
SectionEnd

LangString DESC_SEC_MAIN ${LANG_ENGLISH} "The Swivly browser. It is needed to run Swivly."
LangString DESC_SEC_START ${LANG_ENGLISH} "Add Swivly to the Start menu."
LangString DESC_SEC_DESKTOP ${LANG_ENGLISH} "Add a Swivly shortcut on the desktop."

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_MAIN} $(DESC_SEC_MAIN)
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_START} $(DESC_SEC_START)
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_DESKTOP} $(DESC_SEC_DESKTOP)
!insertmacro MUI_FUNCTION_DESCRIPTION_END
