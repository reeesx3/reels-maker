#Requires -Version 5.1
<#
.SYNOPSIS
  Скачивает закреплённую сборку FFmpeg (BtbN, win64-gpl-shared) и раскладывает её
  в src-tauri/binaries/ffmpeg/.

.DESCRIPTION
  Версия, URL и SHA256 архива берутся из src-tauri/binaries/versions.json.
  Архив кэшируется в src-tauri/binaries/.download/, повторный запуск его не качает.
  В binaries/ffmpeg/ попадают ffmpeg.exe, ffprobe.exe, все DLL из bin/ и LICENSE.txt.
  ffplay, заголовки и import-библиотеки не нужны.

.PARAMETER Force
  Перекачать архив, даже если он уже есть в кэше.
#>
[CmdletBinding()]
param([switch]$Force)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue' # Invoke-WebRequest с прогресс-баром в разы медленнее
Add-Type -AssemblyName System.IO.Compression.FileSystem

$root = Split-Path -Parent $PSScriptRoot
$binaries = Join-Path $root 'src-tauri\binaries'
$versions = Get-Content -Raw -Encoding UTF8 (Join-Path $binaries 'versions.json') | ConvertFrom-Json
$ff = $versions.ffmpeg

$cacheDir = Join-Path $binaries '.download'
$archive = Join-Path $cacheDir $ff.archive
$dest = Join-Path $binaries 'ffmpeg'

function Get-Sha256([string]$path) {
  (Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash.ToLowerInvariant()
}

New-Item -ItemType Directory -Force $cacheDir | Out-Null

if ($Force -or -not (Test-Path -LiteralPath $archive) -or (Get-Sha256 $archive) -ne $ff.sha256) {
  Write-Host "Скачиваю $($ff.archive)"
  Write-Host "  из $($ff.url)"
  [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
  $partial = "$archive.part"
  try {
    Invoke-WebRequest -Uri $ff.url -OutFile $partial -UseBasicParsing
  } catch {
    throw "Не удалось скачать архив FFmpeg: $($_.Exception.Message)`n" +
      "Autobuild-теги BtbN со временем удаляются. Если тег $($ff.buildTag) пропал, " +
      "выберите новый на https://github.com/BtbN/FFmpeg-Builds/releases и обновите versions.json и VERSIONS.md."
  }
  Move-Item -Force -LiteralPath $partial -Destination $archive
}

$actual = Get-Sha256 $archive
if ($actual -ne $ff.sha256) {
  Remove-Item -LiteralPath $archive -Force
  throw "SHA256 архива не совпадает.`n  ожидался: $($ff.sha256)`n  получен:  $actual`nАрхив удалён."
}
Write-Host "SHA256 совпадает: $actual"

# Чистим папку назначения, но оставляем .gitkeep.
New-Item -ItemType Directory -Force $dest | Out-Null
Get-ChildItem -LiteralPath $dest -Force | Where-Object Name -ne '.gitkeep' | Remove-Item -Recurse -Force

$wanted = 0
$zip = [IO.Compression.ZipFile]::OpenRead($archive)
try {
  foreach ($entry in $zip.Entries) {
    # Пути в архиве: <корень>/bin/ffmpeg.exe, <корень>/LICENSE.txt, ...
    $parts = $entry.FullName -split '/'
    if ($parts.Count -lt 2 -or $entry.Name -eq '') { continue }
    $rel = ($parts[1..($parts.Count - 1)]) -join '/'
    $take = $rel -eq 'LICENSE.txt' -or $rel -eq 'bin/ffmpeg.exe' -or $rel -eq 'bin/ffprobe.exe' -or
      ($rel -like 'bin/*.dll' -and $parts.Count -eq 3)
    if (-not $take) { continue }
    $target = Join-Path $dest $entry.Name
    [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $target, $true)
    $wanted++
  }
} finally {
  $zip.Dispose()
}

foreach ($required in 'ffmpeg.exe', 'ffprobe.exe', 'LICENSE.txt') {
  if (-not (Test-Path -LiteralPath (Join-Path $dest $required))) {
    throw "В архиве не найден $required — структура архива изменилась?"
  }
}

$sizeMb = [math]::Round(((Get-ChildItem -LiteralPath $dest -File | Measure-Object Length -Sum).Sum / 1MB), 1)
Write-Host "Готово: $wanted файлов, $sizeMb МБ в $dest"
& (Join-Path $dest 'ffmpeg.exe') -hide_banner -version | Select-Object -First 1
