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
  nsExec::Exec '"$WINDIR\sysnative\sc.exe" stop rhyper'
  Pop $R0
  StrCpy $R1 0
  rhyper_wait_stop:
    nsExec::ExecToStack '"$WINDIR\sysnative\sc.exe" query rhyper'
    Pop $R0
    Pop $R2
    StrCmp $R0 "0" +2
    Goto rhyper_stopped
    StrCpy $R3 0
    rhyper_find_stopped:
      StrCpy $R4 $R2 7 $R3
      StrCmp $R4 "" rhyper_not_stopped
      StrCmp $R4 "STOPPED" rhyper_stopped
      IntOp $R3 $R3 + 1
      Goto rhyper_find_stopped
    rhyper_not_stopped:
      IntOp $R1 $R1 + 1
      IntCmp $R1 10 rhyper_stopped rhyper_sleep rhyper_stopped
    rhyper_sleep:
      Sleep 1000
      Goto rhyper_wait_stop
  rhyper_stopped:
  !insertmacro RHYPER_SET_ASIDE d rhyperd.exe
  !insertmacro RHYPER_SET_ASIDE v openvmm.exe
!macroend

!macro NSIS_HOOK_POSTINSTALL
  nsExec::ExecToLog '"$WINDIR\sysnative\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -File "$INSTDIR\service.ps1" -InstallDir "$INSTDIR"'
  ; the status as a string: nsExec pushes "error" or "timeout" too. Without this a failed service setup ended as a successful install
  Pop $R0
  StrCmp $R0 "0" +2
  Abort "rhyper service setup failed ($R0): see the log above (service.ps1)"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::ExecToLog '"$WINDIR\sysnative\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -File "$INSTDIR\service.ps1" -InstallDir "$INSTDIR" -Uninstall'
  Pop $R0
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; files still in use by running VMs stay; the store (RHYPER_HOME) and %ProgramData%\rhyper are never touched
  Delete "$INSTDIR\*.old*"
  RMDir "$INSTDIR"
!macroend
