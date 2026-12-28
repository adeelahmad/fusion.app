; Fusion's installer closes the fusion.exe it is about to replace or take away (the web app, the API and the watcher:
; Windows keeps a running program's file locked). Only the copy in this folder: no other Fusion is touched.
!macro NSIS_HOOK_PREINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\fusion.exe" "Fusion"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\fusion.exe" "Fusion"
!macroend

; Your home (recordings' catalogue, settings, models) is in %USERPROFILE%\.config\fusion and stays.
