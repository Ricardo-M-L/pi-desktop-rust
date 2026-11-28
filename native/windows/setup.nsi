Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "version.nsh"
Name "pi Desktop"
OutFile "pi-distribution.exe"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\pi Desktop Native"
InstallDirRegKey HKCU "Software\pi Desktop Native" "InstallLocation"
SetCompressor /SOLID lzma
!define ARP "Software\Microsoft\Windows\CurrentVersion\Uninstall\com.pi.desktop.native"

!define MUI_ICON "payload/pi-desktop.ico"
!define MUI_UNICON "payload/pi-desktop.ico"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "payload/licenses/pi-desktop-LICENSE.txt"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "Russian"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "pi Desktop requires 64-bit Windows." /SD IDOK
    SetErrorLevel 1
    Abort
  ${EndIf}
  SetRegView 64
FunctionEnd

Section "pi Desktop"
  SetRegView 64
  SetShellVarContext current
  SetOutPath "$INSTDIR"
  !include "install-files.nsh"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  WriteRegStr HKCU "Software\pi Desktop Native" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${ARP}" "DisplayName" "pi Desktop (Native)"
  WriteRegStr HKCU "${ARP}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${ARP}" "DisplayIcon" "$INSTDIR\pi-desktop.ico"
  WriteRegStr HKCU "${ARP}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${ARP}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${ARP}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${ARP}" "NoModify" 1
  WriteRegDWORD HKCU "${ARP}" "NoRepair" 1
  CreateDirectory "$SMPROGRAMS\pi Desktop Native"
  CreateShortcut "$SMPROGRAMS\pi Desktop Native\pi Desktop.lnk" "$INSTDIR\pi-desktop.exe" "" "$INSTDIR\pi-desktop.ico"
  CreateShortcut "$DESKTOP\pi Desktop Native.lnk" "$INSTDIR\pi-desktop.exe" "" "$INSTDIR\pi-desktop.ico"
SectionEnd

Section "Uninstall"
  SetRegView 64
  SetShellVarContext current
  !include "remove-files.nsh"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  ReadRegStr $0 HKCU "Software\pi Desktop Native" "InstallLocation"
  StrCmp $0 "$INSTDIR" 0 done
    Delete "$DESKTOP\pi Desktop Native.lnk"
    Delete "$SMPROGRAMS\pi Desktop Native\pi Desktop.lnk"
    RMDir "$SMPROGRAMS\pi Desktop Native"
    DeleteRegKey HKCU "${ARP}"
    DeleteRegKey HKCU "Software\pi Desktop Native"
  done:
SectionEnd
