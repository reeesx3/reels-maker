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
- Транскрипция: whisper.cpp локально (по умолчанию), Groq Whisper large-v3-turbo — опциональный режим «Турбо».
- Выбор моментов: цепочка **Gemini `gemini-3.1-flash-lite`** (бесплатный ключ, `thinkingLevel: low`) → **Groq `openai/gpt-oss-120b`** (строгий `json_schema`, `reasoning_effort: low`) → **локальная эвристика** (без сети). Ключи — в Windows Credential Manager. Отказ всех AI — не ошибка: клипы выбирает эвристика, пользователь видит причину (`meta.fallbackReason`).
- Лица: MediaPipe Face Detector (JS) в WebView, только по выбранным фрагментам.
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
│  ├─ screens/               # Import, Progress, Results (+ Clips, Settings позже)
│  ├─ components/            # DropZone, AboutDialog, JobCard (+ DoneJobCard), ApiKeysDialog (+ ApiKeysPanel)
│  │                         #   (+ Player, ClipCard, Trimmer, SubtitleEditor... — этап 9)
│  ├─ hooks/                 # useJob — подписка на job://state и job://progress
│  ├─ dev/                   # DevPanel, WhisperDev, HighlightsDev, SubtitlesDev, RenderDev — только в dev-сборке
│  │                         #   (import.meta.env.DEV); ключи AI — тот же ApiKeysPanel
│  ├─ facetrack/             # MediaPipe + сглаживание траектории
│  ├─ lib/ipc.ts             # единственная точка вызова Tauri (правило ESLint) + все типы контрактов
│  ├─ lib/                   # format.ts, jobs.ts — вспомогательные функции UI
│  └─ store/                 # Zustand (app.ts: экран "import" | "progress" | "results" и задача)
├─ scripts/
│  ├─ fetch-ffmpeg.ps1       # скачать закреплённый ffmpeg, проверить SHA256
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
│  │  ├─ commands/           # Tauri-команды (тонкий слой)
│  │  ├─ pipeline/           # probe, audio, transcribe/ (backend, stderr, words, filter, srt) — готовы;
│  │  │                      #   highlights/ (chunk, prompt + prompt.txt, schema, providers/{gemini,groq},
│  │  │                      #   run — цепочка источников, boundaries, select, heuristic, preview) — готов;
│  │  │                      #   subtitles/ (params, fonts, metrics, text, layout, styles, ass — чистый
│  │  │                      #   генератор, filter_path — путь в фильтре ffmpeg, preview — debug) — готов;
│  │  │                      #   render/ (params, graph — граф фильтров, encoder, args, loudness, pool,
│  │  │                      #   fallback — откат энкодера, verify — проверка файла, clip — render_clip,
│  │  │                      #   report — render.json) — готов; progress (парсер -progress и ETA)
│  │  ├─ models/             # модели whisper: таблица, загрузка (Range, повторы, зеркало), SHA256, импорт
│  │  ├─ jobs/               # задачи: mod (JobManager: этапы, экспорт после рендера, запрос питания, итог в job.log),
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
│  │  └─ settings.rs         # ключи API в Windows Credential Manager (keyring-core) + настройки (этап 10)
│  ├─ examples/
│  │  ├─ highlights_eval.rs  # оценка выбора моментов на готовом транскрипте → отчёт Markdown
│  │  └─ render_args.rs      # аргументы ffmpeg рендера → scripts/render-check/ (для render-check.ps1)
│  ├─ binaries/              # в git только .gitkeep, VERSIONS.md, versions.json
│  │  ├─ ffmpeg/             # ffmpeg.exe, ffprobe.exe, их DLL, LICENSE.txt
│  │  └─ whisper/            # whisper-cli.exe, whisper.dll, ggml*.dll, ggml-silero-v6.2.0.bin, LICENSE.txt
│  └─ resources/
│     ├─ licenses/           # тексты лицензий (входят в установщик)
│     └─ fonts/              # шрифты субтитров (OFL 1.1, в git): Montserrat-ExtraBold.ttf,
│                            #   Montserrat-Bold.ttf, Inter-SemiBold.ttf
└─ .github/workflows/        # сборка установщиков
```

**В установленном приложении** (`bundle.resources`): `<resource_dir>/bin/ffmpeg/`, `<resource_dir>/bin/whisper/`, `<resource_dir>/licenses/`, `<resource_dir>/fonts/` (шрифты субтитров). Каждая программа лежит в своей папке со своими DLL (Windows ищет DLL сначала в папке exe). В `tauri dev` та же раскладка в `target/debug/` (`bin/`, `licenses/`, `fonts/`).

**Запуск процессов** — только через `sidecar.rs`: аргументы массивом (без shell), `CREATE_NO_WINDOW`, таймаут и/или токен отмены (`CancellationToken`, один токен может убить несколько процессов), `kill_on_drop`, хвост stderr 64 КБ, построчное чтение stdout и stderr (`stderr_lines`, разделители `\n` и `\r`). Окружение наследуется, кроме `GGML_*` и `WHISPER_ARG_DEVICE` (убираются всегда); нужные переменные задаются явно (`SpawnOptions.env`). Каждый процесс сразу после запуска привязывается к Job Object приложения (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`): если приложение упало или его сняли через Диспетчер задач, дочерние процессы умирают вместе с ним. Пути с кириллицей и пробелами поддерживаются (покрыто тестом). `tauri-plugin-shell` не используем.

## Данные приложения

- `<appData>/hw.json` (Roaming) — кэш `HwInfo` (ключ: версия формата + версии приложения, ffmpeg, whisper + GPU и драйверы).
- `<appData>/whisper-gpu.json` — запомненный сбой GPU в whisper (`{ key, mode: "cpu" | "noCoopmat", reason, atMs }`); ключ — ключ кэша `hw` + модель, при смене ключа запись не действует. Сброс — «Перепроверить GPU» в dev-панели.
- `<localAppData>/models/` — модели whisper, общие для всех задач: `<file>.bin`, `<file>.bin.verified` (отметка о проверенном SHA256: размер + mtime), `<file>.bin.part` (недокачанный, переживает отмену — для докачки). Не входят в выходы этапов.
- Задачи: `<localAppData>/jobs/<jobId>/` (`%LOCALAPPDATA%`, а не Roaming: wav и кадры весят сотни МБ):
  `state.json` (пишет только `JobManager`) · `job.log` · `export.json` (пишет экспорт; не выход этапа — при перезапуске не удаляется) · `source.json` (ffprobe) · `audio.wav` (16 кГц моно, на шкале видео) · `whisper.json` (сырой вывод `-ojf`) · `transcript.json` · `transcript.words.srt` (только debug-экспорт) · `highlights.raw.json` (сырые ответы LLM: по каждому запросу провайдер, модель, часть, токены, время, HTTP-код, ответ или ошибка; без ключа и транскрипта) · `clips.json` · `preview/` (только debug, не выход этапа: `<clipId>.mp4`, превью субтитров `<clipId>.916.mp4`, `<clipId>.<стиль>.ass`, `<clipId>.<стиль>.mp4`; файлы клипов, которых нет в `clips.json`, удаляются) · `frames/<clipId>/` · `track/<clipId>.json` · `subs/<clipId>.ass` (выход этапа — папка `subs/`) · `out/<clipId>.mp4` + `out/render.json` (выход этапа `render` — папка `out/`)
  Пока этап — заглушка, вместо его выходов пишется маркер `stub-<stage>.txt`. Заглушка `facetrack` (до этапа 8) проходит мгновенно: только маркер, без ffmpeg; пауза — только с `REELS_STUB_SEC`. На экране прогресса строки «Кадрирование» нет.
- **Папка роликов:** `<Видео>\Reels Maker\<имя исходника без расширения>\` (`FOLDERID_Videos`, может быть в OneDrive); недоступна → `<Документы>\Reels Maker\…`; недоступна и она → ролики остаются в `out/` задачи (ошибка экспорта с текстом). Имя папки занято не этой задачей → ` (2)`, ` (3)`…; своя папка — из `export.json`. Файлы `01 — <title>.mp4`, `02 — …` (номер — позиция в `clips.json`), имена очищаются под Windows (≤ 80 символов, путь ≤ 240 UTF-16). Выбор папки — этап 10.
- **Превью в WebView** — asset protocol Tauri (`tauri` feature `protocol-asset`), область только `$APPLOCALDATA/jobs/*/out/*.mp4` (`*` не проходит через `\`, `..` отвергается; Range-запросы — 206). CSP включена (`media-src`/`img-src` — `asset:`, `http://asset.localhost`; в `devCsp` — ещё `ws://localhost:1420` для Vite).
- **Сон:** пока задача `running`, держится запрос `PowerRequestSystemRequired` («Reels Maker обрабатывает видео», видно в `powercfg /requests`); снимается при любом выходе из обработки (охранник в `RunGuard`, и при панике). Экран гаснуть может.
- Выходы этапов пишутся во временные имена `*.part` и атомарно переименовываются. Перед запуском этапа его старые выходы удаляются: любой этап можно перезапустить.
- Ключи API — Windows Credential Manager: служба `ReelsMaker`, записи `gemini_api_key`, `groq_api_key` (в «Диспетчере учётных данных» — `ReelsMaker:gemini_api_key`, хранение Local). Полный ключ на фронтенд не уходит; в `job.log`, `highlights.raw.json`, тексты ошибок и панику не попадает (проверено тестом).
- `job.log` — минимальный лог задачи: время, этап, команда (аргументы), PID, код возврата, длительность, при ошибке — хвост stderr (~50 строк).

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
  error?: { stage: Stage, message: string,          // по-русски, для пользователя; подробности — в job.log
            code?: "model_download" | "model_corrupt" | "disk_full"
                 | "source_missing"     // исходник не найден (удалён, флешка отключена) — «Повторить»
                 | "source_changed" },  // исходник изменился — «Создать задачу заново»
  options: JobOptions
}
type JobOptions = { language: "auto" | string, clipCount: number /*5*/, minSec: number /*15*/,
                    maxSec: number /*30*/,
                    subtitleStyle: SubtitleStyleId /*"classic"; "default" (старые state.json) и
                                                     неизвестные id → "classic" с записью в job.log*/ }

// transcript.json
{ language: string,                    // определённый whisper ("auto") или заданный в опциях
  duration: number,
  model: string,                       // "large-v3-turbo-q5_0"
  backend: "vulkan" | "cpu",
  words: { i: number, w: string, start: number, end: number,
           p: number }[] }             // p — средняя вероятность токенов слова, 0–1
// w — слово вместе с прилегающей пунктуацией, без ведущего пробела ("Привет,"); i — подряд с 0;
// start < end; слова идут по возрастанию времени и лежат в [0, duration]; секунды на шкале
// видео (те же, что в -ss рендера). Пустой результат — ошибка этапа «Речь не распознана…».
// clips.json
{ schemaVersion: 1,
  meta: { providers: ("gemini" | "groq" | "heuristic")[],   // кто реально дал клипы, по порядку частей
          models: string[], promptVersion: string, chunks: number,
          fallbackReason?: string,          // по-русски, для UI: почему без AI или почему частично Groq
          createdAt: number },
  clips: { id: string, startWord: number, endWord: number,
           start: number, end: number,      // секунды на шкале видео, с отступами (−0,15 / +0,30 с)
           title: string,                   // ≤ 60 символов, на языке видео
           hook: string,                    // ≤ 120, на языке видео
           score: number /*0-100; у эвристики 30–60*/,
           reason: string,                  // ≤ 200, по-русски
           provider: "gemini" | "groq" | "heuristic",
           status: "candidate" | "approved" | "rendered" | "error" }[] }
// Инварианты: clips отсортированы по score ↓; id — c01, c02, … в этом порядке; не пересекаются;
// minSec ≤ end−start ≤ maxSec; words[startWord−1].end ≤ start ≤ words[startWord].start;
// words[endWord].end ≤ end ≤ words[endWord+1].start; 0 ≤ start, end ≤ длительность видео.
// Ноль клипов — ошибка этапа «В видео нет фрагмента речи длиннее N с».

type SubtitleStyleId = "classic" | "box" | "minimal"     // «Классика» (по умолчанию), «Плашка», «Минимал»
type SubtitleStyleInfo = { id: SubtitleStyleId, name: string /*по-русски*/, isDefault: boolean,
                           font: string /*"Montserrat ExtraBold"*/, accent: string /*"#RRGGBB"*/ }
// subs/<clipId>.ass — для каждого клипа из clips.json (все статусы). Холст PlayRes 1080×1920,
// WrapStyle 2, ScaledBorderAndShadow yes, YCbCr Matrix TV.709; время от начала клипа (0 = clip.start),
// события в [0; end − start]; текст вместе с обводкой, тенью, плашкой и пиком «прыжка» — в
// безопасной зоне x 192–888, y 288–1248 (строка на ~60 % высоты, центр y 1150). Шрифты не
// встроены ([Fonts] нет): их подключают fontsdir фильтра subtitles и --sub-fonts-dir у mpv.
// На каждое слово строки — одно событие с \an5\pos; подсветка — \t(…\1c…) внутри события.

type LlmProvider = "gemini" | "groq"
type ApiKeyStatus = { provider: LlmProvider, set: boolean, masked: string | null /*"AIza…x4Q"*/, fromEnv: boolean }
type ApiKeyCheck  = { ok: boolean, code: "ok" | "invalid_key" | "region" | "quota" | "network" | "other",
                      message: string }   // по-русски
// track/<clipId>.json
{ clipId: string, srcW: number, srcH: number, cropW: number, cropH: number,
  mode: "track" | "blur", keyframes: { t: number /*от начала клипа*/, x: number }[] }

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
  warnings: string[],                   // по-русски, для UI: HDR без тонмаппинга, апскейл, откат на libx264, частичный успех…
  clips: { id: string,
           status: "done" | "error",
           file?: string,               // "out/c01.mp4" (относительно папки задачи)
           encoder?: EncoderName,       // кто реально дал файл
           width?: number, height?: number, fps?: string /*"30000/1001"*/,
           durationSec?: number, sizeBytes?: number, bitrate?: number /*бит/с, файл целиком*/,
           loudness?: { mode: "linear" | "dynamic" | "skipped",
                        inputI: number | null, outputI: number | null, truePeak: number | null },
           hdr: "pq" | "hlg" | null, tonemapped?: boolean,
           ms: number,                  // время рендера клипа, включая замер громкости
           error?: string }[] }         // по-русски; подробности — в job.log
// Этап done, если готов хотя бы один ролик; ни одного → ошибка этапа. clips.json рендер не меняет.

// export.json — в папке задачи, пишет экспорт (атомарно); не выход этапа
{ schemaVersion: 1,
  dir: string,                          // абсолютный путь папки с роликами (out/ задачи при откате)
  at: number,                           // мс Unix-времени
  files: { clipId: string, path: string /*абсолютный*/, sizeBytes: number, mtimeMs: number }[],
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
           error?: string }[] }         // по-русски; render "done", а файла нет → error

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

// ModelInfo (list_models, import_model)
{ id: string, file: string, sizeBytes: number, installed: boolean,
  recommended: boolean }               // её возьмёт распознавание (по железу или REELS_WHISPER_MODEL)
```

**События:**

- `job://progress`: `{ jobId, stage, pct, etaSec?, message? }` — не чаще 10 раз в секунду на задачу, 0 и 100 отправляются всегда; финальные 100 % идут с последним текстом этапа. ETA — только после ≥3 % и ≥2 с, сглаженная. `stage: "export"` — копирование в папку пользователя (не этап; задача в это время `running`, все этапы `done`).
- `job://state`: полный `JobState` при каждой смене статуса задачи или этапа.
- Только debug: `model://progress` — `{ modelId, phase: "waiting" | "download" | "verify", done, total }` при загрузке модели из dev-панели.

**IPC-команды:**

- `get_hw_info(refresh?)` · `get_about`
- `create_job(path, options) -> JobState` — проверяет файл, создаёт папку и `state.json` (`idle`), ничего не запускает.
- `get_job(jobId) -> JobState` · `list_jobs() -> JobState[]` (новые сверху; повреждённый `state.json` пропускается с записью в лог) · `delete_job(jobId)` (для запущенной задачи — ошибка).
- `run_pipeline(jobId, fromStage?)` — не блокирует, дальше всё идёт событиями. Без `fromStage` — с первого этапа, который не `done`; с `fromStage` этот этап и следующие сбрасываются в `pending`, их выходы удаляются. Одна задача за раз: для второй — ошибка «Уже идёт обработка "<файл>"». Перед запуском сверяется отпечаток исходника.
- `cancel_job(jobId)` — можно вызывать повторно; возвращается, когда процессы убиты и состояние записано.
- `get_api_keys() -> ApiKeyStatus[]` · `set_api_key(provider, key | null)` (`null` — удалить; снимает запомненный в сеансе сбой источника) · `test_api_key(provider) -> ApiKeyCheck` (лёгкий запрос: Gemini — `models/<model>`, Groq — `/models`).
- `list_models() -> ModelInfo[]` · `import_model(modelId, path) -> ModelInfo` — проверяет размер и SHA256 и копирует файл в папку моделей (через `.part` и rename, исходный не трогает); при несовпадении — ошибка «Это не файл модели <id>».
- `list_subtitle_styles() -> SubtitleStyleInfo[]` — пресеты для экрана Import (этап 9).
- `get_job_result(jobId) -> JobResult` — всё для экрана результатов одним вызовом.
- `export_clips(jobId, clipIds | null) -> ExportInfo` — скопировать готовые ролики в папку пользователя: `null` — все («Скопировать снова»), список — только эти клипы (этап 9; записи остальных в `export.json` сохраняются). Ошибка копирования — в `ExportInfo.error`; для идущей задачи — ошибка команды.
- `open_path(path)` (программа по умолчанию, `ShellExecuteW`) · `reveal_path(path)` (Проводник с выделением, `SHOpenFolderAndSelectItems`) — только пути внутри папки задач и папок из `export.json` (канонизация: `..`, другой диск, ссылки наружу — ошибка «Открывать можно только ролики и папки программы»).
- `open_url(url)` — только `https://aistudio.google.com/…` и `https://console.groq.com/…`.
- `open_job_log(jobId)` — `job.log` задачи в программе по умолчанию («Открыть журнал»).
- Позже: `update_clip(jobId, clip)` · `save_track(jobId, track)` · `get_settings` / `set_settings`

**Жизненный цикл задачи:** отмена → этап `pending`, задача `cancelled`, временные файлы этапа удалены, готовые этапы остаются `done`. Закрытие окна во время обработки → то же, но `interrupted`. После падения приложения задачи `running` при старте становятся `interrupted` (этап `running` → `pending`). Возобновление ручное: карточки «Продолжить» / «Удалить» на экране Import. Запуск «с этапа X», когда раньше остался недоделанный этап, начинается с недоделанного.
**Экспорт:** сразу после успешного `render` в этом же запуске `JobManager` копирует ролики (задача `running`, все этапы `done`, прогресс `stage: "export"`, тот же токен отмены). Ошибка, отмена или закрытие окна во время копирования → задача `done`, итог в `export.json` (`.part` удалены). Падение приложения во время копирования → при старте задача `done`. Ошибка этапа при пропавшем/изменённом исходнике получает код `source_missing`/`source_changed`.
**`job.log`:** в начале запуска — версия, ОС, CPU/ОЗУ, GPU с драйверами, энкодер, модель whisper, опции, исходник; в конце — «итог»: результат, время каждого этапа и экспорта, роликов готово из скольких, источник моментов, папка и итог копирования. Без ключей и текста транскрипта.
**Панель задач:** прогресс на кнопке (общий по весам этапов, красный при ошибке — снимается при фокусе окна), по окончании (`done`/`error`) при окне не в фокусе — мигание (`request_user_attention`).

**Только debug** (`cfg(debug_assertions)`): `probe_file(path) -> SourceInfo`, `job_dir(jobId) -> string` — для dev-панели и строки «dev:» экрана прогресса; `download_model(modelId) -> ModelInfo`, `delete_model(modelId)`, `whisper_gpu_info() -> WhisperGpuInfo` (выбор устройства и `whisper-gpu.json`), `reset_whisper_gpu()`, `get_transcript(jobId) -> Transcript`, `export_transcript_srt(jobId) -> path` (SRT «одно слово — одна реплика» рядом с `transcript.json`), `export_clip_preview(jobId, clipId) -> path` (`-ss` до входа, 360p, `libx264 ultrafast`, без кропа и субтитров → `preview/<clipId>.mp4`), `export_subtitle_preview(jobId, clipId, styleId?) -> { video, videoWithSubs, ass }` (ASS выбранным стилем — без стиля стилем задачи — в `preview/`, не в `subs/`; кроп по центру 9:16 540×960, `-ss`/`-t` до входа, `libx264 ultrafast`, без субтитров и с вшитыми), `subtitle_fonts_dir() -> string` (для команды mpv `--sub-fonts-dir`). Убраны на этапе 7: `get_clips`, `get_render_report` (→ `get_job_result`), `open_path(jobId, path)` (→ постоянная `open_path(path)`).
**Отладочные переменные окружения:**

- `REELS_HW_FORCE_CPU=1` (только debug) — GPU и аппаратные энкодеры считаются недоступными, кэш `hw.json` не используется.
- `REELS_STUB_SEC=<сек>` — длительность этапа-заглушки (без переменной заглушка мгновенная).
- `REELS_STUB_FAIL=<stage>` (только debug) — заглушка этого этапа падает на середине.
- `REELS_WHISPER_MODEL=<id>` — модель whisper вместо рекомендованной (выбор в настройках — этап 10).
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
- `REELS_EXPORT_DIR=<путь>` (только debug) — корневая папка экспорта вместо `<Видео>\Reels Maker` (проверки, чтобы не засорять «Видео»).
- `REELS_EXPORT_FAIL=1` (только debug) — экспорт падает (проверка «Скопировать снова»). Обе читаются при каждом экспорте.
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
- **23.11.2026** — итоги этапа 7 (сквозной MVP):
  - Drop или выбор файла сразу создаёт задачу и запускает обработку; после `render` ролики копируются в `<Видео>\Reels Maker\<имя>\` (экспорт — не этап, `export/`); экран результатов `Results` с превью 9:16 (asset protocol, область `jobs/*/out/*.mp4`, CSP включена); диалог ключей AI `components/ApiKeysDialog` в release; история готовых задач на Import.
  - Контракты: `export.json` (= `ExportInfo`), `JobResult`; `state.json` `error.code` + `source_missing`, `source_changed`; `job://progress` + `stage: "export"`, финальные 100 % с последним текстом этапа.
  - IPC: постоянные `get_job_result`, `export_clips(jobId, clipIds | null)`, `open_path(path)`, `reveal_path(path)`, `open_url(url)`, `open_job_log(jobId)`; убраны debug `get_clips`, `get_render_report`, `open_path(jobId, path)`.
  - `JobManager`: запуск с самого раннего недоделанного этапа (исправлен `cancelled` после успешного конца), экспорт после рендера, запрос питания `PowerRequestSystemRequired`, прогресс и мигание кнопки в панели задач, `job.log` с началом (система, опции) и итогом; падение во время экспорта → `done`; ошибка этапа из-за исходника → свой код. Заглушка `facetrack` мгновенная (`REELS_STUB_SEC` — только для проверок).
  - `audio`: проверка места на диске (`disk_full`). Названия этапов: «Выбор лучших моментов», «Создание роликов», строка «Копирование в папку».
  - Новые модули: `export/`, `shell.rs` (`open_in_shell` перенесён из `sidecar.rs`), `power.rs`, `run_info.rs`, `jobs/result.rs`; на фронтенде `screens/Results.tsx`, `components/ApiKeysDialog.tsx`, `DoneJobCard`; `store/app.ts` — экран `"results"`.
  - Зависимости: новых крейтов нет; feature `protocol-asset` у `tauri`; features `Win32_System_Power`, `Win32_System_Com`, `Win32_UI_Shell_Common` у `windows`.
  - Отладка: `REELS_EXPORT_DIR`, `REELS_EXPORT_FAIL`; `REELS_STUB_SEC` без значения по умолчанию.
