; NSIS installer for RustMusic (Windows x64)
; Builds the setup.exe that ships alongside the portable zip.
; Usage: makensis /DAPP_VERSION=0.4.7 /DSRC_EXE=<path> installer.nsi

Unicode true

!ifndef APP_VERSION
  !define APP_VERSION "0.4.7"
!endif
!ifndef SRC_EXE
  !error "SRC_EXE must be defined (path to rustmusic.exe)"
!endif
!ifndef WEBVIEW_DLL
  !define WEBVIEW_DLL "WebKit"
!endif

Name "RustMusic ${APP_VERSION}"
OutFile "RustMusic-${APP_VERSION}-x64-setup.exe"
InstallDir "$PROGRAMFILES64\RustMusic"
InstallDirRegKey HKLM "Software\RustMusic" "Install_Dir"
RequestExecutionLevel admin
SetCompressor /SOLID lzma

Page directory
Page instfiles

UninstPage uninstConfirm
UninstPage instfiles

Section "RustMusic (required)"
  SectionIn RO
  SetOutPath $INSTDIR
  File "${SRC_EXE}"
  File "${WEBVIEW_DLL}"
  WriteRegStr HKLM "Software\RustMusic" "Install_Dir" "$INSTDIR"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\RustMusic" "DisplayName" "RustMusic ${APP_VERSION}"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\RustMusic" "UninstallString" "$INSTDIR\uninstall.exe"
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\RustMusic" "NoModify" 1
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\RustMusic" "NoRepair" 1
  WriteUninstaller "$INSTDIR\uninstall.exe"
SectionEnd

Section "Start Menu Shortcut"
  CreateDirectory "$SMPROGRAMS\RustMusic"
  CreateShortcut "$SMPROGRAMS\RustMusic\RustMusic.lnk" "$INSTDIR\RustMusic.exe"
  CreateShortcut "$SMPROGRAMS\RustMusic\Uninstall.lnk" "$INSTDIR\uninstall.exe"
SectionEnd

Section "Desktop Shortcut"
  CreateShortcut "$DESKTOP\RustMusic.lnk" "$INSTDIR\RustMusic.exe"
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\RustMusic.exe"
  Delete "$INSTDIR\WebView2Loader.dll"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$SMPROGRAMS\RustMusic\RustMusic.lnk"
  Delete "$SMPROGRAMS\RustMusic\Uninstall.lnk"
  RMDir "$SMPROGRAMS\RustMusic"
  Delete "$DESKTOP\RustMusic.lnk"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\RustMusic"
  DeleteRegKey HKLM "Software\RustMusic"
SectionEnd
