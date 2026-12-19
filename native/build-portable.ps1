
#requires -Version 5.1
<#
.SYNOPSIS
Build and test the portable NioTranslate Native Windows x64 executable.
.DESCRIPTION
Run from an x64 Visual Studio Developer PowerShell with the Windows SDK.
The script writes only to native/target, does not launch the app, and does
not read the app's settings or credentials. Use -Offline with cached crates.
#>
[CmdletBinding()]
param(
    [switch]$Offline,
    [ValidatePattern('^[A-Za-z0-9._-]+$')]
    [string]$Toolchain = '1.100.0'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ($env:OS -ne 'Windows_NT') {
    throw 'This build script requires Windows with the MSVC Build Tools and Windows SDK.'
}

$target = 'x86_64-pc-windows-msvc'
$targetDir = Join-Path $PSScriptRoot 'target'
$manifest = Join-Path $PSScriptRoot 'Cargo.toml'

function Find-Application([string]$Name) {
    $tool = Get-Command $Name -CommandType Application -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if (-not $tool) {
        throw "Missing $Name. Open an x64 Visual Studio Developer PowerShell with the Windows SDK, and install rustup. See native/README.md."
    }
    return $tool.Source
}

$rustup = Find-Application 'rustup.exe'
$rc = Find-Application 'rc.exe'
$linker = Find-Application 'link.exe'
$dumpbin = Find-Application 'dumpbin.exe'

function Invoke-NativeCargo([string[]]$CargoArgs) {
    & $rustup run $toolchain cargo @CargoArgs
    if ($LASTEXITCODE -ne 0) {
        throw "Cargo failed with exit code $LASTEXITCODE."
    }
}

# Use only this release recipe's flags; do not leave changes in the caller's environment.
$options = [ordered]@{
    RC = $rc
    'CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER' = $linker
    CARGO_ENCODED_RUSTFLAGS = $null
    RUSTFLAGS = '-C target-feature=+crt-static'
    CARGO_TARGET_DIR = $targetDir
}
$saved = @{}
try {
    foreach ($name in $options.Keys) {
        $saved[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
        [Environment]::SetEnvironmentVariable($name, $options[$name], 'Process')
    }

    $common = @('--manifest-path', $manifest, '--locked', '--target', $target)
    if ($Offline) {
        $common += '--offline'
    }
    Invoke-NativeCargo (@('test', '--bin', 'niotranslate-native') + $common)
    Invoke-NativeCargo (@('build', '--release', '--bin', 'niotranslate-native') + $common)

    $exe = Join-Path (Join-Path (Join-Path $targetDir $target) 'release') 'niotranslate-native.exe'
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
        throw 'Expected native release executable was not produced.'
    }

    $deps = & $dumpbin /dependents $exe
    if ($LASTEXITCODE -ne 0) {
        throw 'Could not inspect the release executable imports.'
    }
    $dynamicCrt = '(?im)^[ \t]*(?:vcruntime[\w.-]*|msvcp[\w.-]*|msvcr\d[\w.-]*|concrt[\w.-]*|ucrtbase[d]?|api-ms-win-crt-[\w.-]+)\.dll[ \t]*$'
    if (($deps -join [Environment]::NewLine) -match $dynamicCrt) {
        throw 'The release executable still imports a dynamic VC/UCRT library. No portable copy was staged.'
    }

    $sha = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
    $prefix = $sha.Substring(0, 12)
    $stage = Join-Path (Join-Path $targetDir 'portable') $prefix
    [void][IO.Directory]::CreateDirectory($stage)
    $portable = Join-Path $stage 'NioTranslate.exe'
    if (-not (Test-Path -LiteralPath $portable)) {
        [IO.File]::Copy($exe, $portable, $false)
    }
    if ((Get-FileHash -LiteralPath $portable -Algorithm SHA256).Hash -ne $sha) {
        throw 'A different file exists at the portable output path. It was not overwritten.'
    }
    $checksum = Join-Path $stage 'NioTranslate.exe.sha256'
    $checksumText = "$sha  NioTranslate.exe" + [Environment]::NewLine
    if (-not (Test-Path -LiteralPath $checksum)) {
        [IO.File]::WriteAllText($checksum, $checksumText, [Text.Encoding]::ASCII)
    } elseif ([IO.File]::ReadAllText($checksum) -cne $checksumText) {
        throw 'A different checksum file already exists. It was not overwritten.'
    }

    Write-Output "Portable EXE: native/target/portable/$prefix/NioTranslate.exe"
    Write-Output "SHA-256: $sha"
} finally {
    foreach ($name in $saved.Keys) {
        [Environment]::SetEnvironmentVariable($name, $saved[$name], 'Process')
    }
}
