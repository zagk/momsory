param(
  [Parameter(Mandatory = $true)][string]$Version,
  [string]$ExePath = "",
  [string]$OutFile = ""
)

# Packages the release executable as a portable zip. A default settings.json
# sits next to momsory.exe so the app starts in portable storage mode
# (settings.json / library-index.sqlite3 / skins next to the executable).

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not $ExePath) { $ExePath = Join-Path $root "target\release\momsory.exe" }
if (-not (Test-Path -LiteralPath $ExePath)) {
  Write-Error "Release executable not found: $ExePath"
  exit 1
}
$exe = (Resolve-Path -LiteralPath $ExePath).Path
$releaseDir = Split-Path -Parent $exe
if (-not $OutFile) {
  $OutFile = Join-Path $releaseDir "momsory_${Version}_portable_x64.zip"
}

$staging = Join-Path ([System.IO.Path]::GetTempPath()) ("momsory-portable-" + [Guid]::NewGuid().ToString("N"))
try {
  New-Item -ItemType Directory -Force -Path $staging | Out-Null
  Copy-Item -LiteralPath $exe -Destination (Join-Path $staging "momsory.exe") -Force
  [System.IO.File]::WriteAllText(
    (Join-Path $staging "settings.json"),
    "{`n}`n",
    (New-Object System.Text.UTF8Encoding($false))
  )
  $readme = @"
momsory $Version portable (Windows x64)
=====================================

Run momsory.exe from this folder.

Portable data:
- settings.json and library-index.sqlite3 are stored in this folder.
- User skins are stored in .\skins\ (built-in Modern, Classic and Odyssey
  Synth skins are embedded in the executable).
- User plugins remain in %APPDATA%\com.momsory.desktop\plugins.

Updates:
- The built-in updater downloads the signed NSIS installer; it installs the
  standard (non-portable) version. Keep this folder backed up if you want to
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
