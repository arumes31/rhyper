; rhyper installer hooks: the "rhyper" service runs rhyperd from $INSTDIR.
; An upgrade stops only the service: VMs keep running, their openvmm.exe (and rhyperd.exe) are renamed aside
; so the new files can be copied in; the new daemon adopts the running VMs.

!macro RHYPER_SET_ASIDE ID FILE
  StrCpy $R0 0
  rhyper_aside_${ID}:
    IntOp $R0 $R0 + 1
    Delete "$INSTDIR\${FILE}.old$R0"
    IfFileExists "$INSTDIR\${FILE}.old$R0" rhyper_aside_${ID}
  Rename "$INSTDIR\${FILE}" "$INSTDIR\${FILE}.old$R0"
!macroend

!macro NSIS_HOOK_PREINSTALL
  nsExec::Exec 'sc.exe stop rhyper'
  Sleep 2000
  !insertmacro RHYPER_SET_ASIDE d rhyperd.exe
  !insertmacro RHYPER_SET_ASIDE v openvmm.exe
!macroend

!macro NSIS_HOOK_POSTINSTALL
  nsExec::ExecToLog '$WINDIR\sysnative\WindowsPowerShell\v1.0\powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$INSTDIR\service.ps1" -InstallDir "$INSTDIR"'
  ; the status as a string: nsExec pushes "error" or "timeout" too. Without this a failed service setup ended as a successful install
  Pop $R0
  StrCmp $R0 "0" +2
  Abort "rhyper service setup failed ($R0): see the log above (service.ps1)"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::ExecToLog '$WINDIR\sysnative\WindowsPowerShell\v1.0\powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$INSTDIR\service.ps1" -InstallDir "$INSTDIR" -Uninstall'
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; files still in use by running VMs stay; the store (RHYPER_HOME) and %ProgramData%\rhyper are never touched
  Delete "$INSTDIR\*.old*"
  RMDir "$INSTDIR"
!macroend
