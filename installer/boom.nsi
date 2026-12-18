Unicode true
RequestExecutionLevel user
!include "MUI2.nsh"
Name "Boom Desktop"
OutFile "..\dist\Boom-Desktop-Setup-x64.exe"
InstallDir "$LOCALAPPDATA\Programs\BoomDesktop"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\BoomDesktop"
!define MUI_LANGDLL_ALLLANGUAGES
!define MUI_LANGDLL_WINDOWTITLE "安装语言 / Language"
!define MUI_LANGDLL_INFO "请选择安装语言 / Choose your language"
!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\Boom桌面.exe"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  StrCpy $LANGUAGE 2052
  !insertmacro MUI_LANGDLL_DISPLAY
FunctionEnd

Section
  SetOutPath "$INSTDIR"
  File /oname=Boom桌面.exe "..\target\release\boom-tool.exe"
  FileOpen $0 "$INSTDIR\boom-language.txt" w
  StrCmp $LANGUAGE 1033 0 +3
  FileWrite $0 "en"
  Goto +2
  FileWrite $0 "zh"
  FileClose $0
  WriteUninstaller "$INSTDIR\Uninstall-Boom.exe"
  CreateShortcut "$SMPROGRAMS\Boom Desktop.lnk" "$INSTDIR\Boom桌面.exe"
  WriteRegStr HKCU "${KEY}" "DisplayName" "Boom Desktop"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\Boom桌面.exe"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\Uninstall-Boom.exe"'
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\Boom桌面.exe"
  IfFileExists "$INSTDIR\Boom桌面.exe" 0 +2
    Abort "请先从托盘退出 Boom 桌面 / Quit Boom Desktop from the tray first."
  Delete "$INSTDIR\boom-language.txt"
  Delete "$INSTDIR\Uninstall-Boom.exe"
  Delete "$SMPROGRAMS\Boom Desktop.lnk"
  DeleteRegKey HKCU "${KEY}"
  RMDir "$INSTDIR"
SectionEnd
