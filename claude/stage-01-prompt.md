Этап 01 — Sidecar-бинарники и железо. Контекст: claude/project-context.md, claude/architecture.md, claude/implementation-plan.md (раздел «1»). Делаем только этот этап.

## Где мы сейчас

- Репозиторий: `C:\Users\reeesx3\Documents\reels-maker`. Этап 0 сделан в ветке `stage-00-skeleton` (Tauri 2 + React 19 + TS + Vite 8 + Tailwind 4 + Zustand, ESLint/Prettier/clippy, `npm run check`).
- Сначала: убедись, что `npm run check` и `npm run tauri dev` проходят. Затем слей `stage-00-skeleton` в `main` и создай от `main` ветку `stage-01-sidecars`. Если что-то не проходит, остановись и спроси меня.
- `src-tauri/src/hw.rs` пока отдаёт только `os` и `arch`. `get_hw_info` синхронная. `src-tauri/binaries/` пустая. Все остальные команды — заглушки `not implemented`.
- Фронтенд вызывает Tauri только через `src/lib/ipc.ts`: это правило проверяет ESLint, тип `HwInfo` описан там же.

## Принятые решения (согласовано, не пересматривать)

1. **ffmpeg/ffprobe:** shared-сборка GPL от BtbN (ветка n8.1, win64-gpl-shared), кладём в установщик. Не latest: закрепить конкретный датированный autobuild-тег и SHA256 архива. В сборке должны быть libass, libx264, h264_nvenc, h264_qsv, h264_amf. Ожидаемый установщик — ~60–80 МБ.
2. **whisper.cpp:** собираем сами из тега `v1.9.5` (если вышел новее, сначала спроси меня), одна сборка Vulkan + CPU. **CUDA не берём**: её DLL весят сотни МБ, а Vulkan покрывает NVIDIA/AMD/Intel. Флаги: `-DGGML_VULKAN=ON -DGGML_BACKEND_DL=ON -DGGML_CPU_ALL_VARIANTS=ON -DGGML_NATIVE=OFF -DBUILD_SHARED_LIBS=ON`. Бэкенд выбирается при запуске: нет Vulkan-драйвера — работает CPU. `vulkan-1.dll` **не** поставляем, её даёт драйвер.
3. **Тестовое железо:** NVIDIA + Intel (встроенная/Arc). Машины без GPU нет. Режим «без GPU» проверяем двумя путями: (а) переменная окружения `REELS_HW_FORCE_CPU=1` (только отладка) — GPU и аппаратные энкодеры считаются недоступными; (б) Windows Sandbox (в ней только Microsoft Basic Render Driver), если Windows Pro.
4. **Демонстрация:** dev-панель (только в debug) + окно «О программе» (во всех сборках).

## Что сделать

### 1. Получение и сборка бинарников (в git не коммитим)

- `scripts/fetch-ffmpeg.ps1`: скачать закреплённый архив BtbN, проверить SHA256, распаковать нужное в `src-tauri/binaries/ffmpeg/`: `ffmpeg.exe`, `ffprobe.exe`, все DLL из `bin/`, `LICENSE.txt`. ffplay не берём.
- `scripts/build-whisper.ps1`: проверить, что есть VS Build Tools (MSVC), CMake, Git и Vulkan SDK (`%VULKAN_SDK%`). Если чего-то нет, вывести понятное сообщение со ссылкой на установку. Клонировать whisper.cpp по тегу, собрать с флагами выше, положить `whisper-cli.exe` и все `ggml*.dll` / `whisper.dll` в `src-tauri/binaries/whisper/`.
- Зависимость от VC++ Redistributable: проверить `dumpbin /dependents`. Если `vcruntime140*.dll` / `msvcp140*.dll` нужны, а установщик их не ставит, собрать со статическим CRT (`-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded`) и проверить, что всё работает. Решение записать в README.
- `src-tauri/binaries/**` добавить в `.gitignore`, кроме `.gitkeep`. В README добавить раздел «Подготовка бинарников» (2 команды) и требования к машине разработчика.
- Записать версии и хэши в `src-tauri/binaries/VERSIONS.md` (этот файл коммитим) — они пригодятся для CI на этапе 11.

### 2. Упаковка в Tauri

- Важно: `externalBin` (sidecar) переносит только сам `.exe`, без DLL. Предпочтительный вариант — каждая программа со своими DLL в отдельной подпапке ресурсов (`bin/ffmpeg/`, `bin/whisper/`) через `bundle.resources`, а путь строится от `app.path().resource_dir()`. Windows ищет DLL сначала в папке exe, поэтому подпапки не мешают друг другу. Если выберешь `externalBin` + DLL рядом с главным exe, докажи, что DLL находятся и в `tauri dev`, и в установленной NSIS-сборке.
- Это меняет структуру `src-tauri/binaries/` из project-context, так что обнови документ (см. «Документы»).

### 3. Запуск дочерних процессов — новый модуль `src-tauri/src/sidecar.rs`

- Разрешение пути к `ffmpeg` / `ffprobe` / `whisper-cli` и понятная ошибка, если файла нет (например «не найден ffmpeg — запустите scripts/fetch-ffmpeg.ps1»).
- Запуск через `std::process::Command` / `tokio::process` (tokio уже есть внутри Tauri): `CREATE_NO_WINDOW` (без мелькающих консолей), аргументы только массивом (никакой склейки в строку для shell), таймаут, захват stdout/stderr.
- Пути с кириллицей и пробелами обязательны (`C:\Users\Иван\Видео\мой ролик.mp4`) — покрыть тестом.
- `tauri-plugin-shell` не подключаем: фронтенду не нужен доступ к процессам. На этапе 2 сюда добавятся отмена (kill) и потоковый stdout — заложи для этого API, но не реализуй.

### 4. `hw.rs` и `get_hw_info`

Расширь `HwInfo` (serde camelCase) и зеркальный тип в `ipc.ts`:

- `os`, `osVersion` (номер сборки Windows), `arch`;
- `cpu { name, physicalCores, logicalCores }`, `ramTotalMb`, `ramAvailableMb`;
- `gpus: [{ name, vendor: "nvidia"|"amd"|"intel"|"other", dedicatedVramMb, integrated }]` — через DXGI (`EnumAdapters1`). WMI не используем: `AdapterRAM` упирается в 4 ГБ. Программный адаптер (Microsoft Basic Render Driver) пропускаем;
- `vulkanAvailable` — удаётся ли загрузить `vulkan-1.dll` (окончательная проверка работы whisper на GPU — на этапе 3);
- `ffmpeg { version, hasLibass, hasLibx264 }`, `whisper { version }` (или признак «бинарник найден»);
- `encoders: [{ name, ok, ms, error? }]` — пробное кодирование 30 кадров `-f lavfi -i color=black:s=1280x720:r=30 -frames:v 30 -c:v <enc> -f null -` с таймаутом ~10 с на каждый. Порядок: `h264_nvenc`, `h264_qsv`, `h264_amf`, `libx264`. Проверяем только кандидатов, под которые есть GPU соответствующего вендора, а `libx264` проверяем всегда;
- `bestEncoder` — первый рабочий по порядку выше (на гибридном ноутбуке NVIDIA + Intel это `h264_nvenc`);
- `recommendedModel` + `modelReason` — правила оформить таблицей констант, рядом комментарий, что откалибруем на этапе 12. Стартовые правила: дискретная GPU с Vulkan и VRAM ≥ 3 ГБ → `large-v3-turbo-q5_0`; иначе RAM ≥ 8 ГБ и ≥ 4 физических ядер → `small`; иначе `base`;
- `detectedAt`, `fromCache`.

Кэш и скорость:

- полное определение занимает секунды (из-за энкодеров), поэтому команда асинхронная и UI не блокирует;
- при старте приложения определение запускается в фоне, результат кладётся в `<appData>/hw.json`;
- ключ кэша: версия приложения + версия ffmpeg + список GPU и драйверов;
- контракт: `get_hw_info(refresh?: boolean)` — по умолчанию отдаёт кэш (или ждёт текущего определения), `refresh: true` перепроверяет.

`REELS_HW_FORCE_CPU=1` работает только в debug: `gpus: []`, `vulkanAvailable: false`, аппаратные энкодеры не проверяются.

### 5. ffprobe — `pipeline::probe`

- Функция `probe(path) -> SourceInfo` (`ffprobe -v error -print_format json -show_format -show_streams`), из неё на этапе 2 появится `source.json`. Поля: `durationSec`, `width`, `height`, `fps` (разбор дробей вида `30000/1001`), `rotation` (из displaymatrix side_data — вертикальные видео с телефона!), `displayWidth/Height` с учётом поворота, `videoCodec`, `pixFmt`, `bitrate`, `sizeBytes`, `hasAudio`, `audio { codec, sampleRate, channels }`.
- Понятные ошибки: файла нет, это не видео, нет видеопотока.
- Сам этап `probe` в задаче (запись `source.json`, `state.json`) — это этап 2, здесь не делаем.

### 6. IPC и UI

- Debug-команда `probe_file(path) -> SourceInfo` регистрируется только при `cfg(debug_assertions)`. В ipc.ts пометить её как dev-only.
- Dev-панель на экране Import (только при `import.meta.env.DEV`): карточка железа (GPU, лучший энкодер, рекомендуемая модель, таблица проверки энкодеров), кнопка «Перепроверить», а после drop — метаданные ffprobe.
- Окно или модалка «О программе» (во всех сборках): версия приложения, версии ffmpeg и whisper.cpp, лицензии. ffmpeg-сборка — GPL (точную версию GPL взять из `LICENSE.txt` архива), x264 — GPLv2+, whisper.cpp — MIT. Ссылки на исходники именно тех версий, что поставляются: тег FFmpeg и коммит/тег сборочных скриптов BtbN, тег whisper.cpp. Тексты лицензий положить в `src-tauri/resources/licenses/` и включить в установщик. Добавить фразу, что ffmpeg и whisper.cpp — отдельные программы, которые приложение запускает как внешние процессы.

### 7. Тесты

- Юнит-тесты: разбор ffprobe JSON (фикстуры: обычное видео, 29.97 fps, поворот 90°, без аудио), выбор модели по таблице, выбор `bestEncoder`, разбор версий.
- Интеграционные тесты с настоящими бинарниками — `#[ignore]`, запуск командой `cargo test -- --ignored` (описать в README).
- `npm run check` зелёный.

## Готово, когда

1. `npm run tauri dev`: dev-панель показывает корректный HwInfo на моей машине (NVIDIA + Intel). Проверка энкодеров: nvenc ок, qsv ок или с понятной ошибкой, libx264 ок; `bestEncoder = h264_nvenc`.
2. С `REELS_HW_FORCE_CPU=1`: `bestEncoder = libx264`, модель `small` или `base`. Если доступна Windows Sandbox — проверено и там на установленной сборке.
3. Перетащил видео (в том числе с кириллицей в пути) — метаданные ffprobe видны, длительность и fps совпадают с MediaInfo / свойствами файла.
4. `npm run tauri build` собирает NSIS-установщик. После установки «О программе» показывает версии и лицензии, ffmpeg/whisper-cli находятся и запускаются без консольных окон. Размер установщика записан.
5. `whisper-cli --help` (или аналог) запускается из установленной сборки без ошибок про DLL.

## Не входит

Система задач, `state.json`, `source.json`, прогресс и отмена (этап 2); загрузка моделей и транскрипция (этап 3), в том числе выбор Vulkan-устройства на гибридных ноутбуках. Его стоит отметить как риск для этапа 3: ggml может выбрать iGPU, см. `GGML_VK_VISIBLE_DEVICES`. CI-сборка (этап 11).

## Новые зависимости (объяснить в итоге)

Ожидаемые: `windows` (DXGI, LoadLibrary, флаги процесса) и, возможно, `sysinfo` (CPU/RAM). Всё остальное — только с обоснованием.

## Документы — обновить в конце этапа (явно перечислить изменения)

- `claude/project-context.md`: убрать CUDA из стека; новая раскладка бинарников (`binaries/ffmpeg/`, `binaries/whisper/`, ресурсы); IPC `get_hw_info(refresh?)` и debug-only `probe_file`; контракты `HwInfo` и `SourceInfo` (`source.json`); запись в «Историю изменений».
- `claude/architecture.md`: размер установщика ~60–80 МБ вместо 10–20; whisper.cpp собираем сами (Vulkan + CPU, без CUDA).
- `claude/implementation-plan.md`: в этапе 11 — CI должен ставить Vulkan SDK и собирать whisper.cpp, а ещё хранить копию архива ffmpeg (autobuild-теги BtbN со временем удаляются).

## Как работать

Сначала покажи план по шагам 1–7 и все отклонения от этого промпта — жду подтверждения. Дальше коммить по шагам в `stage-01-sidecars`. Если не хватает инструмента на машине (Vulkan SDK, VS Build Tools), остановись и скажи, что установить.
