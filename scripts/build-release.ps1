param(
  [string]$KeyPath = "",
  [string]$Password = "",
  [string]$Repo = "zagk/momsory",
  [string]$NotesFile = "",
  [switch]$SkipSign,
  [switch]$SkipBuild,
  [string]$ExePath = "",
  [string]$OutDir = ""
)

# Builds the native GPUI release (momsory-gpui.exe), packages the portable zip
# and the NSIS installer, and — when a signing key is available — signs the
# installer (version-bound minisign) and writes latest.json.
#
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-release.ps1 -SkipSign
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-release.ps1 -Password "<key password>"
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-release.ps1 -KeyPath D:\secure\momsory.key -Password "<password>"
#
# Signing needs the Tauri CLI signer from node_modules (run `npm ci` first),
# TAURI_SIGNING_PRIVATE_KEY (or -KeyPath / keys\momsory.key) and
# TAURI_SIGNING_PRIVATE_KEY_PASSWORD (or -Password).

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$version = (Get-Content (Join-Path $root "src-tauri\tauri.conf.json") -Raw -Encoding UTF8 | ConvertFrom-Json).version
if (-not $OutDir) { $OutDir = Join-Path $root "target\release" }
$OutDir = [System.IO.Path]::GetFullPath($OutDir)

if (-not $SkipBuild) {
  Push-Location $root
  try {
    & cargo build --release -p momsory-gpui
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  } finally {
    Pop-Location
  }
}
if (-not $ExePath) { $ExePath = Join-Path $root "target\release\momsory-gpui.exe" }
if (-not (Test-Path -LiteralPath $ExePath)) {
  Write-Error "GPUI release executable not found: $ExePath"
  exit 1
}
$exe = (Resolve-Path -LiteralPath $ExePath).Path
$exeVersion = (Get-Item -LiteralPath $exe).VersionInfo.ProductVersion
if ($exeVersion -and $exeVersion -ne $version) {
  Write-Error "Executable version '$exeVersion' does not match project version '$version' ($exe). Rebuild without -SkipBuild."
  exit 1
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$zipPath = Join-Path $OutDir "momsory_${version}_portable_x64.zip"
& (Join-Path $PSScriptRoot "package-portable-gpui.ps1") -Version $version -ExePath $exe -OutFile $zipPath | Out-Null
if (-not (Test-Path -LiteralPath $zipPath)) { throw "Portable zip was not created: $zipPath" }
Write-Output "portable: $zipPath"

$installer = Join-Path $OutDir "momsory_${version}_x64-setup.exe"
& (Join-Path $PSScriptRoot "build-gpui-installer.ps1") -Version $version -ExePath $exe -OutFile $installer | Out-Null
if (-not (Test-Path -LiteralPath $installer)) { throw "Installer was not created: $installer" }
Write-Output "installer: $installer"

if ($SkipSign) {
  Write-Output "signing skipped (-SkipSign)"
  exit 0
}

if (-not $env:TAURI_SIGNING_PRIVATE_KEY) {
  if (-not $KeyPath) { $KeyPath = Join-Path $root "keys\momsory.key" }
  if (-not (Test-Path -LiteralPath $KeyPath)) {
    Write-Output "signing key not found ($KeyPath) - built unsigned artifacts only (pass -SkipSign to make this expected)"
    exit 0
  }
  $env:TAURI_SIGNING_PRIVATE_KEY = [System.IO.File]::ReadAllText((Resolve-Path -LiteralPath $KeyPath).Path)
}
if ($Password) { $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = $Password }
if ($null -eq $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) {
  $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ""
}

$signer = Join-Path $root "node_modules\.bin\tauri.cmd"
if (-not (Test-Path -LiteralPath $signer)) {
  Write-Error "Tauri CLI signer not found ($signer) - run npm ci first"
  exit 1
}
$sigPath = "$installer.sig"
Remove-Item -LiteralPath $sigPath -Force -ErrorAction SilentlyContinue
& $signer signer sign --app-version $version $installer
if ($LASTEXITCODE -ne 0) { throw "tauri signer sign failed ($LASTEXITCODE)" }
if (-not (Test-Path -LiteralPath $sigPath)) { throw "Signature was not created: $sigPath" }
Write-Output "signature: $sigPath"

$notes = ""
if ($NotesFile -and (Test-Path -LiteralPath $NotesFile)) {
  $notes = ([System.IO.File]::ReadAllText((Resolve-Path -LiteralPath $NotesFile).Path)).Trim()
}
if (-not $notes) {
  $notes = (git -C $root log -1 --pretty=%B | Out-String).Trim()
}
if (-not $notes) { $notes = "momsory v$version" }
$manifest = Join-Path $OutDir "latest.json"
& (Join-Path $PSScriptRoot "make-latest-json.ps1") -Version $version -Tag "v$version" -Repo $Repo `
  -ArtifactPath $installer -SignaturePath $sigPath -Notes $notes -OutFile $manifest | Out-Null
if (-not (Test-Path -LiteralPath $manifest)) { throw "latest.json was not created: $manifest" }
Write-Output "manifest: $manifest"
