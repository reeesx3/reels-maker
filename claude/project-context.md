# Reels Maker — контекст проекта (читать в начале каждого чата)

**Что делаем:** десктоп-программа для Windows. Пользователь загружает горизонтальное видео, а получает 3–10 вертикальных роликов 9:16 по 15–30 с: со слежением за лицом и вшитыми субтитрами. Моменты выбирает AI.
**Приоритеты:** скорость → простота интерфейса → бесплатность (никаких платных сервисов и лицензий).
**Платформа:** только Windows (x64). macOS не поддерживаем — в бэклоге.
Подробности решений — `claude/architecture.md`, план этапов — `claude/implementation-plan.md`, промпты этапов — `claude/stage-NN-prompt.md`.

## Документы проекта

- Лежат в репозитории в папке `claude/` и коммитятся. **Источник истины — git.**
- Агент, который делает этап, обновляет документы в ветке этапа (список изменений — в промпте этапа) и сливает их вместе с кодом.
- Копия в проекте claude.ai синхронизируется из репозитория в начале каждого нового чата. Если копии расходятся, правильна версия из `main`.

## Стек (фиксирован, менять только по согласованию)

- Оболочка: **Tauri 2** (Rust). Фронтенд: **React + TypeScript + Vite + Tailwind**, состояние — Zustand.
- Sidecar-бинарники (поставляются в установщике как ресурсы, не `externalBin`):
  - **ffmpeg / ffprobe** — сборка BtbN `win64-gpl-shared`, ветка n8.1, закреплённый autobuild-тег и SHA256 (libass, libx264, h264_nvenc / qsv / amf). Лицензия GPL-3.0-or-later.
  - **whisper-cli** — whisper.cpp `v1.9.5`, собираем сами: **Vulkan + CPU** (все варианты CPU, бэкенд выбирается при запуске), статический CRT, без OpenMP. **CUDA не используем.** `vulkan-1.dll` не поставляем — её даёт видеодрайвер. К тегу применяются наши патчи из `scripts/patches/`, в `whisper-cli.exe` встраивается манифест `activeCodePage=UTF-8` (иначе пути с кириллицей роняют загрузку модели). Рядом лежит модель **Silero VAD** (`ggml-silero-v6.2.0.bin`, MIT).
  - Модели whisper (`ggml-*.bin`) в установщик не входят: скачиваются при первой задаче с Hugging Face (закреплённая ревизия, размер и SHA256 в коде), можно указать файл вручную.
  - Точные версии и хэши — `src-tauri/binaries/VERSIONS.md` (+ машиночитаемый `versions.json`).
- Транскрипция: whisper.cpp локально (по умолчанию), Groq `whisper-large-v3-turbo` — режим «Турбо» (включается в настройках с согласием; любой сбой → локальное распознавание с предупреждением).
- Языки интерфейса: русский и английский (свои каталоги строк в TS и Rust, без i18n-библиотек); язык текстов задачи фиксируется при её создании.
- Выбор моментов: цепочка **Gemini `gemini-3.1-flash-lite`** (бесплатный ключ, `thinkingLevel: low`) → **Groq `openai/gpt-oss-120b`** (строгий `json_schema`, `reasoning_effort: low`) → **локальная эвристика** (без сети). Ключи — в Windows Credential Manager. Отказ всех AI — не ошибка: клипы выбирает эвристика, пользователь видит причину (`meta.fallbackReason`).
- Лица: **MediaPipe Face Detector** (`@mediapipe/tasks-vision` 1.2.2, Apache-2.0) в WebView, только по выбранным
  фрагментам: модель BlazeFace **full-range** (float16, v1), кадры 320 px 4 к/с, делегат GPU (WebGL) с откатом на CPU,
  два детектора — главный поток и Web Worker. WASM и модель грузятся с собственного источника приложения (без CDN и
  сети). В WebView — только детекция; дорожки лиц, главное лицо, траектория «штатив с доводкой», `track`/`blur` — Rust.
- Субтитры: ASS (подсветка текущего слова, три пресета), рисует libass внутри ffmpeg; шрифты
  Montserrat ExtraBold / Bold и Inter SemiBold (статические TTF, OFL 1.1) в `resources/fonts/`,
  метрики — `ttf-parser`.
- Рендер: ffmpeg, один проход на клип (+ замер громкости), аппаратный энкодер с запасным `libx264 veryfast`
  и откатом на ходу, клипы параллельно, двухпроходный loudnorm −14 LUFS, HDR → SDR тонмаппингом.

## Структура репозитория

```
reels-maker/
├─ claude/                   # документы проекта (этот файл, архитектура, план, промпты этапов)
├─ src/                      # фронтенд
│  ├─ screens/               # Import (drop + опции), Progress (этапы, ETA), Clips (сетка роликов),
│  │                         #   Settings (настройки), Onboarding (мастер первого запуска)
│  ├─ components/            # DropZone, AboutDialog, JobCard (+ DoneJobCard), ApiKeys (ApiKeysPanel, KeysDialog),
│  │                         #   Models (действия с моделью, прогресс загрузки), OptionsBar (опции новых видео),
│  │                         #   HeaderTools (⚙, ?, индикатор загрузки модели),
│  │                         #   common (Toasts, KeyboardHelp, StylePicker, StyleSample);
│  │                         #   clips/ (ClipCard, cardState — состояние карточки);
│  │                         #   editor/ (ClipEditor, ProxyPlayer + previewSync — кроп и субтитры по кадру,
│  │                         #   Trimmer, SubtitleEditor, TranscriptPanel — «Добавить свой клип»)
│  ├─ ui/                    # набор элементов (Button, Kbd, Spinner, ProgressBar, Badge, Alert, EmptyState,
│  │                         #   Segmented, Stepper, Combobox, Menu, Dialog, Confirm), cx
│  ├─ hooks/                 # useJob — подписка на job://state и job://progress; useHotkeys (уровни: экран,
│  │                         #   редактор, окно поверх; поля ввода не перехватываются); useApiKeys, useModels
│  ├─ dev/                   # DevPanel, WhisperDev, HighlightsDev, SubtitlesDev, RenderDev, FacetrackDev — только в
│  │                         #   dev-сборке (import.meta.env.DEV); ключи AI — тот же ApiKeysPanel
│  ├─ facetrack/             # детекция лиц для этапа facetrack: runner (запросы этапа, слушатель в App, прогрев),
│  │                         #   pool (главный поток + Worker), detector (MediaPipe), worker (module worker),
│  │                         #   models, bench (только dev: замеры моделей через CDP)
│  ├─ lib/ipc.ts             # единственная точка вызова Tauri (правило ESLint) + все типы контрактов
│  ├─ lib/                   # strings.ts + strings/{ru,en,lang}.ts — ВСЕ тексты интерфейса (каталоги одной формы,
│  │                         #   `t` — живая привязка, setLanguage, plural через Intl.PluralRules), format, jobs,
│  │                         #   eta (ETA ожидающих этапов), crop (x(t) трека как в рендере), snap, fonts
│  │                         #   (FontFace из asset protocol), languages (100 языков whisper), styles
│  ├─ index.css              # токены оформления — @theme Tailwind v4 (цвета, радиусы, тени)
│  └─ store/                 # Zustand: app.ts (экран "import" | "progress" | "clips" | "settings" | "onboarding",
│                            #   prevScreen, задача, окно клавиш), settings.ts (SettingsView, загрузки моделей),
│                            #   options.ts (опции Import = settings.defaults), toasts.ts
├─ public/mediapipe/         # models/blaze_face_full_range.tflite (в git); wasm/ — копия из node_modules (не в git)
├─ scripts/
│  ├─ fetch-ffmpeg.ps1       # скачать закреплённый ffmpeg: своё зеркало (deps-ffmpeg-<тег>) → BtbN, SHA256 всегда
│  ├─ install-vulkan-sdk.ps1 # Vulkan SDK из versions.json (установщик LunarG, SHA256, тихо) — для CI и сборщиков
│  ├─ check-binaries.ps1     # проверки бинарников перед релизом: версии, dumpbin (без CRT), энкодеры, libass,
│  │                         #   whisper-cli --help, транскрипция jfk.wav на CPU
│  ├─ ci-cache-key.mjs       # ключ кэша whisper.cpp в CI (versions.json, патчи, скрипт, MSVC, Vulkan SDK)
│  ├─ bump-version.mjs       # версия в 5 местах (tauri.conf.json — источник), --check [--tag vX]
│  ├─ release-assets.mjs     # latest.json, SHA256SUMS.txt, текст релиза (CHANGELOG + .github/release-template.md)
│  ├─ installer-files.mjs    # список файлов установки и сверка с src-tauri/installer-files.txt
│  ├─ tests/                 # node --test: скрипты версии, релиза, эталона, ключа кэша (npm run test:scripts)
│  ├─ copy-mediapipe.mjs     # WASM MediaPipe из node_modules → public/mediapipe/wasm/ (predev/prebuild)
│  ├─ build-whisper.ps1      # собрать whisper.cpp (нужны VS Build Tools, CMake, Git, Vulkan SDK) + патчи,
│  │                         #   манифест UTF-8, Silero VAD; -NoBuild — только шаги после сборки
│  ├─ patches/               # патчи к whisper.cpp (whisper.cpp-<тег>-*.patch)
│  ├─ make-tts-fixture.ps1   # эталон таймкодов: синтез речи Windows с точным временем слов
│  ├─ sandbox-nogpu.ps1      # проверка установщика в Windows Sandbox без GPU
│  ├─ render-check.ps1       # проверка энкодера рендера на ПК без среды разработки (ffmpeg установленной
│  │                         #   программы, пул 1–4, требования, цвета) → текстовый отчёт
│  ├─ render-check/          # render-args.json, test.ass (генерирует cargo run --example render_args)
│  └─ verify-binaries.mjs    # перед `tauri build`: бинарники на месте
├─ src-tauri/
│  ├─ src/
│  │  ├─ commands/           # Tauri-команды (тонкий слой); edit.rs — правка роликов (этап 9)
│  │  ├─ clips/              # правка клипов (этап 9): proxy (прокси превью, фоновая очередь), layout (раскладка
│  │  │                      #   субтитров для превью — та же, что ASS), editor (данные редактора), bounds
│  │  │                      #   (привязка к словам, пределы), text (правка строки, перераспределение времени),
│  │  │                      #   normalize (проверка и нормализация правки, свои клипы u01…), crop (ручные
│  │  │                      #   сдвиги, пересчёт трека без детекции), apply (Rerenderer — перерендер клипа)
│  │  ├─ pipeline/           # probe, audio, transcribe/ (backend, stderr, words, filter, srt; groq/ — «Турбо»:
│  │  │                      #   plan — части по паузам, client — multipart и сбои, parse — ответ) — готовы;
│  │  │                      #   highlights/ (chunk, prompt + prompt.txt, schema, providers/{gemini,groq},
│  │  │                      #   run — цепочка источников, boundaries, select, heuristic, preview) — готов;
│  │  │                      #   subtitles/ (params, fonts, metrics, text, layout, styles, ass — чистый
│  │  │                      #   генератор, filter_path — путь в фильтре ffmpeg, preview — debug) — готов;
│  │  │                      #   render/ (params, graph — граф фильтров, encoder, args, loudness, pool,
│  │  │                      #   fallback — откат энкодера, verify — проверка файла, clip — render_clip,
│  │  │                      #   report — render.json) — готов; facetrack/ (extract — кадры и склейки, model — файлы,
│  │  │                      #   params, track — чистый расчёт трека, source — FaceSource/FacetrackHub/WebView,
│  │  │                      #   stage — раннер, debug — для FacetrackDev) — готов; progress (парсер -progress и ETA)
│  │  ├─ models/             # модели whisper: таблица, загрузка (Range, повторы, зеркало), SHA256, импорт,
│  │  │                      #   shared — одна загрузка на модель (задача и интерфейс), отмена, «нужна задаче»
│  │  ├─ i18n/               # каталог сообщений Rust (ru/en) по модулям, ui_lang(), guard — тест-сторож кириллицы
│  │  ├─ jobs/               # задачи: mod (JobManager: этапы, экспорт после рендера, запрос питания, итог в job.log,
│  │  │                      #   очередь перерендера — один слот с конвейером), rerender (очередь, clip://progress),
│  │  │                      #   model (state.json и переходы), store, stages (трейт этапа, StageCtx, заглушки),
│  │  │                      #   ffmpeg_run (процесс ffmpeg с прогрессом, меткой и сторожем), events (+ панель задач),
│  │  │                      #   result (JobResult), log (job.log), fsio (атомарная запись), clock
│  │  ├─ export/             # копирование роликов в папку пользователя (не этап): names (имена Windows), plan
│  │  │                      #   (повторный экспорт), folders («Видео» → «Документы»), copy (.part + rename),
│  │  │                      #   manifest (export.json)
│  │  ├─ shell.rs            # открыть файл/папку/ссылку (ShellExecuteW), показать в Проводнике
│  │  │                      #   (SHOpenFolderAndSelectItems), проверка разрешённых путей и ссылок
│  │  ├─ power.rs            # «не засыпать» во время обработки (PowerRequestSystemRequired, Drop-охранник)
│  │  ├─ run_info.rs         # начало job.log: версия, ОС, железо, энкодер, модель, опции, исходник
│  │  ├─ hw/                 # железо: gpu (DXGI), vulkan (свой FFI), encoders (пробное кодирование), model, tools, кэш
│  │  ├─ sidecar.rs          # ЕДИНСТВЕННОЕ место запуска внешних процессов (+ Job Object)
│  │  ├─ about.rs            # данные окна «О программе»
│  │  ├─ net.rs              # общий HTTP-клиент (reqwest, Schannel, системный прокси, User-Agent)
│  │  └─ settings/           # keys (Credential Manager), app (settings.json: чтение, патч, мастер), folder
│  │                         #   (проверка папки роликов), env (REELS_DATA_DIR, REELS_KEYRING_SERVICE, язык Windows)
│  │  └─ update/             # обновление программы (этап 11): проверка, запрет установки, загрузка, установка;
│  │                         #   fixtures/ — ТЕСТОВАЯ пара ключей minisign и подписанный payload
│  ├─ tests/update_live.rs   # интеграционные #[ignore]: плагин обновлений против локального latest.json
│  ├─ windows/installer-hooks.nsh # хук NSIS: удаление ключей при «Удалить данные приложения»
│  ├─ tauri.release.conf.json # только CI: createUpdaterArtifacts (локальная сборка без ключа подписи)
│  ├─ installer-files.txt    # эталон файлов установленной программы (путь, размер) — сверка в release.yml
│  ├─ examples/
│  │  ├─ highlights_eval.rs  # оценка выбора моментов на готовом транскрипте → отчёт Markdown
│  │  ├─ render_args.rs      # аргументы ffmpeg рендера → scripts/render-check/ (для render-check.ps1)
│  │  └─ facetrack_eval.rs   # пересчёт треков по сохранённым *.faces.json (калибровка TrackParams)
│  ├─ binaries/              # в git только .gitkeep, VERSIONS.md, versions.json
│  │  ├─ ffmpeg/             # ffmpeg.exe, ffprobe.exe, их DLL, LICENSE.txt
│  │  └─ whisper/            # whisper-cli.exe, whisper.dll, ggml*.dll, ggml-silero-v6.2.0.bin, LICENSE.txt
│  └─ resources/
│     ├─ licenses/           # тексты лицензий (входят в установщик)
│     └─ fonts/              # шрифты субтитров (OFL 1.1, в git): Montserrat-ExtraBold.ttf,
│                            #   Montserrat-Bold.ttf, Inter-SemiBold.ttf
├─ .github/
│  ├─ workflows/             # ci.yml (check + cargo test), deps.yml (whisper.cpp в кэш, исходники GPL),
│  │                         #   release.yml (тег v* → черновик релиза)
│  ├─ actions/binaries/      # composite: ffmpeg (зеркало) + whisper.cpp (кэш или сборка)
│  └─ release-template.md    # текст релиза RU + EN
├─ CHANGELOG.md              # изменения по версиям (RU + EN) → текст релиза и заметки обновления
├─ rust-toolchain.toml       # Rust 1.100.0 (и в CI)
└─ .nvmrc                    # Node 26.13.0 (и в CI; engines в package.json)
```

**Версия** — одна: `src-tauri/tauri.conf.json` (`version`); `Cargo.toml`, `Cargo.lock`, `package.json`, `package-lock.json` держит в согласии `scripts/bump-version.mjs`. SemVer `0.y.z` до v1.0.0; первый релиз — `v0.11.0`. Тег релиза = `v<версия>` (проверяет `release.yml`), пробный прогон — `v<версия>-ci.N`.

**Релизы** — GitHub Releases `reeesx3/reels-maker`: `Reels-Maker_<версия>_x64-setup.exe`, `.sig`, `latest.json`, `SHA256SUMS.txt` (+ attestation в публичном репозитории). `release.yml` создаёт черновик, публикует человек (не pre-release). Зависимости — pre-release `deps-ffmpeg-<тег BtbN>`: архив BtbN, исходники FFmpeg, скрипты BtbN, исходники всех библиотек сборки (GPL). Секреты CI: `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (других нет).

**В установленном приложении** (`bundle.resources`): `<resource_dir>/bin/ffmpeg/`, `<resource_dir>/bin/whisper/`, `<resource_dir>/licenses/`, `<resource_dir>/fonts/` (шрифты субтитров). Каждая программа лежит в своей папке со своими DLL (Windows ищет DLL сначала в папке exe). В `tauri dev` та же раскладка в `target/debug/` (`bin/`, `licenses/`, `fonts/`).

**Запуск процессов** — только через `sidecar.rs`: аргументы массивом (без shell), `CREATE_NO_WINDOW`, таймаут и/или токен отмены (`CancellationToken`, один токен может убить несколько процессов), `kill_on_drop`, хвост stderr 64 КБ, построчное чтение stdout и stderr (`stderr_lines`, разделители `\n` и `\r`). Окружение наследуется, кроме `GGML_*` и `WHISPER_ARG_DEVICE` (убираются всегда); нужные переменные задаются явно (`SpawnOptions.env`). Каждый процесс сразу после запуска привязывается к Job Object приложения (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`): если приложение упало или его сняли через Диспетчер задач, дочерние процессы умирают вместе с ним. Пути с кириллицей и пробелами поддерживаются (покрыто тестом). `tauri-plugin-shell` не используем.

## Данные приложения

- `<appData>/settings.json` (Roaming) — настройки (`Settings`, этап 10). Пишет только `settings/app.rs` (атомарно). Нет файла: нет ключей и моделей → мастер, язык по языку Windows; есть ключи или модели (обновление с этапа 9) → без мастера, язык русский. Не JSON → `settings.json.bad` и значения по умолчанию; неверное поле → значение по умолчанию только для него.
- `<appData>/hw.json` (Roaming) — кэш `HwInfo` (ключ: версия формата + версии приложения, ffmpeg, whisper + GPU и драйверы).
- `<appData>/whisper-gpu.json` — запомненный сбой GPU в whisper (`{ key, mode: "cpu" | "noCoopmat", reason, atMs }`); ключ — ключ кэша `hw` + модель, при смене ключа запись не действует. Сброс — «Перепроверить GPU» в dev-панели.
- `<localAppData>/models/` — модели whisper, общие для всех задач: `<file>.bin`, `<file>.bin.verified` (отметка о проверенном SHA256: размер + mtime), `<file>.bin.part` (недокачанный, переживает отмену — для докачки). Не входят в выходы этапов.
- Задачи: `<localAppData>/jobs/<jobId>/` (`%LOCALAPPDATA%`, а не Roaming: wav и кадры весят сотни МБ):
  `state.json` (пишет только `JobManager`) · `job.log` · `export.json` (пишет экспорт; не выход этапа — при перезапуске не удаляется) · `source.json` (ffprobe) · `audio.wav` (16 кГц моно, на шкале видео) · `whisper.json` (сырой вывод `-ojf`) · `transcript.json` · `groq-asr.json` (этап 10, «Турбо»: сырые ответы Groq по частям, без ключа) · `turbo/` (временные `part_NN.ogg`, удаляются после этапа; не выход) · `transcript.words.srt` (только debug-экспорт) · `highlights.raw.json` (сырые ответы LLM: по каждому запросу провайдер, модель, часть, токены, время, HTTP-код, ответ или ошибка; без ключа и транскрипта) · `clips.json` · `preview/` (только debug, не выход этапа: `<clipId>.mp4`, превью субтитров `<clipId>.916.mp4`, `<clipId>.<стиль>.ass`, `<clipId>.<стиль>.mp4`, превью кадрирования `<clipId>.track.mp4`; файлы клипов, которых нет в `clips.json`, удаляются) · `frames/<clipId>/` (`00000.jpg, …` — кадры детекции 320 px, 4 к/с, `t = номер / 4`; `cuts.txt` — вывод `scdet`) · `track/` (`<clipId>.json`, `<clipId>.faces.json`, `index.json`; выходы этапа `facetrack` — папки `frames/` и `track/`) · `subs/<clipId>.ass` (выход этапа — папка `subs/`) · `out/<clipId>.mp4` + `out/render.json` (выход этапа `render` — папка `out/`) · `proxy/` (этап 9, кэш превью редактора, не выход этапа: `<clipId>.mp4` + `<clipId>.json` — окно [начало предложенного − 10; конец + 10] с, полный кадр в геометрии рендера (квадратный пиксель, поворот) 480 px по меньшей стороне, libx264 `ultrafast` `fastdecode` CRF 26, GOP ½ с, AAC 96k, faststart; `_add.mp4` — кусок для «Добавить свой клип»; устарел — пересоздаётся; создаётся фоном с пониженным приоритетом после `done`)
- **Папка роликов:** `<Видео>\Reels Maker\<имя исходника без расширения>\` (`FOLDERID_Videos`, может быть в OneDrive); недоступна → `<Документы>\Reels Maker\…`; недоступна и она → ролики остаются в `out/` задачи (ошибка экспорта с текстом). Имя папки занято не этой задачей → ` (2)`, ` (3)`…; своя папка — из `export.json`. Файлы `01 — <title>.mp4`, `02 — …` (номер — позиция в `clips.json`), имена очищаются под Windows (≤ 80 символов, путь ≤ 240 UTF-16). **Корень выбирается в настройках** (`outputDir`; `null` — по умолчанию; проверка: существует, папка, можно писать, не папка данных программы, не корень диска, длина пути). Новые задачи копируют в текущий корень; у старой задачи «Скопировать снова» и перерендер идут в её прежнюю папку из `export.json`.
- **Превью и кадры в WebView** — asset protocol Tauri (`tauri` feature `protocol-asset`), область только `$APPLOCALDATA/jobs/*/out/*.mp4`, `$APPLOCALDATA/jobs/*/frames/*/*.jpg`, `$APPLOCALDATA/jobs/*/proxy/*.mp4` и `$RESOURCE/fonts/*.ttf` (шрифты субтитров для `FontFace` превью; `font-src asset: http://asset.localhost`) (`*` не проходит через `\`, `..` отвергается; Range-запросы — 206; `cuts.txt`, `track/`, `state.json`, `job.log`, `audio.wav` — 403, проверено). Кадры грузятся через `Image` с `crossOrigin = "anonymous"` (asset protocol — другой источник, иначе WebGL MediaPipe кадр не берёт; Tauri отдаёт CORS-заголовки). Debug-превью кадрирования добавляется в область во время работы (`asset_protocol_scope().allow_file`, только debug). CSP включена: `script-src 'self' 'wasm-unsafe-eval'` (WASM MediaPipe), `connect-src 'self' ipc: http://ipc.localhost` (`'self'` — `fetch` WASM и модели; к asset `fetch` по-прежнему закрыт), `media-src`/`img-src` — `asset:`, `http://asset.localhost`; Worker — `'self'` через `default-src`; в `devCsp` — ещё `ws://localhost:1420` для Vite. `'unsafe-eval'` нет.
- **Сон:** пока задача `running`, держится запрос `PowerRequestSystemRequired` («Reels Maker обрабатывает видео», видно в `powercfg /requests`); снимается при любом выходе из обработки (охранник в `RunGuard`, и при панике). Экран гаснуть может.
- Выходы этапов пишутся во временные имена `*.part` и атомарно переименовываются. Перед запуском этапа его старые выходы удаляются: любой этап можно перезапустить.
- Ключи API — Windows Credential Manager: служба `ReelsMaker` (`REELS_KEYRING_SERVICE` — другая служба), записи `gemini_api_key`, `groq_api_key` (в «Диспетчере учётных данных» — `ReelsMaker:gemini_api_key`, хранение Local). Полный ключ на фронтенд не уходит; в `job.log`, `highlights.raw.json`, тексты ошибок и панику не попадает (проверено тестом).
- `job.log` — минимальный лог задачи: время, этап, команда (аргументы), PID, код возврата, длительность, при ошибке — хвост stderr (~50 строк). **С этапа 10 — по-английски у всех задач**; тексты для пользователя (ошибки этапов, предупреждения, `fallbackReason`, `reason`) — на языке задачи (`JobOptions.uiLanguage`).

## Контракты данных (общие для всех этапов)

Источник истины для TS-типов — `src/lib/ipc.ts`; Rust-структуры сериализуются в camelCase.

```ts
type Stage = "probe" | "audio" | "transcribe" | "highlights" | "facetrack" | "subtitles" | "render"

// state.json
{
  schemaVersion: 1,
  jobId: string,                       // "20261121-153012-a1b2": время + короткий суффикс
  sourcePath: string,
  source: { sizeBytes: number, mtimeMs: number },   // отпечаток исходника (сам файл не копируется)
  createdAt: number, updatedAt: number,             // мс Unix-времени
  status: "idle" | "running" | "done" | "error" | "cancelled" | "interrupted",
  stage: Stage,                                     // текущий или последний запущенный
  stages: Record<Stage, "pending" | "running" | "done" | "error">,
  sourceDurationSec?: number,                       // этап 9: длительность исходника (после probe) — ETA
  stageMs?: Partial<Record<Stage | "export", number>>,  // этап 9: время этапов последнего успешного прохода
  error?: { stage: Stage, message: string,          // на языке задачи, для пользователя; подробности — в job.log
            code?: "model_download" | "model_corrupt" | "disk_full"
                 | "source_missing"     // исходник не найден (удалён, флешка отключена) — «Повторить»
                 | "source_changed" },  // исходник изменился — «Создать задачу заново»
  options: JobOptions
}
type JobOptions = { language: "auto" | string, clipCount: number /*5*/, minSec: number /*15*/,
                    maxSec: number /*30*/,
                    subtitleStyle: SubtitleChoice /*"classic"; "default" (старые state.json) и
                                                     неизвестные id → "classic" с записью в job.log*/,
                    crop?: CropMode /*этап 9; нет — "auto"*/,
                    transcription?: "local" | "turbo" /*этап 10, ставит create_job из настроек; нет — "local"*/,
                    uiLanguage?: "ru" | "en" /*этап 10, язык текстов задачи, ставит create_job; нет — "ru"*/ }
type CropMode = "auto" | "center" | "blur"     // «Авто (слежение за лицом)», «По центру», «Размытый фон»
type SubtitleChoice = SubtitleStyleId | "none" // "none" — «Без субтитров» (ASS не пишется, граф без subtitles)
// Import: язык — "auto" или один из 100 кодов whisper (src/lib/languages.ts = transcribe/languages.rs)

// transcript.json
{ language: string,                    // определённый whisper ("auto") или заданный в опциях
  duration: number,
  model: string,                       // "large-v3-turbo-q5_0"; у «Турбо» — "whisper-large-v3-turbo"
  backend: "vulkan" | "cpu" | "groq",
  words: { i: number, w: string, start: number, end: number,
           p: number }[],              // p — средняя вероятность токенов слова, 0–1; у Groq —
                                       //   exp(avg_logprob) × (1 − no_speech_prob) сегмента (общий на окно)
  fallbackReason?: string }            // этап 10: «Турбо» не сработал — распознано локально (язык задачи)
// w — слово вместе с прилегающей пунктуацией, без ведущего пробела ("Привет,"); i — подряд с 0;
// start < end; слова идут по возрастанию времени и лежат в [0, duration]; секунды на шкале
// видео (те же, что в -ss рендера). Пустой результат — ошибка этапа «Речь не распознана…».
// «Турбо»: аудио → части ≤ 25 МБ × 0,8 по паузам → Ogg Opus 32k моно → verbose_json (word + segment);
// пунктуация уже в words[]; у слов «встык» начало + min(0,04 с; ½ длины); склейка частей по
// середине слова; тот же фильтр «галлюцинаций». Источники в одном транскрипте не смешиваются.
// clips.json
{ schemaVersion: 1,
  meta: { providers: ("gemini" | "groq" | "heuristic")[],   // кто реально дал клипы, по порядку частей
          models: string[], promptVersion: string, chunks: number,
          fallbackReason?: string,          // на языке задачи, для UI: почему без AI или почему частично Groq
          createdAt: number },
  clips: { id: string, startWord: number, endWord: number,
           start: number, end: number,      // секунды на шкале видео, с отступами (−0,15 / +0,30 с)
           title: string,                   // ≤ 60 символов, на языке видео
           hook: string,                    // ≤ 120, на языке видео
           score?: number /*0-100; у эвристики 30–60; у своих клипов нет*/,
           reason: string,                  // ≤ 200, на языке задачи (язык — параметр промпта)
           provider: "gemini" | "groq" | "heuristic" | "user",
           status: "candidate" | "approved" | "rendered" | "error",
           // --- правка (этап 9), у старых файлов полей нет; пишет только JobManager::edit_clips ---
           origin?: "ai" | "user",          // нет — "ai"; свои клипы — id u01, u02, … (в конце списка)
           hidden?: boolean,                // скрыт: рендерится, но не копируется (копия удаляется)
           original?: { start, end, startWord, endWord, title },  // как предложено; ставится при первой правке
           subtitleStyle?: SubtitleChoice,  // стиль клипа вместо стиля задачи
           crop?: CropMode,                 // кадр клипа вместо опции задачи
           cropOverrides?: { from: number, to: number /*шкала видео*/, x: number /*px кадра рендера*/ }[],
                                            // ручной сдвиг кропа на сцене (между склейками)
           cropX?: number,                  // ручной сдвиг на весь клип
           words?: { w: string, start: number, end: number }[],  // текст субтитров после правки, шкала видео
           rev?: number }[] }               // номер правки; нет — 0; правка только заголовка rev не меняет
// Инварианты: clips отсортированы по score ↓; id — c01, c02, … в этом порядке; не пересекаются;
// minSec ≤ end−start ≤ maxSec; words[startWord−1].end ≤ start ≤ words[startWord].start;
// words[endWord].end ≤ end ≤ words[endWord+1].start; 0 ≤ start, end ≤ длительность видео.
// Ноль клипов — ошибка этапа «В видео нет фрагмента речи длиннее N с».
// Правка (этап 9): границы — по словам, не дальше ±10 с от original, длина 15–60 с, внутри видео;
// пересечения с другими клипами разрешены (сортировка по score и запрет пересечений — только для
// выбора моментов). Номер клипа (index, имя копии) — позиция в clips.json и при правке не меняется.

type SubtitleStyleId = "classic" | "box" | "minimal"     // «Классика» (по умолчанию), «Плашка», «Минимал»
type StyleOption = { id: SubtitleChoice, name: string /*на языке интерфейса*/, isDefault: boolean,
                     font: string /*"Montserrat ExtraBold"*/, accent: string /*"#RRGGBB"*/,
                     preview: PreviewStyle | null }   // для образца (у "none" — null); этап 9, вместо SubtitleStyleInfo
// subs/<clipId>.ass — для каждого клипа из clips.json (все статусы). Холст PlayRes 1080×1920,
// WrapStyle 2, ScaledBorderAndShadow yes, YCbCr Matrix TV.709; время от начала клипа (0 = clip.start),
// события в [0; end − start]; текст вместе с обводкой, тенью, плашкой и пиком «прыжка» — в
// безопасной зоне x 192–888, y 288–1248 (строка на ~60 % высоты, центр y 1150). Шрифты не
// встроены ([Fonts] нет): их подключают fontsdir фильтра subtitles и --sub-fonts-dir у mpv.
// На каждое слово строки — одно событие с \an5\pos; подсветка — \t(…\1c…) внутри события.

type LlmProvider = "gemini" | "groq"
type ApiKeyStatus = { provider: LlmProvider, set: boolean, masked: string | null /*"AIza…x4Q"*/, fromEnv: boolean }
type ApiKeyCheck  = { ok: boolean, code: "ok" | "invalid_key" | "region" | "quota" | "network" | "other",
                      message: string }   // на языке интерфейса
// track/<clipId>.faces.json — сырые рамки (пишет Rust по save_faces), выход этапа facetrack
{ schemaVersion: 1, clipId: string, frameW: number, frameH: number,   // размер кадра детекции
  srcW: number, srcH: number,                                          // кадр рендера (после поворота и SAR)
  model: string /*"blaze_face_full_range"*/, delegate: "gpu" | "cpu",  // делегат главного детектора
  cuts: number[],                                                      // склейки, с от начала клипа
  frames: { t: number, faces: { x: number, y: number, w: number, h: number, score: number }[] }[] }
  // рамки в долях кадра 0–1, все от уверенности 0,3 (отбор — в Rust); frames — все кадры frames/<clipId>/
// track/<clipId>.json — трек кропа (читает рендер)
{ schemaVersion: 1, clipId: string, srcW: number, srcH: number, cropW: number, cropH: number,
  mode: "track" | "blur",
  keyframes: { t: number /*с от начала клипа*/, x: number /*левый край кропа, px кадра srcW×srcH*/ }[],
             // кусочно-линейно; склейка — пара точек через 1 мс между кадрами исходника; при blur пусто
  faceShare: number,                   // доля кадров клипа с главным лицом, 0–1 (основа решения mode)
  cuts: number[] }
// Нет файла (старые задачи, детектор не ответил, ошибка) или srcW/srcH/cropW не совпали с кадром рендера → центр.
// track/index.json — сводка этапа (пишется последним)
{ schemaVersion: 1, runId: string, model?: string, delegate?: "gpu" | "cpu",
  fallbackReason?: string,             // по-русски: почему клипы без трека по центру (детектор не ответил…)
  clips: { clipId: string, mode: "center" | "track" | "blur",
           reason?: string }[] }       // почему центр не из-за fallbackReason (исходник уже вертикальный…)
type ClipCrop = "center" | "track" | "blur"

// source.json = SourceInfo (pipeline::probe)
{ durationSec: number, width: number, height: number,          // как закодировано (до поворота)
  fps: number,                                                  // дроби 30000/1001 разобраны
  rotation: 0 | 90 | 180 | 270,                                 // из displaymatrix
  displayWidth: number, displayHeight: number,                  // с учётом поворота
  videoCodec: string, pixFmt: string | null, bitrate: number | null, sizeBytes: number,
  hasAudio: boolean,
  audio: { codec: string, sampleRate: number, channels: number,
           streamIndex: number,            // номер среди аудиодорожек (-map 0:a:N)
           startTime: number | null } | null,
  startTime: number | null,                // начало контейнера — ноль шкалы видео
  // с этапа 6, необязательные (у старых задач нет — рендер читает их коротким ffprobe):
  color?: { space: string | null, primaries: string | null, transfer: string | null,
            range: "tv" | "pc" | null,
            hdr: "pq" | "hlg" | null },    // из color_transfer первого видеопотока
  sar?: string,                            // "1:1", "16:15" (sample_aspect_ratio)
  frameRate?: string, avgFrameRate?: string }   // r_frame_rate / avg_frame_rate дробью

// out/<clipId>.mp4 — для каждого клипа из clips.json: 1080×1920 H.264 High (уровень ≤ 4.2) yuv420p,
//   SAR 1:1, метки BT.709 (tv), без матрицы поворота; AAC-LC 48 кГц стерео 128 кбит/с;
//   faststart (moov перед mdat); частота исходника ≤ 60 (ниже 23 → кратная стандартная);
//   громкость −14 LUFS, true peak ≤ −1 dBTP; длительность = длина клипа ± 1 кадр.
// out/render.json — отчёт этапа (пишется последним, атомарно)
{ schemaVersion: 1,
  createdAt: number,
  encoder: EncoderName,                 // выбранный по hw (или REELS_RENDER_ENCODER)
  parallel: number,                     // размер пула
  warnings: string[],                   // на языке задачи, для UI: HDR без тонмаппинга, апскейл, откат на libx264, частичный успех…
  clips: { id: string,
           status: "done" | "error",
           file?: string,               // "out/c01.mp4" (относительно папки задачи)
           encoder?: EncoderName,       // кто реально дал файл
           width?: number, height?: number, fps?: string /*"30000/1001"*/,
           durationSec?: number, sizeBytes?: number, bitrate?: number /*бит/с, файл целиком*/,
           loudness?: { mode: "linear" | "dynamic" | "skipped",
                        inputI: number | null, outputI: number | null, truePeak: number | null },
           hdr: "pq" | "hlg" | null, tonemapped?: boolean,
           crop?: ClipCrop,             // этап 8; у старых отчётов нет
           ms: number,                  // время рендера клипа, включая замер громкости
           rev?: number,                // этап 9: rev клипа, из которой сделан ролик (нет — 0)
           error?: string }[] }         // по-русски; подробности — в job.log
// Перерендер клипа (этап 9) заменяет только его запись (upsert), остальные не трогаются.
// Этап done, если готов хотя бы один ролик; ни одного → ошибка этапа. clips.json рендер не меняет.

// export.json — в папке задачи, пишет экспорт (атомарно); не выход этапа
{ schemaVersion: 1,
  dir: string,                          // абсолютный путь папки с роликами (out/ задачи при откате)
  at: number,                           // мс Unix-времени
  files: { clipId: string, path: string /*абсолютный*/, sizeBytes: number, mtimeMs: number,
           rev?: number /*этап 9: rev скопированного ролика*/ }[],
  error?: { message: string /*по-русски*/, code?: "disk_full" } }
// = ExportInfo в IPC. Повторный экспорт: файлы прошлого экспорта заменяемых клипов, у которых
// совпали размер и mtime, удаляются; изменённые и чужие не трогаются; совпало имя → " (2)".

// get_job_result(jobId) -> JobResult
{ job: JobState,
  clips: ClipsFile | null,              // null — нет clips.json
  render: RenderReport | null,          // null — нет out/render.json (тогда items пуст)
  export: ExportInfo | null,
  items: { id: string, index: number /*1, 2, … — позиция в clips.json*/, title: string, hook: string,
           start: number, end: number, score: number, provider: ClipProvider,
           status: "done" | "error",
           file?: string,               // абсолютный путь out/<id>.mp4 (превью, «Открыть»)
           exported?: string,           // абсолютный путь копии (только если файл существует)
           sizeBytes?: number, durationSec?: number,
           crop?: ClipCrop,             // кадрирование готового ролика
           error?: string,              // по-русски; render "done", а файла нет → error
           // этап 9; items — ВСЕ клипы, включая скрытые; score?, provider + "user"
           origin: "ai" | "user", hidden: boolean, edited: boolean /*отличается от original*/,
           rev: number, renderedRev: number, exportedRev?: number,
           copyStale: boolean,          // копии нет, она старее ролика или названа по старому заголовку
           cropMode: CropMode, style: SubtitleChoice,   // выбранные (клип или задача)
           rerender?: ClipEvent }[],    // последнее состояние перерендера
  sourceProblem?: string,               // этап 9: исходник пропал/изменился — править нельзя (язык интерфейса)
  transcriptFallback?: string }         // этап 10: «Турбо» не сработал (= transcript.json fallbackReason)

// Редактор (этап 9; полные типы — ipc.ts):
// ProxyInfo { file, window: { start, end }, width, height, srcW, srcH }
// SubtitleLayout { style: PreviewStyle | null, lines: { start, end /*с от клипа*/, words: { text, x, width,
//   scaleX, on, off }[], plate, from, to }[], words, edited, start, end, canvasW: 1080, canvasH: 1920 }
//   — та же разбивка, позиции и подсветка, что ass::generate (превью субтитров — HTML поверх видео)
// ClipEditorData { clip, index, edited, source, limits, words /*±1 с вокруг ходов ручек*/, others, cuts,
//   crop: CropView /*ключевые кадры на шкале видео, overrides, cropX, auto, blur*/, style, jobStyle,
//   subtitles, proxy, rendered }
// ClipEvent (clip://progress) { jobId, clipId, phase: "queued" | "frames" | "faces" | "render" | "export"
//   | "done" | "error" | "cancelled", pct, error?, warning? }

// HwInfo (get_hw_info, кэш <appData>/hw.json)
{ os: string, osVersion: string /*номер сборки*/, arch: string,
  cpu: { name: string, physicalCores: number, logicalCores: number },
  ramTotalMb: number, ramAvailableMb: number,
  gpus: { name: string, vendor: "nvidia"|"amd"|"intel"|"other", dedicatedVramMb: number,
          integrated: boolean, driverVersion: string | null,
          pciVendorId: number, pciDeviceId: number, luid: string | null }[],  // DXGI, без Basic Render Driver
  vulkanAvailable: boolean,                                        // загружается ли vulkan-1.dll
  vulkanDevices: { index: number, name: string, vendorId: number, deviceId: number,
                   type: "discrete" | "integrated" | "virtual" | "cpu" | "other",
                   luid: string | null }[],   // порядок vkEnumeratePhysicalDevices = индекс GGML_VK_VISIBLE_DEVICES
  ffmpeg: { found: boolean, version: string|null, hasLibass: boolean, hasLibx264: boolean, error: string|null },
  whisper: { found: boolean, version: string|null, error: string|null },
  encoders: { name: "h264_nvenc"|"h264_qsv"|"h264_amf"|"libx264", ok: boolean, ms: number, error?: string }[],
  bestEncoder: EncoderName | null,       // первый рабочий в порядке nvenc → qsv → amf → libx264
  recommendedModel: string, modelReason: string,   // правила в hw/model.rs, калибровка на этапе 12
  detectedAt: number, fromCache: boolean, forcedCpu: boolean }

// ModelInfo (list_models, import_model, download_model)
{ id: string, file: string, sizeBytes: number, installed: boolean,
  recommended: boolean,                // рекомендована по железу
  effective: boolean,                  // её возьмёт следующая задача: REELS_WHISPER_MODEL → настройка → железо
  selected: boolean,                   // выбрана в настройках явно
  inUse: boolean,                      // нужна идущей задаче: удалить и отменить загрузку нельзя
  download?: ModelProgress }           // идёт загрузка: последнее событие

// settings.json = Settings (этап 10)
{ schemaVersion: 1, onboardingDone: boolean, uiLanguage: "ru" | "en",
  transcription: { mode: "local" | "turbo", model: "auto" | string /*id модели*/,
                   turboConsentAt?: number /*мс; согласие, что аудио уходит в Groq*/ },
  outputDir: string | null,            // null — <Видео>\Reels Maker
  defaults: { language: string, clipCount: number /*3–10*/, subtitleStyle: SubtitleChoice, crop: CropMode },
  updates: { autoCheck: boolean /*по умолчанию true*/, lastCheckAt?: number /*мс, ставит Rust*/ } }  // этап 11; нет раздела → по умолчанию
// «Турбо» включается только с ключом Groq и согласием; удаление ключа Groq выключает «Турбо».
// SettingsView (get_settings / set_settings)
{ settings: Settings,
  resolved: { outputDir: string /*корень следующей задачи*/, outputDirIsDefault: boolean, groqKey: boolean },
  overrides: { model?, outputDir?, dataDir?, keyringService? } }   // значения переменных окружения
// SettingsPatch — часть полей Settings + turboConsent: true, outputDirDefault: true; updates: { autoCheck }
// UpdateInfo (check_update, update://available) — этап 11
{ version: string, currentVersion: string, notes: string /*язык интерфейса, без HTML, ≤ 4000*/, date: string | null }
// UpdateStateView (get_update_state)
{ enabled: boolean, currentVersion: string, available: UpdateInfo | null, phase: "idle" | "download" | "install",
  done: number, total: number | null,
  blocked: { kind: "pipeline" | "rerender", fileName } | { kind: "modelDownload", modelId } | null, blockedMessage: string | null }
// UpdateProgress (update://progress)
{ phase: "download" | "install" | "error" | "cancelled", done: number, total: number | null, error?: string }
// ModelProgress (model://progress)
{ modelId: string, phase: "waiting" | "download" | "verify" | "done" | "cancelled" | "error",
  done: number, total: number, error?: string /*язык интерфейса*/ }
```

**События:**

- `job://progress`: `{ jobId, stage, pct, etaSec?, message? }` — не чаще 10 раз в секунду на задачу, 0 и 100 отправляются всегда; финальные 100 % идут с последним текстом этапа. ETA — только после ≥3 % и ≥2 с, сглаженная. `stage: "export"` — копирование в папку пользователя (не этап; задача в это время `running`, все этапы `done`).
- `job://state`: полный `JobState` при каждой смене статуса задачи или этапа.
- `clip://progress`: `ClipEvent` — перерендер клипа (этап 9; отдельно от `job://progress`: прогресс конвейера и правок не смешиваются), не чаще 4 раз в секунду на клип; фазы `frames`/`faces` — только когда границы вышли за кадры, где искали лица.
- `facetrack://request`: `{ jobId, runId, clips: { clipId, frameW, frameH, frames: { t, file }[] }[] }` — кадры клипа готовы (по одному событию на клип, как только извлечены). Слушатель — на уровне `App`.
- `facetrack://cancel`: `{ jobId, runId }` — этап закончил, отменён или перестал ждать: детекция этого запуска прекращается.
- `update://available`: `UpdateInfo` — автопроверка при запуске нашла новую версию (этап 11).
- `update://progress`: `UpdateProgress` — загрузка (не чаще ~7 раз в секунду) → `install` (дальше программа закрывается); `error` / `cancelled` с текстом.
- `model://progress`: `ModelProgress` — ход любой загрузки модели (мастер, настройки, задача; этап 10 — постоянное). Одна загрузка на модель: задача и интерфейс ждут одну и ту же; `cancelled` и `error` несут уже скачанный объём (`.part` остаётся для докачки).
- Прогресс «Турбо» — в `job://progress` этапа `transcribe` (`message`: сжатие, отправка части N из M, ожидание лимита, откат).

**IPC-команды:**

- `get_hw_info(refresh?)` · `get_about` (в нём и версия программы `appVersion`)
- Обновление (этап 11): `check_update() -> UpdateInfo | null` (таймаут 15 с; ошибки: нет сети / GitHub недоступен / подпись не сошлась) · `install_update()` — загрузка с проверкой подписи и установка (NSIS `/P /R`, программа закрывается и запускается снова); отказ, пока идёт обработка, перерендер или загрузка модели (проверка в Rust) · `cancel_update()` · `get_update_state() -> UpdateStateView`. Пока скачивается обновление, `run_pipeline`, `rerender_clips` и `download_model` отказывают («Идёт обновление программы»). Автопроверка — при запуске release-сборки (`updates.autoCheck`), через 3 с, ошибки только в лог.
- `create_job(path, options) -> JobState` — проверяет файл, создаёт папку и `state.json` (`idle`), ничего не запускает; `options.transcription` и `options.uiLanguage` ставит из настроек.
- `get_job(jobId) -> JobState` · `list_jobs() -> JobState[]` (новые сверху; повреждённый `state.json` пропускается с записью в лог) · `delete_job(jobId)` (для запущенной задачи — ошибка).
- `run_pipeline(jobId, fromStage?)` — не блокирует, дальше всё идёт событиями. Без `fromStage` — с первого этапа, который не `done`; с `fromStage` этот этап и следующие сбрасываются в `pending`, их выходы удаляются. Одна задача за раз: для второй — ошибка «Уже идёт обработка "<файл>"». Перед запуском сверяется отпечаток исходника.
- `cancel_job(jobId)` — можно вызывать повторно; возвращается, когда процессы убиты и состояние записано.
- `get_api_keys() -> ApiKeyStatus[]` · `set_api_key(provider, key | null)` (`null` — удалить; снимает запомненный в сеансе сбой источника) · `test_api_key(provider) -> ApiKeyCheck` (лёгкий запрос: Gemini — `models/<model>`, Groq — `/models`).
- `get_settings() -> SettingsView` · `set_settings(patch) -> SettingsView` (проверка и нормализация в Rust; отказ — текст на языке интерфейса; смена языка действует сразу и на тексты Rust) · `open_output_dir()` (открыть папку роликов следующей задачи, нет — создать). Выбор папки — диалог `@tauri-apps/plugin-dialog` (`pickFolder`), проверка — в `set_settings`.
- `download_model(modelId) -> ModelInfo` (общая загрузка; отмена — ошибка «Отменено») · `cancel_model_download(modelId)` · `delete_model(modelId)` — постоянные (этап 10); для модели, нужной идущей задаче, — ошибка.
- `list_models() -> ModelInfo[]` · `import_model(modelId, path) -> ModelInfo` — проверяет размер и SHA256 и копирует файл в папку моделей (через `.part` и rename, исходный не трогает); при несовпадении — ошибка «Это не файл модели <id>».
- `list_subtitle_styles() -> StyleOption[]` — пресеты и «Без субтитров» с образцом (Import, редактор).
- `get_job_result(jobId) -> JobResult` — всё для экрана результатов одним вызовом.
- `export_clips(jobId, clipIds | null) -> ExportInfo` — скопировать готовые ролики в папку пользователя: `null` — все («Скопировать снова»), список — только эти клипы (этап 9; записи остальных в `export.json` сохраняются). Ошибка копирования — в `ExportInfo.error`; для идущей задачи — ошибка команды.
- `open_path(path)` (программа по умолчанию, `ShellExecuteW`) · `reveal_path(path)` (Проводник с выделением, `SHOpenFolderAndSelectItems`) — только пути внутри папки задач и папок из `export.json` (канонизация: `..`, другой диск, ссылки наружу — ошибка «Открывать можно только ролики и папки программы»).
- `open_url(url)` — только `https://aistudio.google.com/…` и `https://console.groq.com/…`.
- `open_job_log(jobId)` — `job.log` задачи в программе по умолчанию («Открыть журнал»).
- `save_faces(jobId, runId, clipId, faces: { frameW, frameH, model, delegate, frames })` — рамки клипа от детектора; Rust пишет `faces.json`, считает и пишет `track.json`. Чужой `jobId`/`runId` или закрытый сеанс — ошибка `Stale framing run — the answer was dropped` (служебная, фронтенд её игнорирует).
- `facetrack_progress(jobId, runId, clipId, done, error?)` — обработано `done` кадров клипа (прогресс этапа и «пульс» для таймаута; не чаще 4 раз в секунду) или `error` (язык интерфейса) — детектор не работает, этап больше не ждёт.
- `facetrack_pending() -> FacetrackRequest | null` — необработанные запросы текущего сеанса (фронтенд забирает их при монтировании: событие без слушателя теряется).
- Правка роликов (этап 9, `commands/edit.rs`; всё, кроме прокси и перерендера, — без рендера):
  - `get_transcript(jobId) -> Transcript` (стала постоянной: панель «Добавить свой клип») · `get_clip_editor(jobId, clipId) -> ClipEditorData` · `ensure_proxy(jobId, clipId) -> ProxyInfo` (создаёт, если нет или устарел; ждёт готовности, подхватывает фоновое создание) · `ensure_proxy_range(jobId, start, end) -> { proxy, source }` (`proxy/_add.mp4`, кусок ± 2 с).
  - `snap_clip_bounds(jobId, clipId, start, end, handle) -> SnapResult` (привязка к словам, почему ручка остановилась: `range` | `length` | `video`, пересечения) · `subtitle_layout(jobId, draft) -> SubtitleLayout` (с `edit` — правка строки: Rust перераспределяет время слов и возвращает новые слова).
  - `update_clip(jobId, clipId, patch) -> Clip` — проверка и нормализация в Rust, `original` при первой правке, `rev += 1`; правка только заголовка — сразу переименование копии · `add_clip(jobId, startWord, endWord, title?) -> Clip` (`u01…`, без оценки) · `set_clip_hidden(jobId, clipId, hidden) -> Clip` (скрыть — удалить свою копию по правилу повторного экспорта; вернуть — скопировать) · `reset_clip(jobId, clipId) -> Clip` («Вернуть как предложил AI»; стиль клипа остаётся) · `set_style_for_all(jobId, style) -> string[]` (стиль задачи, переопределения сняты; возвращает клипы к перерендеру).
  - `rerender_clips(jobId, clipIds)` — в очередь, дальше `clip://progress` · `cancel_rerender(jobId, clipId | null)` · `get_busy() -> { jobId, fileName, kind: "pipeline" | "rerender" } | null`.

**Жизненный цикл задачи:** отмена → этап `pending`, задача `cancelled`, временные файлы этапа удалены, готовые этапы остаются `done`. Закрытие окна во время обработки → то же, но `interrupted`. После падения приложения задачи `running` при старте становятся `interrupted` (этап `running` → `pending`). Возобновление ручное: карточки «Продолжить» / «Удалить» на экране Import. Запуск «с этапа X», когда раньше остался недоделанный этап, начинается с недоделанного.
**Кадрирование (`facetrack`):** этап открывает сеанс с новым `runId`; кадры и склейки клипов извлекаются пулом (3), запрос по клипу уходит фронтенду сразу. Фронтенд (слушатель в `App`; детектор прогревается, как только задача пошла) шлёт `facetrack_progress` и `save_faces`. Отмена / закрытие окна → `facetrack://cancel`, этап возвращает отмену сразу, `frames/` и `track/` удаляются. Нет первого ответа 30 с, тишина 15 с или `error` → этап `done`, клипы без трека по центру, причина — `track/index.json` → предупреждение рендера «Кадрирование по центру: не удалось найти лица — <причина> (N из M роликов)». Исходник уже 9:16 (или запас по ширине < 4 %) — все клипы по центру без детекции.
**Экспорт:** сразу после успешного `render` в этом же запуске `JobManager` копирует ролики (задача `running`, все этапы `done`, прогресс `stage: "export"`, тот же токен отмены). Ошибка, отмена или закрытие окна во время копирования → задача `done`, итог в `export.json` (`.part` удалены). Падение приложения во время копирования → при старте задача `done`. Ошибка этапа при пропавшем/изменённом исходнике получает код `source_missing`/`source_changed`.
**Перерендер (этап 9):** «Применить» = `update_clip` + `rerender_clips`. Очередь задачи в одном слоте с конвейером (`JobManager`: одна задача или одна очередь правок за раз; конвейер другой задачи → ошибка «Идёт обработка…»), клипы — пулом по правилам рендера. На клип: кадры и детекция лиц — только если границы вышли за кадры `frames/<clipId>/` (тогда весь клип заново), иначе трек пересчитывается по `faces.json` без детекции; ручные сдвиги поверх трека; ASS (`"none"` — без ASS); `render_clip` (атомарная замена `out/<id>.mp4`); upsert записи в `render.json`; копия этого клипа под тем же номером (`export_lock`). Ошибка — прежний ролик и копия не меняются, `clip://progress` `error`. Отмена / закрытие окна — процессы убиты, ролик прежний. Исходник пропал или изменился — правка запрещена (`sourceProblem`). Записи в `job.log` — метки `[edit]` и `[proxy]`.
**`job.log`:** в начале запуска — версия, ОС, CPU/ОЗУ, GPU с драйверами, энкодер, модель whisper, опции, исходник; в конце — `summary:` результат, время каждого этапа и экспорта, роликов готово из скольких, источник моментов, папка и итог копирования. Без ключей и текста транскрипта.
**Панель задач:** прогресс на кнопке (общий по весам этапов, красный при ошибке — снимается при фокусе окна), по окончании (`done`/`error`) при окне не в фокусе — мигание (`request_user_attention`).

**Только debug** (`cfg(debug_assertions)`): `probe_file(path) -> SourceInfo`, `job_dir(jobId) -> string` — для dev-панели и строки «dev:» экрана прогресса; `whisper_gpu_info() -> WhisperGpuInfo` (выбор устройства и `whisper-gpu.json`), `reset_whisper_gpu()`, `get_transcript(jobId) -> Transcript`, `export_transcript_srt(jobId) -> path` (SRT «одно слово — одна реплика» рядом с `transcript.json`), `export_clip_preview(jobId, clipId) -> path` (`-ss` до входа, 360p, `libx264 ultrafast`, без кропа и субтитров → `preview/<clipId>.mp4`), `export_subtitle_preview(jobId, clipId, styleId?) -> { video, videoWithSubs, ass }` (ASS выбранным стилем — без стиля стилем задачи — в `preview/`, не в `subs/`; кроп по центру 9:16 540×960, `-ss`/`-t` до входа, `libx264 ultrafast`, без субтитров и с вшитыми), `subtitle_fonts_dir() -> string` (для команды mpv `--sub-fonts-dir`), `facetrack_extract(jobId, width, suffix?)` (кадры клипов другой ширины в `frames/<clipId><suffix>/` — замеры моделей), `get_track(jobId, clipId) -> TrackView` (трек, `faces.json`, промежуточные данные расчёта, кадры), `recompute_track(jobId, clipId, params?)` (пересчёт по `faces.json` без детекции с подменой `TrackParams`, пишет `track.json`), `export_track_preview(jobId, clipId) -> path` (360p, рамка кропа поверх полного кадра → `preview/<clipId>.track.mp4`). Убраны на этапе 7: `get_clips`, `get_render_report` (→ `get_job_result`), `open_path(jobId, path)` (→ постоянная `open_path(path)`).
**Отладочные переменные окружения:**

- `REELS_HW_FORCE_CPU=1` (только debug) — GPU и аппаратные энкодеры считаются недоступными, кэш `hw.json` не используется.
- `REELS_FACETRACK=center|blur|off` (только debug) — кадрирование: все по центру / все размытый фон / фронтенд не вызывается (проверка пути «нет ответа» → центр с предупреждением).
- `REELS_FACETRACK_TIMEOUT=<сек>` (только debug) — сколько ждать фронтенд (по умолчанию 30 с до первого ответа, 15 с между ответами).
- `REELS_WHISPER_MODEL=<id>` — модель whisper вместо выбранной в настройках и рекомендованной.
- `REELS_DATA_DIR=<абсолютный путь>` (работает и в release) — корень вместо `<appData>` и `<localAppData>`: `settings.json`, `hw.json`, `models/`, `jobs/`, профиль WebView2; через `app.appDirectoriesOverride`, поэтому за ним идёт и область asset protocol. Проверка «чистой установки».
- `REELS_KEYRING_SERVICE=<имя>` (работает и в release) — служба Credential Manager вместо `ReelsMaker`. Решение этапа 11: обе переменные остаются в release (проверка чистой установки на рабочей машине; это лишь другие папки и служба ключей того же пользователя).
- `REELS_UPDATER_ENDPOINT=<URL latest.json>` (только debug) — проверять обновления по своему адресу (http допускается); без неё в debug проверка выключена. Подпись — всегда, ключом из `tauri.conf.json`.
- `REELS_GROQ_ASR_FAIL=429|413|region|badkey|badjson|timeout|network` (только debug) — сбой «Турбо» без сети.
- `REELS_GROQ_ASR_PART_MB=<МБ>` (только debug) — лимит части «Турбо» (делить короткое аудио).
- `REELS_LLM_BASE_URL_GROQ` подменяет и адрес распознавания «Турбо».
- `REELS_WHISPER_GPU=1` (только debug) — whisper на первой GPU Vulkan, даже встроенной (проверка пути GPU без дискретной карты).
- `REELS_WHISPER_BREAK_GPU=1` (только debug) — заведомо неверное устройство Vulkan → проверка отката на CPU.
- `REELS_MODEL_BASE_URLS=<url1>,<url2>` (только debug) — подменить источники моделей (например, на локальный сервер или недоступный адрес).
- `REELS_GEMINI_KEY`, `REELS_GROQ_KEY` (только debug) — ключи поверх Credential Manager (тесты, пример).
- `REELS_GEMINI_MODEL`, `REELS_GROQ_MODEL`, `REELS_GEMINI_THINKING` (только debug) — другая модель / уровень размышлений Gemini.
- `REELS_LLM_FORCE=gemini|groq|heuristic` (только debug) — использовать только этот источник.
- `REELS_LLM_BASE_URL_GEMINI`, `REELS_LLM_BASE_URL_GROQ` (только debug) — подмена адреса API.
- `REELS_LLM_FAIL=gemini:429,groq:region` (только debug) — имитация сбоев без сети: `429`, `500`, `region`, `badkey`, `badjson`, `timeout`.
- `REELS_SUBS_SAFEZONE=1` (только debug) — в превью субтитров поверх кадра рисуется рамка безопасной зоны (в `subs/` не попадает).
- `REELS_RENDER_ENCODER=<h264_nvenc|h264_qsv|h264_amf|libx264>` (только debug) — энкодер рендера вместо выбранного по `hw`.
- `REELS_RENDER_PARALLEL=<n>` (только debug) — размер пула рендера.
- `REELS_RENDER_BREAK_HW=1` (только debug) — аппаратный энкодер получает заведомо неверную опцию (проверка отката на libx264).
- `REELS_RENDER_FAIL=<clipId>` (только debug) — этот клип падает и на libx264 (проверка частичного успеха).
- `REELS_EXPORT_DIR=<путь>` (только debug) — корневая папка экспорта вместо выбранной в настройках (проверки, чтобы не засорять «Видео»).
- `REELS_EXPORT_FAIL=1` (только debug) — экспорт падает (проверка «Скопировать снова»). Обе читаются при каждом экспорте.
- `REELS_RERENDER_FAIL=<clipId>` (только debug) — перерендер этого клипа падает (прежний ролик остаётся).
- `REELS_RERENDER_DELAY=<сек>` (только debug) — пауза перед рендером при перерендере (проверка отмены и закрытия окна). `REELS_FACETRACK` действует и на перерендер.
- Тесты: `REELS_UPDATE_GOLDEN=1` (перезаписать golden-файлы ASS этапа 5), `REELS_TEST_MODEL=<id>` (модель интеграционных тестов, по умолчанию `base`), `REELS_TTS_FIXTURE_DIR` (папка эталона `make-tts-fixture.ps1`).

## Правила работы по этапам

1. В чате работаем **только над текущим этапом**. Соседние этапы не трогаем, кроме заглушек.
2. Контракты, структура папок и IPC меняются **только** через обновление этого документа (явно сказать об изменении).
3. Новые зависимости — только если стек выше не покрывает задачу. Объяснить, почему.
4. Этап закрыт, когда выполнены его критерии готовности из плана и запущен тест на эталонном видео.
5. Каждый этап — отдельная git-ветка `stage-NN-name`, слияние после проверки.
6. Проверки перед коммитом: `npm run check` (TS, ESLint, Prettier, rustfmt, clippy) и `cargo test`; интеграционные тесты с настоящими бинарниками — `cargo test -- --ignored`.
7. Документы в `claude/` обновляются в той же ветке, что и код этапа.

## История изменений

- **20.11.2026** — macOS исключена из целевых платформ: поддерживаем только Windows x64. Убраны сборки whisper.cpp под Metal, энкодер VideoToolbox, сборка .dmg и проверки на Mac. Версия для macOS перенесена в бэклог.
- **21.11.2026** — итоги этапа 1 (sidecar-бинарники и железо):
  - Из стека убрана CUDA: whisper.cpp `v1.9.5` собираем сами (Vulkan + CPU, статический CRT, `GGML_OPENMP=OFF`); ffmpeg — BtbN n8.1 GPL shared.
  - Новая раскладка бинарников: `binaries/ffmpeg/`, `binaries/whisper/` → в установщике `bin/ffmpeg/`, `bin/whisper/` через `bundle.resources` (вместо `externalBin` по target triple). Добавлены `binaries/VERSIONS.md`, `versions.json`, `resources/licenses/`, папка `scripts/`.
  - Новые модули: `sidecar.rs`, `about.rs`, `hw/` (вместо `hw.rs`), `pipeline/probe.rs`; на фронтенде `src/dev/`, `AboutDialog`.
  - IPC: `get_hw_info(refresh?)` (асинхронная, с кэшем `<appData>/hw.json`), новая `get_about`, debug-only `probe_file`.
  - Контракты: добавлены `HwInfo` и `SourceInfo` (= `source.json`).
- **21.11.2026** — итоги этапа 2 (система задач и прогресс; документы внесены задним числом по коду из `main`):
  - Новый контракт `state.json` (`schemaVersion`, отпечаток исходника, `status`, `error`, время создания и изменения); `JobOptions` — настоящие структуры в Rust.
  - Папка задач перенесена в `<localAppData>/jobs/<jobId>/`; в её составе `job.log`; выходы этапов пишутся через `*.part` и атомарный rename.
  - IPC: новые `list_jobs`, `delete_job`, debug-only `job_dir`; описана семантика `create_job`, `run_pipeline`, `cancel_job`.
  - Событие `job://state`; у `job://progress` — ограничение частоты и ETA.
  - `sidecar.rs`: `spawn()` с построчным stdout, `CancellationToken`, Windows Job Object. Новые модули `jobs/` (вместо `jobs.rs`), `pipeline/progress.rs`; на фронтенде `screens/Progress`, `components/JobCard`, `hooks/useJob`, `lib/jobs.ts`.
  - Отладка: `REELS_STUB_SEC`, `REELS_STUB_FAIL`.
  - Документы перенесены в репозиторий (`claude/`), источник истины — git.
- **21.11.2026** — итоги этапа 3 (аудио и локальная транскрипция):
  - Этапы `audio` (wav 16 кГц моно на шкале видео, `aresample=async=1:first_pts=0`) и `transcribe` (whisper-cli `-ojf -pp -dtw <пресет> -nfa --vad`, откат на CPU, фильтр «галлюцинаций») подключены в `Pipeline::standard`; зависимости (`HwProvider`, `ModelManager`, `GpuStateStore`) передаются через конструктор.
  - Контракты: `transcript.json` + `model`, `backend`, `words[].p`, правила для `w` и времени; `state.json`: `error.code`; новый `ModelInfo`; `HwInfo.gpus[]` + `pciVendorId`, `pciDeviceId`, `luid`; `HwInfo.vulkanDevices` (кэш `hw.json`, версия формата 2); `source.json` + `startTime`, `audio.streamIndex`, `audio.startTime`.
  - IPC: `list_models`, `import_model`; debug — `download_model`, `delete_model`, `whisper_gpu_info`, `reset_whisper_gpu`, `get_transcript`, `export_transcript_srt`; debug-событие `model://progress`.
  - Данные: `<localAppData>/models/`, `<appData>/whisper-gpu.json`, в папке задачи `whisper.json`.
  - Бинарники: патч whisper.cpp (DTW на коротком последнем окне), манифест UTF-8 в `whisper-cli.exe`, модель Silero VAD в `binaries/whisper/` (запись в `VERSIONS.md` / `versions.json`, лицензия в `resources/licenses/` и «О программе»).
  - `sidecar.rs`: `SpawnOptions.env` (унаследованные `GGML_*` убираются), `stderr_lines()`.
  - Новые модули: `models/`, `hw/vulkan.rs`, `pipeline/audio.rs`, `pipeline/transcribe/`; на фронтенде `src/dev/WhisperDev.tsx`; скрипт `make-tts-fixture.ps1`.
  - Зависимости: `reqwest` (native-tls/Schannel + системный прокси, без HTTP/2), `sha2` 0.10; feature `Win32_Storage_FileSystem` крейта `windows`; у tokio — `fs` (и `net` в dev-dependencies).
  - Отладка: `REELS_WHISPER_MODEL`, `REELS_WHISPER_GPU`, `REELS_WHISPER_BREAK_GPU`, `REELS_MODEL_BASE_URLS`.
- **22.11.2026** — итоги этапа 4 (выбор моментов):
  - Этап `highlights` подключён в `Pipeline::standard` (зависимости — `HighlightDeps`: ключи, адреса API, часы для пауз, пороги). Цепочка Gemini `gemini-3.1-flash-lite` → Groq `openai/gpt-oss-120b` → локальная эвристика; стек: модели вместо «Llama/Qwen», эвристика — третий источник.
  - Контракт `clips.json`: `schemaVersion`, `meta` (`providers`, `models`, `promptVersion`, `chunks`, `fallbackReason`, `createdAt`), у клипа `provider`; инварианты записаны. Новые типы `LlmProvider`, `ApiKeyStatus`, `ApiKeyCheck`.
  - IPC: `get_api_keys`, `set_api_key`, `test_api_key`; debug — `get_clips`, `export_clip_preview`, `open_path`.
  - Данные: `highlights.raw.json` в папке задачи, debug `preview/`; ключи — Windows Credential Manager (служба `ReelsMaker`).
  - Новые модули: `net.rs` (общий HTTP-клиент, на него переведена загрузка моделей), `settings.rs` (ключи), `pipeline/highlights/`, `examples/highlights_eval.rs`; на фронтенде `src/dev/HighlightsDev.tsx`. `Progress::rebase` — ETA заново после пауз на лимитах.
  - Зависимости: `keyring-core`, `windows-native-keyring-store` (без feature `search`); features `Win32_UI_Shell`, `Win32_UI_WindowsAndMessaging` у `windows`.
  - Отладка: `REELS_GEMINI_KEY`, `REELS_GROQ_KEY`, `REELS_GEMINI_MODEL`, `REELS_GROQ_MODEL`, `REELS_GEMINI_THINKING`, `REELS_LLM_FORCE`, `REELS_LLM_BASE_URL_GEMINI`, `REELS_LLM_BASE_URL_GROQ`, `REELS_LLM_FAIL`.
- **22.11.2026** — итоги этапа 5 (субтитры):
  - Этап `subtitles` подключён в `Pipeline::standard` (зависимости — `SubtitleDeps`: папка шрифтов, `SubtitleParams`). Генератор ASS — чистая функция `pipeline::subtitles::ass::generate` (слова в отсчёте клипа, пресет, метрики шрифтов, параметры).
  - Контракты: `SubtitleStyleId`, `SubtitleStyleInfo`; `JobOptions.subtitleStyle` по умолчанию `"classic"` (`"default"` и неизвестные → `classic` с записью в `job.log`); формат `subs/<clipId>.ass` (холст, отсчёт от клипа, безопасная зона, шрифты через `fontsdir`).
  - IPC: `list_subtitle_styles`; debug — `export_subtitle_preview`, `subtitle_fonts_dir`.
  - Данные: `subs/<clipId>.ass`; debug-превью субтитров в `preview/`; шрифты — `<resource_dir>/fonts/` (в git `src-tauri/resources/fonts/`, версии и SHA256 — `binaries/VERSIONS.md` / `versions.json`, лицензии OFL — `resources/licenses/`).
  - Новые модули: `pipeline/subtitles/`; на фронтенде `src/dev/SubtitlesDev.tsx`. Очистка `preview/` в `highlights::preview` теперь узнаёт клип по началу имени файла.
  - Зависимости: `ttf-parser` 0.25 (без features по умолчанию, только `std`).
  - Отладка: `REELS_SUBS_SAFEZONE`; тесты: `REELS_UPDATE_GOLDEN`.
- **22.11.2026** — итоги этапа 6 (рендер, кроп по центру):
  - Этап `render` подключён в `Pipeline::standard` (зависимости — `RenderDeps`: hw-провайдер, папка шрифтов, `RenderParams`, отладочные подмены). Рендер одного клипа — `pipeline::render::clip::render_clip` (для этапа 9); точка расширения кропа — `CropPlan` (сейчас `Center`).
  - Контракты: `source.json` + необязательные `color`, `sar`, `frameRate`, `avgFrameRate`; формат `out/<clipId>.mp4` и `out/render.json`; выход этапа `render` — папка `out/`.
  - IPC (только debug): `get_render_report`; `open_path` открывает и папки внутри папки задачи.
  - Новые модули: `pipeline/render/`, `jobs/ffmpeg_run.rs` (на нём теперь и `StageCtx::run_ffmpeg`); `job.log` — записи с меткой клипа; `examples/render_args.rs`, `scripts/render-check.ps1` + `scripts/render-check/`; на фронтенде `src/dev/RenderDev.tsx`, типы `RenderReport`, `ClipRenderReport`, `ColorInfo` в `ipc.ts`.
  - Зависимостей не добавлено.
  - Отладка: `REELS_RENDER_ENCODER`, `REELS_RENDER_PARALLEL`, `REELS_RENDER_BREAK_HW`, `REELS_RENDER_FAIL`.
- **24.11.2026** — итоги этапа 8 (слежение за лицом):
  - Этап `facetrack` подключён в `Pipeline::standard` (зависимости — `FacetrackDeps`: источник рамок `FaceSource`, `FacetrackParams`, отладка); заглушек в стандартном конвейере больше нет (`StubStage` — только тесты, `REELS_STUB_SEC` / `REELS_STUB_FAIL` убраны). Детекция — MediaPipe в WebView (главный поток + Web Worker), трек — Rust; рендер — `CropPlan::Track` (выражение `x(t)`) и `CropPlan::Blur`.
  - Контракты: новые `track/<clipId>.faces.json`, `track/index.json`, `ClipCrop`; `track/<clipId>.json` + `schemaVersion`, `faceShare`, `cuts`; `render.json` и `JobResult.items` + `crop`.
  - IPC: `save_track` заменён на `save_faces`; новые `facetrack_progress`, `facetrack_pending`; debug — `facetrack_extract`, `get_track`, `recompute_track`, `export_track_preview`. События `facetrack://request`, `facetrack://cancel`.
  - Данные: `frames/<clipId>/` (JPEG 320 px 4 к/с + `cuts.txt`), `track/`; asset protocol + `frames/*/*.jpg`; CSP + `'wasm-unsafe-eval'`, `connect-src 'self'`.
  - Новые модули: `pipeline/facetrack/`, `examples/facetrack_eval.rs`; на фронтенде `src/facetrack/` (runner, pool, detector, worker, models, bench), `src/dev/FacetrackDev.tsx`; `public/mediapipe/`, `scripts/copy-mediapipe.mjs`.
  - Зависимости: npm `@mediapipe/tasks-vision` 1.2.2 (Apache-2.0); крейтов нет. Версии, размеры и SHA256 WASM и модели — `binaries/VERSIONS.md` / `versions.json`, лицензия — `resources/licenses/MediaPipe-Apache-2.0.txt`, «О программе».
  - Отладка: `REELS_FACETRACK`, `REELS_FACETRACK_TIMEOUT`.
- **26.11.2026** — итоги этапа 9 (интерфейс):
  - Экраны: Import (drop + опции: язык из 100, число роликов 3–10, стиль с образцом, кадр; запоминаются), Progress (ETA общего времени по `stageMs`/`sourceDurationSec`, подтверждение отмены), **Clips** (вместо Results: сетка карточек, скрытые, «Стиль для всех», «Добавить свой клип», очередь перерендера); редактор клипа (прокси-плеер с кропом и субтитрами по кадру, обрезка по словам, текст, стиль, кадр и ручной сдвиг, «Отменить изменения», «Вернуть как предложил AI», «Применить»). Экспорт остаётся автоматическим: «Скопировать» у карточки и «Скопировать снова».
  - Контракты: `JobOptions.crop`, `subtitleStyle` + `"none"`; `state.json` + `sourceDurationSec`, `stageMs`; `clips.json` — поля правки (`origin`, `hidden`, `original`, `subtitleStyle`, `crop`, `cropOverrides`, `cropX`, `words`, `rev`), `score?`, `provider: "user"`, клипы `u01…`; `render.json` и `export.json` + `rev`; `JobResult.items` + поля правки, `sourceProblem`; `StyleOption` вместо `SubtitleStyleInfo`; новые `ProxyInfo`, `SubtitleLayout`, `ClipEditorData`, `ClipEvent`.
  - IPC: `get_transcript` (постоянная), `get_clip_editor`, `ensure_proxy`, `ensure_proxy_range`, `snap_clip_bounds`, `subtitle_layout`, `update_clip`, `add_clip`, `set_clip_hidden`, `reset_clip`, `set_style_for_all`, `rerender_clips`, `cancel_rerender`, `get_busy`; событие `clip://progress`.
  - Данные: `proxy/` в папке задачи; asset protocol + `proxy/*.mp4`, `$RESOURCE/fonts/*.ttf`; CSP + `font-src`. Окно 1280×800, минимум 1024×680.
  - Конвейер: рендер без субтитров (`ass: Option`), стиль и слова по клипу на этапе `subtitles`, опция кадра задачи в `facetrack`, проверка длины 15–60 с; `sidecar` — пониженный приоритет (фоновые прокси); `JobHooks.after_done`.
  - Новые модули: `clips/`, `jobs/rerender.rs`, `commands/edit.rs`, `pipeline/transcribe/languages.rs`; на фронтенде `ui/`, `lib/strings.ts` и др., `components/clips/`, `components/editor/`, `screens/Clips.tsx` (вместо `Results.tsx`), `store/options.ts`, `store/toasts.ts`, `hooks/useHotkeys.ts`; токены — `@theme` в `index.css`.
  - Зависимостей не добавлено.
  - Отладка: `REELS_RERENDER_FAIL`, `REELS_RERENDER_DELAY`.
- **28.11.2026** — итоги этапа 10 (настройки, ключи, мастер, «Турбо», английский):
  - Новый `<appData>/settings.json` (`Settings`): мастер пройден, язык интерфейса, режим и модель распознавания (+ время согласия на «Турбо»), папка роликов, опции новых видео (перенесены из localStorage этапа 9 один раз). Решение «показывать мастер» — по наличию ключей и моделей.
  - Контракты: `JobOptions.transcription`, `uiLanguage`; `transcript.json` — `backend: "groq"`, `model: "whisper-large-v3-turbo"`, `fallbackReason`, `p` у Groq; `JobResult.transcriptFallback`; `ModelInfo` + `effective`, `selected`, `inUse`, `download`; новые `SettingsView`, `SettingsPatch`, `ModelProgress` с `done`/`cancelled`/`error`. Тексты для пользователя — на языке задачи (было «по-русски»), `job.log` — по-английски.
  - IPC: `get_settings`, `set_settings(patch)`, `open_output_dir`; постоянные `download_model`, `cancel_model_download`, `delete_model`; событие `model://progress` — постоянное.
  - Данные: `groq-asr.json` и временная `turbo/` в папке задачи; выбор корня папки роликов (старые задачи — в свою папку).
  - Интерфейс: экраны `Settings` и `Onboarding`, ⚙ / Ctrl+, на всех экранах, индикатор загрузки модели, бейдж «Турбо» на Import, предупреждение об откате «Турбо» на «Роликах»; `ApiKeysDialog` заменён на `components/ApiKeys`; английский каталог строк, переключение на лету.
  - Rust: модули `settings/` (вместо `settings.rs`), `i18n/` (каталог ru/en, сторож кириллицы для Rust и TS), `pipeline/transcribe/groq/`, `models/shared.rs`; `choose_model`: `REELS_WHISPER_MODEL` → настройка → железо.
  - Зависимости: feature `stream` у `reqwest` и `tokio-util` (`io`) — потоковая отправка multipart; features `Win32_Globalization` у `windows` (язык Windows). i18n-библиотек нет.
  - Отладка: `REELS_DATA_DIR`, `REELS_KEYRING_SERVICE` (и в release), `REELS_GROQ_ASR_FAIL`, `REELS_GROQ_ASR_PART_MB`.
- **29.11.2026** — итоги этапа 11 (сборка и распространение):
  - Репозиторий на GitHub `reeesx3/reels-maker` (публичный с 30.11.2026, secret scanning и push protection включены); история переписана на noreply-адрес автора, служебный ref Codex удалён. Релизы — там же; зависимости — pre-release `deps-ffmpeg-<тег BtbN>` (архив BtbN + исходники FFmpeg, скриптов BtbN и всех библиотек сборки).
  - CI: `ci.yml`, `deps.yml`, `release.yml` (`windows-2022`, тег `v*` → черновик), composite `.github/actions/binaries`; Rust 1.100.0 и Node 26.13.0 закреплены; `versions.json`: `ffmpeg.mirror`, `whisper.build` (генератор, флаги, MSVC), `vulkanSdk`, `ciSmoke`.
  - Версия — одна (`tauri.conf.json`, скрипт `bump-version.mjs`), первая — `0.11.0`; `CHANGELOG.md` (RU + EN) → текст релиза и заметки обновления.
  - Обновление: `tauri-plugin-updater` (Rust), модуль `update/`, команды `check_update`, `install_update`, `cancel_update`, `get_update_state`, события `update://available`, `update://progress`; `settings.json` → `updates { autoCheck, lastCheckAt? }`; баннер и раздел «Обновления»; `REELS_UPDATER_ENDPOINT` (debug). Ключ подписи — minisign `F7E06A4DB6024C3F`; секреты CI `TAURI_SIGNING_PRIVATE_KEY(_PASSWORD)`.
  - Установщик: RU / EN по языку Windows без окна выбора, WebView2 — встроенный загрузчик, хук деинсталлятора (ключи), эталон файлов `installer-files.txt`. «О программе» — ссылки на наши копии исходников.
  - Потоки whisper на GPU — не больше логических ядер. `REELS_DATA_DIR` / `REELS_KEYRING_SERVICE` остаются в release.
- **23.11.2026** — итоги этапа 7 (сквозной MVP):
  - Drop или выбор файла сразу создаёт задачу и запускает обработку; после `render` ролики копируются в `<Видео>\Reels Maker\<имя>\` (экспорт — не этап, `export/`); экран результатов `Results` с превью 9:16 (asset protocol, область `jobs/*/out/*.mp4`, CSP включена); диалог ключей AI `components/ApiKeysDialog` в release; история готовых задач на Import.
  - Контракты: `export.json` (= `ExportInfo`), `JobResult`; `state.json` `error.code` + `source_missing`, `source_changed`; `job://progress` + `stage: "export"`, финальные 100 % с последним текстом этапа.
  - IPC: постоянные `get_job_result`, `export_clips(jobId, clipIds | null)`, `open_path(path)`, `reveal_path(path)`, `open_url(url)`, `open_job_log(jobId)`; убраны debug `get_clips`, `get_render_report`, `open_path(jobId, path)`.
  - `JobManager`: запуск с самого раннего недоделанного этапа (исправлен `cancelled` после успешного конца), экспорт после рендера, запрос питания `PowerRequestSystemRequired`, прогресс и мигание кнопки в панели задач, `job.log` с началом (система, опции) и итогом; падение во время экспорта → `done`; ошибка этапа из-за исходника → свой код. Заглушка `facetrack` мгновенная (`REELS_STUB_SEC` — только для проверок).
  - `audio`: проверка места на диске (`disk_full`). Названия этапов: «Выбор лучших моментов», «Создание роликов», строка «Копирование в папку».
  - Новые модули: `export/`, `shell.rs` (`open_in_shell` перенесён из `sidecar.rs`), `power.rs`, `run_info.rs`, `jobs/result.rs`; на фронтенде `screens/Results.tsx`, `components/ApiKeysDialog.tsx`, `DoneJobCard`; `store/app.ts` — экран `"results"`.
  - Зависимости: новых крейтов нет; feature `protocol-asset` у `tauri`; features `Win32_System_Power`, `Win32_System_Com`, `Win32_UI_Shell_Common` у `windows`.
  - Отладка: `REELS_EXPORT_DIR`, `REELS_EXPORT_FAIL`; `REELS_STUB_SEC` без значения по умолчанию.
