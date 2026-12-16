; Uninstall removes "Start with the computer" (desktop/main.ts LOGIN.name). Not on an update: electron-builder runs the old
; uninstaller then, and the setting must survive it.
!macro customUnInstall
  ${ifNot} ${isUpdated}
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Ping Floyd"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "Ping Floyd"
  ${endIf}
!macroend
