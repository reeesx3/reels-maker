#Requires -Version 5.1
<#
.SYNOPSIS
  Собирает whisper.cpp (Vulkan + CPU) из закреплённого тега и раскладывает результат
  в src-tauri/binaries/whisper/.

.DESCRIPTION
  Тег, коммит, генератор CMake, флаги и цель сборки берутся из src-tauri/binaries/versions.json
  (whisper, whisper.build); версии MSVC и Vulkan SDK сверяются с whisper.build.msvcToolset и
  vulkanSdk.version (в CI несовпадение — ошибка). Тот же скрипт собирает whisper.cpp в CI.
  Исходники клонируются в src-tauri/binaries/.download/ (в git не попадают).

  Одна сборка на все машины:
    - GGML_VULKAN + GGML_BACKEND_DL: бэкенды — отдельные DLL, выбираются при запуске.
      Нет Vulkan-драйвера — ggml-vulkan.dll не загрузится и работает CPU.
    - GGML_CPU_ALL_VARIANTS: несколько вариантов CPU-бэкенда (SSE4.2/AVX2/AVX-512...),
      подходящий выбирается при запуске. GGML_NATIVE=OFF — не привязываемся к CPU сборщика.
    - CUDA не собираем: её DLL весят сотни МБ, а Vulkan покрывает NVIDIA/AMD/Intel.
    - Статический CRT (/MT): установщик не ставит VC++ Redistributable, а сам Tauri
      тоже линкует CRT статически. Проверяется через dumpbin /dependents.
  vulkan-1.dll не поставляем — её даёт видеодрайвер.

  Рядом с whisper-cli кладётся модель Silero VAD (ggml, ~0,9 МБ, MIT): она скачивается
  по закреплённой ревизии из versions.json (whisperVad) и проверяется по SHA256.

  В whisper-cli.exe встраивается манифест с activeCodePage=UTF-8. Без него whisper-cli
  получает аргументы в кодовой странице системы (cp1251), а загрузчик модели
  переводит путь как UTF-8 и падает (0xC0000409) на любом пути с кириллицей — например,
  если имя пользователя Windows русское. С манифестом (Windows 10 1903+) аргументы,
  fopen и загрузчик модели одинаково работают в UTF-8.

.PARAMETER Clean
  Удалить папку сборки и собрать с нуля.

.PARAMETER NoBuild
  Без сборки: только шаги после неё для уже лежащих бинарников — манифест UTF-8 и
  модель Silero VAD.
#>
[CmdletBinding()]
param([switch]$Clean, [switch]$NoBuild)

$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$binaries = Join-Path $root 'src-tauri\binaries'
$versions = Get-Content -Raw -Encoding UTF8 (Join-Path $binaries 'versions.json') | ConvertFrom-Json
$wh = $versions.whisper

$srcDir = Join-Path $binaries ".download\whisper.cpp-$($wh.version)"
# Папка сборки — по короткому пути вне репозитория. Вложенный проект vulkan-shaders-gen
# (ExternalProject) создаёт очень глубокие папки, и с длинным префиксом MSBuild FileTracker
# упирается в MAX_PATH (error FTK1011).
$buildDir = Join-Path $env:LOCALAPPDATA "rmb\wh-$($wh.version)"
$dest = Join-Path $binaries 'whisper'

# ---------------------------------------------------------------------------
# Модель Silero VAD
# ---------------------------------------------------------------------------

function Install-VadModel {
  $vad = $versions.whisperVad
  $cacheDir = Join-Path $binaries '.download'
  New-Item -ItemType Directory -Force $cacheDir | Out-Null
  $cached = Join-Path $cacheDir $vad.file
  $ok = $false
  if (Test-Path -LiteralPath $cached) {
    $ok = (Get-FileHash -Algorithm SHA256 -LiteralPath $cached).Hash.ToLower() -eq $vad.sha256
  }
  if (-not $ok) {
    Write-Host "Скачивание $($vad.file) ($($vad.size) байт)..."
    $part = "$cached.part"
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Invoke-WebRequest -UseBasicParsing -Uri $vad.url -OutFile $part
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $part).Hash.ToLower()
    if ($hash -ne $vad.sha256) {
      Remove-Item -LiteralPath $part -Force
      throw "SHA256 модели VAD не совпал: $hash, ожидался $($vad.sha256)"
    }
    Move-Item -LiteralPath $part -Destination $cached -Force
  }
  New-Item -ItemType Directory -Force $dest | Out-Null
  Copy-Item -LiteralPath $cached -Destination (Join-Path $dest $vad.file) -Force
  Write-Host "Silero VAD: $($vad.file) (SHA256 проверен)"
}

# ---------------------------------------------------------------------------
# Манифест UTF-8 для whisper-cli.exe
# ---------------------------------------------------------------------------

function Set-Utf8Manifest {
  $exe = Join-Path $dest 'whisper-cli.exe'
  $mt = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\mt.exe" -ErrorAction SilentlyContinue |
    Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
  if (-not $mt) { throw 'Не найден mt.exe (Windows SDK из VS Build Tools)' }
  $manifest = Join-Path $env:TEMP 'reels-whisper-utf8.manifest'
  $xml = @'
<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly manifestVersion="1.0" xmlns="urn:schemas-microsoft-com:asm.v1">
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
    </windowsSettings>
  </application>
</assembly>
'@
  [IO.File]::WriteAllText($manifest, $xml, (New-Object Text.UTF8Encoding $false))
  # -updateresource дополняет манифест линкера (asInvoker), а не заменяет его.
  & $mt -nologo -manifest $manifest "-updateresource:$exe;#1"
  if ($LASTEXITCODE -ne 0) { throw "mt.exe завершился с кодом $LASTEXITCODE" }
  $check = Join-Path $env:TEMP 'reels-whisper-check.manifest'
  & $mt -nologo "-inputresource:$exe;#1" "-out:$check"
  if (-not (Select-String -LiteralPath $check -Pattern 'activeCodePage' -Quiet)) {
    throw 'Манифест UTF-8 не встроился в whisper-cli.exe'
  }
  Remove-Item -LiteralPath $manifest, $check -Force
  Write-Host 'whisper-cli.exe: манифест activeCodePage=UTF-8 встроен'
}

if ($NoBuild) {
  if (-not (Test-Path -LiteralPath (Join-Path $dest 'whisper-cli.exe'))) {
    throw "Нет $dest\whisper-cli.exe — сначала соберите без -NoBuild"
  }
  Set-Utf8Manifest
  Install-VadModel
  exit 0
}

# ---------------------------------------------------------------------------
# Проверка инструментов
# ---------------------------------------------------------------------------

$missing = New-Object System.Collections.Generic.List[string]

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vsPath = $null
if (Test-Path -LiteralPath $vswhere) {
  $vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
}
if (-not $vsPath) {
  $missing.Add("Visual Studio Build Tools 2022 с нагрузкой «Разработка классических приложений на C++»:`n    https://visualstudio.microsoft.com/visual-cpp-build-tools/")
}

$cmake = (Get-Command cmake -ErrorAction SilentlyContinue).Source
if (-not $cmake -and $vsPath) {
  $bundled = Join-Path $vsPath 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
  if (Test-Path -LiteralPath $bundled) { $cmake = $bundled }
}
if (-not $cmake) {
  $missing.Add("CMake 3.21+ (или компонент «C++ CMake tools for Windows» в VS Build Tools):`n    https://cmake.org/download/")
}

$git = (Get-Command git -ErrorAction SilentlyContinue).Source
if (-not $git) {
  $missing.Add("Git:`n    https://git-scm.com/download/win")
}

$vulkanSdk = $env:VULKAN_SDK
if (-not $vulkanSdk) { $vulkanSdk = [Environment]::GetEnvironmentVariable('VULKAN_SDK', 'Machine') }
if (-not $vulkanSdk -or -not (Test-Path -LiteralPath (Join-Path $vulkanSdk 'Bin\glslc.exe'))) {
  $missing.Add("Vulkan SDK (переменная VULKAN_SDK и glslc.exe). После установки перезапустите терминал:`n    https://vulkan.lunarg.com/sdk/home#windows")
}

$dumpbin = $null
if ($vsPath) {
  $dumpbin = Get-ChildItem -Path (Join-Path $vsPath 'VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe') -ErrorAction SilentlyContinue |
    Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
}

if ($missing.Count -gt 0) {
  Write-Host "Не хватает инструментов для сборки whisper.cpp:" -ForegroundColor Red
  foreach ($m in $missing) { Write-Host "  - $m" }
  exit 1
}
$env:VULKAN_SDK = $vulkanSdk

Write-Host "MSVC:       $vsPath"
Write-Host "CMake:      $cmake"
Write-Host "Vulkan SDK: $vulkanSdk"

# Версия MSVC: бинарники в кэше CI и локальная сборка должны собираться одним мажором
# (versions.json → whisper.build.msvcToolset). В CI несовпадение — ошибка, локально — предупреждение.
$toolset = Get-ChildItem -Path (Join-Path $vsPath 'VC\Tools\MSVC') -Directory -ErrorAction SilentlyContinue |
  Sort-Object Name -Descending | Select-Object -First 1 -ExpandProperty Name
Write-Host "MSVC toolset: $toolset (ожидается $($wh.build.msvcToolset).*)"
if (-not $toolset -or -not $toolset.StartsWith("$($wh.build.msvcToolset).")) {
  $msg = "MSVC $toolset не совпадает с whisper.build.msvcToolset = $($wh.build.msvcToolset) в versions.json"
  if ($env:CI -eq 'true') { throw $msg } else { Write-Warning $msg }
}
$expectedVk = $versions.vulkanSdk.version
if ($expectedVk -and (Split-Path -Leaf $vulkanSdk) -ne $expectedVk) {
  $msg = "Vulkan SDK $(Split-Path -Leaf $vulkanSdk) не совпадает с vulkanSdk.version = $expectedVk в versions.json"
  if ($env:CI -eq 'true') { throw $msg } else { Write-Warning $msg }
}

# ---------------------------------------------------------------------------
# Исходники
# ---------------------------------------------------------------------------

if (-not (Test-Path -LiteralPath (Join-Path $srcDir '.git'))) {
  New-Item -ItemType Directory -Force (Split-Path -Parent $srcDir) | Out-Null
  & $git -c advice.detachedHead=false clone --depth 1 --branch $wh.version $wh.repo $srcDir
  if ($LASTEXITCODE -ne 0) { throw "git clone завершился с кодом $LASTEXITCODE" }
}
$head = (& $git -C $srcDir rev-parse HEAD).Trim()
if ($head -ne $wh.commit) {
  throw "Тег $($wh.version) указывает на $head, а в versions.json записан $($wh.commit). Тег перевесили? Проверьте вручную."
}
Write-Host "whisper.cpp $($wh.version) ($head)"

# Свои патчи к закреплённому тегу: scripts/patches/whisper.cpp-<тег>-*.patch.
# Повторный запуск безопасен: уже применённый патч пропускается.
$patches = @(Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'patches') -Filter "whisper.cpp-$($wh.version)-*.patch" -ErrorAction SilentlyContinue | Sort-Object Name)
foreach ($patch in $patches) {
  $ErrorActionPreference = 'Continue'
  & $git -C $srcDir apply --ignore-whitespace --reverse --check $patch.FullName *> $null
  $applied = $LASTEXITCODE -eq 0
  if (-not $applied) { & $git -C $srcDir apply --ignore-whitespace $patch.FullName }
  $code = $LASTEXITCODE
  $ErrorActionPreference = 'Stop'
  if ($applied) { Write-Host "Патч уже применён: $($patch.Name)"; continue }
  if ($code -ne 0) { throw "Не удалось применить $($patch.Name) (код $code)" }
  Write-Host "Патч применён: $($patch.Name)"
}

# ---------------------------------------------------------------------------
# Сборка
# ---------------------------------------------------------------------------

if ($Clean -and (Test-Path -LiteralPath $buildDir)) { Remove-Item -Recurse -Force $buildDir }

$build = $wh.build
$configure = @('-S', $srcDir, '-B', $buildDir, '-G', $build.generator, '-A', $build.platform) + @($build.cmakeFlags)
Write-Host "CMake: $($configure[4..($configure.Count - 1)] -join ' ')"
& $cmake @configure
if ($LASTEXITCODE -ne 0) { throw "cmake configure завершился с кодом $LASTEXITCODE" }

& $cmake --build $buildDir --config Release --target $build.target --parallel
if ($LASTEXITCODE -ne 0) { throw "cmake --build завершился с кодом $LASTEXITCODE" }

$outDir = Join-Path $buildDir 'bin\Release'
if (-not (Test-Path -LiteralPath (Join-Path $outDir 'whisper-cli.exe'))) {
  throw "Не найден $outDir\whisper-cli.exe"
}

# ---------------------------------------------------------------------------
# Раскладка
# ---------------------------------------------------------------------------

New-Item -ItemType Directory -Force $dest | Out-Null
Get-ChildItem -LiteralPath $dest -Force | Where-Object Name -ne '.gitkeep' | Remove-Item -Recurse -Force

$files = @(Get-Item -LiteralPath (Join-Path $outDir 'whisper-cli.exe'))
$files += Get-ChildItem -LiteralPath $outDir -Filter '*.dll' |
  Where-Object { $_.Name -like 'ggml*.dll' -or $_.Name -eq 'whisper.dll' }
foreach ($f in $files) { Copy-Item -LiteralPath $f.FullName -Destination $dest }
Copy-Item -LiteralPath (Join-Path $srcDir 'LICENSE') -Destination (Join-Path $dest 'LICENSE.txt')
# Штамп версии: whisper-cli не умеет печатать свою версию, приложение читает этот файл.
Set-Content -LiteralPath (Join-Path $dest 'version.txt') -Value "$($wh.version) $head" -Encoding ASCII
Set-Utf8Manifest
Install-VadModel

# ---------------------------------------------------------------------------
# Проверки
# ---------------------------------------------------------------------------

if ($dumpbin) {
  $crt = @()
  foreach ($f in Get-ChildItem -LiteralPath $dest -Include '*.exe', '*.dll' -Recurse) {
    $deps = & $dumpbin /nologo /dependents $f.FullName | Where-Object { $_ -match '^\s+\S+\.dll\s*$' } | ForEach-Object { $_.Trim() }
    $bad = $deps | Where-Object { $_ -match '^(vcruntime|msvcp|concrt|vcomp)\d' }
    if ($bad) { $crt += "$($f.Name): $($bad -join ', ')" }
    if ($deps -contains 'vulkan-1.dll') { Write-Host "  $($f.Name) зависит от vulkan-1.dll (даёт драйвер)" }
  }
  if ($crt.Count -gt 0) {
    throw "Найдены зависимости от VC++ Redistributable, а установщик его не ставит:`n  $($crt -join "`n  ")"
  }
  Write-Host 'dumpbin: зависимостей от VC++ Redistributable нет'
} else {
  Write-Warning 'dumpbin не найден — проверка зависимостей от CRT пропущена'
}

# whisper-cli печатает справку в stderr; в PowerShell 5.1 перенаправленный stderr нативной
# программы при ErrorActionPreference=Stop считается ошибкой, поэтому временно Continue.
$ErrorActionPreference = 'Continue'
& (Join-Path $dest 'whisper-cli.exe') --help *> $null
$helpExit = $LASTEXITCODE
$ErrorActionPreference = 'Stop'
if ($helpExit -ne 0) { throw "whisper-cli --help завершился с кодом $helpExit (не хватает DLL?)" }
Write-Host 'whisper-cli --help: OK'

$sizeMb = [math]::Round(((Get-ChildItem -LiteralPath $dest -File | Measure-Object Length -Sum).Sum / 1MB), 1)
Write-Host "Готово: $($files.Count) файлов, $sizeMb МБ в $dest"
Get-ChildItem -LiteralPath $dest -File | Sort-Object Name | ForEach-Object { '  {0,-28} {1,8:N1} МБ' -f $_.Name, ($_.Length / 1MB) }
