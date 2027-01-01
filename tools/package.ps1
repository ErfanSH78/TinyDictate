# Packages the release assets into dist\:
#   TinyDictate-Setup-x64.exe      (Inno Setup installer, English/Persian)
#   TinyDictate-Portable-x64.zip
#   SHA256SUMS.txt
#
# Asset names are version-independent on purpose: README buttons point at
# /releases/latest/download/<asset>, so they keep working for every release.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File tools\package.ps1 [-Version 0.3.1] [-Iscc path\to\ISCC.exe]
# The release exe must already be built: cargo build --release --offline
param(
    [string] $Version = '',
    [string] $Iscc = '',
    [string] $Dist = ''
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if (-not $Version) {
    $match = Select-String -Path 'Cargo.toml' -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
    if (-not $match) { throw 'Could not read the package version from Cargo.toml' }
    $Version = $match.Matches[0].Groups[1].Value
}

$exe = Join-Path $root 'target\release\tinydictate.exe'
if (-not (Test-Path $exe)) {
    throw "Release exe not found at $exe. Run tools\build.ps1 build --release --offline first."
}

if (-not $Dist) { $Dist = Join-Path $root 'dist' }
$Dist = [System.IO.Path]::GetFullPath($Dist)
New-Item -ItemType Directory -Force -Path $Dist | Out-Null

if (-not $Iscc) {
    if ($env:ISCC_EXE) {
        $Iscc = $env:ISCC_EXE
    } else {
        $candidate = Get-Command ISCC.exe -ErrorAction SilentlyContinue
        if ($candidate) { $Iscc = $candidate.Source }
    }
}
if (-not $Iscc) {
    foreach ($candidate in @(
            'C:\Program Files (x86)\Inno Setup 6\ISCC.exe',
            'C:\Program Files\Inno Setup 6\ISCC.exe',
            (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'))) {
        if (Test-Path $candidate) { $Iscc = $candidate; break }
    }
}
if (-not $Iscc -or -not (Test-Path $Iscc)) {
    throw 'ISCC.exe not found. Install Inno Setup 6 or pass -Iscc <path>.'
}

$stage = Join-Path $Dist '_portable-stage'
$zip = Join-Path $Dist 'TinyDictate-Portable-x64.zip'
$setup = Join-Path $Dist 'TinyDictate-Setup-x64.exe'

if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
if (Test-Path $zip) { Remove-Item -Force $zip }
if (Test-Path $setup) { Remove-Item -Force $setup }
New-Item -ItemType Directory -Force -Path $stage | Out-Null

Copy-Item $exe (Join-Path $stage 'tinydictate.exe')
Copy-Item (Join-Path $root 'models') (Join-Path $stage 'models') -Recurse
foreach ($file in @('README.md', 'README.fa.md', 'THIRD_PARTY_NOTICES.txt', 'LICENSE')) {
    Copy-Item (Join-Path $root $file) (Join-Path $stage $file)
}
Copy-Item (Join-Path $root 'licenses') (Join-Path $stage 'licenses') -Recurse

# Portable builds default to the English interface; the tray menu switches it.
$portableConfig = @(
    'hotkey=F9'
    'language=auto'
    'idle_unload_sec=45'
    'overlay=1'
    'ui_language=en'
    'auto_last_lang=en'
) -join "`r`n"
Set-Content -Path (Join-Path $stage 'config.txt') -Value ($portableConfig + "`r`n") -Encoding ascii -NoNewline

Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip -CompressionLevel Optimal
Remove-Item -Recurse -Force $stage

& $Iscc "/DAppVersion=$Version" "/DOutputDir=$Dist" (Join-Path $root 'installer\TinyDictate.iss')
if ($LASTEXITCODE -ne 0) { throw "ISCC.exe failed with exit code $LASTEXITCODE" }

if (-not (Test-Path $setup) -or (Get-Item $setup).Length -eq 0) { throw "Installer was not created: $setup" }
if (-not (Test-Path $zip) -or (Get-Item $zip).Length -eq 0) { throw "Portable zip was not created: $zip" }

$sums = foreach ($asset in @($setup, $zip)) {
    $hash = (Get-FileHash $asset -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $(Split-Path $asset -Leaf)"
}
Set-Content -Path (Join-Path $Dist 'SHA256SUMS.txt') -Value $sums -Encoding ascii

Write-Output "Version: $Version"
foreach ($file in @($setup, $zip, (Join-Path $Dist 'SHA256SUMS.txt'))) {
    $item = Get-Item $file
    $hash = (Get-FileHash $file -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Output ("{0}  {1} bytes  sha256={2}" -f $item.Name, $item.Length, $hash)
}
