; Cmdr's additions to Tauri's NSIS installer (`bundle.windows.nsis.installerHooks` in
; `tauri.windows.conf.json`). Why each line: `src/shell_open/DETAILS.md` § "The Explorer verb".
;
; "Open in Cmdr" on a folder, a drive, and a folder's background in Explorer's right-click
; menu. Per-user (`SHCTX` is HKCU in this `currentUser` install), written on every install and
; update, removed on uninstall. Each runs `Cmdr.exe --open "<folder>"`, which hands the folder
; to the running Cmdr (`src/shell_open/`). On Windows 11 they sit under "Show more options".

!define CMDR_VERB_KEY_DIR "Software\Classes\Directory\shell\Cmdr.OpenInCmdr"
!define CMDR_VERB_KEY_BACKGROUND "Software\Classes\Directory\Background\shell\Cmdr.OpenInCmdr"
!define CMDR_VERB_KEY_DRIVE "Software\Classes\Drive\shell\Cmdr.OpenInCmdr"

!macro CMDR_WRITE_VERB KEY
  WriteRegStr SHCTX "${KEY}" "" "Open in Cmdr"
  WriteRegStr SHCTX "${KEY}" "Icon" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0"
  ; `%V` is the folder for all three (the background's own folder, a drive's root).
  WriteRegStr SHCTX "${KEY}\command" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" --open $\"%V$\""
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro CMDR_WRITE_VERB "${CMDR_VERB_KEY_DIR}"
  !insertmacro CMDR_WRITE_VERB "${CMDR_VERB_KEY_BACKGROUND}"
  !insertmacro CMDR_WRITE_VERB "${CMDR_VERB_KEY_DRIVE}"
  ; SHCNE_ASSOCCHANGED, so a running Explorer drops its cached menus.
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; An update runs the uninstaller with /UPDATE and installs right after: keep the verbs then,
  ; so Explorer never loses them mid-update.
  ${If} $UpdateMode <> 1
    DeleteRegKey SHCTX "${CMDR_VERB_KEY_DIR}"
    DeleteRegKey SHCTX "${CMDR_VERB_KEY_BACKGROUND}"
    DeleteRegKey SHCTX "${CMDR_VERB_KEY_DRIVE}"
    System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
  ${EndIf}
!macroend
