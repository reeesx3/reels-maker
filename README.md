# Reels Maker

Десктоп-программа для Windows: из горизонтального видео делает вертикальные ролики 9:16 с субтитрами.

Стек: Tauri 2 (Rust) + React + TypeScript + Vite + Tailwind, состояние — Zustand.

## Как пользоваться (MVP)

1. Перетащите видео в окно (или «Выбрать файл») — обработка начинается сразу, без кнопок.
2. Экран прогресса: анализ видео → извлечение звука → распознавание речи → выбор лучших моментов →
   кадрирование → субтитры → создание роликов → копирование в папку. Кадрирование следит за лицом
   говорящего (MediaPipe прямо в окне программы, без сети); если лиц в клипе мало (слайды,
   природа) — ролик с размытым фоном и кадром целиком. Окно можно свернуть: по окончании кнопка в
   панели задач мигает, во время обработки на ней виден прогресс, компьютер не уходит в сон.
3. Готовые ролики копируются в `<Видео>\Reels Maker\<имя исходника>\` как `01 — <заголовок>.mp4`,
   `02 — …` (если «Видео» недоступна — `<Документы>\Reels Maker\…`). Экран результатов: превью 9:16,
   «Открыть», «Показать в папке», «Открыть папку».
4. Ключи AI (Gemini, Groq — бесплатные) — «Ключи AI» в шапке. Без ключа или без сети моменты
   выбирает сама программа, причина видна на экране результатов, «Повторить с AI» выбирает
   моменты заново без повторного распознавания речи.
5. Готовые задачи — на главном экране в «Готовые». Удаление задачи не удаляет скопированные ролики.

При ошибке — понятный текст, «Повторить» (с упавшего этапа) и «Открыть журнал» (`job.log`:
сведения о системе, команды, итог с временем этапов). Данные задач —
`%LOCALAPPDATA%\com.reeesx3.reelsmaker\jobs\<id>\`.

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

### Выбор моментов (AI)

Цепочка источников: Gemini (`gemini-3.1-flash-lite`) → Groq (`openai/gpt-oss-120b`) → локальная
эвристика. Без ключей и без интернета клипы всё равно будут: их выберет эвристика, а в
`clips.json` (`meta.fallbackReason`) появится объяснение, почему без AI.

**Ключи.** Бесплатные ключи: [aistudio.google.com/apikey](https://aistudio.google.com/apikey) (Gemini),
[console.groq.com/keys](https://console.groq.com/keys) (Groq). В dev-сборке их вводят в dev-панели,
блок «Ключи AI»: «Сохранить» (в Windows Credential Manager, служба `ReelsMaker`, записи
`gemini_api_key` / `groq_api_key`), «Проверить» (различает неверный ключ, регион, квоту и отсутствие
сети), «Удалить». На фронтенд уходит только маска ключа. В debug-сборке ключи можно задать и
переменными окружения — они перекрывают хранилище (в dev-панели пометка «из окружения»):

```powershell
$env:REELS_GEMINI_KEY = Read-Host "Gemini key"
```

```powershell
$env:REELS_GROQ_KEY = Read-Host "Groq key"
```

Gemini недоступен в России и Беларуси, Groq — в России, Китае и ещё нескольких странах; приложение
это распознаёт и сразу переходит к следующему источнику (обход ограничений не предлагает). На
бесплатном тарифе Gemini присланный текст транскрипта Google может использовать для улучшения своих
продуктов; аудио в облако не уходит.

**Отладочные переменные (только debug-сборка):**

- `REELS_LLM_FORCE=gemini|groq|heuristic` — использовать только этот источник.
- `REELS_LLM_FAIL=gemini:429,groq:region` — имитация сбоев без сетевого запроса: `429`, `500`,
  `region`, `badkey`, `badjson`, `timeout`.
- `REELS_GEMINI_MODEL`, `REELS_GROQ_MODEL` — другая модель; `REELS_GEMINI_THINKING` — уровень
  размышлений Gemini (`minimal`, `low`, `medium`).
- `REELS_LLM_BASE_URL_GEMINI`, `REELS_LLM_BASE_URL_GROQ` — другой адрес API (локальный сервер в
  тестах, недоступный адрес для проверки работы без интернета).

**Что смотреть.** В папке задачи: `clips.json` (клипы и `meta`), `highlights.raw.json` (по каждому
запросу — источник, модель, часть, токены, время, HTTP-код, ответ модели или текст ошибки; без
ключей и без транскрипта), `job.log` (цепочка источников, повторы и их причины, отброшенные клипы,
итог). На экране обработки dev-сборки — таблица клипов и кнопка «Превью»: быстрый перекод фрагмента
(360p, без кропа и субтитров) в `preview/<clipId>.mp4`, чтобы на слух проверить начало и конец.

**Оценка на готовом транскрипте** (сравнение провайдеров, уровней размышления и версий промпта):

```powershell
cargo run --manifest-path src-tauri/Cargo.toml --example highlights_eval -- <папка задачи | transcript.json> --provider gemini --out report.md
```

Параметры: `--provider gemini|groq|heuristic` (без него — вся цепочка), `--count N`, `--min S`,
`--max S`, `--thinking minimal|low|medium`, `--model ID`, `--out файл.md`, `-v` (лог в stderr),
`--replay` (без сети: заново прогнать разбор, привязку и отбор на ответах Gemini из
`highlights.raw.json` папки задачи — для сравнения порогов `HighlightParams`).
Отчёт: по каждому клипу время, длительность, score, title, hook, полный текст, проверка
инвариантов; итог — токены, время, число запросов.

**Тесты с настоящими API** (нужны `REELS_GEMINI_KEY` / `REELS_GROQ_KEY`):

```powershell
cargo test --manifest-path src-tauri/Cargo.toml --lib live_ -- --ignored --test-threads=1
```

### Субтитры

Этап `subtitles` пишет `subs/<clipId>.ass` для каждого клипа (холст 1080×1920, время от начала
клипа, текст в безопасной зоне x 192–888, y 288–1248). Шрифты в ASS не встроены — они лежат в
`src-tauri/resources/fonts/` (в dev-сборке — `src-tauri/target/debug/fonts/`, в установленной
программе — `<папка программы>\fonts\`) и подключаются явно.

**Превью в dev-панели.** На экране прогресса готовой задачи блок «dev: субтитры»: выбор стиля,
«Превью субтитров cNN» — ASS выбранным стилем в `preview/` и быстрый кроп 9:16 540×960 без
субтитров и с вшитыми (открывается сам), плюс команда mpv с кнопкой «Скопировать». Рамка
безопасной зоны на превью — переменная окружения при запуске приложения:

```powershell
$env:REELS_SUBS_SAFEZONE = "1"; npm run tauri dev
```

**Проверка в mpv** (видео без субтитров + ASS + вшитые шрифты, системные Montserrat/Inter не нужны):

```powershell
mpv "<папка задачи>\preview\c01.916.mp4" --sub-file="<папка задачи>\preview\c01.classic.ass" --sub-fonts-dir="src-tauri\target\debug\fonts"
```

mpv ставится так: `winget install shinchiro.mpv`.

Файл этапа (`subs\c01.ass`) проверяется так же — поверх `preview\c01.916.mp4`: оба отсчитывают
время от начала клипа. С ключом `-v` mpv пишет в лог, какие шрифты выбрал libass.

**Golden-файлы** (`src-tauri/src/pipeline/subtitles/golden/`) обновляются только явно, после
просмотра diff:

```powershell
$env:REELS_UPDATE_GOLDEN = "1"; cargo test --manifest-path src-tauri/Cargo.toml --lib subtitles::tests::golden_files; Remove-Item Env:REELS_UPDATE_GOLDEN
```

Интеграционные тесты с ffmpeg (безопасная зона по `bbox`, лог libass, цвета после кодирования):
`cargo test --manifest-path src-tauri/Cargo.toml --lib subtitles -- --ignored`.

### Рендер

Этап `render` пишет `out/<clipId>.mp4` (1080×1920 H.264 High, AAC 48 кГц стерео, −14 LUFS) и
отчёт `out/render.json`. Энкодер — лучший рабочий по железу (`hw.bestEncoder`), запасной —
libx264; клипы идут параллельно (AMF/QSV/NVENC — до 3 процессов, libx264 — 2).

**Из dev-панели.** На экране прогресса задачи с готовыми субтитрами блок «dev: рендер»: кнопка
«Рендер» (`run_pipeline(jobId, "render")`, прогресс — как у других этапов), после него таблица из
`out/render.json` (статус, энкодер, время, размер, битрейт, громкость до → после) и кнопки
«Открыть ролик» / «Открыть папку out». Подробности по каждому клипу — в `job.log` (команды с меткой
клипа, откаты энкодера, громкость, проверка файла).

**Отладочные переменные** (только debug, задаются при запуске приложения):

| Переменная                       | Что делает                                                           |
| -------------------------------- | -------------------------------------------------------------------- |
| `REELS_RENDER_ENCODER=<энкодер>` | `h264_nvenc`, `h264_qsv`, `h264_amf` или `libx264` вместо выбранного |
| `REELS_RENDER_PARALLEL=<n>`      | размер пула                                                          |
| `REELS_RENDER_BREAK_HW=1`        | аппаратный энкодер получает неверную опцию — проверка отката         |
| `REELS_RENDER_FAIL=<clipId>`     | этот клип падает и на libx264 — проверка частичного успеха           |

```powershell
$env:REELS_RENDER_ENCODER = "libx264"; $env:REELS_RENDER_PARALLEL = "2"; npm run tauri dev
```

Интеграционные тесты с ffmpeg (форматы исходников, синхронность, цвета, громкость, HDR, отмена,
откат): `cargo test --manifest-path src-tauri/Cargo.toml --lib render -- --ignored`.

**Проверка энкодера на другом ПК** (например, с NVIDIA) без Rust и Node: установите программу из
этой ветки и запустите скрипт — он берёт ffmpeg установленной программы и прогоняет те же
аргументы, что строит приложение (`scripts/render-check/render-args.json`), при пуле 1–4:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\render-check.ps1
```

Нужна вся папка `scripts` (скрипт читает `scripts\render-check\`). Параметры: `-Encoders
h264_nvenc,libx264`, `-Pools 1,2,3,4`, `-AppDir "<папка программы>"`, `-Report <файл>`. Итог —
текстовый отчёт на рабочем столе (`render-check-report.txt`). После изменения параметров рендера
файлы аргументов пересоздаются: `cargo run --manifest-path src-tauri/Cargo.toml --example render_args`.

### Кадрирование (слежение за лицом)

Этап `facetrack`: ffmpeg извлекает кадры клипов (320 px, 4 к/с, `frames/<clipId>/`) и находит
склейки на полной частоте; детекция лиц — MediaPipe в окне программы (главный поток + Web
Worker, `src/facetrack/`); трек кропа считает Rust (`track/<clipId>.json`, сырые рамки —
`track/<clipId>.faces.json`, сводка — `track/index.json`). WASM MediaPipe копируется из
`node_modules` в `public/mediapipe/wasm/` скриптом `scripts/copy-mediapipe.mjs` (запускается сам
перед `npm run dev` и `npm run build`). Если окно не ответило (MediaPipe не загрузился и т. п.) —
ролики по центру с предупреждением, задача не падает.

В dev-сборке на экране обработки — блок «dev: кадрирование»: кадр с рамками всех лиц, главное
лицо, кроп и склейки, график траектории, «Пересчитать трек» с другими параметрами (без
повторной детекции) и «Превью с рамкой» (360p, рамка кропа поверх полного кадра).

**Отладочные переменные** (только debug):

| Переменная                      | Что делает                                                                            |
| ------------------------------- | ------------------------------------------------------------------------------------- |
| `REELS_FACETRACK=center`        | все клипы по центру, без детекции                                                     |
| `REELS_FACETRACK=blur`          | все клипы — размытый фон                                                              |
| `REELS_FACETRACK=off`           | окно не вызывается — проверка пути «детектор не ответил» (центр + предупреждение)     |
| `REELS_FACETRACK_TIMEOUT=<сек>` | сколько ждать ответа окна (по умолчанию 30 с до первого ответа и 15 с между ответами) |

В консоли dev-сборки (`localStorage`): `facetrack.worker = "off"` — без второго детектора в Worker,
`facetrack.workerDelegate = "cpu"` — Worker на CPU (для замеров).

Пересчёт треков по сохранённым рамкам без приложения (калибровка параметров):

```powershell
cargo run --manifest-path src-tauri/Cargo.toml --example facetrack_eval -- "<папка задачи>	rack"
```

### Экспорт и результаты

После этапа `render` ролики копируются в папку пользователя (`export/`, не этап конвейера; итог —
`export.json` в папке задачи). Повторный экспорт той же задачи идёт в ту же папку: свои
неизменённые файлы заменяются, изменённые и чужие остаются, совпавшие имена получают ` (2)`.

**Отладочные переменные** (только debug, читаются при каждом экспорте):

| Переменная                | Что делает                                                                           |
| ------------------------- | ------------------------------------------------------------------------------------ |
| `REELS_EXPORT_DIR=<путь>` | корневая папка экспорта вместо `<Видео>\Reels Maker` (проверки без мусора в «Видео») |
| `REELS_EXPORT_FAIL=1`     | копирование падает — проверка «Скопировать снова»                                    |

```powershell
$env:REELS_EXPORT_DIR = "$env:TEMP\reels-export"; npm run tauri dev
```

Сквозной тест (настоящие ffmpeg и whisper, эвристика, экспорт и повторный экспорт; нужен эталон
`scripts\make-tts-fixture.ps1` и модель `REELS_TEST_MODEL`, по умолчанию `base`):

```powershell
cargo test --manifest-path src-tauri/Cargo.toml --lib -- --ignored --nocapture --test-threads=1 jobs::e2e_tests
```

Запрос «не засыпать» во время обработки виден в `powercfg /requests` (командная строка от
администратора, раздел SYSTEM: «Reels Maker обрабатывает видео»).

## Сборка установщика

```powershell
npm run tauri build
```

Результат: `src-tauri/target/release/bundle/nsis/Reels Maker_<версия>_x64-setup.exe`.
