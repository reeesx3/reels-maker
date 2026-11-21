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
- `build-whisper.ps1` проверяет инструменты, клонирует whisper.cpp по тегу, собирает его
  (Vulkan + CPU) и кладёт `whisper-cli.exe` и DLL в `src-tauri/binaries/whisper/`.
  Первая сборка занимает 5–15 минут.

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
cargo test --manifest-path src-tauri/Cargo.toml -- --ignored
```

### Отладка определения железа

- `REELS_HW_FORCE_CPU=1` (только debug-сборка): GPU и аппаратные энкодеры считаются
  недоступными, кэш `hw.json` не используется.
- Проверка на машине без GPU: [Windows Sandbox](https://learn.microsoft.com/windows/security/application-security/application-isolation/windows-sandbox/)
  через `scripts/sandbox-nogpu.ps1`: vGPU выключен, остаётся только Microsoft Basic Render
  Driver. Скрипт монтирует в песочницу папку с собранным установщиком
  (`src-tauri/target/release/bundle/nsis/`).

## Сборка установщика

```powershell
npm run tauri build
```

Результат: `src-tauri/target/release/bundle/nsis/Reels Maker_<версия>_x64-setup.exe`.
