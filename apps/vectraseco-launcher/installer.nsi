; Per-user installer, no administrator rights. Built by pack-release.ps1:
;   makensis /DSTAGE=<folder> /DVERSION=<x.y.z> /DOUTFILE=<setup.exe> installer.nsi

Unicode true
!include "MUI2.nsh"
!define MUI_ICON "icons\icon.ico"
!define MUI_UNICON "icons\icon.ico"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "WordFunc.nsh"

Name "VectraSeco"
OutFile "${OUTFILE}"
RequestExecutionLevel user
; Not %LOCALAPPDATA%\VectraSeco: the runtime's own default cache and data live there.
InstallDir "$LOCALAPPDATA\Programs\VectraSeco"
InstallDirRegKey HKCU "Software\VectraSeco" "InstallDir"

!insertmacro MUI_PAGE_COMPONENTS
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE OwnFolder
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "PortugueseBR"
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Spanish"

Var Old ; where this run puts what it takes out of an existing folder

; A file that cannot be opened for writing is running.
!macro MustBeClosed FILE
  ${If} ${FileExists} "$INSTDIR\${FILE}"
    ClearErrors
    FileOpen $0 "$INSTDIR\${FILE}" a
    ${If} ${Errors}
      MessageBox MB_ICONSTOP "$(Running)"
      Abort
    ${EndIf}
    FileClose $0
  ${EndIf}
!macroend

!macro AllClosed
  !insertmacro MustBeClosed "vectraseco-launcher.exe"
  !insertmacro MustBeClosed "bin\vectraseco.exe"
  !insertmacro MustBeClosed "olyport-launcher.exe"
  !insertmacro MustBeClosed "bin\olyport.exe"
  !insertmacro MustBeClosed "vcruntime140.dll"
  !insertmacro MustBeClosed "vcruntime140_1.dll"
  !insertmacro MustBeClosed "bin\msvcp140.dll"
  !insertmacro MustBeClosed "bin\vcruntime140.dll"
  !insertmacro MustBeClosed "bin\vcruntime140_1.dll"
  !insertmacro MustBeClosed "bin\D3D12\D3D12Core.dll"
!macroend

; Takes back what MoveOld moved, when the install does not finish.
!macro PutBack PATH
  ${If} ${FileExists} "$Old\${PATH}"
    ${If} ${FileExists} "$INSTDIR\${PATH}\*.*"
      RMDir /r "$INSTDIR\${PATH}"
    ${Else}
      Delete "$INSTDIR\${PATH}"
    ${EndIf}
    Rename "$Old\${PATH}" "$INSTDIR\${PATH}"
  ${EndIf}
!macroend

!macro MoveOld PATH
  ${If} ${FileExists} "$INSTDIR\${PATH}"
    CreateDirectory "$Old\bin"
    ClearErrors
    Rename "$INSTDIR\${PATH}" "$Old\${PATH}"
    ${If} ${Errors}
      MessageBox MB_ICONSTOP "$(Running)"
      Abort
    ${EndIf}
  ${EndIf}
!macroend

; NSIS writes the directory box back over $INSTDIR after OwnFolder, so a typed folder
; gets its name again here, before any section uses it.
Section "-OwnName"
  Call AddOwnName
SectionEnd

; Optional: downloads nvngx_dlss.dll directly from NVIDIA's repository and verifies SHA-256.
; The installer never redistributes NVIDIA's proprietary binary itself.
Section /o "$(InstallDlss)" SecDlss
  CreateDirectory "$INSTDIR\bin\dlss"
  DetailPrint "$(DlssDownloading)"
  nsExec::ExecToLog 'powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "$$ErrorActionPreference=''Stop''; $$url=''https://github.com/NVIDIA/DLSS/raw/v310.9.16/lib/Windows_x86_64/rel/nvngx_dlss.dll''; $$sha=''d00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e''; $$tmp=''$INSTDIR\bin\dlss\nvngx_dlss.dll.part''; $$dst=''$INSTDIR\bin\dlss\nvngx_dlss.dll''; & curl.exe -fL --silent --show-error -o $$tmp $$url; if ($$LASTEXITCODE -ne 0) { Remove-Item -Force -ErrorAction SilentlyContinue -LiteralPath $$tmp; exit 1 }; $$got=(Get-FileHash -Algorithm SHA256 -LiteralPath $$tmp).Hash.ToLowerInvariant(); if ($$got -ne $$sha) { Remove-Item -Force -LiteralPath $$tmp; Write-Error ''checksum mismatch''; exit 2 }; Move-Item -Force -LiteralPath $$tmp -Destination $$dst"'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "$(DlssFailed)"
  ${EndIf}
SectionEnd

; Unchecked by default. Saves are moved, never deleted.
Section /o "$(FreshSaves)" SecFresh
  !insertmacro AllClosed
  Call NameOld
  !insertmacro MoveOld "data"
SectionEnd

Section "$(CleanOld)" SecClean
  Call NameOld
  !insertmacro MoveOld "series-s.cmd"
  !insertmacro MoveOld "series-x.cmd"
  !insertmacro MoveOld "configure.cmd"
  !insertmacro MoveOld "bin\configure.ps1"
  !insertmacro MoveOld "bin\launch.ps1"
  !insertmacro MoveOld "olyport-launcher.exe"
  !insertmacro MoveOld "bin\olyport.exe"
  Delete "$SMPROGRAMS\OlyPort.lnk"
  Delete "$DESKTOP\OlyPort.lnk"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\OlyPort"
SectionEnd

Section "VectraSeco" SecMain
  SectionIn RO
  !insertmacro AllClosed
  Call NameOld
  ; The version being replaced, to go back to.
  !insertmacro MoveOld "vectraseco-launcher.exe"
  !insertmacro MoveOld "bin\vectraseco.exe"
  !insertmacro MoveOld "bin\shader-replace"
  SetOutPath "$INSTDIR"
  File /r "${STAGE}\*"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\VectraSeco.lnk" "$INSTDIR\vectraseco-launcher.exe"
  CreateShortcut "$DESKTOP\VectraSeco.lnk" "$INSTDIR\vectraseco-launcher.exe"
  WriteRegStr HKCU "Software\VectraSeco" "InstallDir" "$INSTDIR"
  !define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\VectraSeco"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "VectraSeco"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\vectraseco-launcher.exe"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
SectionEnd

Function .onInstFailed
  ${If} $Old != ""
    !insertmacro PutBack "data"
    !insertmacro PutBack "vectraseco-launcher.exe"
    !insertmacro PutBack "bin\vectraseco.exe"
    !insertmacro PutBack "bin\shader-replace"
  ${EndIf}
FunctionEnd

LangString NoWrite ${LANG_PORTUGUESEBR} "Não dá para gravar nesta pasta sem ser administrador. Escolha outra."
LangString NoWrite ${LANG_ENGLISH} "This folder cannot be written without administrator rights. Choose another."
LangString NoWrite ${LANG_SPANISH} "No se puede escribir en esta carpeta sin ser administrador. Elige otra."
LangString OnCloud ${LANG_PORTUGUESEBR} "Esta pasta está no OneDrive, que pode travar arquivos enquanto sincroniza. Instalar aqui mesmo assim?"
LangString OnCloud ${LANG_ENGLISH} "This folder is in OneDrive, which may lock files while it syncs. Install here anyway?"
LangString OnCloud ${LANG_SPANISH} "Esta carpeta está en OneDrive, que puede bloquear archivos al sincronizar. ¿Instalar aquí de todos modos?"
LangString FreshSaves ${LANG_PORTUGUESEBR} "Começar sem os saves atuais (são guardados, não apagados)"
LangString FreshSaves ${LANG_ENGLISH} "Start without the current saves (kept aside, not deleted)"
LangString FreshSaves ${LANG_SPANISH} "Empezar sin las partidas actuales (se guardan, no se borran)"
LangString CleanOld ${LANG_PORTUGUESEBR} "Retirar arquivos da versão antiga"
LangString CleanOld ${LANG_ENGLISH} "Remove files of the old version"
LangString CleanOld ${LANG_SPANISH} "Retirar archivos de la versión anterior"
LangString Running ${LANG_PORTUGUESEBR} "Feche o VectraSeco e o jogo e rode o instalador de novo."
LangString Running ${LANG_ENGLISH} "Close VectraSeco and the game, then run the installer again."
LangString Running ${LANG_SPANISH} "Cierra VectraSeco y el juego y vuelve a ejecutar el instalador."
LangString InstallDlss ${LANG_PORTUGUESEBR} "Baixar suporte NVIDIA DLSS (nvngx_dlss.dll direto da NVIDIA)"
LangString InstallDlss ${LANG_ENGLISH} "Download NVIDIA DLSS support (nvngx_dlss.dll directly from NVIDIA)"
LangString InstallDlss ${LANG_SPANISH} "Descargar soporte NVIDIA DLSS (nvngx_dlss.dll directamente de NVIDIA)"
LangString DlssDownloading ${LANG_PORTUGUESEBR} "Baixando nvngx_dlss.dll da NVIDIA e verificando SHA-256..."
LangString DlssDownloading ${LANG_ENGLISH} "Downloading nvngx_dlss.dll from NVIDIA and verifying SHA-256..."
LangString DlssDownloading ${LANG_SPANISH} "Descargando nvngx_dlss.dll de NVIDIA y verificando SHA-256..."
LangString DlssFailed ${LANG_PORTUGUESEBR} "Não foi possível baixar o NVIDIA DLSS agora. Você pode baixar depois em Suporte no Launcher."
LangString DlssFailed ${LANG_ENGLISH} "Could not download NVIDIA DLSS right now. You can download it later in Support inside the Launcher."
LangString DlssFailed ${LANG_SPANISH} "No se pudo descargar NVIDIA DLSS ahora. Puedes descargarlo después en Soporte dentro del Launcher."

; An existing VectraSeco folder on the desktop is updated where it is.
Function .onInit
  ReadRegStr $0 HKCU "Software\VectraSeco" "InstallDir"
  ${If} $0 == ""
    ReadRegStr $0 HKCU "Software\OlyPort" "InstallDir"
    ${If} $0 != ""
      StrCpy $INSTDIR $0
    ${ElseIf} ${FileExists} "$DESKTOP\OlyPort\bin\olyport.exe"
      StrCpy $INSTDIR "$DESKTOP\OlyPort"
    ${ElseIf} ${FileExists} "$DESKTOP\VectraSeco\bin\vectraseco.exe"
      StrCpy $INSTDIR "$DESKTOP\VectraSeco"
    ${EndIf}
  ${EndIf}
  ; A folder moved or renamed after the install leaves the registry behind.
  ${IfNot} ${FileExists} "$INSTDIR\vectraseco-launcher.exe"
  ${AndIf} ${FileExists} "$DESKTOP\VectraSeco\vectraseco-launcher.exe"
    StrCpy $INSTDIR "$DESKTOP\VectraSeco"
  ${EndIf}
FunctionEnd

; The uninstaller removes bin\ and cache\, so never install straight into a shared folder.
Function AddOwnName
  ${GetFileName} "$INSTDIR" $0
  ${IfNot} ${FileExists} "$INSTDIR\bin\vectraseco.exe"
  ${AndIfNot} ${FileExists} "$INSTDIR\bin\olyport.exe"
  ${AndIf} $0 != "VectraSeco"
    StrCpy $INSTDIR "$INSTDIR\VectraSeco"
  ${EndIf}
FunctionEnd

Function OwnFolder
  Call AddOwnName
  ; Try a write before anything is moved.
  CreateDirectory "$INSTDIR"
  ClearErrors
  FileOpen $0 "$INSTDIR\.write-test" w
  ${If} ${Errors}
    MessageBox MB_ICONSTOP "$(NoWrite)" /SD IDOK
    Abort
  ${EndIf}
  FileClose $0
  Delete "$INSTDIR\.write-test"
  RMDir "$INSTDIR" ; only while empty
  ClearErrors
  ${WordFind} "$INSTDIR" "OneDrive" "E+1{" $0
  ${IfNot} ${Errors}
    MessageBox MB_ICONEXCLAMATION|MB_YESNO "$(OnCloud)" /SD IDYES IDYES +2
    Abort
  ${EndIf}
FunctionEnd

Function NameOld
  ${If} $Old == ""
    ${GetTime} "" "L" $0 $1 $2 $3 $4 $5 $6
    StrCpy $Old "$INSTDIR\antigo-$2$1$0-$4$5$6"
  ${EndIf}
FunctionEnd

; Only what was installed or what the launcher can rebuild. data\ (saves),
; backups\, logs\, settings files and user.env / user.ps1 stay.
Section "Uninstall"
  !insertmacro AllClosed
  Delete "$INSTDIR\vectraseco-launcher.exe"
  Delete "$INSTDIR\vcruntime140.dll"
  Delete "$INSTDIR\vcruntime140_1.dll"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\NOTICE.md"
  RMDir /r "$INSTDIR\bin"
  RMDir /r "$INSTDIR\cache"
  RMDir /r "$INSTDIR\updates"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\VectraSeco.lnk"
  Delete "$DESKTOP\VectraSeco.lnk"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\VectraSeco"
  DeleteRegKey HKCU "Software\VectraSeco"
SectionEnd
