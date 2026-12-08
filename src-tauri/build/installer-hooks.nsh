; Lumen Tunnel service (src/platform/service.rs).
; Lumen installs it on its first TUN connection or kill switch change; it runs a
; copy of Lumen from Program Files. Uninstalling Lumen removes it together with
; the kill switch filters, which only the service installs. An update keeps
; both: the next connection refreshes the copy.
; The service of this build removes the filters first, without a prompt: they
; must not outlive Lumen when the administrator prompt below is declined.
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
