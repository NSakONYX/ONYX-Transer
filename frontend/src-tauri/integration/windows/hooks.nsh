; “Send with ONYX” in the context menu of Windows Explorer.
;
; The installer runs for the current user, so SHCTX is HKEY_CURRENT_USER and no
; administrator rights are needed. Explorer starts one process for every selected item,
; and the first process collects the paths. “Player” raises the limit of the selection.
; Explorer replaces %1 itself. No shell reads the command.

!macro ONYX_ADD_SEND_VERB CLASS
  WriteRegStr SHCTX "Software\Classes\${CLASS}\shell\ONYXTransfer.Send" "" "Send with ONYX"
  WriteRegStr SHCTX "Software\Classes\${CLASS}\shell\ONYXTransfer.Send" "Icon" "$INSTDIR\${MAINBINARYNAME}.exe,0"
  WriteRegStr SHCTX "Software\Classes\${CLASS}\shell\ONYXTransfer.Send" "MultiSelectModel" "Player"
  WriteRegStr SHCTX "Software\Classes\${CLASS}\shell\ONYXTransfer.Send\command" "" '"$INSTDIR\${MAINBINARYNAME}.exe" --send "%1"'
!macroend

!macro ONYX_REMOVE_SEND_VERB CLASS
  DeleteRegKey SHCTX "Software\Classes\${CLASS}\shell\ONYXTransfer.Send"
!macroend

; SHCNE_ASSOCCHANGED makes open Explorer windows read the menu again.
!macro ONYX_REFRESH_EXPLORER
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro ONYX_ADD_SEND_VERB "*"
  !insertmacro ONYX_ADD_SEND_VERB "Directory"
  !insertmacro ONYX_REFRESH_EXPLORER
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  !insertmacro ONYX_REMOVE_SEND_VERB "*"
  !insertmacro ONYX_REMOVE_SEND_VERB "Directory"
  !insertmacro ONYX_REFRESH_EXPLORER
!macroend
