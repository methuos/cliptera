; Cliptera for Windows: an installer for the current user that also sets up
; the media tools (FFmpeg, ffprobe, yt-dlp, mpv) by running Cliptera's own
; tool setup. Built on Linux by packaging/windows/build-windows.sh.
;
; Defines (all given by the build script):
;   VERSION  0.1.0             NUMERIC  0.1.0.0
;   EXE      the cliptera.exe to install
;   STAGE    folder with LICENSE.txt and THIRD-PARTY-LICENSES.txt (Windows line ends)
;   ROOT     the repository, for the icon
;   OUTFILE  the installer to write

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma
RequestExecutionLevel user

!define APP "Cliptera"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Cliptera"
!define APPLICATION_KEY "Software\Classes\Applications\cliptera.exe"
; Saved projects (.cliptera), which a double-click opens.
!define PROJECT_KEY "Software\Classes\Cliptera.Project"
!define PROJECT_EXTENSION_KEY "Software\Classes\.cliptera"
; Where Cliptera keeps its media tools (directories::ProjectDirs, data_local_dir).
!define TOOLS "$LOCALAPPDATA\Cliptera\Cliptera\data\tools"

Name "${APP} ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\Cliptera"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
BrandingText "${APP} ${VERSION}"
ShowInstDetails show
ShowUninstDetails show

VIProductVersion "${NUMERIC}"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "FileDescription" "${APP} ${VERSION} Setup"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "GNU GPL 3.0 or later"

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!define MUI_ICON "${ROOT}/assets/icon.ico"
!define MUI_UNICON "${ROOT}/assets/icon.ico"
!define MUI_ABORTWARNING

!define MUI_WELCOMEPAGE_TITLE "${APP} ${VERSION}"
!define MUI_WELCOMEPAGE_TEXT "This installs ${APP} ${VERSION}.$\r$\n$\r$\nDuring the installation ${APP} also downloads its media tools: FFmpeg, ffprobe, yt-dlp and the mpv player library, a few hundred MB. Please keep the internet connected; this can take several minutes.$\r$\n$\r$\nNo administrator rights are needed: ${APP} is installed for you only."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${STAGE}/LICENSE.txt"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\cliptera.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Start ${APP}"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

; Cliptera updating itself (`setup.exe /S /UPDATE`, started by Cliptera as it
; closes): wait for it to close and keep the user's choices. With /RESTART
; (Restart to update) the new Cliptera starts afterwards.
Var Updating
Var Restarting

Function .onInit
  StrCpy $Updating 0
  StrCpy $Restarting 0
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/UPDATE" $R1
  ${IfNot} ${Errors}
    StrCpy $Updating 1
  ${EndIf}
  ClearErrors
  ${GetOptions} $R0 "/RESTART" $R1
  ${IfNot} ${Errors}
    StrCpy $Restarting 1
  ${EndIf}
FunctionEnd

; Waits up to two minutes until cliptera.exe can be replaced.
Function WaitForCliptera
  ${IfNot} ${FileExists} "$INSTDIR\cliptera.exe"
    Return
  ${EndIf}
  StrCpy $R2 0
  ${Do}
    ClearErrors
    FileOpen $R3 "$INSTDIR\cliptera.exe" a
    ${IfNot} ${Errors}
      FileClose $R3
      Return
    ${EndIf}
    IntOp $R2 $R2 + 1
    ${If} $R2 >= 120
      DetailPrint "Cliptera is still running; trying anyway."
      Return
    ${EndIf}
    Sleep 1000
  ${Loop}
FunctionEnd

Function .onInstSuccess
  ${If} $Restarting == 1
    Exec '"$INSTDIR\cliptera.exe"'
  ${EndIf}
FunctionEnd

; Video types for which Cliptera is offered under "Open with". Nothing
; becomes the default program for them.
!macro VideoTypes MACRO
  !insertmacro ${MACRO} ".mp4"
  !insertmacro ${MACRO} ".m4v"
  !insertmacro ${MACRO} ".mkv"
  !insertmacro ${MACRO} ".webm"
  !insertmacro ${MACRO} ".mov"
  !insertmacro ${MACRO} ".avi"
  !insertmacro ${MACRO} ".ts"
  !insertmacro ${MACRO} ".flv"
  !insertmacro ${MACRO} ".wmv"
!macroend
!macro OfferFor EXTENSION
  WriteRegStr HKCU "${APPLICATION_KEY}\SupportedTypes" "${EXTENSION}" ""
  WriteRegStr HKCU "Software\Classes\${EXTENSION}\OpenWithList\cliptera.exe" "" ""
!macroend
!macro OfferNoLongerFor EXTENSION
  DeleteRegKey HKCU "Software\Classes\${EXTENSION}\OpenWithList\cliptera.exe"
!macroend

Section "${APP}" SecApp
  SectionIn RO
  ${If} $Updating == 1
    Call WaitForCliptera
  ${EndIf}
  SetOutPath "$INSTDIR"
  File "/oname=cliptera.exe" "${EXE}"
  File "/oname=LICENSE.txt" "${STAGE}/LICENSE.txt"
  File "/oname=THIRD-PARTY-LICENSES.txt" "${STAGE}/THIRD-PARTY-LICENSES.txt"
  ; A notes file that versions before 0.1.0 installed here.
  Delete "$INSTDIR\BETA-NOTES.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\cliptera.exe"

  ; Settings > Apps lists it, with its icon and version.
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "${APP}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\cliptera.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" $0

  ; "Open with" > Cliptera for videos: `cliptera FILE` opens the file.
  WriteRegStr HKCU "${APPLICATION_KEY}" "FriendlyAppName" "${APP}"
  WriteRegStr HKCU "${APPLICATION_KEY}\DefaultIcon" "" "$INSTDIR\cliptera.exe,0"
  WriteRegStr HKCU "${APPLICATION_KEY}\shell\open\command" "" '"$INSTDIR\cliptera.exe" "%1"'
  !insertmacro VideoTypes OfferFor
  WriteRegStr HKCU "${PROJECT_KEY}" "" "${APP} project"
  WriteRegStr HKCU "${PROJECT_KEY}\DefaultIcon" "" "$INSTDIR\cliptera.exe,0"
  WriteRegStr HKCU "${PROJECT_KEY}\shell\open\command" "" '"$INSTDIR\cliptera.exe" "%1"'
  WriteRegStr HKCU "${PROJECT_EXTENSION_KEY}" "" "Cliptera.Project"
  ; SHCNE_ASSOCCHANGED: Explorer reads the file types again.
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

Section "Desktop shortcut" SecDesktop
  ; An update keeps the choice made when Cliptera was installed.
  ${If} $Updating == 1
  ${AndIfNot} ${FileExists} "$DESKTOP\${APP}.lnk"
    Return
  ${EndIf}
  CreateShortcut "$DESKTOP\${APP}.lnk" "$INSTDIR\cliptera.exe"
SectionEnd

; Always runs, after the program is in place.
Section "-Media tools" SecTools
  DetailPrint "Installing the media tools: FFmpeg, ffprobe, yt-dlp and mpv."
  DetailPrint "This downloads a few hundred MB and can take several minutes..."
  nsExec::ExecToLog '"$INSTDIR\cliptera.exe" --prepare-tools'
  Pop $0
  ${If} $0 == "0"
    DetailPrint "The media tools are ready."
  ${Else}
    DetailPrint "The media tools could not be installed now (result: $0)."
    MessageBox MB_OK|MB_ICONEXCLAMATION "${APP} couldn't download its media tools now. Is the internet connected?$\r$\n$\r$\nThe installation is complete: ${APP} tries again the first time it starts." /SD IDOK
  ${EndIf}
SectionEnd

LangString DESC_App ${LANG_ENGLISH} "The ${APP} program, its Start menu entry, $\"Open with$\" for videos and saved projects."
LangString DESC_Desktop ${LANG_ENGLISH} "A shortcut to ${APP} on the desktop."
!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecApp} $(DESC_App)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} $(DESC_Desktop)
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  Delete "$INSTDIR\cliptera.exe"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\THIRD-PARTY-LICENSES.txt"
  Delete "$INSTDIR\uninstall.exe"
  ; Only if nothing else was put there.
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APP}.lnk"
  Delete "$DESKTOP\${APP}.lnk"

  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegKey HKCU "${APPLICATION_KEY}"
  !insertmacro VideoTypes OfferNoLongerFor
  DeleteRegKey HKCU "${PROJECT_KEY}"
  DeleteRegKey HKCU "${PROJECT_EXTENSION_KEY}"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'

  ; The tools are large but shared by every later install: kept unless asked.
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Also delete ${APP}'s downloaded media tools (about 1-2 GB)?$\r$\n$\r$\nYour videos and settings are kept either way." /SD IDNO IDNO keep_tools
    RMDir /r "${TOOLS}"
    RMDir "$LOCALAPPDATA\Cliptera\Cliptera\data"
  keep_tools:
SectionEnd
