!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    Push $R9
    ClearErrors
    ReadRegStr $R9 HKLM "SYSTEM\CurrentControlSet\Services\LumenTunnel" "ImagePath"
    ${IfNot} ${Errors}
      ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --lumen-clear-kill-switch'
      ExecShellWait "runas" "$INSTDIR\${MAINBINARYNAME}.exe" "--lumen-uninstall-service" SW_HIDE
    ${EndIf}
    Pop $R9
  ${EndIf}
!macroend
