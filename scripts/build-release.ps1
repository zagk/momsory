param(
  [string]$KeyPath = ""
)

# Builds the release app + NSIS installer with updater artifacts signed by the
# minisign key (default: keys\momsory.key next to this script's parent folder).
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-release.ps1
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-release.ps1 -KeyPath D:\secure\momsory.key

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not $KeyPath) { $KeyPath = Join-Path $root "keys\momsory.key" }
if (-not (Test-Path $KeyPath)) {
  Write-Error "Signing key not found: $KeyPath`nGenerate one with: npm run tauri -- signer generate --ci -w keys\momsory.key (then put the .key.pub contents into src-tauri\tauri.conf.json plugins.updater.pubkey)"
  exit 1
}

$env:TAURI_SIGNING_PRIVATE_KEY = [System.IO.File]::ReadAllText((Resolve-Path $KeyPath).Path)
if (-not $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) {
  $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ""
}

Push-Location $root
try {
  & npm.cmd run tauri build
  $code = $LASTEXITCODE
  if ($code -eq 0) {
    $version = (Get-Content (Join-Path $root "src-tauri\tauri.conf.json") -Raw -Encoding UTF8 | ConvertFrom-Json).version
    $zipPath = Join-Path $root "target\release\momsory_${version}_portable_x64.zip"
    & (Join-Path $PSScriptRoot "package-portable.ps1") `
      -Version $version `
      -ExePath (Join-Path $root "target\release\momsory.exe") `
      -OutFile $zipPath
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $zipPath)) { $code = 1 }
  }
} finally {
  Pop-Location
}
exit $code
