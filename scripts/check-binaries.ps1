#Requires -Version 5.1
<#
.SYNOPSIS
  Проверяет sidecar-бинарники перед сборкой установщика (в CI — перед черновиком релиза).

.DESCRIPTION
  - версии: `ffmpeg -version` и whisper/version.txt совпадают с versions.json;
  - dumpbin /dependents у whisper-cli.exe, whisper.dll и ggml*.dll: нет vcruntime*/msvcp*/
    vcomp*/concrt* (установщик не ставит VC++ Redistributable);
  - `ffmpeg -encoders`: libx264, h264_nvenc, h264_qsv, h264_amf; `-filters`: ass (libass);
  - `whisper-cli --help` запускается;
  - с -Model и -Audio — короткая транскрипция на CPU и сверка текста.
  Любое расхождение — код 1. С -Summary дописывает таблицу в Markdown (для $GITHUB_STEP_SUMMARY).

.PARAMETER Model
  Путь к модели ggml (например, ggml-base.bin) для транскрипции.

.PARAMETER Audio
  WAV 16 кГц для транскрипции (в CI — samples/jfk.wav из whisper.cpp).

.PARAMETER Expect
  Фраза, которая должна быть в распознанном тексте (без учёта регистра и знаков).

.PARAMETER Summary
  Файл, в который дописать отчёт в Markdown.
#>
[CmdletBinding()]
param(
  [string]$Model,
  [string]$Audio,
  [string]$Expect = 'ask not what your country can do for you',
  [string]$Summary
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$binaries = Join-Path $root 'src-tauri\binaries'
$versions = Get-Content -Raw -Encoding UTF8 (Join-Path $binaries 'versions.json') | ConvertFrom-Json
$ffDir = Join-Path $binaries 'ffmpeg'
$whDir = Join-Path $binaries 'whisper'
$ffmpeg = Join-Path $ffDir 'ffmpeg.exe'
$cli = Join-Path $whDir 'whisper-cli.exe'

$results = New-Object System.Collections.Generic.List[object]
function Add-Result([string]$name, [bool]$ok, [string]$detail) {
  $results.Add([pscustomobject]@{ Name = $name; Ok = $ok; Detail = $detail })
  $mark = if ($ok) { 'OK  ' } else { 'FAIL' }
  Write-Host "[$mark] $name — $detail"
}

# Запуск нативной программы с таймаутом. stdout и stderr — во временные файлы (порядок строк
# внутри каждого потока сохраняется), текст = stdout + stderr. При зависании процесс снимается,
# возвращается то, что успело выйти (Code = -1, TimedOut).
function Invoke-Native([string]$exe, [string[]]$arguments, [int]$timeoutSec = 120) {
  $out = [IO.Path]::GetTempFileName()
  $err = [IO.Path]::GetTempFileName()
  try {
    $argLine = ($arguments | ForEach-Object { if ($_ -match '[\s"]') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ } }) -join ' '
    $p = Start-Process -FilePath $exe -ArgumentList $argLine -NoNewWindow -PassThru `
      -RedirectStandardOutput $out -RedirectStandardError $err
    $null = $p.Handle # без этого Start-Process -PassThru не отдаёт ExitCode
    $timedOut = -not $p.WaitForExit($timeoutSec * 1000)
    if ($timedOut) { try { $p.Kill() } catch {} ; [void]$p.WaitForExit(5000) }
    $code = if ($timedOut) { -1 } else { $p.WaitForExit(); $p.ExitCode }
    $text = (Get-Content -Raw -LiteralPath $out) + "`n" + (Get-Content -Raw -LiteralPath $err)
    return [pscustomobject]@{ Code = $code; TimedOut = $timedOut; Text = $text.Trim() }
  } finally {
    Remove-Item -LiteralPath $out, $err -Force -ErrorAction SilentlyContinue
  }
}

# --- версии -----------------------------------------------------------------
$r = Invoke-Native $ffmpeg @('-hide_banner', '-version')
$first = ($r.Text -split "`n")[0]
Add-Result 'ffmpeg: версия' ($r.Code -eq 0 -and $first -like "ffmpeg version $($versions.ffmpeg.version)-*") $first

$stamp = (Get-Content -Raw -LiteralPath (Join-Path $whDir 'version.txt')).Trim()
$want = "$($versions.whisper.version) $($versions.whisper.commit)"
Add-Result 'whisper: version.txt' ($stamp -eq $want) $stamp

# --- зависимости от CRT -----------------------------------------------------
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
$dumpbin = Get-ChildItem -Path (Join-Path $vsPath 'VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe') -ErrorAction SilentlyContinue |
  Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
if (-not $dumpbin) {
  Add-Result 'dumpbin' $false 'dumpbin.exe не найден (нужен MSVC)'
} else {
  $bad = @()
  $files = @(Get-Item -LiteralPath $cli) + @(Get-ChildItem -LiteralPath $whDir -Filter '*.dll' |
      Where-Object { $_.Name -like 'ggml*.dll' -or $_.Name -eq 'whisper.dll' })
  foreach ($f in $files) {
    $deps = & $dumpbin /nologo /dependents $f.FullName | Where-Object { $_ -match '^\s+\S+\.dll\s*$' } | ForEach-Object { $_.Trim() }
    $crt = $deps | Where-Object { $_ -match '^(vcruntime|msvcp|concrt|vcomp)\d' }
    if ($crt) { $bad += "$($f.Name): $($crt -join ', ')" }
  }
  $detail = if ($bad) { $bad -join '; ' } else { "$($files.Count) файлов без vcruntime/msvcp/vcomp/concrt" }
  Add-Result 'dumpbin /dependents' ($bad.Count -eq 0) $detail
}

# --- энкодеры и libass ------------------------------------------------------
$enc = (Invoke-Native $ffmpeg @('-hide_banner', '-encoders')).Text
$missing = @('libx264', 'h264_nvenc', 'h264_qsv', 'h264_amf') | Where-Object { $enc -notmatch "\s$_\s" }
Add-Result 'ffmpeg -encoders' ($missing.Count -eq 0) $(if ($missing) { "нет: $($missing -join ', ')" } else { 'libx264, h264_nvenc, h264_qsv, h264_amf' })
$flt = (Invoke-Native $ffmpeg @('-hide_banner', '-filters')).Text
Add-Result 'ffmpeg -filters: ass' ($flt -match '\sass\s') 'libass'

# --- whisper-cli ------------------------------------------------------------
$r = Invoke-Native $cli @('--help')
Add-Result 'whisper-cli --help' ($r.Code -eq 0) "код $($r.Code)"

if ($Model -and $Audio) {
  $sw = [Diagnostics.Stopwatch]::StartNew()
  # -ng: только CPU (на раннере GPU нет; локально проверяем тот же путь, что и откат на CPU).
  # Потоки — физические ядра, как в приложении (transcribe::cpu_threads): без OpenMP пул потоков
  # ggml ждёт в активном цикле, и при потоках > ядер (раннер — 2 vCPU) whisper почти встаёт.
  $cores = (Get-CimInstance Win32_Processor | Measure-Object NumberOfCores -Sum).Sum
  if (-not $cores -or $cores -lt 1) { $cores = [Environment]::ProcessorCount }
  $r = Invoke-Native $cli @('-m', $Model, '-f', $Audio, '-l', 'en', '-nt', '-ng', '-t', "$cores") 300
  $sw.Stop()
  $norm = { param($s) (($s.ToLowerInvariant() -replace "[^a-z ]", ' ') -replace '\s+', ' ').Trim() }
  $text = ($r.Text -split "`n" | Where-Object { $_ -notmatch '^(whisper_|ggml_|load_backend|system_info|main:|read_audio_data|\s*$)' }) -join ' '
  $ok = $r.Code -eq 0 -and (& $norm $text).Contains((& $norm $Expect))
  $backend = ($r.Text -split "`n" | Where-Object { $_ -match 'use gpu|loaded CPU backend' } | ForEach-Object { ($_ -replace '^.*(use gpu\s*=\s*\d|ggml-cpu-[a-z0-9]+\.dll).*$', '$1') }) -join ', '
  Add-Result 'транскрипция (CPU)' $ok ("{0:N1} с, потоков {3}; «{1}»; {2}" -f $sw.Elapsed.TotalSeconds, $text.Trim(), $backend, $cores)
  if ($r.TimedOut) { Write-Host "whisper-cli не завершился за 300 с — снят. Последние строки:" }
  if (-not $ok) { Write-Host (($r.Text -split "`n" | Select-Object -Last 40) -join "`n") }
}

# --- отчёт ------------------------------------------------------------------
if ($Summary) {
  $lines = @('### Проверка бинарников', '', '| Проверка | Итог | Подробности |', '| --- | --- | --- |')
  foreach ($x in $results) {
    $lines += "| $($x.Name) | $(if ($x.Ok) { '✅' } else { '❌' }) | $($x.Detail -replace '\|', '\|') |"
  }
  $lines += ''
  $lines += '| Файл | Байт |'
  $lines += '| --- | ---: |'
  foreach ($f in Get-ChildItem -LiteralPath $ffDir, $whDir -File | Sort-Object FullName) {
    $lines += "| $($f.Directory.Name)/$($f.Name) | $($f.Length) |"
  }
  [IO.File]::AppendAllText($Summary, ($lines -join "`n") + "`n", (New-Object Text.UTF8Encoding $false))
}

$failed = @($results | Where-Object { -not $_.Ok })
if ($failed.Count -gt 0) {
  Write-Host "Не прошло проверок: $($failed.Count)" -ForegroundColor Red
  exit 1
}
Write-Host 'Все проверки бинарников прошли.'
