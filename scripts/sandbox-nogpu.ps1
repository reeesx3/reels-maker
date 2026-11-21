#Requires -Version 5.1
<#
.SYNOPSIS
  Открывает Windows Sandbox без GPU, чтобы проверить установленную сборку на машине «без видеокарты».

.DESCRIPTION
  В Windows Sandbox vGPU по умолчанию включён, поэтому конфигурация явно выключает его
  (<vGPU>Disable</vGPU>): внутри остаётся только Microsoft Basic Render Driver, драйвера Vulkan нет.
  Папка с NSIS-установщиком (src-tauri/target/release/bundle/nsis) монтируется только для чтения
  на рабочий стол песочницы.

  Требуется Windows 10/11 Pro или Enterprise с включённым компонентом «Windows Sandbox»
  (Containers-DisposableClientVM).
#>
$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$nsis = Join-Path $root 'src-tauri\target\release\bundle\nsis'
if (-not (Test-Path -LiteralPath $nsis)) {
  throw "Нет папки $nsis — сначала соберите установщик: npm run tauri build"
}

$sandboxExe = Join-Path $env:WINDIR 'System32\WindowsSandbox.exe'
if (-not (Test-Path -LiteralPath $sandboxExe)) {
  throw 'Windows Sandbox не установлена. Включите компонент «Песочница Windows» (нужны права администратора):' +
    "`n  Enable-WindowsOptionalFeature -Online -FeatureName Containers-DisposableClientVM -All"
}

$wsb = Join-Path $env:TEMP 'reels-maker-nogpu.wsb'
$config = @"
<Configuration>
  <vGPU>Disable</vGPU>
  <Networking>Disable</Networking>
  <MappedFolders>
    <MappedFolder>
      <HostFolder>$nsis</HostFolder>
      <SandboxFolder>C:\Users\WDAGUtilityAccount\Desktop\installer</SandboxFolder>
      <ReadOnly>true</ReadOnly>
    </MappedFolder>
  </MappedFolders>
  <LogonCommand>
    <Command>explorer.exe C:\Users\WDAGUtilityAccount\Desktop\installer</Command>
  </LogonCommand>
</Configuration>
"@
[IO.File]::WriteAllText($wsb, $config, (New-Object Text.UTF8Encoding $false))
Write-Host "Запускаю Windows Sandbox ($wsb)"
Start-Process -FilePath $wsb
