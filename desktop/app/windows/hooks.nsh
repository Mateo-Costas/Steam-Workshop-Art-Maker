; WorkshopArt keeps its settings and the tools it downloads next to the
; executable (config.json and SteamWorkshopAppData\, as the Python build did),
; where the stock uninstaller does not look. Remove them with the rest of the
; app data when the user ticks "Delete the application data" (or passes
; /DELETEAPPDATA), never during an update.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    Delete "$INSTDIR\config.json"
    RMDir /r "$INSTDIR\SteamWorkshopAppData"
    RMDir "$INSTDIR"
  ${EndIf}
!macroend
