<#
.SYNOPSIS
  Проверка энкодера рендера на машине без среды разработки (этап 6, ПК с NVIDIA).

.DESCRIPTION
  Берёт ffmpeg, ffprobe и шрифты установленной программы Reels Maker, создаёт синтетический
  исходник и прогоняет на нём те же аргументы ffmpeg, что строит приложение
  (render-check/render-args.json, генерируется `cargo run --example render_args`), для
  выбранных энкодеров при пуле 1, 2, 3, 4 одновременных процесса. Для каждого запуска:
  время, коды возврата, ошибки исчерпания сессий; для каждого файла — проверка требований
  (H.264 High <= 4.2, yuv420p, 1080x1920, SAR 1:1, 30 к/с, метки BT.709, без поворота,
  AAC-LC 48 кГц стерео, длительность, битрейт, moov перед mdat) и цвета акцента субтитров
  (<= 3 уровней). Итог — один текстовый отчёт (по умолчанию на рабочем столе).

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .\render-check.ps1
  powershell -ExecutionPolicy Bypass -File .\render-check.ps1 -Encoders h264_nvenc -Pools 1,2,3,4,5
#>
param(
  [string]$AppDir = "",
  [string[]]$Encoders = @("h264_nvenc", "libx264"),
  [string[]]$Pools = @("1", "2", "3", "4"),
  [string]$Report = ""
)

$ErrorActionPreference = "Stop"
# С -File список через запятую приходит одной строкой.
# Новые имена: присваивание в [string[]]-параметр снова сделало бы числа строками.
$encList = @($Encoders | ForEach-Object { $_ -split "," } | Where-Object { $_ })
$poolList = [int[]]@($Pools | ForEach-Object { $_ -split "," } | Where-Object { $_ })
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$data = Join-Path $here "render-check"
if (-not $Report) { $Report = Join-Path ([Environment]::GetFolderPath("Desktop")) "render-check-report.txt" }

$lines = New-Object System.Collections.Generic.List[string]
function Say([string]$text) { $lines.Add($text); Write-Host $text }

# --- Где установлена программа ---
$candidates = @($AppDir, (Join-Path $env:LOCALAPPDATA "Reels Maker"), (Join-Path $env:ProgramFiles "Reels Maker")) |
  Where-Object { $_ -and (Test-Path (Join-Path $_ "bin\ffmpeg\ffmpeg.exe")) }
if (-not $candidates) {
  throw "Не найдена установленная программа Reels Maker. Укажите папку: -AppDir 'C:\...\Reels Maker'"
}
$app = @($candidates)[0]
$ffmpeg = Join-Path $app "bin\ffmpeg\ffmpeg.exe"
$ffprobe = Join-Path $app "bin\ffmpeg\ffprobe.exe"
$fontsSrc = Join-Path $app "fonts"

$cfg = Get-Content -Raw -Encoding UTF8 (Join-Path $data "render-args.json") | ConvertFrom-Json

# --- Рабочая папка: всё по относительным путям ---
$work = Join-Path $env:TEMP "reels-render-check"
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
New-Item -ItemType Directory -Force (Join-Path $work "fonts") | Out-Null
Copy-Item (Join-Path $data "test.ass") $work
Copy-Item (Join-Path $fontsSrc "*.ttf") (Join-Path $work "fonts")

Say "Reels Maker: проверка рендера ($(Get-Date -Format 'yyyy-MM-dd HH:mm'))"
Say "Программа: $app"
Say ("ffmpeg: " + ((& $ffmpeg -hide_banner -version | Select-Object -First 1) -replace "^ffmpeg version ", ""))
$os = Get-CimInstance Win32_OperatingSystem
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
Say "Windows: $($os.Caption) $($os.BuildNumber); CPU: $($cpu.Name.Trim()), ядер $($cpu.NumberOfCores) / потоков $($cpu.NumberOfLogicalProcessors)"
foreach ($g in Get-CimInstance Win32_VideoController) { Say "GPU: $($g.Name), драйвер $($g.DriverVersion)" }
$smi = Get-Command nvidia-smi -ErrorAction SilentlyContinue
if ($smi) { Say ("nvidia-smi: " + ((& nvidia-smi --query-gpu=name,driver_version,encoder.stats.sessionCount --format=csv,noheader) -join "; ")) }
Say ""

function Quote-Arg([string]$a) {
  if ($a -eq "") { return '""' }
  if ($a -notmatch '[\s"]') { return $a }
  return '"' + ($a -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
}

function Start-Ff([string[]]$argv, [string]$tag) {
  $argLine = ($argv | ForEach-Object { Quote-Arg $_ }) -join " "
  $p = Start-Process -FilePath $ffmpeg -ArgumentList $argLine -WorkingDirectory $work -NoNewWindow -PassThru `
    -RedirectStandardError (Join-Path $work "$tag.err.txt") -RedirectStandardOutput (Join-Path $work "$tag.out.txt")
  $null = $p.Handle  # без этого ExitCode у Start-Process бывает пустым
  return $p
}

# --- Синтетический исходник ---
$srcArgs = @($cfg.source | ForEach-Object { $_ -replace "^\{SRC\}$", "source.mp4" })
$p = Start-Ff $srcArgs "source"
$p.WaitForExit()
if ($p.ExitCode -ne 0) { throw "Не удалось создать исходник: $(Get-Content -Raw (Join-Path $work 'source.err.txt'))" }

# --- Проверки ---
function Read-Atoms([string]$path) {
  $fs = [System.IO.File]::OpenRead($path)
  $top = @()
  try {
    $br = New-Object System.IO.BinaryReader($fs)
    while ($fs.Position + 8 -le $fs.Length) {
      $b = $br.ReadBytes(8)
      $size = [uint64](([uint32]$b[0] -shl 24) -bor ([uint32]$b[1] -shl 16) -bor ([uint32]$b[2] -shl 8) -bor [uint32]$b[3])
      $kind = [System.Text.Encoding]::ASCII.GetString($b, 4, 4)
      $hdr = 8
      if ($size -eq 1) {
        $e = $br.ReadBytes(8); [array]::Reverse($e); $size = [BitConverter]::ToUInt64($e, 0); $hdr = 16
      } elseif ($size -eq 0) { $size = $fs.Length - $fs.Position + 8 }
      $top += $kind
      $fs.Position = $fs.Position - $hdr + $size
    }
  } finally { $fs.Close() }
  return $top
}

function Region-Mean([byte[]]$rgb, [int]$x0, [int]$y0, [int]$size) {
  $s = @(0.0, 0.0, 0.0)
  for ($y = $y0; $y -lt $y0 + $size; $y += 2) {
    for ($x = $x0; $x -lt $x0 + $size; $x += 2) {
      $i = ($y * 1080 + $x) * 3
      $s[0] += $rgb[$i]; $s[1] += $rgb[$i + 1]; $s[2] += $rgb[$i + 2]
    }
  }
  $n = [math]::Pow([math]::Ceiling($size / 2), 2)
  return @([math]::Round($s[0] / $n, 1), [math]::Round($s[1] / $n, 1), [math]::Round($s[2] / $n, 1))
}

function Check-File([string]$file) {
  $problems = @()
  $json = & $ffprobe -v error -print_format json -show_format -show_streams (Join-Path $work $file) | Out-String | ConvertFrom-Json
  $v = $json.streams | Where-Object { $_.codec_type -eq "video" } | Select-Object -First 1
  $a = $json.streams | Where-Object { $_.codec_type -eq "audio" } | Select-Object -First 1
  if (-not $v) { return @("нет видео") }
  if (-not $a) { $problems += "нет звука" }
  if ($v.codec_name -ne "h264") { $problems += "кодек $($v.codec_name)" }
  if ($v.profile -ne "High") { $problems += "профиль $($v.profile)" }
  if ([int]$v.level -gt $cfg.spec.maxLevel) { $problems += "уровень $($v.level)" }
  if ($v.pix_fmt -ne "yuv420p") { $problems += "pix_fmt $($v.pix_fmt)" }
  if ($v.width -ne $cfg.spec.width -or $v.height -ne $cfg.spec.height) { $problems += "кадр $($v.width)x$($v.height)" }
  if ($v.sample_aspect_ratio -and $v.sample_aspect_ratio -ne "1:1") { $problems += "SAR $($v.sample_aspect_ratio)" }
  if ($v.r_frame_rate -ne $cfg.spec.fps -or $v.avg_frame_rate -ne $cfg.spec.fps) { $problems += "частота $($v.r_frame_rate)/$($v.avg_frame_rate)" }
  if ($v.color_space -ne "bt709" -or $v.color_transfer -ne "bt709" -or $v.color_primaries -ne "bt709" -or $v.color_range -ne "tv") {
    $problems += "цвет $($v.color_space)/$($v.color_transfer)/$($v.color_primaries)/$($v.color_range)"
  }
  if ($v.side_data_list | Where-Object { $_.side_data_type -eq "Display Matrix" }) { $problems += "матрица поворота" }
  if ($a -and ($a.codec_name -ne "aac" -or $a.profile -ne "LC" -or [int]$a.sample_rate -ne $cfg.spec.audioRate -or $a.channels -ne 2)) {
    $problems += "звук $($a.codec_name) $($a.profile) $($a.sample_rate) $($a.channels)ch"
  }
  $dur = [double]::Parse($v.duration, [Globalization.CultureInfo]::InvariantCulture)
  if ([math]::Abs($dur - $cfg.clipSec) -gt (1.0 / 30 + 0.001)) { $problems += "длительность $dur" }
  $br = [int64]$json.format.bit_rate
  if ($br -gt $cfg.spec.maxBitrate) { $problems += "битрейт $br" }
  $top = Read-Atoms (Join-Path $work $file)
  if ([array]::IndexOf($top, "moov") -lt 0 -or [array]::IndexOf($top, "moov") -gt [array]::IndexOf($top, "mdat")) {
    $problems += "атомы: $($top -join ' ')"
  }
  return [pscustomobject]@{ Problems = $problems; Bitrate = $br; Size = [int64]$json.format.size }
}

function Check-Colors([string]$file) {
  $raw = Join-Path $work "frame.rgb"
  & $ffmpeg -v error -y -i (Join-Path $work $file) -vf "scale=in_color_matrix=bt709:in_range=tv,format=rgb24" -frames:v 1 -f rawvideo $raw
  $rgb = [System.IO.File]::ReadAllBytes($raw)
  $out = @()
  foreach ($k in @("accent", "white")) {
    $r = $cfg.$k
    $m = Region-Mean $rgb $r.x $r.y $r.size
    $diff = [math]::Max([math]::Max([math]::Abs($m[0] - $r.rgb[0]), [math]::Abs($m[1] - $r.rgb[1])), [math]::Abs($m[2] - $r.rgb[2]))
    $ok = if ($diff -le 3) { "ok" } else { "ОТКЛОНЕНИЕ" }
    $out += "$k ожидалось ($($r.rgb -join ',')) получено ($($m -join ',')) разница $diff — $ok"
  }
  return $out
}

$sessionMarkers = "OpenEncodeSessionEx failed|out of memory \(10\)|incompatible client key|AMF_OUT_OF_MEMORY|MFX_ERR_MEMORY_ALLOC"
$totalProblems = 0

foreach ($enc in $encList) {
  $template = $cfg.encoders.$enc
  if (-not $template) { Say "== ${enc}: нет аргументов в render-args.json"; $totalProblems++; continue }
  Say "== $enc"
  foreach ($n in $poolList) {
    $procs = @()
    $sw = [Diagnostics.Stopwatch]::StartNew()
    for ($i = 0; $i -lt $n; $i++) {
      $start = $cfg.clipStarts[$i % $cfg.clipStarts.Count]
      $out = "out-$enc-p$n-$i.mp4"
      $argv = @($template | ForEach-Object {
          $_ -replace "^\{SRC\}$", "source.mp4" -replace "^\{OUT\}$", $out -replace "^\{SS\}$", $start
        })
      $procs += [pscustomobject]@{ Proc = (Start-Ff $argv "run-$enc-p$n-$i"); Out = $out; Tag = "run-$enc-p$n-$i" }
    }
    foreach ($x in $procs) { $x.Proc.WaitForExit() }
    $sec = [math]::Round($sw.Elapsed.TotalSeconds, 2)
    $ok = @($procs | Where-Object { $_.Proc.ExitCode -eq 0 })
    $media = $n * $cfg.clipSec
    Say ("  пул {0}: {1} с, успешно {2} из {3}, {4:N1}x реального времени" -f $n, $sec, $ok.Count, $n, ($media / $sec))
    foreach ($x in $procs) {
      $err = Get-Content -Raw -Encoding UTF8 (Join-Path $work "$($x.Tag).err.txt")
      if ($x.Proc.ExitCode -ne 0) {
        $totalProblems++
        $kind = if ($err -match $sessionMarkers) { "ИСЧЕРПАНЫ СЕССИИ" } else { "сбой" }
        $errLines = @($err -split "`r?`n" | Where-Object { $_.Trim() })
        $own = @($errLines | Where-Object { $_ -match "^\[$enc @" })
        $tail = if ($own.Count -gt 0) { ($own | Select-Object -Last 3) -join " | " } else { ($errLines | Select-Object -Last 4) -join " | " }
        Say "    $($x.Out): код $($x.Proc.ExitCode), ${kind}: $tail"
        continue
      }
      $c = Check-File $x.Out
      if ($c.Problems.Count -gt 0) {
        $totalProblems++
        Say "    $($x.Out): НЕ ПРОШЁЛ ПРОВЕРКУ: $($c.Problems -join '; ')"
      } else {
        Say ("    {0}: ok, {1:N1} МБ, {2:N2} Мбит/с" -f $x.Out, ($c.Size / 1MB), ($c.Bitrate / 1e6))
      }
    }
    if ($n -eq $poolList[0] -and $ok.Count -gt 0) {
      foreach ($l in (Check-Colors $ok[0].Out)) {
        if ($l -match "ОТКЛОНЕНИЕ") { $totalProblems++ }
        Say "    цвета: $l"
      }
    }
  }
  Say ""
}

Say $(if ($totalProblems -eq 0) { "ИТОГ: всё в порядке" } else { "ИТОГ: проблем — $totalProblems (подробности выше)" })
Say "Рабочая папка с файлами и логами ffmpeg: $work"
[System.IO.File]::WriteAllLines($Report, $lines, (New-Object System.Text.UTF8Encoding $true))
Write-Host ""
Write-Host "Отчёт сохранён: $Report — пришлите его обратно."
