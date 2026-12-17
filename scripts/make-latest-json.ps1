param(
  [Parameter(Mandatory = $true)][string]$Version,
  [string]$Tag = "",
  [string]$Repo = "",
  [string]$BaseUrl = "",
  [Parameter(Mandatory = $true)][string]$ArtifactPath,
  [string]$SignaturePath = "",
  [string]$Notes = "",
  [string]$NotesFile = "",
  [string]$PubDate = "",
  [string]$OutFile = ""
)

# Generates the static updater manifest (latest.json) for a GitHub release
# (or any HTTPS static host). The signature is the full contents of the
# `.exe.sig` file produced by `scripts/build-release.ps1`.
#
# Examples:
#   ./scripts/make-latest-json.ps1 -Version 0.1.1 -Repo myid/momsory `
#       -ArtifactPath target/release/bundle/nsis/momsory_0.1.1_x64-setup.exe `
#       -NotesFile RELEASE_NOTES.md
#   ./scripts/make-latest-json.ps1 -Version 0.1.1 -BaseUrl https://updates.example.com/momsory `
#       -ArtifactPath ... -OutFile latest.json

$ErrorActionPreference = "Stop"

if (-not $Tag) { $Tag = "v$Version" }
if ($Version -notmatch '^\d+\.\d+\.\d+([\-+][0-9A-Za-z\.\-]+)?$') {
  throw "Version '$Version' is not semver-like (expected e.g. 0.1.1)"
}
$artifact = (Resolve-Path -LiteralPath $ArtifactPath).Path
if (-not $SignaturePath) { $SignaturePath = "$artifact.sig" }
$signature = ([System.IO.File]::ReadAllText((Resolve-Path -LiteralPath $SignaturePath).Path)).Trim()
if (-not $signature) { throw "Signature file is empty: $SignaturePath" }

$fileName = [System.IO.Path]::GetFileName($artifact)
$encodedName = [Uri]::EscapeDataString($fileName)
if ($BaseUrl) {
  $url = "$($BaseUrl.TrimEnd('/'))/$Tag/$encodedName"
} elseif ($Repo) {
  $url = "https://github.com/$($Repo.Trim().Trim('/'))/releases/download/$Tag/$encodedName"
} else {
  throw "Provide -Repo <owner/name> or -BaseUrl <url>"
}

if ($NotesFile) {
  $Notes = ([System.IO.File]::ReadAllText((Resolve-Path -LiteralPath $NotesFile).Path)).Trim()
}
if (-not $PubDate) { $PubDate = [DateTime]::UtcNow.ToString("yyyy-MM-ddTHH:mm:ssZ") }
if (-not $OutFile) { $OutFile = Join-Path (Split-Path -Parent $artifact) "latest.json" }

$manifest = [ordered]@{
  version   = $Version
  notes     = $Notes
  pub_date  = $PubDate
  platforms = [ordered]@{
    "windows-x86_64" = [ordered]@{
      signature = $signature
      url       = $url
    }
  }
}
$json = ($manifest | ConvertTo-Json -Depth 6) + "`n"
$outPath = [System.IO.Path]::GetFullPath($OutFile)
[System.IO.File]::WriteAllText($outPath, $json, (New-Object System.Text.UTF8Encoding($false)))
Write-Output $outPath
