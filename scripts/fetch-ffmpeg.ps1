#Requires -Version 5.1
<#
.SYNOPSIS
  Скачивает закреплённую сборку FFmpeg (BtbN, win64-gpl-shared) и раскладывает её
  в src-tauri/binaries/ffmpeg/.

.DESCRIPTION
  Версия, адреса и SHA256 архива берутся из src-tauri/binaries/versions.json.
  Источники по порядку: своё зеркало (ffmpeg.mirror.url — pre-release deps-ffmpeg-<тег> в
  репозитории проекта), затем BtbN (ffmpeg.url). SHA256 сверяется всегда.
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

# Скачать URL в файл. Ассет релиза GitHub при заданном GITHUB_TOKEN качается через API —
# так он доступен и пока репозиторий приватный (в CI токен даёт сам Actions).
function Get-Url([string]$url, [string]$outFile) {
  $headers = @{ 'User-Agent' = 'reels-maker-fetch-ffmpeg' }
  if ($env:GITHUB_TOKEN -and $url -match '^https://github\.com/([^/]+/[^/]+)/releases/download/([^/]+)/([^/]+)$') {
    $repo, $tag, $file = $Matches[1], $Matches[2], $Matches[3]
    $auth = @{ 'User-Agent' = $headers['User-Agent']; Authorization = "Bearer $env:GITHUB_TOKEN"; Accept = 'application/vnd.github+json' }
    $rel = Invoke-RestMethod -UseBasicParsing -Headers $auth -Uri "https://api.github.com/repos/$repo/releases/tags/$tag"
    $asset = $rel.assets | Where-Object name -eq $file | Select-Object -First 1
    if (-not $asset) { throw "в релизе $tag нет файла $file" }
    $auth['Accept'] = 'application/octet-stream'
    Invoke-WebRequest -UseBasicParsing -Headers $auth -Uri $asset.url -OutFile $outFile
  } else {
    Invoke-WebRequest -UseBasicParsing -Headers $headers -Uri $url -OutFile $outFile
  }
}

if ($Force -or -not (Test-Path -LiteralPath $archive) -or (Get-Sha256 $archive) -ne $ff.sha256) {
  [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
  $partial = "$archive.part"
  # Сначала своё зеркало (pre-release deps-ffmpeg-* в репозитории проекта), потом BtbN:
  # autobuild-теги BtbN со временем удаляются. SHA256 сверяется для любого источника.
  $sources = @()
  if ($ff.mirror -and $ff.mirror.url) { $sources += [pscustomobject]@{ Name = 'зеркало'; Url = $ff.mirror.url } }
  $sources += [pscustomobject]@{ Name = 'BtbN'; Url = $ff.url }
  $errors = @()
  $got = $false
  foreach ($s in $sources) {
    Write-Host "Скачиваю $($ff.archive) ($($s.Name))"
    Write-Host "  из $($s.Url)"
    try {
      Get-Url $s.Url $partial
      $hash = Get-Sha256 $partial
      if ($hash -ne $ff.sha256) { throw "SHA256 не совпадает: $hash, ожидался $($ff.sha256)" }
      Move-Item -Force -LiteralPath $partial -Destination $archive
      Write-Host "  источник: $($s.Name)"
      $got = $true
      break
    } catch {
      Remove-Item -LiteralPath $partial -Force -ErrorAction SilentlyContinue
      $errors += "  $($s.Name): $($_.Exception.Message)"
      Write-Warning "Источник «$($s.Name)» не подошёл: $($_.Exception.Message)"
    }
  }
  if (-not $got) {
    throw "Не удалось скачать архив FFmpeg ни из одного источника:`n$($errors -join "`n")`n" +
      "Если пропали и зеркало, и тег BtbN $($ff.buildTag) — выберите новую сборку на " +
      "https://github.com/BtbN/FFmpeg-Builds/releases, обновите versions.json и VERSIONS.md и создайте зеркало (deps.yml)."
  }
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
# Без «| Select-Object -First 1»: он обрывает вывод ffmpeg, и код возврата скрипта становится ненулевым.
$ver = & (Join-Path $dest 'ffmpeg.exe') -hide_banner -version
if ($LASTEXITCODE -ne 0) { throw "ffmpeg -version завершился с кодом $LASTEXITCODE" }
$ver[0]
exit 0
