# Packs SMBhelper.exe and the files that ship with it into dist/SMBhelper_<version>.zip.
# The zip has no subfolder: unpacking it gives SMBhelper.exe and the text files directly.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
$zipName = "SMBhelper_$version.zip"
$dist = Join-Path $root 'dist'
$stage = Join-Path $dist 'stage'
Remove-Item -Recurse -Force $dist -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $stage | Out-Null

Copy-Item target/release/SMBhelper.exe $stage
Copy-Item README.md $stage
Copy-Item THIRD-PARTY-NOTICES.md $stage

Compress-Archive -Path (Join-Path $stage '*') -DestinationPath (Join-Path $dist $zipName)

# Release notes: the section for this version from CHANGELOG.md.
$changelog = Get-Content CHANGELOG.md -Raw
# Single quotes, so PowerShell doesn't read the regex as code. Group 1 is everything after the heading line.
$pattern = '(?ms)^## \[?' + [regex]::Escape($version) + '\]?[^\r\n]*\r?\n(.*?)(?=^## |\z)'
$m = [regex]::Match($changelog, $pattern)
$notes = if ($m.Success) { $m.Groups[1].Value.Trim() } else { "SMBhelper $version" }
Set-Content -Path (Join-Path $dist 'release-notes.md') -Value $notes -Encoding utf8

Write-Host "Packed $zipName"
Get-ChildItem $stage | Format-Table Name, Length
if ($env:GITHUB_OUTPUT) {
  "version=$version" | Out-File -FilePath $env:GITHUB_OUTPUT -Append -Encoding utf8
  "zip=$zipName" | Out-File -FilePath $env:GITHUB_OUTPUT -Append -Encoding utf8
}
