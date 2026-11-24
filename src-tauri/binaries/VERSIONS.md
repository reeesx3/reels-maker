# Версии sidecar-бинарников

Сами бинарники в git не лежат. Их получают скрипты из `scripts/` (см. README, раздел
«Подготовка бинарников»). Машиночитаемая копия этих данных — [`versions.json`](versions.json):
её читают скрипты, а приложение встраивает при сборке (окно «О программе»).
При обновлении версии меняйте оба файла.

## FFmpeg

| Поле              | Значение                                                                                                                          |
| ----------------- | --------------------------------------------------------------------------------------------------------------------------------- |
| Сборка            | BtbN FFmpeg-Builds, `win64-gpl-shared`, ветка `n8.1`                                                                              |
| Версия            | `n8.1.3-39-g660b5aa7db` (ветка `release/8.1`, тег `n8.1.3` + 39 коммитов)                                                         |
| Исходники FFmpeg  | <https://git.ffmpeg.org/gitweb/ffmpeg.git/commit/660b5aa7db>                                                                      |
| Autobuild-тег     | `autobuild-2026-11-20-12-40`                                                                                                      |
| Сборочные скрипты | [`7f2a6b1050d302144de8366afa37a75e46f326aa`](https://github.com/BtbN/FFmpeg-Builds/tree/7f2a6b1050d302144de8366afa37a75e46f326aa) |
| Архив             | `ffmpeg-n8.1.3-39-g660b5aa7db-win64-gpl-shared-8.1.zip` (90,9 МБ)                                                                 |
| SHA256 архива     | `08d62c2d6550231d0d618d5fbe78429f11744a50a0c61b380c0b2b0991f3824c`                                                                |
| Лицензия          | GPL-3.0-or-later (`--enable-gpl --enable-version3`)                                                                               |
| В приложении      | `ffmpeg.exe`, `ffprobe.exe`, 7 DLL из `bin/`, `LICENSE.txt`: ~193 МБ без сжатия                                                   |

Нужные для проекта возможности сборки: `libass`, `libx264`, `h264_nvenc`, `h264_qsv`, `h264_amf`.

Autobuild-теги BtbN со временем удаляются. CI (этап 11) должен хранить у себя копию архива
и сверять её с SHA256 выше.

## whisper.cpp

| Поле      | Значение                                                                 |
| --------- | ------------------------------------------------------------------------ |
| Тег       | `v1.9.5`                                                                 |
| Коммит    | `d1be6fde11ac6e0407606b4e42fe72d34add8037`                               |
| Исходники | <https://github.com/ggml-org/whisper.cpp/tree/v1.9.5>                    |
| Лицензия  | MIT                                                                      |
| Сборка    | своя, `scripts/build-whisper.ps1`: Vulkan + CPU (все варианты), без CUDA |

Флаги CMake:

```
-DGGML_VULKAN=ON -DGGML_BACKEND_DL=ON -DGGML_CPU_ALL_VARIANTS=ON -DGGML_NATIVE=OFF
-DBUILD_SHARED_LIBS=ON -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded -DGGML_OPENMP=OFF
```

`GGML_OPENMP=OFF` — чтобы не зависеть от `vcomp140.dll` из VC++ Redistributable (см. README).

Свои изменения поверх тега (применяет `scripts/build-whisper.ps1`):

| Что                                                                            | Зачем                                                                                                                                                                                         |
| ------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `scripts/patches/whisper.cpp-v1.9.5-dtw-short-window.patch`                    | DTW пропускается для окна короче медианного фильтра (< 0,14 с в конце аудио): иначе `WHISPER_ASSERT(filter_width < a->ne[2])` роняет whisper-cli. Токены такого окна остаются с `t_dtw = -1`. |
| Манифест `activeCodePage=UTF-8` в `whisper-cli.exe` (`mt.exe -updateresource`) | Без него аргументы приходят в кодовой странице системы, а загрузчик модели читает путь как UTF-8 и падает (`0xC0000409`) на пути с кириллицей. Нужен Windows 10 1903+.                        |

## Silero VAD

| Поле      | Значение                                                                                                               |
| --------- | ---------------------------------------------------------------------------------------------------------------------- |
| Файл      | `ggml-silero-v6.2.0.bin` (885 098 байт), рядом с `whisper-cli.exe` (`binaries/whisper/`, в установщике `bin/whisper/`) |
| Источник  | <https://huggingface.co/ggml-org/whisper-vad>, ревизия `9ffd54a1e1ee413ddf265af9913beaf518d1639b`                      |
| SHA256    | `2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987`                                                     |
| Исходники | <https://github.com/snakers4/silero-vad> (модель v6.2.0, переведена в формат ggml проектом whisper.cpp)                |
| Лицензия  | MIT (`resources/licenses/silero-vad-MIT.txt`)                                                                          |

Скачивается скриптом `scripts/build-whisper.ps1` (в том числе с `-NoBuild`) с проверкой SHA256.

## Модели whisper (скачиваются приложением, в установщик не входят)

Репозиторий <https://huggingface.co/ggerganov/whisper.cpp>, ревизия
`5359861c739e955e79d9a303bcbc70fb988958b1`, лицензия MIT. Размеры и SHA256 сверены с
`https://huggingface.co/api/models/ggerganov/whisper.cpp/tree/<ревизия>` и закреплены в
`src-tauri/src/models/mod.rs`:

| Файл                           | Байт        | SHA256                                                             |
| ------------------------------ | ----------- | ------------------------------------------------------------------ |
| `ggml-large-v3-turbo-q5_0.bin` | 574 041 195 | `394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2` |
| `ggml-small.bin`               | 487 601 967 | `1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b` |
| `ggml-base.bin`                | 147 951 465 | `60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe` |

В приложении whisper.cpp занимает ~56 МБ без сжатия (из них `ggml-vulkan.dll` — 43,5 МБ).

Собрано на: MSVC 14.44 (VS Build Tools 2022), CMake 3.31, Vulkan SDK 1.4.363.1. Хэши артефактов сборки не воспроизводимы между машинами, поэтому здесь не
записываются; для CI важны тег, коммит и флаги.

## Шрифты субтитров

Лежат в git: `src-tauri/resources/fonts/` → в установщике `<resource_dir>/fonts/` (`bundle.resources`).
Только статические TTF (variable-шрифты libass выбирает ненадёжно). Полная кириллица (`ё`, `й`,
`«»`, `—`, `№`, `…`) проверена по `cmap`. В ASS не встраиваются: их подключает `fontsdir` фильтра
`subtitles` (ffmpeg) и `--sub-fonts-dir` (mpv).

| Файл                       | Версия | Источник                                                                                                                                 | Байт    | SHA256                                                             |
| -------------------------- | ------ | ---------------------------------------------------------------------------------------------------------------------------------------- | ------- | ------------------------------------------------------------------ |
| `Montserrat-ExtraBold.ttf` | 9.000  | [JulietaUla/Montserrat@679ead9bcd](https://github.com/JulietaUla/Montserrat/tree/679ead9bcd0d6cef6d3712369dc49fe72e8bd8d7), `fonts/ttf/` | 455 468 | `d3ac6a843d3ba6d5cafd44cf39e437055c8aed7e261010f595f57d3c7b3e2c1b` |
| `Montserrat-Bold.ttf`      | 9.000  | то же                                                                                                                                    | 454 864 | `bc6e854971cea46b463be6f9eef4d9cd52f51cfc1fc0dd90c9d3e6483dc0ec61` |
| `Inter-SemiBold.ttf`       | 4.001  | [rsms/inter v4.1](https://github.com/rsms/inter/releases/tag/v4.1) (`e3a3d4c57d`), архив `Inter-4.1.zip`, `extras/ttf/`                  | 419 744 | `78a843fade9d4612a5567302fb595b56976eb5fcebf4fea5a5912d638bafcde3` |

Всего 1 330 076 байт (1,27 МиБ). Лицензия — SIL OFL 1.1 (`resources/licenses/Montserrat-OFL.txt`,
`Inter-OFL.txt`). Montserrat взят с коммита, а не с тега: последний тег `v7.222` (2021) — версия
7.222 с меньшим покрытием (970 символов против 1312); на Google Fonts Montserrat есть только variable.

Имена для стилей ASS (проверено по логу libass `fontselect`, шрифты в системе не установлены):
`Montserrat ExtraBold` (Bold=0) → `Montserrat-ExtraBold`; `Montserrat` (Bold=-1) → `Montserrat-Bold`;
`Inter SemiBold` (Bold=0) → `Inter-SemiBold`.

## MediaPipe (детекция лиц, этап 8)

Не sidecar: WASM и модель лежат во фронтенде (`dist/mediapipe/`), грузятся WebView с собственного
источника приложения — без CDN и сети. WASM копирует из `node_modules` скрипт
`scripts/copy-mediapipe.mjs` (`predev`/`prebuild`), в git его нет; модель — в git
(`public/mediapipe/models/`).

| Поле      | Значение                                                                |
| --------- | ----------------------------------------------------------------------- |
| Пакет     | `@mediapipe/tasks-vision` `1.2.2` (npm, точная версия в `package.json`) |
| Исходники | <https://github.com/google-ai-edge/mediapipe>                           |
| Лицензия  | Apache-2.0 (`resources/licenses/MediaPipe-Apache-2.0.txt`)              |

| Файл                                              | Размер, байт | SHA256                                                             |
| ------------------------------------------------- | ------------ | ------------------------------------------------------------------ |
| `mediapipe/wasm/vision_wasm_internal.js`          | 334 128      | `f2b9c17131ea79716ec6bf07b117a087b2749a6f8a1e2f1f2e77a9382092db5b` |
| `mediapipe/wasm/vision_wasm_internal.wasm`        | 14 603 354   | `f5bd25147ac89d506074293ce2675969b10e827180db95a0d9689c2ed80764ab` |
| `mediapipe/wasm/vision_wasm_module_internal.js`   | 334 166      | `72fba0ac8a4034ce9d63f68389df1dead52069409ea621688eedf97f01d4362f` |
| `mediapipe/wasm/vision_wasm_module_internal.wasm` | 14 603 372   | `b8927a2eebfe80dd98a426a210a9e820c8215168c06f3bcf5d4d09080f623db5` |
| `mediapipe/models/blaze_face_full_range.tflite`   | 1 083 786    | `3698b18f063835bc609069ef052228fbe86d9c9a6dc8dcb7c7c2d69aed2b181b` |

`vision_wasm_internal.*` — детектор в главном потоке, `vision_wasm_module_internal.*` — второй
детектор в Web Worker (module worker грузит ES-модульный вариант). Модель — BlazeFace
full-range, float16, версия 1:
<https://storage.googleapis.com/mediapipe-models/face_detector/blaze_face_full_range/float16/1/blaze_face_full_range.tflite>
(версия 1 совпадает с `latest` на 24.11.2026). Short-range сравнивалась и не взята: на средних
планах находила лицо в 18–62 % кадров (таблица — `claude/implementation-plan.md`, этап 8).

## Размер установщика (NSIS)

| Дата       | Состав                                                | Размер        |
| ---------- | ----------------------------------------------------- | ------------- |
| 2026-11-21 | приложение + FFmpeg, **без whisper.cpp**              | 56,75 МиБ     |
| 2026-11-21 | полный: приложение + FFmpeg + whisper.cpp             | **63,01 МиБ** |
| 2026-11-21 | этап 3: + reqwest (native-tls), Silero VAD (0,84 МиБ) | **64,08 МиБ** |
| 2026-11-22 | этап 4: keyring, выбор моментов                       | **64,18 МиБ** |
| 2026-11-22 | этап 5: + шрифты субтитров (1,27 МиБ без сжатия)      | **64,59 МиБ** |
