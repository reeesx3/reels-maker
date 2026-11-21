# Reels Maker

Десктоп-программа для Windows: из горизонтального видео делает вертикальные ролики 9:16 с субтитрами.

Стек: Tauri 2 (Rust) + React + TypeScript + Vite + Tailwind, состояние — Zustand.

## Требования к машине разработчика

- Windows 10/11 x64.
- Node.js 20+ и Rust (stable, MSVC-тулчейн).
- Visual Studio Build Tools 2022 с нагрузкой «Разработка классических приложений на C++»
  (MSVC, Windows SDK, компонент «C++ CMake tools for Windows»):
  <https://visualstudio.microsoft.com/visual-cpp-build-tools/>.
- Git.
- [Vulkan SDK](https://vulkan.lunarg.com/sdk/home#windows): нужен только для сборки whisper.cpp.
  Установщик выставляет переменную `VULKAN_SDK`; после установки перезапустите терминал.

## Подготовка бинарников

ffmpeg/ffprobe и whisper.cpp в git не лежат. Перед первым запуском выполните из корня проекта:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\fetch-ffmpeg.ps1
```

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-whisper.ps1
```

- `fetch-ffmpeg.ps1` скачивает закреплённую сборку FFmpeg (BtbN, GPL, shared), проверяет SHA256
  и кладёт `ffmpeg.exe`, `ffprobe.exe` и их DLL в `src-tauri/binaries/ffmpeg/`.
- `build-whisper.ps1` проверяет инструменты, клонирует whisper.cpp по тегу, применяет наши
  патчи из `scripts/patches/`, собирает его (Vulkan + CPU) и кладёт `whisper-cli.exe` и DLL в
  `src-tauri/binaries/whisper/`. Затем встраивает в `whisper-cli.exe` манифест
  `activeCodePage=UTF-8` (без него пути с кириллицей ломают загрузку модели) и скачивает модель
  Silero VAD (`ggml-silero-v6.2.0.bin`, проверка SHA256). Первая сборка занимает 5–15 минут.
  Если бинарники уже собраны и нужны только последние два шага — `build-whisper.ps1 -NoBuild`.

Версии, ссылки и хэши — в [`src-tauri/binaries/VERSIONS.md`](src-tauri/binaries/VERSIONS.md).

Без бинарников приложение запускается, но всё, что вызывает ffmpeg или whisper, сообщит, какой
скрипт нужно запустить. `npm run tauri build` без бинарников не соберётся
(проверка `scripts/verify-binaries.mjs`).

### Почему статический CRT и без OpenMP у whisper.cpp

Установщик не ставит VC++ Redistributable (Tauri и сам линкует CRT статически). Обычная сборка
whisper.cpp зависит от него дважды:

- `vcruntime140*.dll` / `msvcp140*.dll` — убираем статическим CRT
  (`-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded`);
- `vcomp140.dll` (OpenMP от MSVC) — статической версии нет, поэтому `-DGGML_OPENMP=OFF`:
  ggml переключается на собственный пул потоков. Скорость на CPU сверим на этапе 12; если
  OpenMP окажется заметно быстрее, можно положить `vcomp140.dll` рядом с `whisper-cli.exe`
  (Microsoft разрешает такое размещение redistributable-файлов).

Скрипт проверяет через `dumpbin /dependents`, что ни одна DLL не зависит от
`vcruntime`/`msvcp`/`vcomp`/`concrt`. Сборка FFmpeg от BtbN сделана MinGW и тоже не требует
VC++ Redistributable.

Папка сборки whisper.cpp — `%LOCALAPPDATA%\rmb\wh-<тег>`: вложенный проект `vulkan-shaders-gen`
создаёт очень глубокие пути, и внутри репозитория MSBuild упирается в лимит 260 символов
(`error FTK1011`).

`vulkan-1.dll` мы не поставляем: её устанавливает видеодрайвер. Если её нет, whisper.cpp
работает на CPU.

## Модели распознавания речи

Модели whisper в установщик не входят. При первой задаче этап «Распознавание речи» скачивает
модель, подходящую компьютеру (`large-v3-turbo-q5_0` при дискретной видеокарте с Vulkan и
VRAM ≥ 3 ГБ, иначе `small` или `base`), с прогрессом на экране обработки. Источники —
huggingface.co, затем зеркало hf-mirror.com; ревизия репозитория, размеры и SHA256 закреплены
в `src-tauri/src/models/mod.rs`. Отмена не удаляет недокачанное: следующая попытка продолжит с
того же места.

Модели лежат в `%LOCALAPPDATA%\com.reeesx3.reelsmaker\models\` и общие для всех задач.

Без интернета: на экране ошибки нажмите «Указать файл модели…» и выберите файл, скачанный
вручную (например, `ggml-small.bin` из <https://huggingface.co/ggerganov/whisper.cpp>).
Размер и SHA256 проверяются, файл копируется в папку моделей; чужой файл будет отклонён.
В dev-сборке модели можно скачать, удалить или указать вручную в dev-панели.

## Разработка

```powershell
npm install
```

```powershell
npm run tauri dev
```

Проверки (TypeScript, ESLint, Prettier, rustfmt, clippy):

```powershell
npm run check
```

### Тесты

Юнит-тесты Rust (без внешних программ):

```powershell
cargo test --manifest-path src-tauri/Cargo.toml
```

Интеграционные тесты с настоящими ffmpeg/ffprobe/whisper-cli (нужны подготовленные бинарники,
помечены `#[ignore]`):

```powershell
cargo test --manifest-path src-tauri/Cargo.toml -- --ignored --test-threads=1
```

Тесты транскрипции берут модель из папки моделей приложения (по умолчанию `base`, другая —
`REELS_TEST_MODEL=<id>`; если её нет, тест её скачает) и эталон таймкодов, который создаёт

```powershell
powershell -ExecutionPolicy Bypass -File scripts\make-tts-fixture.ps1
```

Скрипт синтезирует речь средствами Windows (`System.Speech`) с точным временем каждого слова:
EN всегда, RU — если установлен русский голос. Результат — `src-tauri/target/tts-fixture/<язык>/`
(`fixture.wav`, `truth.json`), в git не попадает; другую папку можно задать в
`REELS_TTS_FIXTURE_DIR`. Тест сравнивает таймкоды слов с эталоном: медиана расхождения ≤ 0,10 с,
90-й перцентиль ≤ 0,20 с.

Синхронность на реальном видео: в dev-сборке на экране обработки нажмите «Экспорт SRT по словам»
и откройте `transcript.words.srt` из папки задачи вместе с видео в mpv или VLC. Видео для ручной
проверки можно положить в `test-videos/` (папка в `.gitignore`).

### Отладка определения железа

- `REELS_HW_FORCE_CPU=1` (только debug-сборка): GPU и аппаратные энкодеры считаются
  недоступными, кэш `hw.json` не используется.

### Отладка распознавания речи

- `REELS_WHISPER_MODEL=<id>` — модель вместо рекомендованной (`large-v3-turbo-q5_0`, `small`, `base`).
- `REELS_WHISPER_GPU=1` (только debug) — распознавать на первой GPU Vulkan, даже встроенной.
- `REELS_WHISPER_BREAK_GPU=1` (только debug) — заведомо неверное устройство Vulkan: проверка
  отката на процессор (задача должна дойти до конца с `backend: "cpu"`).
- `REELS_MODEL_BASE_URLS=<url1>,<url2>` (только debug) — свои источники моделей, например
  недоступный адрес для проверки работы без интернета.
- Сбой видеокарты запоминается в `%APPDATA%\com.reeesx3.reelsmaker\whisper-gpu.json`;
  сбросить — «Перепроверить GPU» в dev-панели или удалить файл.
- Подробности каждого запуска (модель, бэкенд, устройство, язык, время, RTF, удалённые фильтром
  фразы) — в `job.log` папки задачи.
- Проверка на машине без GPU: [Windows Sandbox](https://learn.microsoft.com/windows/security/application-security/application-isolation/windows-sandbox/)
  через `scripts/sandbox-nogpu.ps1`: vGPU выключен, остаётся только Microsoft Basic Render
  Driver. Скрипт монтирует в песочницу папку с собранным установщиком
  (`src-tauri/target/release/bundle/nsis/`).

## Сборка установщика

```powershell
npm run tauri build
```

Результат: `src-tauri/target/release/bundle/nsis/Reels Maker_<версия>_x64-setup.exe`.
