# Изменения / Changelog

Формат — [Keep a Changelog](https://keepachangelog.com/ru/1.1.0/), версии — [SemVer](https://semver.org/lang/ru/)
(до v1.0.0 — `0.y.z`). У каждой версии два подраздела: «Что нового» (RU) и «What's new» (EN).
Из них собираются текст релиза и заметки в окне обновления программы (`latest.json` → `notes`):
программа показывает подраздел на языке интерфейса. Пишите коротко, по пункту на изменение,
без HTML.

## [0.11.1] — 2026-11-30

### Что нового

- Версия программы видна в нижней строке главного экрана — сразу понятно, что обновление встало.

### What's new

- The app version is shown in the bottom line of the main screen, so you can see the update was installed.

## [0.11.0] — 2026-11-30

### Что нового

- Первый публичный выпуск: установщик для Windows 10/11 x64 на странице релизов GitHub.
- Программа сама проверяет обновления при запуске и предлагает поставить новую версию; проверку можно выключить в «Настройки → Обновления».
- Установщик на русском или английском — по языку Windows.
- Ролики 9:16 из длинного видео: распознавание речи на компьютере (Vulkan или процессор) или в облаке («Турбо»), выбор моментов с AI (Gemini, Groq) или без него, субтитры трёх стилей, слежение за лицом, правка клипов.
- Распознавание на видеокарте не тормозит на компьютерах с двумя ядрами процессора.

### What's new

- First public release: a Windows 10/11 x64 installer on the GitHub releases page.
- The app checks for updates at startup and offers to install a new version; turn it off in Settings → Updates.
- The installer speaks Russian or English, following the Windows language.
- 9:16 clips from a long video: speech recognition on your computer (Vulkan or CPU) or in the cloud (Turbo), AI highlight picking (Gemini, Groq) or without AI, three subtitle styles, face tracking, clip editing.
- GPU transcription no longer stalls on dual-core computers.
