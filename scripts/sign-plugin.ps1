param(
  [Parameter(Mandatory = $true)][string]$ZipPath,
  [Parameter(Mandatory = $true)][string]$Version,
  [string]$KeyPath = "",
  [string]$Password = "",
  [string]$OutSig = ""
)

# Signs a plugin ZIP for the momsory plugin marketplace with the delegated
# publisher (or root) minisign key. The output matches the `<zip>.sig` files in
# zagk/momsory-plugins and the index `signature` field: one base64-wrapped
# minisign signature whose trusted comment carries `version:<Version>`, so the
# app's signed-version binding accepts it. Signing uses the Tauri CLI from
# node_modules (run `npm ci` first) and honours TAURI_SIGNING_PRIVATE_KEY /
# TAURI_SIGNING_PRIVATE_KEY_PASSWORD like scripts\build-release.ps1.
#
# Usage:
#   powershell -File scripts\sign-plugin.ps1 -ZipPath plugins\my-plugin.zip -Version 1.0.0 -KeyPath keys\momsory-publisher.key
#   # password via -Password or $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD
#   # key via -KeyPath or $env:TAURI_SIGNING_PRIVATE_KEY

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not (Test-Path -LiteralPath $ZipPath)) {
  Write-Error "Plugin ZIP not found: $ZipPath"
  exit 1
}
$zip = (Resolve-Path -LiteralPath $ZipPath).Path
if ($Version -notmatch '^\d+\.\d+\.\d+([\-+][0-9A-Za-z\.\-]+)?$') {
  Write-Error "Version '$Version' is not semver-like (expected e.g. 1.0.0)"
  exit 1
}
if (-not $OutSig) { $OutSig = "$zip.sig" }
if ($KeyPath) {
  if (-not (Test-Path -LiteralPath $KeyPath)) {
    Write-Error "Signing key not found: $KeyPath"
    exit 1
  }
  $env:TAURI_SIGNING_PRIVATE_KEY = [System.IO.File]::ReadAllText((Resolve-Path -LiteralPath $KeyPath).Path)
}
if (-not $env:TAURI_SIGNING_PRIVATE_KEY) {
  Write-Error "Provide -KeyPath or set TAURI_SIGNING_PRIVATE_KEY"
  exit 1
}
if ($Password) { $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = $Password }
if ($null -eq $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) {
  $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ""
}
$signer = Join-Path $root "node_modules\.bin\tauri.cmd"
if (-not (Test-Path -LiteralPath $signer)) {
  Write-Error "Tauri CLI not found ($signer) - run npm ci first"
  exit 1
}
$defaultSig = "$zip.sig"
Remove-Item -LiteralPath $defaultSig -Force -ErrorAction SilentlyContinue
& $signer signer sign --app-version $Version $zip
if ($LASTEXITCODE -ne 0) { throw "tauri signer sign failed ($LASTEXITCODE)" }
if (-not (Test-Path -LiteralPath $defaultSig)) { throw "Signature was not created: $defaultSig" }
$outPath = [System.IO.Path]::GetFullPath($OutSig)
if ($outPath -ne $defaultSig) {
  Move-Item -LiteralPath $defaultSig -Destination $outPath -Force
}
$sha = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLower()
Write-Output "signature: $outPath"
Write-Output "sha256: $sha"
Write-Output "index signature (one base64 line, same as the .sig file):"
Get-Content -LiteralPath $outPath -Raw -Encoding UTF8
