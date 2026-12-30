param(
  [Parameter(Mandatory = $true)][string]$Version,
  [string]$ExePath = "",
  [string]$OutFile = "",
  [string]$Makensis = ""
)

# Builds the per-user NSIS installer for the native GPUI executable
# (momsory-gpui.exe) with scripts\gpui-installer.nsi. The installer accepts
# /S, /D=<dir>, /P (passive = silent, used by the in-app updater) and /UPDATE
# (in-place update from the registered install directory).

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not $ExePath) { $ExePath = Join-Path $root "target\release\momsory-gpui.exe" }
if (-not (Test-Path -LiteralPath $ExePath)) {
  Write-Error "GPUI executable not found: $ExePath"
  exit 1
}
$exe = (Resolve-Path -LiteralPath $ExePath).Path
if (-not $OutFile) {
  $OutFile = Join-Path $root "target\release\momsory_${Version}_x64-setup.exe"
}
$outPath = [System.IO.Path]::GetFullPath($OutFile)
$icon = Join-Path $root "src-tauri\icons\icon.ico"
if (-not (Test-Path -LiteralPath $icon)) {
  Write-Error "Installer icon not found: $icon"
  exit 1
}

if (-not $Makensis) {
  $candidates = @()
  $tauriDir = Join-Path $env:LOCALAPPDATA "tauri"
  if (Test-Path -LiteralPath $tauriDir) {
    $candidates += Get-ChildItem -LiteralPath $tauriDir -Directory -Filter "NSIS-*" -ErrorAction SilentlyContinue |
      Sort-Object Name -Descending |
      ForEach-Object { Join-Path $_.FullName "makensis.exe" }
  }
  if (${env:ProgramFiles(x86)}) { $candidates += Join-Path ${env:ProgramFiles(x86)} "NSIS\makensis.exe" }
  if ($env:ProgramFiles) { $candidates += Join-Path $env:ProgramFiles "NSIS\makensis.exe" }
  $command = Get-Command makensis.exe -ErrorAction SilentlyContinue
  if ($command) { $candidates += $command.Source }
  foreach ($candidate in $candidates) {
    if ($candidate -and (Test-Path -LiteralPath $candidate)) { $Makensis = $candidate; break }
  }
}
if (-not $Makensis -or -not (Test-Path -LiteralPath $Makensis)) {
  Write-Error "makensis.exe not found. Install NSIS 3 (choco install nsis -y) or pass -Makensis <path>."
  exit 1
}

# NSIS Unicode parses UTF-8 only when the source has a BOM; work in a staging
# folder with BOM-prefixed copies of the script and generated config.
$work = Join-Path $root "target\gpui-nsis"
New-Item -ItemType Directory -Force -Path $work | Out-Null
$utf8Bom = New-Object System.Text.UTF8Encoding($true)
$scriptText = [System.IO.File]::ReadAllText((Join-Path $PSScriptRoot "gpui-installer.nsi"), [System.Text.Encoding]::UTF8)
[System.IO.File]::WriteAllText((Join-Path $work "gpui-installer.nsi"), $scriptText, $utf8Bom)
$config = @'
!define VERSION "<VERSION>"
!define SOURCE_EXE "<EXE>"
!define OUT_FILE "<OUT>"
!define ICON_FILE "<ICON>"
'@.Replace("<VERSION>", $Version).Replace("<EXE>", $exe).Replace("<OUT>", $outPath).Replace("<ICON>", $icon)
[System.IO.File]::WriteAllText((Join-Path $work "gpui-config.nsi"), $config, $utf8Bom)

Remove-Item -LiteralPath $outPath -Force -ErrorAction SilentlyContinue
Push-Location $work
try {
  & $Makensis "/V2" "gpui-installer.nsi"
  if ($LASTEXITCODE -ne 0) { throw "makensis failed ($LASTEXITCODE)" }
} finally {
  Pop-Location
}
if (-not (Test-Path -LiteralPath $outPath)) { throw "Installer was not created: $outPath" }
Write-Output $outPath
