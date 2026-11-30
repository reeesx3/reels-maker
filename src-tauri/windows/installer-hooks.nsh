; Хуки установщика NSIS (этап 11), подключаются через bundle.windows.nsis.installerHooks.
;
; Деинсталлятор Tauri удаляет %APPDATA%\com.reeesx3.reelsmaker (настройки) и
; %LOCALAPPDATA%\com.reeesx3.reelsmaker (модели, задачи) только при отмеченной галочке
; «Удалить данные приложения» и никогда — при обновлении (/UPDATE). При той же галочке
; удаляем и ключи AI из Диспетчера учётных данных Windows (служба ReelsMaker). Готовые
; ролики в папке роликов (по умолчанию «Видео\Reels Maker») не трогаются никогда.

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    nsExec::Exec 'cmdkey /delete:ReelsMaker:gemini_api_key'
    Pop $0
    nsExec::Exec 'cmdkey /delete:ReelsMaker:groq_api_key'
    Pop $0
  ${EndIf}
!macroend
