Unicode true
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "version.nsh"
Icon "payload/pi-desktop.ico"
Name "pi Desktop Portable"
OutFile "pi-distribution.exe"
RequestExecutionLevel user
SilentInstall silent
AutoCloseWindow true
SetCompressor /SOLID lzma

Section
  ${IfNot} ${RunningX64}
    SetErrorLevel 1
    Quit
  ${EndIf}
  GetFullPathName $R0 "."
  InitPluginsDir
  StrCpy $INSTDIR "$PLUGINSDIR\app"
  SetOutPath "$INSTDIR"
  !include "install-files.nsh"
  SetOutPath "$R0"
  ${GetParameters} $0
  ClearErrors
  ExecWait '"$INSTDIR\pi-desktop.exe" $0' $1
  IfErrors launch_failed
  SetErrorLevel $1
  Goto done
  launch_failed:
    SetErrorLevel 1
  done:
SectionEnd
