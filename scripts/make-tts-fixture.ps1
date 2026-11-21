#Requires -Version 5.1
<#
.SYNOPSIS
  Эталон таймкодов для проверки транскрипции: синтез речи средствами Windows
  (System.Speech) с точным временем каждого слова.

.DESCRIPTION
  Для каждого языка пишет <OutDir>\<lang>\fixture.wav (16 кГц, моно, 16 бит) и truth.json:
    { "language": "en", "voice": "...", "words": [ { "w": "The", "t": 0.100 }, ... ] }
  где t — начало слова в секундах (событие SpeakProgress синтезатора).

  Текст разбит на части с паузами по 3 с: так проверяется пересчёт времени после VAD
  (whisper распознаёт аудио без пауз и переводит таймкоды обратно).

  EN синтезируется всегда (голос en-US есть в любой Windows). RU — если установлен
  русский голос (например, Microsoft Irina); иначе пропускается с сообщением.
  PromptBuilder создаётся с культурой голоса: с культурой системы русский голос молчит.

  Результат в git не кладётся. Интеграционный тест
  `pipeline::transcribe::tests::integration::tts_timing_*` ищет его в
  src-tauri\target\tts-fixture (или в папке из REELS_TTS_FIXTURE_DIR).

.PARAMETER OutDir
  Куда писать. По умолчанию src-tauri\target\tts-fixture.
#>
[CmdletBinding()]
param([string]$OutDir)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (-not $OutDir) { $OutDir = Join-Path $root 'src-tauri\target\tts-fixture' }

Add-Type -AssemblyName System.Speech
Add-Type -ReferencedAssemblies System.Speech -TypeDefinition @'
using System;
using System.Globalization;
using System.Speech.AudioFormat;
using System.Speech.Synthesis;
using System.Text;

public static class TtsFixture {
  static string Esc(string s) { return s.Replace("\\", "\\\\").Replace("\"", "\\\""); }

  // Возвращает JSON со словами или null, если голоса нужной культуры нет.
  public static string Run(string wavPath, string culture, string[] parts, double pauseSec) {
    using (var s = new SpeechSynthesizer()) {
      string voice = null;
      foreach (var v in s.GetInstalledVoices())
        if (v.Enabled && v.VoiceInfo.Culture.Name == culture) { voice = v.VoiceInfo.Name; break; }
      if (voice == null) return null;
      s.SelectVoice(voice);
      s.Rate = 0;
      s.SetOutputToWaveFile(wavPath,
        new SpeechAudioFormatInfo(16000, AudioBitsPerSample.Sixteen, AudioChannel.Mono));
      var words = new StringBuilder();
      s.SpeakProgress += (o, e) => {
        if (words.Length > 0) words.Append(",\n    ");
        words.Append("{ \"w\": \"").Append(Esc(e.Text)).Append("\", \"t\": ")
          .Append(e.AudioPosition.TotalSeconds.ToString("0.000", CultureInfo.InvariantCulture))
          .Append(" }");
      };
      var p = new PromptBuilder(new CultureInfo(culture));
      p.AppendBreak(TimeSpan.FromSeconds(0.5));
      foreach (var part in parts) {
        p.AppendText(part);
        p.AppendBreak(TimeSpan.FromSeconds(pauseSec));
      }
      s.Speak(p);
      s.SetOutputToNull();
      return "{\n  \"language\": \"" + culture.Substring(0, 2) + "\",\n  \"voice\": \"" + Esc(voice) +
        "\",\n  \"words\": [\n    " + words + "\n  ]\n}\n";
    }
  }
}
'@

$texts = [ordered]@{
  'en-US' = @(
    'The quick brown fox jumps over the lazy dog. Today we are testing word level timestamps for short vertical videos.',
    'After a long pause, the speaker continues with another sentence about video editing, subtitles, and automatic highlights.',
    'Good subtitles appear exactly when the words are spoken. If they are late, viewers notice it immediately.',
    'Finally, we count numbers from one to ten: one, two, three, four, five, six, seven, eight, nine, ten.'
  )
  'ru-RU' = @(
    'Привет, это проверка распознавания речи. Сегодня мы проверяем таймкоды каждого слова для коротких вертикальных роликов.',
    'После длинной паузы диктор продолжает говорить о монтаже видео, субтитрах и автоматическом поиске ярких моментов.',
    'Хорошие субтитры появляются ровно тогда, когда звучат слова. Если они опаздывают, зритель сразу это замечает.',
    'Напоследок посчитаем от одного до десяти: один, два, три, четыре, пять, шесть, семь, восемь, девять, десять.'
  )
}

foreach ($culture in $texts.Keys) {
  $lang = $culture.Substring(0, 2)
  $dir = Join-Path $OutDir $lang
  New-Item -ItemType Directory -Force $dir | Out-Null
  $wav = Join-Path $dir 'fixture.wav'
  $json = [TtsFixture]::Run($wav, $culture, [string[]]$texts[$culture], 3.0)
  if (-not $json) {
    Write-Host "Голос $culture не установлен — $lang пропущен (Параметры → Время и язык → Речь)." -ForegroundColor Yellow
    if (Test-Path -LiteralPath $dir) { Remove-Item -Recurse -Force $dir }
    continue
  }
  [IO.File]::WriteAllText((Join-Path $dir 'truth.json'), $json, (New-Object Text.UTF8Encoding $false))
  $count = ([regex]::Matches($json, '"w":')).Count
  $sec = [math]::Round((Get-Item -LiteralPath $wav).Length / 32000.0, 1)
  if ($count -eq 0) { throw "Голос $culture не прислал ни одного события SpeakProgress" }
  Write-Host "$lang`: $count слов, $sec с → $dir"
}
