#Requires -Version 5.1
<#
.SYNOPSIS
  Ставит закреплённую версию Vulkan SDK (официальный установщик LunarG) — нужен для сборки
  whisper.cpp с бэкендом Vulkan (glslc, заголовки, vulkan-1.lib).

.DESCRIPTION
  Версия, адрес, размер и SHA256 установщика — из src-tauri/binaries/versions.json (vulkanSdk).
  SHA256 опубликован LunarG (https://vulkan.lunarg.com/sdk/sha/<версия>/windows/<файл>.json) и
  сверяется до запуска. Ставится только обязательная часть SDK, тихо, в C:\VulkanSDK\<версия>.
  В GitHub Actions путь записывается в VULKAN_SDK и PATH следующих шагов.

  Нужен только тому, кто собирает whisper.cpp (scripts/build-whisper.ps1). Требует прав
  администратора (на раннерах GitHub они есть).
#>
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$root = Split-Path -Parent $PSScriptRoot
$versions = Get-Content -Raw -Encoding UTF8 (Join-Path $root 'src-tauri\binaries\versions.json') | ConvertFrom-Json
$vk = $versions.vulkanSdk
$target = "C:\VulkanSDK\$($vk.version)"

if (Test-Path -LiteralPath (Join-Path $target 'Bin\glslc.exe')) {
  Write-Host "Vulkan SDK $($vk.version) уже стоит: $target"
} else {
  $installer = Join-Path $env:TEMP (Split-Path -Leaf $vk.url)
  Write-Host "Скачиваю Vulkan SDK $($vk.version) ($([math]::Round($vk.size / 1MB)) МБ)"
  Write-Host "  из $($vk.url)"
  [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
  Invoke-WebRequest -UseBasicParsing -Uri $vk.url -OutFile $installer
  $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $installer).Hash.ToLowerInvariant()
  if ($hash -ne $vk.sha256) {
    Remove-Item -LiteralPath $installer -Force
    throw "SHA256 установщика Vulkan SDK не совпадает: $hash, ожидался $($vk.sha256)"
  }
  Write-Host "SHA256 совпадает: $hash"
  $p = Start-Process -FilePath $installer -Wait -PassThru -ArgumentList @(
    '--root', $target, '--accept-licenses', '--default-answer', '--confirm-command', 'install'
  )
  if ($p.ExitCode -ne 0) { throw "Установщик Vulkan SDK завершился с кодом $($p.ExitCode)" }
  Remove-Item -LiteralPath $installer -Force
  if (-not (Test-Path -LiteralPath (Join-Path $target 'Bin\glslc.exe'))) {
    throw "После установки нет $target\Bin\glslc.exe"
  }
  Write-Host "Vulkan SDK $($vk.version) установлен: $target"
}

$env:VULKAN_SDK = $target
if ($env:GITHUB_ENV) {
  # Без BOM: Add-Content -Encoding utf8 в PowerShell 5.1 пишет BOM в пустой файл.
  $utf8 = New-Object Text.UTF8Encoding $false
  [IO.File]::AppendAllText($env:GITHUB_ENV, "VULKAN_SDK=$target`n", $utf8)
  [IO.File]::AppendAllText($env:GITHUB_PATH, (Join-Path $target 'Bin') + "`n", $utf8)
}
$ver = & (Join-Path $target 'Bin\glslc.exe') --version
if ($LASTEXITCODE -ne 0) { throw "glslc --version завершился с кодом $LASTEXITCODE" }
$ver[0]
exit 0
