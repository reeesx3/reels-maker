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

# Нативная программа с выводом в stderr: в PowerShell 5.1 при Stop это считается ошибкой.
function Invoke-Native([string]$exe, [string[]]$arguments) {
  $prev = $ErrorActionPreference
  $ErrorActionPreference = 'Continue'
  try {
    # Строки stderr приходят как ErrorRecord; исходная строка — в TargetObject.
    $out = & $exe @arguments 2>&1 | ForEach-Object {
      if ($_ -is [Management.Automation.ErrorRecord]) { "$($_.TargetObject)" } else { "$_" }
    }
    return [pscustomobject]@{ Code = $LASTEXITCODE; Text = ($out -join "`n") }
  } finally {
    $ErrorActionPreference = $prev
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
  $r = Invoke-Native $cli @('-m', $Model, '-f', $Audio, '-l', 'en', '-nt', '-ng', '-t', '4')
  $sw.Stop()
  $norm = { param($s) (($s.ToLowerInvariant() -replace "[^a-z ]", ' ') -replace '\s+', ' ').Trim() }
  $text = ($r.Text -split "`n" | Where-Object { $_ -notmatch '^(whisper_|ggml_|load_backend|system_info|main:|read_audio_data|\s*$)' }) -join ' '
  $ok = $r.Code -eq 0 -and (& $norm $text).Contains((& $norm $Expect))
  $backend = ($r.Text -split "`n" | Where-Object { $_ -match 'use gpu|loaded CPU backend' } | ForEach-Object { ($_ -replace '^.*(use gpu\s*=\s*\d|ggml-cpu-[a-z0-9]+\.dll).*$', '$1') }) -join ', '
  Add-Result 'транскрипция (CPU)' $ok ("{0:N1} с; «{1}»; {2}" -f $sw.Elapsed.TotalSeconds, $text.Trim(), $backend)
  if (-not $ok) { Write-Host $r.Text }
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
