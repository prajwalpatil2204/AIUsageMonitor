; TokenPulse — NSIS installer (per-user)
; Build:  makensis -DVERSION=1.2.1 -DEXE_PATH=<abs exe> -DICON_DIR=<abs icons>
;          -DOUT_DIR=<abs out> crates/aim-app/installer.nsi

Unicode true
ManifestDPIAware true

!ifndef VERSION
  !define VERSION "1.2.1"
!endif
!ifndef EXE_PATH
  !define EXE_PATH "..${PATH_SEP}..${PATH_SEP}target${PATH_SEP}release${PATH_SEP}tokenpulse.exe"
!endif
!ifndef ICON_DIR
  !define ICON_DIR "icons"
!endif
; Path separator for compile-time file directives. Windows makensis requires
; backslashes in File/Icon paths; override with -DPATH_SEP=/ elsewhere.
!ifndef PATH_SEP
  !define PATH_SEP "\"
!endif
; Output directory for the setup exe. Override with -DOUT_DIR=<abs path>.
!ifndef OUT_DIR
  !define OUT_DIR "..${PATH_SEP}..${PATH_SEP}release"
!endif
!define APPNAME "TokenPulse"
!define APPID   "{8F4A6C1E-2B7D-4E93-9C55-A1B2C3D4E5F6}"
!define EXEFILE "TokenPulse.exe"

Name "${APPNAME} ${VERSION}"
OutFile "${OUT_DIR}${PATH_SEP}TokenPulse_${VERSION}_x64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\TokenPulse"
InstallDirRegKey HKCU "Software\${APPNAME}" "InstallDir"
RequestExecutionLevel user

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=1033 "ProductName" "${APPNAME}"
VIAddVersionKey /LANG=1033 "FileDescription" "${APPNAME} installer"
VIAddVersionKey /LANG=1033 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=1033 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=1033 "LegalCopyright" "(c) 2026 Prajwal Patil. MIT License"
VIAddVersionKey /LANG=1033 "CompanyName" "Prajwal Patil"

!define MUI_ICON   "${ICON_DIR}${PATH_SEP}icon.ico"
!define MUI_UNICON "${ICON_DIR}${PATH_SEP}icon.ico"
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_BITMAP "${ICON_DIR}${PATH_SEP}installer-header.bmp"
!define MUI_WELCOMEFINISHPAGE_BITMAP "${ICON_DIR}${PATH_SEP}installer-sidebar.bmp"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXEFILE}"
!define MUI_FINISHPAGE_RUN_TEXT "Launch ${APPNAME}"

!include "MUI2.nsh"
!include "FileFunc.nsh"

; Pages
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "Install"
  ; Stop a running instance so the executable can be replaced.
  ExecWait 'taskkill /IM "${EXEFILE}" /F'
  Sleep 500

  ; Remove the pre-rename "AI Usage Monitor" install: it is stopped, its files,
  ; and shortcuts are removed. The app moves its data folder and its "Start with
  ; Windows" entry on the first start.
  ExecWait 'taskkill /IM "AI Usage Monitor.exe" /F'
  Sleep 500
  RMDir /r "$LOCALAPPDATA\Programs\AIUsageMonitor"
  Delete "$DESKTOP\AI Usage Monitor.lnk"
  Delete "$SMPROGRAMS\AI Usage Monitor\AI Usage Monitor.lnk"
  RMDir "$SMPROGRAMS\AI Usage Monitor"
  DeleteRegKey HKCU "Software\AI Usage Monitor"
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\PrajwalPatil.AIUsageMonitor"

  SetOutPath "$INSTDIR"

  ; Main executable
  File "/oname=${EXEFILE}" "${EXE_PATH}"
  ; Licenses of the libraries in it, see about.toml
!ifdef LICENSES_PATH
  File "/oname=licenses.html" "${LICENSES_PATH}"
!endif

  ; Versions up to 1.0.9 drew their windows with WebView2. Remove its setup
  ; program and its browser profile; nothing of the user is stored in there.
  Delete "$INSTDIR\MicrosoftEdgeWebview2Setup.exe"
  RMDir /r "$LOCALAPPDATA\AIUsageMonitor\WebView2"
  RMDir /r "$LOCALAPPDATA\TokenPulse\WebView2"

  ; Registry: app registration, uninstall entry, autostart placeholder
  WriteRegStr HKCU "Software\${APPNAME}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}" "DisplayName" "${APPNAME}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}" "Publisher" "Prajwal Patil"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}" "DisplayIcon" "$INSTDIR\${EXEFILE}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $2 $3 $4
  IntFmt $2 "0x%08X" $2
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}" "EstimatedSize" $2

  ; Shortcuts
  CreateDirectory "$SMPROGRAMS\${APPNAME}"
  CreateShortCut "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk" "$INSTDIR\${EXEFILE}"
  CreateShortCut "$DESKTOP\${APPNAME}.lnk" "$INSTDIR\${EXEFILE}"

  ; Uninstaller
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; The app's own update runs this installer with /relaunch: start the new version.
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/relaunch" $R1
  ${IfNot} ${Errors}
    Exec '"$INSTDIR\${EXEFILE}"'
  ${EndIf}
SectionEnd

Section "Uninstall"
  ; Close a running instance, then clean up
  ExecWait 'taskkill /IM "${EXEFILE}" /F'  ; ignore failure (app not running)
  Sleep 500
  Delete "$INSTDIR\${EXEFILE}"
  Delete "$INSTDIR\licenses.html"
  Delete "$INSTDIR\MicrosoftEdgeWebview2Setup.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk"
  RMDir "$SMPROGRAMS\${APPNAME}"
  Delete "$DESKTOP\${APPNAME}.lnk"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}"
  DeleteRegKey HKCU "Software\${APPNAME}"
  ; Written by the app itself: "Start with Windows" and notifications
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${APPNAME}"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "${APPNAME}"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "AI Usage Monitor"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "AI Usage Monitor"
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\PrajwalPatil.TokenPulse"
SectionEnd
