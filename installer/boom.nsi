Unicode true
RequestExecutionLevel highest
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

!define BOOM_TRAY "Boom.Desktop.Tray.17E7F342-13AA-402A-B908-A9CEAF880820"
LangString CloseBoom ${LANG_SIMPCHINESE} "Boom 桌面正在运行。是否让它正常退出并继续安装？$\r$\n$\r$\n选择「否」将取消安装，当前程序会继续运行。"
LangString CloseBoom ${LANG_ENGLISH} "Boom Desktop is running. Quit it normally and continue installing?$\r$\n$\r$\nChoose No to cancel setup and leave it running."
LangString WaitingBoom ${LANG_SIMPCHINESE} "正在等待 Boom 桌面保存数据并退出…"
LangString WaitingBoom ${LANG_ENGLISH} "Waiting for Boom Desktop to save your data and quit…"
LangString RetryBoom ${LANG_SIMPCHINESE} "Boom 桌面尚未退出。请检查是否有待处理的提示，或从托盘退出后重试。取消将停止安装。"
LangString RetryBoom ${LANG_ENGLISH} "Boom Desktop has not exited. Check for prompts or quit from the tray, then retry. Cancel stops setup."

; Match the same tray window as --quit, including portable builds with a different file name.
Function WaitForBoom
  check:
    FindWindow $0 "${BOOM_TRAY}" "${BOOM_TRAY}"
    StrCmp $0 0 done
    MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "$(CloseBoom)" /SD IDNO IDYES request
    Quit
  request:
    System::Call 'user32::GetWindowThreadProcessId(p r0, *i .r1) i.r2'
    StrCmp $2 0 check
    System::Call 'kernel32::OpenProcess(i 0x100000, i 0, i r1) p.r2'
    StrCmp $2 0 failed
    System::Call 'user32::PostMessageW(p r0, i 0x0010, p 0, p 0) i.r3'
    StrCmp $3 0 release
    DetailPrint "$(WaitingBoom)"
  wait:
    System::Call 'kernel32::WaitForSingleObject(p r2, i 20000) i.r3'
    StrCmp $3 0 exited
    StrCmp $3 258 0 release
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(RetryBoom)" /SD IDCANCEL IDRETRY wait
    System::Call 'kernel32::CloseHandle(p r2)'
    Quit
  exited:
    System::Call 'kernel32::CloseHandle(p r2)'
    Goto check
  release:
    System::Call 'kernel32::CloseHandle(p r2)'
  failed:
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(RetryBoom)" /SD IDCANCEL IDRETRY check
    Quit
  done:
FunctionEnd

Function .onInit
  StrCpy $LANGUAGE 2052
  !insertmacro MUI_LANGDLL_DISPLAY
FunctionEnd

Section
  Call WaitForBoom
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
