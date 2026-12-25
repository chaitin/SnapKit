Unicode true
Name "SnapKit"
OutFile "SnapKit-0.5.1-windows-x64.exe"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\SnapKit"
SetCompressor /SOLID lzma
!include "MUI2.nsh"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Section "SnapKit"
  SetShellVarContext current
  SetOutPath "$INSTDIR"
  IfFileExists "$INSTDIR\snapkit-agent.exe" 0 install
  MessageBox MB_OK "请先退出 SnapKit 并卸载旧版本，再安装当前版本。"
  Abort
  install:
  File "snapkit.exe"
  File "snapkit-agent.exe"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\SnapKit.lnk" "$INSTDIR\snapkit-agent.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SnapKit" "DisplayName" "SnapKit"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SnapKit" "DisplayVersion" "0.5.1"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SnapKit" "UninstallString" '"$INSTDIR\uninstall.exe"'
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  ClearErrors
  Delete "$INSTDIR\snapkit-agent.exe"
  IfErrors 0 remove
  MessageBox MB_OK "请先从托盘退出 SnapKit，再卸载。"
  Abort
  remove:
  Delete "$INSTDIR\snapkit.exe"
  Delete "$SMPROGRAMS\SnapKit.lnk"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SnapKit"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
