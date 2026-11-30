#Requires -Version 5.1
<#
.SYNOPSIS
  Открывает Windows Sandbox без GPU, чтобы проверить установщик на машине «без видеокарты».

.DESCRIPTION
  В Windows Sandbox vGPU по умолчанию включён, поэтому конфигурация явно выключает его
  (<vGPU>Disable</vGPU>): внутри остаётся только Microsoft Basic Render Driver, драйвера Vulkan нет.

  Источник установщика (этап 11):
    - по умолчанию — локальная сборка (src-tauri/target/release/bundle/nsis), папка монтируется
      только для чтения на рабочий стол песочницы; сеть выключена;
    - -Release <тег> — установщик из GitHub Releases (опубликованного релиза): сеть включена,
      в песочнице открывается страница релиза в Edge. Скачайте установщик браузером — только у
      скачанного из интернета файла есть метка «из интернета», и только на нём SmartScreen
      показывает «Windows защитила ваш компьютер» (файл из подключённой папки её не имеет);
    - -Installer <путь> — конкретный файл (например, артефакт CI), монтируется его папка.

  Язык: песочница наследует язык Windows хоста (на русской Windows установщик — на русском).
  -English — перед входом в песочницу язык интерфейса пользователя меняется на en-US
  (Set-WinUILanguageOverride), и установщик NSIS, и мастер программы — на английском.

  Требуется Windows 10/11 Pro или Enterprise с включённым компонентом «Windows Sandbox»
  (Containers-DisposableClientVM).

.PARAMETER Release
  Тег релиза на GitHub (v0.11.0) — открыть страницу релиза в песочнице с сетью.

.PARAMETER Installer
  Путь к установщику .exe (папка монтируется только для чтения).

.PARAMETER English
  Английский язык интерфейса внутри песочницы.
#>
[CmdletBinding()]
param([string]$Release, [string]$Installer, [switch]$English)

$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$repo = 'https://github.com/reeesx3/reels-maker'

$sandboxExe = Join-Path $env:WINDIR 'System32\WindowsSandbox.exe'
if (-not (Test-Path -LiteralPath $sandboxExe)) {
  throw 'Windows Sandbox не установлена. Включите компонент «Песочница Windows» (нужны права администратора):' +
    "`n  Enable-WindowsOptionalFeature -Online -FeatureName Containers-DisposableClientVM -All"
}

$desktop = 'C:\Users\WDAGUtilityAccount\Desktop'
$mapped = ''
$networking = 'Disable'
$commands = @()

if ($English) {
  $commands += "powershell -NoProfile -Command `"Set-WinUILanguageOverride -Language en-US; Set-Culture en-US`""
}

if ($Release) {
  $networking = 'Enable'
  $commands += "cmd /c start msedge $repo/releases/tag/$Release"
} else {
  $folder = if ($Installer) {
    if (-not (Test-Path -LiteralPath $Installer)) { throw "Нет файла $Installer" }
    Split-Path -Parent (Resolve-Path -LiteralPath $Installer)
  } else {
    Join-Path $root 'src-tauri\target\release\bundle\nsis'
  }
  if (-not (Test-Path -LiteralPath $folder)) {
    throw "Нет папки $folder — сначала соберите установщик: npm run tauri build (или укажите -Installer / -Release)"
  }
  $mapped = @"
  <MappedFolders>
    <MappedFolder>
      <HostFolder>$folder</HostFolder>
      <SandboxFolder>$desktop\installer</SandboxFolder>
      <ReadOnly>true</ReadOnly>
    </MappedFolder>
  </MappedFolders>
"@
  $commands += "explorer.exe $desktop\installer"
}

# LogonCommand — одна команда: несколько собираем через cmd /c.
$logon = if ($commands.Count -eq 1) { $commands[0] } else { 'cmd /c "' + ($commands -join ' & ') + '"' }
$logon = [Security.SecurityElement]::Escape($logon)

$wsb = Join-Path $env:TEMP 'reels-maker-nogpu.wsb'
$config = @"
<Configuration>
  <vGPU>Disable</vGPU>
  <Networking>$networking</Networking>
$mapped
  <LogonCommand>
    <Command>$logon</Command>
  </LogonCommand>
</Configuration>
"@
[IO.File]::WriteAllText($wsb, $config, (New-Object Text.UTF8Encoding $false))
Write-Host "Запускаю Windows Sandbox ($wsb): сеть $networking$(if ($English) { ', язык en-US' })"
Start-Process -FilePath $wsb
