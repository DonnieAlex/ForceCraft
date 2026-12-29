#Requires -Version 7.0
<#
.SYNOPSIS
Stage and package the ForceCraft Windows x86_64 release archive.

.DESCRIPTION
Builds the flat 17-entry `forcecraft-windows-x86_64.zip` archive from an
existing release build of `forcecraft.exe`, `forcecraft-proxy.exe`,
`forcecraft-broker.exe`, `fcc.exe` and `forcecraft-gui.exe`, the three Windows
installer scripts, the installation and service checklist documents, the
generated SBOM and the complete notice set. The five PE binaries, SBOM and
notice set match the Linux release archive 1:1; the installer scripts are
platform-specific. The archive contains only those files at its root.

The zip is deterministic: entries are written in ordinal name order with a
fixed timestamp, fixed permissions and no extra fields. A standard `sha256sum`
checksum file is written beside the archive. The staging directory is left in
place for inspection and is never packed into the archive.

Prerequisites (normally produced by the Windows CI job):
  - release build: target/release/forcecraft.exe,
    target/release/forcecraft-proxy.exe, target/release/forcecraft-broker.exe,
    target/release/fcc.exe and target/release/forcecraft-gui.exe
  - SBOM: forcecraft-sbom.cdx.json
  - generated notices: THIRD-PARTY-LICENSES.txt

.EXAMPLE
.\scripts\package-release-windows.ps1

.EXAMPLE
.\scripts\package-release-windows.ps1 -Output .\forcecraft-windows-x86_64.zip
#>
[CmdletBinding()]
param(
    [string]$Output = 'forcecraft-windows-x86_64.zip',
    [string]$StageDir = 'target/windows-release',
    [string]$BinDir = 'target/release',
    [string]$SbomPath = 'forcecraft-sbom.cdx.json',
    [string]$NoticesPath = 'THIRD-PARTY-LICENSES.txt'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))

function Resolve-RepoPath {
    param([string]$Path)
    if ([System.IO.Path]::IsPathRooted($Path)) {
        return [System.IO.Path]::GetFullPath($Path)
    }
    return [System.IO.Path]::GetFullPath((Join-Path $repoRoot $Path))
}

function Assert-File {
    param([string]$Path, [string]$Label)
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "package-release-windows: missing $Label`: $Path"
    }
    if ((Get-Item -LiteralPath $Path).Length -le 0) {
        throw "package-release-windows: empty $Label`: $Path"
    }
}

function Assert-PeX64 {
    param([string]$Path)
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -lt 0x40 -or $bytes[0] -ne 0x4D -or $bytes[1] -ne 0x5A) {
        throw "package-release-windows: not a Windows x86_64 PE binary: $Path"
    }
    $peOffset = [System.BitConverter]::ToInt32($bytes, 0x3C)
    if ($peOffset -lt 0 -or ($peOffset + 6) -gt $bytes.Length) {
        throw "package-release-windows: not a Windows x86_64 PE binary: $Path"
    }
    if ($bytes[$peOffset] -ne 0x50 -or $bytes[$peOffset + 1] -ne 0x45 -or
        $bytes[$peOffset + 2] -ne 0 -or $bytes[$peOffset + 3] -ne 0) {
        throw "package-release-windows: not a Windows x86_64 PE binary: $Path"
    }
    $machine = [System.BitConverter]::ToUInt16($bytes, $peOffset + 4)
    if ($machine -ne 0x8664) {
        throw "package-release-windows: not a Windows x86_64 PE binary: $Path (machine 0x$($machine.ToString('X4')))"
    }
}

$outputPath = Resolve-RepoPath $Output
$stagePath = Resolve-RepoPath $StageDir
$binPath = Resolve-RepoPath $BinDir
$sbomFile = Resolve-RepoPath $SbomPath
$noticesFile = Resolve-RepoPath $NoticesPath

if ($stagePath -eq $repoRoot -or $outputPath -eq $repoRoot) {
    throw 'package-release-windows: refusing to use the repository root as staging directory or output file'
}

$peBinaries = @(
    'forcecraft.exe',
    'forcecraft-proxy.exe',
    'forcecraft-broker.exe',
    'fcc.exe',
    'forcecraft-gui.exe'
)

$sources = [System.Collections.Generic.SortedDictionary[string, string]]::new([System.StringComparer]::Ordinal)
foreach ($binary in $peBinaries) {
    $sources[$binary] = Join-Path $binPath $binary
}
$sources['install-server-windows.ps1'] = Join-Path (Join-Path $repoRoot 'scripts') 'install-server-windows.ps1'
$sources['install-server-windows.cmd'] = Join-Path (Join-Path $repoRoot 'scripts') 'install-server-windows.cmd'
$sources['install-user-windows.ps1'] = Join-Path (Join-Path $repoRoot 'scripts') 'install-user-windows.ps1'
$sources['INSTALLATION_INSTRUCTIONS.md'] = Join-Path (Join-Path $repoRoot 'Server') 'INSTALLATION_INSTRUCTIONS.md'
$sources['WINDOWS-SERVICE-SMOKE.md'] = Join-Path (Join-Path $repoRoot 'docs') 'windows-service-smoke.md'
$sources['forcecraft-sbom.cdx.json'] = $sbomFile
$sources['NOTICE'] = Join-Path $repoRoot 'NOTICE'
$sources['LICENSE'] = Join-Path $repoRoot 'LICENSE'
$sources['ASSETS.md'] = Join-Path $repoRoot 'ASSETS.md'
$sources['THIRD-PARTY.md'] = Join-Path (Join-Path $repoRoot 'docs') 'third-party.md'
$sources['THIRD-PARTY-NOTICES.md'] = Join-Path $repoRoot 'THIRD-PARTY-NOTICES.md'
$sources['THIRD-PARTY-LICENSES.txt'] = $noticesFile

foreach ($item in $sources.GetEnumerator()) {
    Assert-File -Path $item.Value -Label "release input $($item.Key)"
}
foreach ($binary in $peBinaries) {
    Assert-PeX64 -Path $sources[$binary]
}

try {
    $sbom = Get-Content -LiteralPath $sbomFile -Raw | ConvertFrom-Json
} catch {
    throw "package-release-windows: SBOM is not valid JSON: $sbomFile"
}
$bomFormat = $sbom.PSObject.Properties['bomFormat']
$components = $sbom.PSObject.Properties['components']
if (-not $bomFormat -or $bomFormat.Value -ne 'CycloneDX') {
    throw "package-release-windows: SBOM bomFormat is not CycloneDX: $sbomFile"
}
if (-not $components -or @($components.Value).Count -eq 0) {
    throw "package-release-windows: SBOM has no components: $sbomFile"
}

if (Test-Path -LiteralPath $stagePath) {
    Remove-Item -LiteralPath $stagePath -Recurse -Force
}
New-Item -ItemType Directory -Path $stagePath -Force | Out-Null

foreach ($item in $sources.GetEnumerator()) {
    $destination = Join-Path $stagePath $item.Key
    Copy-Item -LiteralPath $item.Value -Destination $destination -Force
}

$outputDir = Split-Path -Parent $outputPath
if ($outputDir -and -not (Test-Path -LiteralPath $outputDir)) {
    New-Item -ItemType Directory -Path $outputDir -Force | Out-Null
}

$tempZip = "$outputPath.tmp"
if (Test-Path -LiteralPath $tempZip) {
    Remove-Item -LiteralPath $tempZip -Force
}

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

try {
    $stream = [System.IO.File]::Open(
        $tempZip,
        [System.IO.FileMode]::Create,
        [System.IO.FileAccess]::ReadWrite,
        [System.IO.FileShare]::None)
    try {
        $zip = [System.IO.Compression.ZipArchive]::new(
            $stream,
            [System.IO.Compression.ZipArchiveMode]::Create,
            $false)
        try {
            foreach ($item in $sources.GetEnumerator()) {
                $entry = $zip.CreateEntry(
                    $item.Key,
                    [System.IO.Compression.CompressionLevel]::Optimal)
                $entry.LastWriteTime = [System.DateTimeOffset]::new(
                    1980, 1, 1, 0, 0, 0, [System.TimeSpan]::Zero)
                $entry.ExternalAttributes = (0x81A4 -shl 16)
                $inputFile = [System.IO.File]::OpenRead((Join-Path $stagePath $item.Key))
                try {
                    $entryStream = $entry.Open()
                    try {
                        $inputFile.CopyTo($entryStream)
                    } finally {
                        $entryStream.Dispose()
                    }
                } finally {
                    $inputFile.Dispose()
                }
            }
        } finally {
            $zip.Dispose()
        }
    } finally {
        $stream.Dispose()
    }
    [System.IO.File]::Move($tempZip, $outputPath, $true)
} finally {
    if (Test-Path -LiteralPath $tempZip) {
        Remove-Item -LiteralPath $tempZip -Force -ErrorAction SilentlyContinue
    }
}

$archiveBytes = [System.IO.File]::ReadAllBytes($outputPath)
$digest = [System.Convert]::ToHexString(
    [System.Security.Cryptography.SHA256]::HashData($archiveBytes)).ToLowerInvariant()
$checksumPath = "$outputPath.sha256"
$checksumText = "$digest  $([System.IO.Path]::GetFileName($outputPath))`n"
[System.IO.File]::WriteAllText(
    $checksumPath,
    $checksumText,
    [System.Text.UTF8Encoding]::new($false))

Write-Host "package-release-windows: wrote $outputPath ($($sources.Count) entries, $($archiveBytes.Length) bytes)"
Write-Host "package-release-windows: wrote $checksumPath (sha256 $digest)"
