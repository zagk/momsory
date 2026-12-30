param(
  [Parameter(Mandatory = $true)][string]$Version,
  [string]$ExePath = "",
  [string]$OutFile = ""
)

# Packages the native GPUI release executable as a portable zip. A default
# settings.json sits next to momsory-gpui.exe so the app starts in portable
# mode (settings.json, library-index.sqlite3 and themes\ live next to the exe).

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not $ExePath) { $ExePath = Join-Path $root "target\release\momsory-gpui.exe" }
if (-not (Test-Path -LiteralPath $ExePath)) {
  Write-Error "GPUI release executable not found: $ExePath"
  exit 1
}
$exe = (Resolve-Path -LiteralPath $ExePath).Path
$releaseDir = Split-Path -Parent $exe
if (-not $OutFile) {
  $OutFile = Join-Path $releaseDir "momsory_${Version}_portable_x64.zip"
}

$staging = Join-Path ([System.IO.Path]::GetTempPath()) ("momsory-gpui-portable-" + [Guid]::NewGuid().ToString("N"))
try {
  New-Item -ItemType Directory -Force -Path $staging | Out-Null
  Copy-Item -LiteralPath $exe -Destination (Join-Path $staging "momsory-gpui.exe") -Force
  [System.IO.File]::WriteAllText(
    (Join-Path $staging "settings.json"),
    "{`n}`n",
    (New-Object System.Text.UTF8Encoding($false))
  )
  $readme = @"
momsory $Version portable (Windows x64, native GPUI build)
==========================================================

Run momsory-gpui.exe from this folder.

Portable data:
- settings.json next to the exe enables portable mode: settings.json,
  library-index.sqlite3 and themes\ are kept in this folder.
- General user plugins and skins stay in %LOCALAPPDATA%\momsory-gpui.
- Optional: pass music folders/files on the command line, or set
  MOMSORY_GPUI_MUSIC=C:\Music;D:\More.
- MOMSORY_GPUI_CONFIG=<path> overrides the settings file location.

Updates:
- The built-in updater downloads the signed NSIS installer and updates an
  installed copy in %LOCALAPPDATA%\Programs\momsory-gpui (the updater does not
  modify this portable folder). Keep this folder backed up if you want to
  continue using the portable build.
"@
  [System.IO.File]::WriteAllText(
    (Join-Path $staging "README.txt"),
    $readme,
    (New-Object System.Text.UTF8Encoding($true))
  )

  $outPath = [System.IO.Path]::GetFullPath($OutFile)
  Remove-Item -LiteralPath $outPath -Force -ErrorAction SilentlyContinue
  Compress-Archive -Path (Join-Path $staging "*") -DestinationPath $outPath -CompressionLevel Optimal
  Write-Output $outPath
} finally {
  Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue
}
