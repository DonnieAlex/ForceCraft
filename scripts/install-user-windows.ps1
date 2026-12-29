#Requires -Version 7.0
<#
.SYNOPSIS
Install or remove the ForceCraft user desktop client and command-line client.

.DESCRIPTION
Status: shipped in the flat `forcecraft-windows-x86_64.zip` release archive for
Windows x86_64 final users. No administrator rights are required. Windows
desktop association and the single-instance listener remain unsupported, and
this script does not register a file association or a registry fragment beyond
the user Path entry and Start Menu shortcut described below.

The default install copies forcecraft-gui.exe and fcc.exe from the unpacked
archive (beside this script first, then -SourceDir) into the per-user bin
directory under %LOCALAPPDATA%\ForceCraft\bin, adds that directory once to the
user Path in HKCU:\Environment while preserving its existing value and
REG_EXPAND_SZ type, broadcasts WM_SETTINGCHANGE, writes the embedded original
ForceCraft icon, and creates a Start Menu shortcut in
%APPDATA%\Microsoft\Windows\Start Menu\Programs\ForceCraft.lnk.

-NoGui / --no-gui and -NoCli / --no-cli scope the install or removal to one
component. -Uninstall / --uninstall removes the installed binaries, shortcut,
icon, the exact Path entry added by this script and the empty user directory,
and refuses to touch files outside the managed ForceCraft user locations.
Add -WhatIf to preview every action with no side effects.

.PARAMETER SourceDir
Optional directory to search for forcecraft-gui.exe and fcc.exe after the
directory containing this script.

.PARAMETER BinDir
Optional user bin directory. Must be inside %LOCALAPPDATA%\ForceCraft.

.PARAMETER ShortcutPath
Optional Start Menu shortcut path. Must be ForceCraft.lnk directly inside the
user Start Menu Programs directory.

.EXAMPLE
.\install-user-windows.ps1

.EXAMPLE
.\install-user-windows.ps1 --no-gui

.EXAMPLE
.\install-user-windows.ps1 -NoCli

.EXAMPLE
.\install-user-windows.ps1 -WhatIf

.EXAMPLE
.\install-user-windows.ps1 --uninstall
#>
[CmdletBinding(SupportsShouldProcess = $true, ConfirmImpact = 'Low')]
param(
    [string]$SourceDir = '',
    [string]$BinDir = '',
    [string]$ShortcutPath = '',
    [Alias('no-gui')][switch]$NoGui,
    [Alias('no-cli')][switch]$NoCli,
    [switch]$Uninstall,
    [Parameter(ValueFromRemainingArguments = $true)][string[]]$CliExtras = @()
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$InstallerName = 'install-user-windows'

# Accept the hyphenated CLI forms in addition to the PowerShell parameter
# aliases (-no-gui, -no-cli, -Uninstall). PowerShell treats a leading `--` as
# a positional argument, so those tokens arrive in $CliExtras.
foreach ($extra in @($CliExtras)) {
    switch ($extra.ToLowerInvariant()) {
        '--no-gui' { $NoGui = $true }
        '--no-cli' { $NoCli = $true }
        '--uninstall' { $Uninstall = $true }
        default { throw "$InstallerName`: unknown option: $extra" }
    }
}

function Write-Step([string]$Message) {
    Write-Host "$InstallerName`: $Message"
}

function Assert-TargetPlatform {
    if (-not $IsWindows -and -not $WhatIfPreference) {
        throw "$InstallerName`: this installer runs on Windows; use -WhatIf to preview on other platforms."
    }
}

# Icon data: an ICO wrapper around the original ForceCraft mark at
# assets/logo/forcecraft-mark-256.png (256x256 PNG), base64-encoded so the
# release zip carries no separate icon file. Provenance: ASSETS.md,
# "Product marks" row (original ForceCraft mark generated from the SVG).
$IconBase64 = @'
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
'@

$localAppData = if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) { $env:LOCALAPPDATA } else { Join-Path $HOME '.local/share' }
$appData = if (-not [string]::IsNullOrWhiteSpace($env:APPDATA)) { $env:APPDATA } else { Join-Path $HOME '.config' }
$UserRoot = [System.IO.Path]::GetFullPath((Join-Path $localAppData 'ForceCraft'))
$DefaultBin = Join-Path $UserRoot 'bin'
$ProgramsDir = Join-Path $appData 'Microsoft\Windows\Start Menu\Programs'
$DefaultShortcut = Join-Path $ProgramsDir 'ForceCraft.lnk'
$ResolvedBin = if ([string]::IsNullOrWhiteSpace($BinDir)) { $DefaultBin } else { [System.IO.Path]::GetFullPath($BinDir) }
$ResolvedShortcut = if ([string]::IsNullOrWhiteSpace($ShortcutPath)) { $DefaultShortcut } else { [System.IO.Path]::GetFullPath($ShortcutPath) }
$IconPath = Join-Path $ResolvedBin 'forcecraft.ico'
$CliExe = Join-Path $ResolvedBin 'fcc.exe'
$GuiExe = Join-Path $ResolvedBin 'forcecraft-gui.exe'
$EnvKey = 'HKCU:\Environment'
$PathName = 'Path'

function Assert-SafePaths {
    if ($ResolvedBin -cne $DefaultBin -and
        -not $ResolvedBin.StartsWith(($UserRoot.TrimEnd('\', '/') + '\'), [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "$InstallerName`: refusing bin directory outside $UserRoot`: $ResolvedBin"
    }
    if ($ResolvedBin -eq $UserRoot) {
        throw "$InstallerName`: refusing to use the ForceCraft user root as the bin directory"
    }
    if ($ResolvedShortcut -cne $DefaultShortcut) {
        throw "$InstallerName`: refusing shortcut path outside the user Start Menu Programs directory`: $ResolvedShortcut"
    }
    foreach ($managed in @($CliExe, $GuiExe, $IconPath)) {
        if ([System.IO.Path]::GetDirectoryName($managed) -cne $ResolvedBin) {
            throw "$InstallerName`: refusing managed path outside the user bin directory`: $managed"
        }
    }
}

function Get-UserPathParts {
    if (-not $IsWindows) {
        return @{ Value = ''; Parts = @(); Kind = 'ExpandString' }
    }
    $key = Get-Item -LiteralPath $EnvKey -ErrorAction SilentlyContinue
    if (-not $key) {
        return @{ Value = ''; Parts = @(); Kind = 'ExpandString' }
    }
    $raw = ''
    $kind = 'ExpandString'
    try {
        $raw = [string]$key.GetValue($PathName, '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        if ($key.GetValueKind($PathName) -eq [Microsoft.Win32.RegistryValueKind]::String) {
            $kind = 'String'
        }
    } catch {
        $raw = ''
    }
    $parts = @()
    if (-not [string]::IsNullOrEmpty($raw)) {
        $parts = @($raw.Split(';') | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    }
    return @{ Value = $raw; Parts = $parts; Kind = $kind }
}

function Send-EnvironmentChange {
    if (-not $IsWindows) {
        return
    }
    if (-not ('ForceCraftUserEnv' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class ForceCraftUserEnv {
    [DllImport("user32.dll", CharSet = CharSet.Auto, SetLastError = true)]
    public static extern IntPtr SendMessageTimeout(
        IntPtr hWnd, uint Msg, IntPtr wParam, string lParam,
        uint fuFlags, uint uTimeout, out IntPtr lpdwResult);
}
'@
    }
    $result = [IntPtr]::Zero
    [void][ForceCraftUserEnv]::SendMessageTimeout(
        [IntPtr]0xffff, 0x001A, [IntPtr]::Zero, 'Environment', 0x0002, 5000, [ref]$result)
}

function Write-UserPath {
    param(
        [string]$Value,
        [string]$Kind
    )
    New-ItemProperty -Path $EnvKey -Name $PathName -Value $Value -PropertyType $Kind -Force | Out-Null
    $machinePath = [System.Environment]::GetEnvironmentVariable('Path', 'Machine')
    $userPath = [System.Environment]::GetEnvironmentVariable('Path', 'User')
    if ([string]::IsNullOrWhiteSpace($machinePath)) {
        $env:Path = $userPath
    } elseif ([string]::IsNullOrWhiteSpace($userPath)) {
        $env:Path = $machinePath
    } else {
        $env:Path = "$userPath;$machinePath"
    }
    Send-EnvironmentChange
}

function Resolve-SourceBinary {
    param([string]$Name)
    $dirs = @($PSScriptRoot)
    if (-not [string]::IsNullOrWhiteSpace($SourceDir)) {
        $dirs += [System.IO.Path]::GetFullPath($SourceDir)
    }
    foreach ($dir in $dirs) {
        $candidate = Join-Path $dir $Name
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            return (Resolve-Path -LiteralPath $candidate).Path
        }
    }
    if ($WhatIfPreference) {
        Write-Step "preview only: $Name source not found beside the script or in -SourceDir"
        return (Join-Path $PSScriptRoot $Name)
    }
    throw "$InstallerName`: $Name not found beside the script or in -SourceDir; unpack the Windows release archive first."
}

function New-Shortcut {
    param(
        [string]$Target,
        [string]$Shortcut,
        [string]$Icon,
        [string]$WorkDir
    )
    $shell = New-Object -ComObject WScript.Shell
    $link = $shell.CreateShortcut($Shortcut)
    try {
        $link.TargetPath = $Target
        $link.WorkingDirectory = $WorkDir
        $link.Description = 'ForceCraft desktop client'
        $link.IconLocation = "$Icon,0"
        $link.Save()
    } finally {
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($link)
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($shell)
    }
}

Assert-TargetPlatform
Assert-SafePaths

$doGui = -not $NoGui
$doCli = -not $NoCli
if (-not $doGui -and -not $doCli) {
    throw "$InstallerName`: nothing to do; -NoGui and -NoCli cannot both be set."
}

$normalizedBin = $ResolvedBin.TrimEnd('\', '/')

if ($Uninstall) {
    Write-Step "mode=uninstall gui=$doGui cli=$doCli"
    Write-Step "bin=$ResolvedBin shortcut=$ResolvedShortcut"
    $managed = @()
    if ($doCli) {
        $managed += @{ Path = $CliExe; Label = 'command-line client' }
    }
    if ($doGui) {
        $managed += @{ Path = $GuiExe; Label = 'desktop client' }
        $managed += @{ Path = $IconPath; Label = 'icon' }
        $managed += @{ Path = $ResolvedShortcut; Label = 'Start Menu shortcut' }
    }
    foreach ($item in $managed) {
        if (Test-Path -LiteralPath $item.Path -PathType Leaf) {
            if ($PSCmdlet.ShouldProcess($item.Path, "Remove $($item.Label)")) {
                Remove-Item -LiteralPath $item.Path -Force
                Write-Step "removed $($item.Label): $($item.Path)"
            }
        } else {
            Write-Step "no $($item.Label) present: $($item.Path)"
        }
    }
    if ($doCli) {
        $current = Get-UserPathParts
        $kept = @($current.Parts | Where-Object { $_.TrimEnd('\', '/') -cne $normalizedBin })
        if ($kept.Count -ne $current.Parts.Count) {
            if ($PSCmdlet.ShouldProcess("$EnvKey\$PathName", 'Remove the ForceCraft user Path entry')) {
                Write-UserPath -Value ($kept -join ';') -Kind $current.Kind
                Write-Step "removed Path entry: $ResolvedBin"
            }
        } else {
            Write-Step "no Path entry present: $ResolvedBin"
        }
    }
    if (Test-Path -LiteralPath $ResolvedBin -PathType Container) {
        $leftovers = @(Get-ChildItem -LiteralPath $ResolvedBin -Force)
        if ($leftovers.Count -eq 0) {
            if ($PSCmdlet.ShouldProcess($ResolvedBin, 'Remove empty user bin directory')) {
                Remove-Item -LiteralPath $ResolvedBin -Force
                Write-Step "removed empty user bin directory: $ResolvedBin"
            }
        } else {
            Write-Step "keeping non-empty user bin directory: $ResolvedBin"
        }
    }
    if (Test-Path -LiteralPath $UserRoot -PathType Container) {
        $leftovers = @(Get-ChildItem -LiteralPath $UserRoot -Force)
        if ($leftovers.Count -eq 0) {
            if ($PSCmdlet.ShouldProcess($UserRoot, 'Remove empty ForceCraft user directory')) {
                Remove-Item -LiteralPath $UserRoot -Force
                Write-Step "removed empty ForceCraft user directory: $UserRoot"
            }
        }
    }
    Write-Step 'uninstall complete.'
    exit 0
}

$cliSource = ''
$guiSource = ''
if ($doCli) {
    $cliSource = Resolve-SourceBinary -Name 'fcc.exe'
}
if ($doGui) {
    $guiSource = Resolve-SourceBinary -Name 'forcecraft-gui.exe'
}

Write-Step "mode=install gui=$doGui cli=$doCli"
Write-Step "bin=$ResolvedBin shortcut=$ResolvedShortcut"
if ($doCli) {
    Write-Step "cli source=$cliSource"
}
if ($doGui) {
    Write-Step "gui source=$guiSource"
}

if ($PSCmdlet.ShouldProcess($ResolvedBin, 'Create user bin directory')) {
    New-Item -ItemType Directory -Path $ResolvedBin -Force | Out-Null
    Write-Step "created user bin directory: $ResolvedBin"
}
if ($doGui -and $PSCmdlet.ShouldProcess($ProgramsDir, 'Ensure Start Menu Programs directory')) {
    New-Item -ItemType Directory -Path $ProgramsDir -Force | Out-Null
}
if ($doCli -and $PSCmdlet.ShouldProcess($CliExe, 'Install fcc.exe')) {
    Copy-Item -LiteralPath $cliSource -Destination $CliExe -Force
    Write-Step "installed command-line client: $CliExe"
}
if ($doGui -and $PSCmdlet.ShouldProcess($GuiExe, 'Install forcecraft-gui.exe')) {
    Copy-Item -LiteralPath $guiSource -Destination $GuiExe -Force
    Write-Step "installed desktop client: $GuiExe"
}
if ($doGui -and $PSCmdlet.ShouldProcess($IconPath, 'Write embedded ForceCraft icon')) {
    $iconBytes = [System.Convert]::FromBase64String(($IconBase64 -replace '\s', ''))
    [System.IO.File]::WriteAllBytes($IconPath, $iconBytes)
    Write-Step "wrote icon: $IconPath"
}
if ($doGui -and $PSCmdlet.ShouldProcess($ResolvedShortcut, 'Create Start Menu shortcut')) {
    New-Shortcut -Target $GuiExe -Shortcut $ResolvedShortcut -Icon $IconPath -WorkDir $ResolvedBin
    Write-Step "created Start Menu shortcut: $ResolvedShortcut"
}
if ($doCli) {
    $current = Get-UserPathParts
    $normalizedParts = @($current.Parts | ForEach-Object { $_.TrimEnd('\', '/') })
    $matches = @($normalizedParts | Where-Object { $_ -ceq $normalizedBin }).Count
    if ($matches -eq 0) {
        $updated = if ([string]::IsNullOrEmpty($current.Value)) { $ResolvedBin } else { "$($current.Value.TrimEnd(';'));$ResolvedBin" }
        if ($PSCmdlet.ShouldProcess("$EnvKey\$PathName", 'Add the ForceCraft user bin directory to Path')) {
            Write-UserPath -Value $updated -Kind $current.Kind
            Write-Step "added Path entry once: $ResolvedBin"
        }
    } else {
        Write-Step "Path already contains $ResolvedBin ($matches time(s)); left unchanged"
    }
}
Write-Step 'install complete.'
