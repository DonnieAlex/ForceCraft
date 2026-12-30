#Requires -Version 7.0
<#
.SYNOPSIS
Inspect a ForceCraft Windows x86_64 release archive.

.DESCRIPTION
Read-only packaging gate for `forcecraft-windows-x86_64.zip`. It verifies the
flat 17-entry archive layout, the five Windows x86_64 PE binaries (1:1 binary,
SBOM and notice parity with the Linux release archive; the two installer
scripts are platform-specific), installer scripts, documentation, SBOM and
notice set, the PE headers of all five binaries, the installer PowerShell
syntax and expected markers (including CLI/Start Menu/icon/PATH expectations),
the checksum file format and digest, and rejects non-release entries such as
nested paths, build output, caches, editor files, images, registry fragments
and key material.

The expected layout is documented in docs/release-clean-room.md, section 4.

.PARAMETER Archive
Path to the zip archive. Defaults to forcecraft-windows-x86_64.zip in the
repository root.

.PARAMETER Checksum
Path to the sha256sum-format checksum file. Defaults to `<Archive>.sha256`.

.EXAMPLE
.\scripts\check-release-windows-zip.ps1

.EXAMPLE
.\scripts\check-release-windows-zip.ps1 -Archive .\forcecraft-windows-x86_64.zip
#>
[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [string]$Archive = '',
    [string]$Checksum = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
if ([string]::IsNullOrWhiteSpace($Archive)) {
    $archivePath = Join-Path $repoRoot 'forcecraft-windows-x86_64.zip'
} else {
    $archivePath = [System.IO.Path]::GetFullPath($Archive)
}
if ([string]::IsNullOrWhiteSpace($Checksum)) {
    $checksumPath = "$archivePath.sha256"
} else {
    $checksumPath = [System.IO.Path]::GetFullPath($Checksum)
}

$peBinaries = @(
    'forcecraft.exe',
    'forcecraft-proxy.exe',
    'forcecraft-broker.exe',
    'fcc.exe',
    'forcecraft-gui.exe'
)

$requiredEntries = @(
    'forcecraft.exe',
    'forcecraft-proxy.exe',
    'forcecraft-broker.exe',
    'fcc.exe',
    'forcecraft-gui.exe',
    'install-server-windows.ps1',
    'install-user-windows.ps1',
    'INSTALLATION_INSTRUCTIONS.md',
    'WINDOWS-SERVICE-SMOKE.md',
    'USER-GUIDE.md',
    'forcecraft-sbom.cdx.json',
    'NOTICE',
    'LICENSE',
    'ASSETS.md',
    'THIRD-PARTY.md',
    'THIRD-PARTY-NOTICES.md',
    'THIRD-PARTY-LICENSES.txt'
)

$problems = [System.Collections.Generic.List[string]]::new()

function Add-Problem {
    param([string]$Message)
    $problems.Add($Message)
}

function Get-ForbiddenReason {
    param([string]$Name)
    if ($Name -match '^(/|\\)' -or $Name -match '^[A-Za-z]:' -or
        $Name -match '(^|[\\/])\.\.([\\/]|$)') {
        return 'unsafe path'
    }
    if ($Name.Contains('\')) {
        return 'non-flat or unsafe path'
    }
    if ($Name.Contains('/')) {
        return 'non-flat path'
    }
    $lower = $Name.ToLowerInvariant()
    if ($lower -in @('.ds_store', 'thumbs.db', 'desktop.ini')) {
        return 'OS metadata file'
    }
    if ($lower.EndsWith('~') -or $lower.EndsWith('.swp') -or $lower.EndsWith('.swo') -or
        $lower.EndsWith('.bak') -or $lower.EndsWith('.tmp')) {
        return 'editor backup'
    }
    if ($lower -match '^(id_rsa|id_ed25519|id_ecdsa)') {
        return 'key material'
    }
    if ($lower -in @('target', '.git', '.github', '__pycache__', '.vscode', '.idea', '.cache', 'keys', 'secrets')) {
        return 'non-release path'
    }
    $extension = [System.IO.Path]::GetExtension($lower)
    switch ($extension) {
        '.pyc' { return 'Python bytecode' }
        '.pyo' { return 'Python bytecode' }
        '.desktop' { return 'desktop association' }
        '.reg' { return 'registry fragment' }
        '.xml' { return 'XML document' }
        '.ico' { return 'icon asset' }
        '.png' { return 'image asset' }
        '.svg' { return 'image asset' }
        '.jpg' { return 'image asset' }
        '.jpeg' { return 'image asset' }
        '.gif' { return 'image asset' }
        '.bmp' { return 'image asset' }
        '.webp' { return 'image asset' }
        '.pem' { return 'key or certificate material' }
        '.key' { return 'key material' }
        '.crt' { return 'certificate material' }
        '.pfx' { return 'key material' }
        '.p12' { return 'key material' }
        '.log' { return 'log file' }
        '.env' { return 'environment or secret file' }
        '.zip' { return 'nested archive' }
        '.tar' { return 'nested archive' }
        '.gz' { return 'nested archive' }
    }
    return $null
}

function Get-PeProblem {
    param([byte[]]$Bytes, [string]$Label)
    if ($Bytes.Length -lt 0x40 -or $Bytes[0] -ne 0x4D -or $Bytes[1] -ne 0x5A) {
        return "$Label is not a Windows x86_64 PE binary (missing MZ header)"
    }
    $peOffset = [System.BitConverter]::ToInt32($Bytes, 0x3C)
    if ($peOffset -lt 0 -or ($peOffset + 6) -gt $Bytes.Length) {
        return "$Label is not a Windows x86_64 PE binary (invalid PE offset)"
    }
    if ($Bytes[$peOffset] -ne 0x50 -or $Bytes[$peOffset + 1] -ne 0x45 -or
        $Bytes[$peOffset + 2] -ne 0 -or $Bytes[$peOffset + 3] -ne 0) {
        return "$Label is not a Windows x86_64 PE binary (missing PE signature)"
    }
    $machine = [System.BitConverter]::ToUInt16($Bytes, $peOffset + 4)
    if ($machine -ne 0x8664) {
        return "$Label is not a Windows x86_64 PE binary (machine 0x$($machine.ToString('X4')))"
    }
    return $null
}

function Test-ChecksumFile {
    if (-not (Test-Path -LiteralPath $checksumPath -PathType Leaf)) {
        Add-Problem "checksum file not found: $checksumPath"
        return $false
    }
    $raw = [System.IO.File]::ReadAllText($checksumPath)
    if ($raw.Contains("`r")) {
        Add-Problem "checksum file must use LF line endings: $checksumPath"
        return $false
    }
    $match = [regex]::Match($raw, '^([0-9a-f]{64})  ([^\r\n]+)\n\z')
    if (-not $match.Success) {
        Add-Problem "checksum file format is not a standard sha256sum line: $checksumPath"
        return $false
    }
    $expectedName = [System.IO.Path]::GetFileName($archivePath)
    if ($match.Groups[2].Value -cne $expectedName) {
        Add-Problem "checksum names $($match.Groups[2].Value), expected $expectedName"
        return $false
    }
    $actual = (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($match.Groups[1].Value -cne $actual) {
        Add-Problem "checksum digest does not match archive: $checksumPath"
        return $false
    }
    return $true
}

function Add-TextMarkerProblems {
    param([string]$Name, [string]$Text)
    $markers = switch ($Name) {
        'INSTALLATION_INSTRUCTIONS.md' {
            @(
                @{ Needle = 'ForceCraft'; Label = 'ForceCraft' },
                @{ Needle = 'forcecraft-windows-x86_64.zip'; Label = 'forcecraft-windows-x86_64.zip' },
                @{ Needle = 'install-server-windows.ps1'; Label = 'install-server-windows.ps1' },
                @{ Needle = 'install-user-windows.ps1'; Label = 'install-user-windows.ps1' },
                @{ Needle = 'WINDOWS-SERVICE-SMOKE.md'; Label = 'WINDOWS-SERVICE-SMOKE.md' },
                @{ Needle = 'forcecraft.exe'; Label = 'forcecraft.exe' },
                @{ Needle = 'fcc.exe'; Label = 'fcc.exe' }
            )
        }
        'WINDOWS-SERVICE-SMOKE.md' {
            @(
                @{ Needle = 'forcecraft-windows-x86_64.zip'; Label = 'forcecraft-windows-x86_64.zip' },
                @{ Needle = 'install-server-windows.ps1'; Label = 'install-server-windows.ps1' },
                @{ Needle = 'install-user-windows.ps1'; Label = 'install-user-windows.ps1' },
                @{ Needle = 'forcecraft.exe'; Label = 'forcecraft.exe' },
                @{ Needle = 'fcc.exe'; Label = 'fcc.exe' },
                @{ Needle = 'INSTALLATION_INSTRUCTIONS.md'; Label = 'INSTALLATION_INSTRUCTIONS.md' }
            )
        }
        'USER-GUIDE.md' {
            @(
                @{ Needle = '# ForceCraft user guide'; Label = 'user guide title' },
                @{ Needle = 'install-user-windows.ps1'; Label = 'Windows client installer' },
                @{ Needle = '.forcecraft_gui.conf'; Label = 'GUI settings file' },
                @{ Needle = '--uninstall'; Label = 'client uninstall' }
            )
        }
        'NOTICE' {
            @(@{ Needle = 'ForceCraft'; Label = 'ForceCraft' })
        }
        'LICENSE' {
            @(@{ Needle = 'license'; Label = 'licence text'; IgnoreCase = $true })
        }
        'ASSETS.md' {
            @(@{ Needle = 'Asset provenance'; Label = 'Asset provenance' })
        }
        'THIRD-PARTY.md' {
            @(@{ Needle = 'Third-party dependency licences'; Label = 'Third-party dependency licences' })
        }
        'THIRD-PARTY-NOTICES.md' {
            @(
                @{ Needle = 'MPL-2.0'; Label = 'MPL-2.0' },
                @{ Needle = 'OFL-1.1'; Label = 'OFL-1.1' },
                @{ Needle = 'UFL-1.0'; Label = 'UFL-1.0' }
            )
        }
        'THIRD-PARTY-LICENSES.txt' {
            @(
                @{ Needle = 'Component and licence index'; Label = 'Component and licence index' },
                @{ Needle = 'Apache License'; Label = 'Apache License' },
                @{ Needle = 'Permission is hereby granted, free of charge'; Label = 'MIT text' },
                @{ Needle = 'Mozilla Public License Version 2.0'; Label = 'MPL-2.0 text' },
                @{ Needle = 'SIL OPEN FONT LICENSE Version 1.1'; Label = 'OFL-1.1 text' },
                @{ Needle = 'UBUNTU FONT LICENCE Version 1.0'; Label = 'UFL-1.0 text' }
            )
        }
        default { @() }
    }
    foreach ($marker in $markers) {
        $hasIgnoreCase = $marker.ContainsKey('IgnoreCase') -and $marker.IgnoreCase
        $present = if ($hasIgnoreCase) {
            $Text -match [regex]::Escape($marker.Needle)
        } else {
            $Text.Contains($marker.Needle)
        }
        if (-not $present) {
            Add-Problem "$Name does not contain: $($marker.Label)"
        }
    }
}

function Test-EntryContent {
    param([string]$Name, [string]$Text, [byte[]]$Bytes)
    if ($peBinaries -ccontains $Name) {
        $peProblem = Get-PeProblem -Bytes $Bytes -Label $Name
        if ($peProblem) {
            Add-Problem $peProblem
        }
        return
    }
    if ($Name -eq 'install-server-windows.ps1') {
        $tokens = $null
        $parseErrors = $null
        [System.Management.Automation.Language.Parser]::ParseInput(
            $Text, [ref]$tokens, [ref]$parseErrors) | Out-Null
        $parseErrorList = @($parseErrors)
        if ($parseErrorList.Count -ne 0) {
            $first = $parseErrorList[0].Message
            Add-Problem "install-server-windows.ps1 parser reported $($parseErrorList.Count) error(s): $first"
        }
        $needles = @(
            '#Requires -Version',
            'SupportsShouldProcess',
            '[string]$Source',
            "Join-Path `$PSScriptRoot 'forcecraft.exe'",
            '--service',
            '-Purge is only valid with -Uninstall.',
            'forcecraft.exe not found; pass -Source with the release binary.',
            'forcecraft.env',
            'Restrict data directory permissions',
            'New-NetFirewallRule',
            '[switch]$Uninstall',
            '[switch]$KeepState',
            'removed server state and configuration',
            '[switch]$Purge',
            'NT AUTHORITY\LocalSystem'
        )
        foreach ($needle in $needles) {
            if (-not $Text.Contains($needle)) {
                Add-Problem "install-server-windows.ps1 does not contain: $needle"
            }
        }
        return
    }
    if ($Name -eq 'install-user-windows.ps1') {
        $tokens = $null
        $parseErrors = $null
        [System.Management.Automation.Language.Parser]::ParseInput(
            $Text, [ref]$tokens, [ref]$parseErrors) | Out-Null
        $parseErrorList = @($parseErrors)
        if ($parseErrorList.Count -ne 0) {
            $first = $parseErrorList[0].Message
            Add-Problem "install-user-windows.ps1 parser reported $($parseErrorList.Count) error(s): $first"
        }
        $needles = @(
            '#Requires -Version 7.0',
            'SupportsShouldProcess',
            '[Alias(''no-gui'')][switch]$NoGui',
            '[Alias(''no-cli'')][switch]$NoCli',
            '--uninstall',
            'HKCU:\Environment',
            'REG_EXPAND_SZ',
            'WM_SETTINGCHANGE',
            '-WhatIf',
            'Start Menu\Programs\ForceCraft.lnk',
            'forcecraft-gui.exe',
            'fcc.exe',
            'forcecraft.ico',
            'forcecraft-mark-256.png',
            'Assert-SafePaths'
        )
        foreach ($needle in $needles) {
            if (-not $Text.Contains($needle)) {
                Add-Problem "install-user-windows.ps1 does not contain: $needle"
            }
        }
        return
    }
    if ($Name -eq 'forcecraft-sbom.cdx.json') {
        try {
            $sbom = ConvertFrom-Json -InputObject $Text
        } catch {
            Add-Problem 'forcecraft-sbom.cdx.json is not valid JSON'
            return
        }
        $bomFormat = $sbom.PSObject.Properties['bomFormat']
        $specVersion = $sbom.PSObject.Properties['specVersion']
        $components = $sbom.PSObject.Properties['components']
        $dependencies = $sbom.PSObject.Properties['dependencies']
        if (-not $bomFormat -or $bomFormat.Value -ne 'CycloneDX') {
            Add-Problem 'forcecraft-sbom.cdx.json has no CycloneDX bomFormat'
        }
        if (-not $specVersion -or $specVersion.Value -ne '1.5') {
            Add-Problem 'forcecraft-sbom.cdx.json has no CycloneDX 1.5 specVersion'
        }
        if (-not $components -or @($components.Value).Count -eq 0) {
            Add-Problem 'forcecraft-sbom.cdx.json has no components'
        }
        if (-not $dependencies -or @($dependencies.Value).Count -eq 0) {
            Add-Problem 'forcecraft-sbom.cdx.json has no dependency entries'
        }
        return
    }
    Add-TextMarkerProblems -Name $Name -Text $Text
}

if (-not (Test-Path -LiteralPath $archivePath -PathType Leaf)) {
    [Console]::Error.WriteLine("check-release-windows-zip: archive not found: $archivePath")
    exit 1
}

$checksumOk = Test-ChecksumFile

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$entries = @()
$entryNames = [System.Collections.Generic.List[string]]::new()
$seenExact = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
$seenFolded = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)

try {
    $zip = [System.IO.Compression.ZipFile]::OpenRead($archivePath)
} catch {
    Add-Problem "cannot open zip archive: $archivePath ($($_.Exception.Message))"
    $zip = $null
}

if ($null -ne $zip) {
    try {
        foreach ($entry in $zip.Entries) {
            $name = $entry.FullName
            if ([string]::IsNullOrEmpty($name)) {
                Add-Problem 'empty entry name'
                continue
            }
            if (-not $seenExact.Add($name)) {
                Add-Problem "duplicate entry: $name"
                continue
            }
            if (-not $seenFolded.Add($name)) {
                Add-Problem "duplicate entry (case-insensitive): $name"
            }
            $entryNames.Add($name)
            $entries += [pscustomobject]@{
                Name = $name
                Entry = $entry
                IsDirectory = $name.EndsWith('/') -or $name.EndsWith('\')
            }
            if ($name.EndsWith('/') -or $name.EndsWith('\')) {
                Add-Problem "forbidden entry: $name (directory entry)"
                continue
            }
            $reason = Get-ForbiddenReason -Name $name
            if ($reason) {
                Add-Problem "forbidden entry: $name ($reason)"
            } elseif ($requiredEntries -cnotcontains $name) {
                Add-Problem "unexpected entry: $name"
            }
        }

        foreach ($required in $requiredEntries) {
            $found = @($entries | Where-Object { $_.Name -ceq $required })
            if ($found.Count -eq 0) {
                Add-Problem "missing required entry: $required"
            }
        }
        if ($entries.Count -ne $requiredEntries.Count) {
            Add-Problem "expected $($requiredEntries.Count) flat entries, found $($entries.Count)"
        }

        foreach ($required in $requiredEntries) {
            $found = @($entries | Where-Object { $_.Name -ceq $required })
            if ($found.Count -eq 0) {
                continue
            }
            $item = $found[0]
            if ($item.IsDirectory) {
                continue
            }
            $bytes = $null
            try {
                $stream = $item.Entry.Open()
                try {
                    $memory = [System.IO.MemoryStream]::new()
                    $stream.CopyTo($memory)
                    $bytes = $memory.ToArray()
                } finally {
                    $stream.Dispose()
                }
            } catch {
                Add-Problem "cannot read entry: $required ($($_.Exception.Message))"
                continue
            }
            if ($bytes.Length -eq 0) {
                Add-Problem "empty required entry: $required"
                continue
            }
            $text = [System.Text.Encoding]::UTF8.GetString($bytes)
            Test-EntryContent -Name $required -Text $text -Bytes $bytes
        }
    } finally {
        $zip.Dispose()
    }
}

if ($problems.Count -gt 0) {
    [Console]::Error.WriteLine("check-release-windows-zip: $archivePath failed")
    foreach ($problem in $problems) {
        [Console]::Error.WriteLine("  $problem")
    }
    exit 1
}

$checksumMessage = if ($checksumOk) { 'checksum verified, ' } else { '' }
Write-Host "check-release-windows-zip: ok ($([System.IO.Path]::GetFileName($archivePath)), $($entries.Count) entries, ${checksumMessage}notices present)"
exit 0
