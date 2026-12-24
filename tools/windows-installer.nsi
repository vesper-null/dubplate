; dubplate's Windows installer (dubplate-windows-setup.exe): for this user only, so no administrator,
; in %LOCALAPPDATA%\Programs\dubplate, with a Start-menu entry and an entry in Settings → Apps.
; That folder is the user's own, so dubplate's updater (src/update.rs) can replace the program
; there as it does a downloaded copy, and update::note_installed keeps the version Settings → Apps
; shows in step. Settings, sets and stick backups are elsewhere (%APPDATA%\dubplate and
; %LOCALAPPDATA%\dubplate) and are never removed.
;
; Built by tools/build-windows.sh (makensis in Docker, on Linux):
;   makensis -DVERSION=1.0.0-rc.3 -DNUMVERSION=1.0.0.0 -DEXE=dubplate.exe -DICON=dubplate.ico \
;            -DOUT=dubplate-setup.exe tools/windows-installer.nsi
; Tested under Wine by tests/setup_wine.py (build-windows.sh --test).

; 64-bit, like dubplate itself (and Wine in the test image runs only 64-bit programs)
Target amd64-unicode
ManifestDPIAware true
RequestExecutionLevel user
SetCompressor /SOLID lzma

!include MUI2.nsh
!include FileFunc.nsh

!define UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\dubplate"

Name "dubplate"
OutFile "${OUT}"
; no folder choice: it must be a folder this user can write to, or updates stop working
InstallDir "$LOCALAPPDATA\Programs\dubplate"
BrandingText "dubplate ${VERSION}"
ShowInstDetails nevershow
ShowUninstDetails nevershow

VIProductVersion "${NUMVERSION}"
VIAddVersionKey "ProductName" "dubplate"
VIAddVersionKey "FileDescription" "dubplate setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "CompanyName" "vesper-null"
VIAddVersionKey "LegalCopyright" "AGPL-3.0-or-later"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_ABORTWARNING

!define MUI_WELCOMEPAGE_TITLE "dubplate ${VERSION}"
!define MUI_WELCOMEPAGE_TEXT "This puts dubplate on this computer for you, with an entry in the Start menu. It doesn't need an administrator.$\r$\n$\r$\nIt goes in $INSTDIR. If you have dubplate already, it's replaced by this version; your settings, sets and stick backups are kept.$\r$\n$\r$\ndubplate updates itself from its own page, so you only run this once.$\r$\n$\r$\nIf dubplate is open, close its window first."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES

!define MUI_FINISHPAGE_TITLE "dubplate is installed"
!define MUI_FINISHPAGE_TEXT "Start it from the Start menu: it opens in your web browser, with a small window beside it. Keep that window open while you use dubplate; closing it stops the program."
!define MUI_FINISHPAGE_RUN "$INSTDIR\dubplate.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Start dubplate now"
; (the "show readme" box, used for a desktop shortcut)
!define MUI_FINISHPAGE_SHOWREADME ""
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Put dubplate on the desktop too"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION DesktopShortcut
!insertmacro MUI_PAGE_FINISH

!define MUI_UNCONFIRMPAGE_TEXT_TOP "dubplate will be removed from this computer. Your settings, sets and stick backups stay, so installing it again carries on where you left off."
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

; A running dubplate.exe can't be replaced or removed: ask for its window to be closed first.
; (Silent runs, /S, give up at once with error level 2.)
!macro CLOSED_FIRST un
Function ${un}ClosedFirst
    retry:
    IfFileExists "$INSTDIR\dubplate.exe" 0 done
    ClearErrors
    FileOpen $0 "$INSTDIR\dubplate.exe" a
    IfErrors 0 closed
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "dubplate is running.$\r$\n$\r$\nClose its window (that stops it), then click Retry." /SD IDCANCEL IDRETRY retry
    SetErrorLevel 2
    DetailPrint "dubplate is running: nothing was changed."
    Abort
    closed:
    FileClose $0
    done:
FunctionEnd
!macroend
!insertmacro CLOSED_FIRST ""
!insertmacro CLOSED_FIRST "un."

Section
    Call ClosedFirst
    SetOutPath "$INSTDIR"
    File "/oname=dubplate.exe" "${EXE}"
    WriteUninstaller "$INSTDIR\uninstall.exe"
    CreateShortcut "$SMPROGRAMS\dubplate.lnk" "$INSTDIR\dubplate.exe" "" "$INSTDIR\dubplate.exe" 0

    WriteRegStr HKCU "${UNINST}" "DisplayName" "dubplate"
    WriteRegStr HKCU "${UNINST}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${UNINST}" "Publisher" "vesper-null"
    WriteRegStr HKCU "${UNINST}" "DisplayIcon" "$INSTDIR\dubplate.exe,0"
    WriteRegStr HKCU "${UNINST}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${UNINST}" "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegStr HKCU "${UNINST}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
    WriteRegStr HKCU "${UNINST}" "URLInfoAbout" "https://github.com/vesper-null/dubplate"
    WriteRegStr HKCU "${UNINST}" "HelpLink" "https://vesper-null.github.io/dubplate/"
    WriteRegDWORD HKCU "${UNINST}" "NoModify" 1
    WriteRegDWORD HKCU "${UNINST}" "NoRepair" 1
    ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
    WriteRegDWORD HKCU "${UNINST}" "EstimatedSize" $0
SectionEnd

Function DesktopShortcut
    CreateShortcut "$DESKTOP\dubplate.lnk" "$INSTDIR\dubplate.exe" "" "$INSTDIR\dubplate.exe" 0
FunctionEnd

Section "Uninstall"
    Call un.ClosedFirst
    Delete "$INSTDIR\dubplate.exe"
    ; what an update can leave beside the program (self_replace's copies, the updater's write test)
    Delete "$INSTDIR\*.__relocated__.exe"
    Delete "$INSTDIR\*.__selfdelete__.exe"
    Delete "$INSTDIR\*.__temp__.exe"
    Delete "$INSTDIR\.dubplate-write-test-*"
    Delete "$INSTDIR\uninstall.exe"
    RMDir "$INSTDIR"
    Delete "$SMPROGRAMS\dubplate.lnk"
    Delete "$DESKTOP\dubplate.lnk"
    DeleteRegKey HKCU "${UNINST}"
SectionEnd
