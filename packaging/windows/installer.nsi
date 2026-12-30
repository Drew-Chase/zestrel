; Installs Zestrel for everybody on this computer, together with its service.
; The service runs it with /S to update. It must then start nothing and ask nothing.
Unicode true

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "WinVer.nsh"

!define NAME "Zestrel"
!define PUBLISHER "Drew Chase"
!define KEY "Software\${NAME}"
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NAME}"

Name "${NAME}"
OutFile "${OUT}"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
InstallDir "$PROGRAMFILES64\${NAME}"

VIProductVersion "${NUMERIC_VERSION}.0"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "CompanyName" "${PUBLISHER}"
VIAddVersionKey "LegalCopyright" "Copyright (c) 2026 ${PUBLISHER}"
VIAddVersionKey "FileDescription" "${NAME} Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

!define MUI_ICON "${SOURCE}\icon.ico"
!define MUI_UNICON "${SOURCE}\icon.ico"
!define MUI_FINISHPAGE_RUN ""
!define MUI_FINISHPAGE_RUN_FUNCTION OpenApp
!define MUI_FINISHPAGE_RUN_TEXT "Open ${NAME}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

!macro Prepare
  SetRegView 64
  SetShellVarContext all
!macroend

!macro StopEverything
  DetailPrint "Stopping ${NAME}"
  ; Waits until the service has stopped. Fails if there is none, which is fine.
  nsExec::Exec 'net stop "${NAME}"'
  Pop $0
  nsExec::Exec 'taskkill /F /IM zestrel.exe'
  Pop $0
  nsExec::Exec 'taskkill /F /IM zestrel_host.exe'
  Pop $0
  Sleep 500
!macroend

Function .onInit
  !insertmacro Prepare
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_ICONSTOP "${NAME} needs 64-bit Windows 10 or newer." /SD IDOK
    SetErrorLevel 1
    Quit
  ${EndIf}
  ReadRegStr $0 HKLM "${KEY}" "InstalledBy"
  ${If} $0 == "msi"
    MessageBox MB_ICONSTOP "${NAME} was installed with the .msi file. Update it with that, or remove it first." /SD IDOK
    SetErrorLevel 1
    Quit
  ${EndIf}
FunctionEnd

Function un.onInit
  !insertmacro Prepare
FunctionEnd

; The installer is an admin, but the app must not be.
Function OpenApp
  Exec '"$WINDIR\explorer.exe" "$SMPROGRAMS\${NAME}.lnk"'
FunctionEnd

Section "Install"
  !insertmacro StopEverything
  SetOutPath "$INSTDIR"
  ClearErrors
  File "${SOURCE}\zestrel.exe"
  File "${SOURCE}\zestrel_service.exe"
  File "${SOURCE}\zestrel_host.exe"
  File "${SOURCE}\THIRD-PARTY-LICENSES.txt"
  File "${SOURCE}\Figtree-OFL.txt"
  File "${SOURCE}\Unbounded-OFL.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\zestrel.exe"

  WriteRegStr HKLM "${KEY}" "InstallPath" "$INSTDIR"
  WriteRegStr HKLM "${KEY}" "InstalledBy" "setup"
  WriteRegStr HKLM "${UNINSTALL}" "DisplayName" "${NAME}"
  WriteRegStr HKLM "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINSTALL}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKLM "${UNINSTALL}" "URLInfoAbout" "https://zestrel.app"
  WriteRegStr HKLM "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL}" "DisplayIcon" "$INSTDIR\zestrel.exe"
  WriteRegStr HKLM "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKLM "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTALL}" "NoRepair" 1

  ; Fails if it's there already, which is fine.
  nsExec::Exec 'sc create "${NAME}" binPath= "\"$INSTDIR\zestrel_service.exe\"" start= auto DisplayName= "${NAME}"'
  Pop $0
  nsExec::Exec 'sc description "${NAME}" "Keeps ${NAME} running, so this computer can be reached, and up to date."'
  Pop $0
  nsExec::Exec 'sc failure "${NAME}" reset= 86400 actions= restart/5000/restart/60000//'
  Pop $0
  nsExec::Exec 'net start "${NAME}"'
  Pop $0
  ${If} $0 != 0
    DetailPrint "The service didn't start"
    SetErrorLevel 2
  ${EndIf}
SectionEnd

Section "Uninstall"
  !insertmacro StopEverything
  nsExec::Exec 'sc delete "${NAME}"'
  Pop $0
  ; Undoes what an admin allowed, also outside of our own key.
  nsExec::Exec '"$INSTDIR\zestrel_host.exe" --forget'
  Pop $0
  Delete "$INSTDIR\zestrel.exe"
  Delete "$INSTDIR\zestrel_host.exe"
  Delete "$INSTDIR\zestrel_service.exe"
  Delete "$INSTDIR\THIRD-PARTY-LICENSES.txt"
  Delete "$INSTDIR\Figtree-OFL.txt"
  Delete "$INSTDIR\Unbounded-OFL.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir /r "$INSTDIR\update"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  DeleteRegKey HKLM "${UNINSTALL}"
  DeleteRegKey HKLM "${KEY}"
SectionEnd
