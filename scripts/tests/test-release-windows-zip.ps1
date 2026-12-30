#Requires -Version 7.0
<#
.SYNOPSIS
Test the Windows release archive gate and packaging script with throwaway zips.

.DESCRIPTION
Builds synthetic 17-entry ForceCraft Windows release archives in a temporary
directory, then checks that `scripts/check-release-windows-zip.ps1` accepts a
complete archive and rejects missing entries, forbidden entries, unexpected
entries, bad or missing checksums, non-Windows binaries and broken installer
syntax (including the user installer). It also runs
`scripts/package-release-windows.ps1` twice on throwaway
inputs and verifies the output archive is accepted, deterministic and refuses
a non-PE binary for each of the five shipped executables.

The test needs PowerShell 7 and never downloads a release, builds Rust or
changes the host. Run from any directory:

  pwsh -NoLogo -NoProfile -File scripts/tests/test-release-windows-zip.ps1
#>
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
if (Get-Variable -Name PSNativeCommandUseErrorActionPreference -ErrorAction SilentlyContinue) {
    $PSNativeCommandUseErrorActionPreference = $false
}

$repoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$checker = Join-Path (Join-Path $repoRoot 'scripts') 'check-release-windows-zip.ps1'
$packager = Join-Path (Join-Path $repoRoot 'scripts') 'package-release-windows.ps1'
$peBinaries = @(
    'forcecraft.exe',
    'forcecraft-proxy.exe',
    'forcecraft-broker.exe',
    'fcc.exe',
    'forcecraft-gui.exe'
)

$pwshPath = Join-Path $PSHOME $(if ($IsWindows) { 'pwsh.exe' } else { 'pwsh' })
if (-not (Test-Path -LiteralPath $pwshPath)) {
    $pwshPath = (Get-Command pwsh -ErrorAction Stop).Source
}

$sandbox = Join-Path ([System.IO.Path]::GetTempPath()) "forcecraft-winzip-test-$([guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path $sandbox -Force | Out-Null

$script:PassCount = 0
$script:FailCount = 0

function Write-Ok {
    param([string]$Label)
    $script:PassCount++
    Write-Host "ok - $Label"
}

function Write-NotOk {
    param([string]$Label)
    $script:FailCount++
    Write-Host "not ok - $Label"
}

function Assert-True {
    param([bool]$Condition, [string]$Label)
    if ($Condition) { Write-Ok $Label } else { Write-NotOk $Label }
}

function Assert-Matches {
    param([string]$Text, [string]$Pattern, [string]$Label)
    if ($Text -match $Pattern) { Write-Ok $Label } else { Write-NotOk "$Label (missing: $Pattern)" }
}

function Invoke-Script {
    param(
        [string]$ScriptPath,
        [string[]]$Arguments = @()
    )
    $all = @('-NoLogo', '-NoProfile', '-NonInteractive', '-File', $ScriptPath) + $Arguments
    $lines = @(& $pwshPath @all 2>&1 | ForEach-Object { "$_" })
    $exitCode = $LASTEXITCODE
    return [pscustomobject]@{
        ExitCode = $exitCode
        Text = ($lines -join "`n")
    }
}

function New-FakePe {
    $bytes = [byte[]]::new(0x100)
    $bytes[0] = 0x4D
    $bytes[1] = 0x5A
    [Array]::Copy([BitConverter]::GetBytes([int]0x40), 0, $bytes, 0x3C, 4)
    $bytes[0x40] = 0x50
    $bytes[0x41] = 0x45
    $bytes[0x42] = 0
    $bytes[0x43] = 0
    [Array]::Copy([BitConverter]::GetBytes([uint16]0x8664), 0, $bytes, 0x44, 2)
    for ($i = 0x48; $i -lt $bytes.Length; $i++) {
        $bytes[$i] = [byte](($i * 7) % 251)
    }
    return ,$bytes
}

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

function New-ZipFixture {
    param(
        [string]$Path,
        [System.Collections.IDictionary]$Entries
    )
    $directory = Split-Path -Parent $Path
    if (-not (Test-Path -LiteralPath $directory)) {
        New-Item -ItemType Directory -Path $directory -Force | Out-Null
    }
    if (Test-Path -LiteralPath $Path) {
        Remove-Item -LiteralPath $Path -Force
    }
    $stream = [System.IO.File]::Open(
        $Path,
        [System.IO.FileMode]::Create,
        [System.IO.FileAccess]::ReadWrite,
        [System.IO.FileShare]::None)
    try {
        $zip = [System.IO.Compression.ZipArchive]::new(
            $stream,
            [System.IO.Compression.ZipArchiveMode]::Create,
            $false)
        try {
            foreach ($name in @($Entries.Keys | Sort-Object)) {
                $value = $Entries[$name]
                $bytes = if ($value -is [byte[]]) {
                    $value
                } elseif ($value -is [string]) {
                    [System.Text.Encoding]::UTF8.GetBytes($value)
                } else {
                    [byte[]]$value
                }
                $entry = $zip.CreateEntry([string]$name, [System.IO.Compression.CompressionLevel]::Optimal)
                $entry.LastWriteTime = [System.DateTimeOffset]::new(1980, 1, 1, 0, 0, 0, [System.TimeSpan]::Zero)
                $out = $entry.Open()
                try {
                    $out.Write($bytes, 0, $bytes.Length)
                } finally {
                    $out.Dispose()
                }
            }
        } finally {
            $zip.Dispose()
        }
    } finally {
        $stream.Dispose()
    }
}

function Write-Checksum {
    param(
        [string]$ArchivePath,
        [string]$ChecksumPath = "$ArchivePath.sha256",
        [string]$Digest = ''
    )
    if ([string]::IsNullOrEmpty($Digest)) {
        $Digest = (Get-FileHash -LiteralPath $ArchivePath -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    $name = [System.IO.Path]::GetFileName($ArchivePath)
    [System.IO.File]::WriteAllText(
        $ChecksumPath,
        "$Digest  $name`n",
        [System.Text.UTF8Encoding]::new($false))
}

function New-PackagingInputs {
    param([string]$Root)
    $bin = Join-Path $Root 'bin'
    New-Item -ItemType Directory -Path $bin -Force | Out-Null
    foreach ($binary in @('forcecraft.exe', 'forcecraft-proxy.exe', 'forcecraft-broker.exe', 'fcc.exe', 'forcecraft-gui.exe')) {
        [System.IO.File]::WriteAllBytes((Join-Path $bin $binary), (New-FakePe))
    }
    $sbom = Join-Path $Root 'forcecraft-sbom.cdx.json'
    [System.IO.File]::WriteAllText(
        $sbom,
        '{"bomFormat":"CycloneDX","specVersion":"1.5","components":[{"name":"forcecraft"}],"dependencies":[{"ref":"forcecraft:workspace","dependsOn":[]}]}' + "`n",
        [System.Text.UTF8Encoding]::new($false))
    $notices = Join-Path $Root 'THIRD-PARTY-LICENSES.txt'
    [System.IO.File]::WriteAllText(
        $notices,
        @(
            'Component and licence index',
            'Apache License',
            'Permission is hereby granted, free of charge',
            'Mozilla Public License Version 2.0',
            'SIL OPEN FONT LICENSE Version 1.1',
            'UBUNTU FONT LICENCE Version 1.0'
        ) -join "`n" + "`n",
        [System.Text.UTF8Encoding]::new($false))
    return [pscustomobject]@{
        BinDir = $bin
        SbomPath = $sbom
        NoticesPath = $notices
    }
}

function New-BaseEntries {
    param(
        [string]$SbomPath,
        [string]$NoticesPath
    )
    $entries = @{}
    foreach ($binary in @('forcecraft.exe', 'forcecraft-proxy.exe', 'forcecraft-broker.exe', 'fcc.exe', 'forcecraft-gui.exe')) {
        $entries[$binary] = New-FakePe
    }
    $entries['install-server-windows.ps1'] = [System.IO.File]::ReadAllText(
        (Join-Path (Join-Path $repoRoot 'scripts') 'install-server-windows.ps1'))
    $entries['install-user-windows.ps1'] = [System.IO.File]::ReadAllText(
        (Join-Path (Join-Path $repoRoot 'scripts') 'install-user-windows.ps1'))
    $entries['INSTALLATION_INSTRUCTIONS.md'] = [System.IO.File]::ReadAllText(
        (Join-Path (Join-Path $repoRoot 'Server') 'INSTALLATION_INSTRUCTIONS.md'))
    $entries['WINDOWS-SERVICE-SMOKE.md'] = [System.IO.File]::ReadAllText(
        (Join-Path (Join-Path $repoRoot 'docs') 'windows-service-smoke.md'))
    $entries['USER-GUIDE.md'] = [System.IO.File]::ReadAllText(
        (Join-Path $repoRoot 'USER-GUIDE.md'))
    $entries['forcecraft-sbom.cdx.json'] = [System.IO.File]::ReadAllText($SbomPath)
    $entries['NOTICE'] = [System.IO.File]::ReadAllText((Join-Path $repoRoot 'NOTICE'))
    $entries['LICENSE'] = [System.IO.File]::ReadAllText((Join-Path $repoRoot 'LICENSE'))
    $entries['ASSETS.md'] = [System.IO.File]::ReadAllText((Join-Path $repoRoot 'ASSETS.md'))
    $entries['THIRD-PARTY.md'] = [System.IO.File]::ReadAllText(
        (Join-Path (Join-Path $repoRoot 'docs') 'third-party.md'))
    $entries['THIRD-PARTY-NOTICES.md'] = [System.IO.File]::ReadAllText(
        (Join-Path $repoRoot 'THIRD-PARTY-NOTICES.md'))
    $entries['THIRD-PARTY-LICENSES.txt'] = [System.IO.File]::ReadAllText($NoticesPath)
    return $entries
}

function New-ZipCase {
    param(
        [string]$Name,
        [System.Collections.IDictionary]$Entries,
        [switch]$SkipChecksum
    )
    $archive = Join-Path (Join-Path $sandbox 'cases') "$Name.zip"
    New-ZipFixture -Path $archive -Entries $Entries
    if (-not $SkipChecksum) {
        Write-Checksum -ArchivePath $archive
    }
    return $archive
}

try {
    $inputs = New-PackagingInputs -Root (Join-Path $sandbox 'inputs')

    $good = New-ZipCase -Name 'good' -Entries (New-BaseEntries -SbomPath $inputs.SbomPath -NoticesPath $inputs.NoticesPath)
    $result = Invoke-Script -ScriptPath $checker -Arguments @($good)
    Assert-True ($result.ExitCode -eq 0) 'complete archive passes the gate'
    Assert-Matches $result.Text 'check-release-windows-zip: ok' 'gate prints ok summary'
    Assert-Matches $result.Text '17 entries' 'gate reports 17 entries'
    Assert-Matches $result.Text 'checksum verified' 'gate reports checksum verified'

    foreach ($binary in $peBinaries) {
        $entries = New-BaseEntries -SbomPath $inputs.SbomPath -NoticesPath $inputs.NoticesPath
        $entries.Remove($binary)
        $missing = New-ZipCase -Name "missing-$binary" -Entries $entries
        $result = Invoke-Script -ScriptPath $checker -Arguments @($missing)
        Assert-True ($result.ExitCode -ne 0) "archive missing $binary is refused"
        Assert-Matches $result.Text "missing required entry: $([regex]::Escape($binary))" "gate names the missing $binary"
    }

    $entries = New-BaseEntries -SbomPath $inputs.SbomPath -NoticesPath $inputs.NoticesPath
    $entries['forcecraft.ico'] = 'icon placeholder'
    $icon = New-ZipCase -Name 'icon' -Entries $entries
    $result = Invoke-Script -ScriptPath $checker -Arguments @($icon)
    Assert-True ($result.ExitCode -ne 0) 'archive with an icon entry is refused'
    Assert-Matches $result.Text 'forbidden entry: forcecraft\.ico' 'gate names the forbidden icon entry'

    $entries = New-BaseEntries -SbomPath $inputs.SbomPath -NoticesPath $inputs.NoticesPath
    $entries['target/forcecraft.pdb'] = 'symbol placeholder'
    $nested = New-ZipCase -Name 'nested' -Entries $entries
    $result = Invoke-Script -ScriptPath $checker -Arguments @($nested)
    Assert-True ($result.ExitCode -ne 0) 'archive with a nested build-output entry is refused'
    Assert-Matches $result.Text 'forbidden entry: target/forcecraft\.pdb' 'gate names the forbidden nested entry'

    $entries = New-BaseEntries -SbomPath $inputs.SbomPath -NoticesPath $inputs.NoticesPath
    $entries['server.key'] = 'private key placeholder'
    $secret = New-ZipCase -Name 'secret' -Entries $entries
    $result = Invoke-Script -ScriptPath $checker -Arguments @($secret)
    Assert-True ($result.ExitCode -ne 0) 'archive with key material is refused'
    Assert-Matches $result.Text 'forbidden entry: server\.key' 'gate names the forbidden key entry'

    $entries = New-BaseEntries -SbomPath $inputs.SbomPath -NoticesPath $inputs.NoticesPath
    $entries['extra.txt'] = 'unexpected file'
    $extra = New-ZipCase -Name 'extra' -Entries $entries
    $result = Invoke-Script -ScriptPath $checker -Arguments @($extra)
    Assert-True ($result.ExitCode -ne 0) 'archive with an unexpected entry is refused'
    Assert-Matches $result.Text 'unexpected entry: extra\.txt' 'gate names the unexpected entry'

    foreach ($binary in $peBinaries) {
        $entries = New-BaseEntries -SbomPath $inputs.SbomPath -NoticesPath $inputs.NoticesPath
        $entries[$binary] = 'not a PE file'
        $nonpe = New-ZipCase -Name "nonpe-$binary" -Entries $entries
        $result = Invoke-Script -ScriptPath $checker -Arguments @($nonpe)
        Assert-True ($result.ExitCode -ne 0) "archive with a non-PE $binary is refused"
        Assert-Matches $result.Text "$([regex]::Escape($binary)) is not a Windows x86_64 PE binary" "gate names the non-PE $binary"
    }

    $entries = New-BaseEntries -SbomPath $inputs.SbomPath -NoticesPath $inputs.NoticesPath
    $entries['install-server-windows.ps1'] = "param(`n`$broken = `nfunction {"
    $badps = New-ZipCase -Name 'badps' -Entries $entries
    $result = Invoke-Script -ScriptPath $checker -Arguments @($badps)
    Assert-True ($result.ExitCode -ne 0) 'archive with broken installer PowerShell syntax is refused'
    Assert-Matches $result.Text 'install-server-windows\.ps1 parser reported' 'gate reports the installer parser error'

    $entries = New-BaseEntries -SbomPath $inputs.SbomPath -NoticesPath $inputs.NoticesPath
    $entries.Remove('install-server-windows.ps1')
    $missingServer = New-ZipCase -Name 'missing-server-installer' -Entries $entries
    $result = Invoke-Script -ScriptPath $checker -Arguments @($missingServer)
    Assert-True ($result.ExitCode -ne 0) 'archive missing install-server-windows.ps1 is refused'
    Assert-Matches $result.Text 'missing required entry: install-server-windows\.ps1' 'gate names the missing server installer'

    $entries = New-BaseEntries -SbomPath $inputs.SbomPath -NoticesPath $inputs.NoticesPath
    $entries['install-server-windows.cmd'] = '@echo off'
    $removedWrapper = New-ZipCase -Name 'removed-cmd-wrapper' -Entries $entries
    $result = Invoke-Script -ScriptPath $checker -Arguments @($removedWrapper)
    Assert-True ($result.ExitCode -ne 0) 'archive with the removed cmd wrapper is refused'
    Assert-Matches $result.Text 'unexpected entry: install-server-windows\.cmd' 'gate names the removed cmd wrapper'

    $entries = New-BaseEntries -SbomPath $inputs.SbomPath -NoticesPath $inputs.NoticesPath
    $entries.Remove('install-user-windows.ps1')
    $missingUser = New-ZipCase -Name 'missing-user-installer' -Entries $entries
    $result = Invoke-Script -ScriptPath $checker -Arguments @($missingUser)
    Assert-True ($result.ExitCode -ne 0) 'archive missing install-user-windows.ps1 is refused'
    Assert-Matches $result.Text 'missing required entry: install-user-windows\.ps1' 'gate names the missing user installer'

    $entries = New-BaseEntries -SbomPath $inputs.SbomPath -NoticesPath $inputs.NoticesPath
    $entries['install-user-windows.ps1'] = "param(`n`$broken = `nfunction {"
    $badUserPs = New-ZipCase -Name 'bad-user-ps' -Entries $entries
    $result = Invoke-Script -ScriptPath $checker -Arguments @($badUserPs)
    Assert-True ($result.ExitCode -ne 0) 'archive with broken user installer PowerShell syntax is refused'
    Assert-Matches $result.Text 'install-user-windows\.ps1 parser reported' 'gate reports the user installer parser error'

    $badDigest = Join-Path (Join-Path $sandbox 'cases') 'bad-digest.zip'
    Copy-Item -LiteralPath $good -Destination $badDigest -Force
    Write-Checksum -ArchivePath $badDigest -Digest ('0' * 64)
    $result = Invoke-Script -ScriptPath $checker -Arguments @($badDigest)
    Assert-True ($result.ExitCode -ne 0) 'archive with a wrong checksum digest is refused'
    Assert-Matches $result.Text 'checksum digest does not match archive' 'gate reports the digest mismatch'

    $badFormat = Join-Path (Join-Path $sandbox 'cases') 'bad-format.zip'
    Copy-Item -LiteralPath $good -Destination $badFormat -Force
    [System.IO.File]::WriteAllText("$badFormat.sha256", "not a checksum`n", [System.Text.UTF8Encoding]::new($false))
    $result = Invoke-Script -ScriptPath $checker -Arguments @($badFormat)
    Assert-True ($result.ExitCode -ne 0) 'archive with a malformed checksum file is refused'
    Assert-Matches $result.Text 'checksum file format is not a standard sha256sum line' 'gate reports the malformed checksum'

    $noChecksum = Join-Path (Join-Path $sandbox 'cases') 'no-checksum.zip'
    Copy-Item -LiteralPath $good -Destination $noChecksum -Force
    $result = Invoke-Script -ScriptPath $checker -Arguments @($noChecksum)
    Assert-True ($result.ExitCode -ne 0) 'archive with no checksum file is refused'
    Assert-Matches $result.Text 'checksum file not found' 'gate reports the missing checksum file'

    $badChecksumPath = Join-Path (Join-Path $sandbox 'cases') 'wrong-name.zip'
    Copy-Item -LiteralPath $good -Destination $badChecksumPath -Force
    [System.IO.File]::WriteAllText(
        "$badChecksumPath.sha256",
        "$((Get-FileHash -LiteralPath $badChecksumPath -Algorithm SHA256).Hash.ToLowerInvariant())  other.zip`n",
        [System.Text.UTF8Encoding]::new($false))
    $result = Invoke-Script -ScriptPath $checker -Arguments @($badChecksumPath)
    Assert-True ($result.ExitCode -ne 0) 'archive with a checksum naming another file is refused'
    Assert-Matches $result.Text 'checksum names other\.zip' 'gate reports the checksum file name mismatch'

    $firstStage = Join-Path $sandbox 'pack-stage-a'
    $secondStage = Join-Path $sandbox 'pack-stage-b'
    $firstZip = Join-Path (Join-Path $sandbox 'pack-a') 'forcecraft-windows-x86_64.zip'
    $secondZip = Join-Path (Join-Path $sandbox 'pack-b') 'forcecraft-windows-x86_64.zip'
    $packageArgs = @(
        '-BinDir', $inputs.BinDir,
        '-SbomPath', $inputs.SbomPath,
        '-NoticesPath', $inputs.NoticesPath
    )
    $first = Invoke-Script -ScriptPath $packager -Arguments ($packageArgs + @('-Output', $firstZip, '-StageDir', $firstStage))
    Assert-True ($first.ExitCode -eq 0) 'packaging script builds a release archive from throwaway inputs'
    $second = Invoke-Script -ScriptPath $packager -Arguments ($packageArgs + @('-Output', $secondZip, '-StageDir', $secondStage))
    Assert-True ($second.ExitCode -eq 0) 'packaging script builds a second archive from the same inputs'
    if ($first.ExitCode -eq 0 -and $second.ExitCode -eq 0) {
        $firstHash = (Get-FileHash -LiteralPath $firstZip -Algorithm SHA256).Hash
        $secondHash = (Get-FileHash -LiteralPath $secondZip -Algorithm SHA256).Hash
        Assert-True ($firstHash -eq $secondHash) 'packaging script produces byte-identical archives'
        Assert-True (Test-Path -LiteralPath "$firstZip.sha256" -PathType Leaf) 'packaging script writes the checksum file'
        $result = Invoke-Script -ScriptPath $checker -Arguments @($firstZip)
        Assert-True ($result.ExitCode -eq 0) 'packaged synthetic archive passes the gate'
        Assert-Matches $result.Text 'check-release-windows-zip: ok' 'packaged synthetic archive prints the gate ok summary'
    }

    foreach ($binary in $peBinaries) {
        $badBin = Join-Path $sandbox "bad-bin-$binary"
        New-Item -ItemType Directory -Path $badBin -Force | Out-Null
        foreach ($candidate in $peBinaries) {
            $content = if ($candidate -eq $binary) { "not a PE`n" } else { New-FakePe }
            if ($content -is [string]) {
                [System.IO.File]::WriteAllText((Join-Path $badBin $candidate), $content)
            } else {
                [System.IO.File]::WriteAllBytes((Join-Path $badBin $candidate), $content)
            }
        }
        $badOut = Join-Path $sandbox "bad-out-$binary.zip"
        $bad = Invoke-Script -ScriptPath $packager -Arguments @(
            '-Output', $badOut,
            '-StageDir', (Join-Path $sandbox "bad-stage-$binary"),
            '-BinDir', $badBin,
            '-SbomPath', $inputs.SbomPath,
            '-NoticesPath', $inputs.NoticesPath
        )
        Assert-True ($bad.ExitCode -ne 0) "packaging script refuses a non-PE $binary"
        Assert-Matches $bad.Text 'not a Windows x86_64 PE binary' "packaging script reports the non-PE $binary"
    }
} finally {
    if (Test-Path -LiteralPath $sandbox) {
        Remove-Item -LiteralPath $sandbox -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Write-Host "test-release-windows-zip: $($script:PassCount) passed, $($script:FailCount) failed"
if ($script:FailCount -gt 0) {
    exit 1
}
exit 0
