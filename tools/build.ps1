# Builds/tests TinyDictate with Cargo offline.
# Usage: powershell -ExecutionPolicy Bypass -File tools\build.ps1 build --release --offline
#
# MSVC discovery order:
#   1. A developer environment that already has link.exe on PATH.
#   2. TINYDICTATE_MSVC_ROOT (+ optional TINYDICTATE_SDK_ROOT).
#   3. Visual Studio found through vswhere / VsDevCmd.bat.
#   4. The local D:\tools\msvc toolchain, when present.
param([Parameter(ValueFromRemainingArguments = $true)] [string[]] $CargoArgs)

$ErrorActionPreference = 'Stop'

function Set-MsvcEnvironment([string] $msvcRoot, [string] $sdkRoot) {
    $msvc = Get-ChildItem (Join-Path $msvcRoot 'VC\Tools\MSVC') -Directory |
        Sort-Object Name -Descending | Select-Object -First 1
    if (-not $msvc) { throw "No MSVC toolset found under $msvcRoot" }

    if (-not $sdkRoot) { $sdkRoot = Join-Path $msvcRoot 'Windows Kits\10' }
    $sdkLib = Join-Path $sdkRoot 'Lib'
    $ver = Get-ChildItem $sdkLib -Directory | Sort-Object Name -Descending | Select-Object -First 1
    if (-not $ver) { throw "No Windows SDK found under $sdkRoot" }

    $env:PATH = "$($msvc.FullName)\bin\Hostx64\x64;$env:PATH"
    $env:LIB = "$($msvc.FullName)\lib\x64;$sdkLib\$($ver.Name)\um\x64;$sdkLib\$($ver.Name)\ucrt\x64"
    $env:INCLUDE = "$($msvc.FullName)\include;$(Join-Path $sdkRoot 'Include')" +
        "\$($ver.Name)\um;$(Join-Path $sdkRoot 'Include')\$($ver.Name)\shared;" +
        "$(Join-Path $sdkRoot 'Include')\$($ver.Name)\ucrt;$(Join-Path $sdkRoot 'Include')\$($ver.Name)\winrt"
}

if (-not (Get-Command link.exe -ErrorAction SilentlyContinue)) {
    $configured = $false
    if ($env:TINYDICTATE_MSVC_ROOT) {
        Set-MsvcEnvironment $env:TINYDICTATE_MSVC_ROOT $env:TINYDICTATE_SDK_ROOT
        $configured = $true
    }

    if (-not $configured) {
        $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
        if (Test-Path $vswhere) {
            $install = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath 2>$null
            if ($install) {
                $devCmd = Join-Path $install 'Common7\Tools\VsDevCmd.bat'
                if (Test-Path $devCmd) {
                    $lines = & cmd.exe /s /c "`"`"$devCmd`" -no_logo -arch=x64 -host_arch=x64 >nul && set`""
                    foreach ($line in $lines) {
                        if ($line -match '^([^=]+)=(.*)$') {
                            Set-Item -Path "Env:$($matches[1])" -Value $matches[2]
                        }
                    }
                    $configured = [bool](Get-Command link.exe -ErrorAction SilentlyContinue)
                }
            }
        }
    }

    if (-not $configured -and (Test-Path 'D:\tools\msvc\VC\Tools\MSVC')) {
        Set-MsvcEnvironment 'D:\tools\msvc' ''
        $configured = $true
    }

    if (-not $configured) {
        throw 'MSVC link.exe not found. Run from an x64 Native Tools prompt or set TINYDICTATE_MSVC_ROOT (and TINYDICTATE_SDK_ROOT).'
    }
}

$env:CARGO_NET_OFFLINE = 'true'
Set-Location (Split-Path -Parent $PSScriptRoot)
if (-not $CargoArgs) { $CargoArgs = @('build', '--release', '--offline') }
& cargo @CargoArgs
exit $LASTEXITCODE
