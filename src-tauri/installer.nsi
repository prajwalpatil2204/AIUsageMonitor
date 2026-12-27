; AI Usage Monitor — NSIS installer (per-user)
; Build:  makensis -DVERSION=1.0.9 -DEXE_PATH=<abs exe> -DICON_DIR=<abs icons> \
;          -DOUT_DIR=<abs out> src-tauri/installer.nsi
; The exe path comes from the cargo xwin release build; icons/BMPs live in
; src-tauri/icons. If MicrosoftEdgeWebview2Setup.exe sits next to this script
; it is bundled and used to install the WebView2 runtime when missing.

Unicode true
ManifestDPIAware true

!ifndef VERSION
  !define VERSION "1.0.9"
!endif
!ifndef EXE_PATH
  !define EXE_PATH "..${PATH_SEP}target${PATH_SEP}x86_64-pc-windows-msvc${PATH_SEP}release${PATH_SEP}ai-usage-monitor.exe"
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
  !define OUT_DIR "..${PATH_SEP}release"
!endif
; WebView2 bootstrapper to bundle when present. Override with -DWEBVIEW2_SETUP.
!ifndef WEBVIEW2_SETUP
  !define WEBVIEW2_SETUP "..${PATH_SEP}MicrosoftEdgeWebview2Setup.exe"
!endif

!define APPNAME "AI Usage Monitor"
!define APPID   "{8F4A6C1E-2B7D-4E93-9C55-A1B2C3D4E5F6}"
!define EXEFILE "AI Usage Monitor.exe"

Name "${APPNAME} ${VERSION}"
OutFile "${OUT_DIR}${PATH_SEP}AIUsageMonitor_${VERSION}_x64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\AIUsageMonitor"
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
  SetOutPath "$INSTDIR"

  ; Main executable
  File "/oname=${EXEFILE}" "${EXE_PATH}"

  ; WebView2 runtime bootstrap — bundled only when the bootstrapper has been
  ; staged next to the repo root before compiling.
  !if /FileExists "${WEBVIEW2_SETUP}"
    File "${WEBVIEW2_SETUP}"
  !endif
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4E5}" "pv"
  ReadRegStr $1 HKCU "SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4E5}" "pv"
  StrCmp $0 "" +2
    Goto webview_done
  StrCmp $1 "" +2
    Goto webview_done
  IfFileExists "$INSTDIR\MicrosoftEdgeWebview2Setup.exe" 0 webview_note
    DetailPrint "Installing WebView2 runtime…"
    ExecWait '"$INSTDIR\MicrosoftEdgeWebview2Setup.exe" /silent /install'
    Goto webview_done
webview_note:
  MessageBox MB_ICONINFORMATION "${APPNAME} needs the Microsoft Edge WebView2 runtime, which was not found on this PC.$\nInstall it from https://developer.microsoft.com/microsoft-edge/webview2/ and then run ${APPNAME} again."
webview_done:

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
SectionEnd

Section "Uninstall"
  ; Close a running instance, then clean up
  ExecWait 'taskkill /IM "${EXEFILE}" /F'  ; ignore failure (app not running)
  Sleep 500
  Delete "$INSTDIR\${EXEFILE}"
  Delete "$INSTDIR\MicrosoftEdgeWebview2Setup.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk"
  RMDir "$SMPROGRAMS\${APPNAME}"
  Delete "$DESKTOP\${APPNAME}.lnk"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}"
  DeleteRegKey HKCU "Software\${APPNAME}"
SectionEnd
