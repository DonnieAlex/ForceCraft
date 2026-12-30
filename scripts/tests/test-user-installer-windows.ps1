#Requires -Version 7.0
<#
.SYNOPSIS
Live smoke test for the ForceCraft Windows user installer.

.DESCRIPTION
`install-user-windows.ps1` is the single Windows client installer (GUI and
CLI). Runs on a Windows host against the flat unpacked 16-entry release
archive. It previews
with -WhatIf, performs a default install and checks both binaries, the Start
Menu shortcut, the embedded icon and the single user Path entry, removes them
with -Uninstall, then checks the -NoGui and -NoCli scoped install/uninstall
paths and the fail-closed path guards. The original user Path value and kind
are restored and the temporary user profile directories are removed in finally.

  pwsh -NoLogo -NoProfile -File scripts/tests/test-user-installer-windows.ps1 `
    -InstallerPath .\install-user-windows.ps1 -SourceDir .
#>
[CmdletBinding()]
param(
    [string]$InstallerPath = '',
    [string]$SourceDir = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
if ([string]::IsNullOrWhiteSpace($InstallerPath)) {
    $InstallerPath = Join-Path (Join-Path $repoRoot 'scripts') 'install-user-windows.ps1'
} else {
    $InstallerPath = [System.IO.Path]::GetFullPath($InstallerPath)
}
if ([string]::IsNullOrWhiteSpace($SourceDir)) {
    $SourceDir = Split-Path -Parent $InstallerPath
} else {
    $SourceDir = [System.IO.Path]::GetFullPath($SourceDir)
}

if (-not $IsWindows) {
    [Console]::Error.WriteLine('test-user-installer-windows: requires Windows')
    exit 1
}

$script:PassCount = 0
$script:FailCount = 0

function Assert-True {
    param([bool]$Condition, [string]$Label)
    if ($Condition) {
        $script:PassCount++
        Write-Host "ok - $Label"
    } else {
        $script:FailCount++
        Write-Host "not ok - $Label"
    }
}

function Invoke-Installer {
    param([string[]]$Arguments = @())
    $pwshName = if ($IsWindows) { 'pwsh.exe' } else { 'pwsh' }
    $pwshPath = Join-Path $PSHOME $pwshName
    if (-not (Test-Path -LiteralPath $pwshPath)) {
        $pwshPath = (Get-Command pwsh -ErrorAction Stop).Source
    }
    $all = @('-NoLogo', '-NoProfile', '-NonInteractive', '-File', $InstallerPath) + $Arguments
    $lines = @(& $pwshPath @all 2>&1 | ForEach-Object { "$_" })
    return [pscustomobject]@{
        ExitCode = $LASTEXITCODE
        Text = ($lines -join "`n")
    }
}

function Get-PathParts {
    param([string]$Value)
    if ([string]::IsNullOrEmpty($Value)) { return @() }
    return @($Value.Split(';') | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
}

function Get-UserEnvPath {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $false)
    try {
        $value = [string]$key.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    } finally {
        if ($key) { $key.Dispose() }
    }
    return $value
}

$sandbox = Join-Path ([System.IO.Path]::GetTempPath()) "forcecraft-user-install-$([guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path $sandbox -Force | Out-Null
$origLocalAppData = $env:LOCALAPPDATA
$origAppData = $env:APPDATA

$regKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
$origPathValue = $regKey.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
$origPathKind = if ($null -ne $origPathValue) { $regKey.GetValueKind('Path') } else { $null }
$regKey.Dispose()

$failure = $null
try {
    $env:LOCALAPPDATA = Join-Path $sandbox 'local'
    $env:APPDATA = Join-Path $sandbox 'appdata'

    $userRoot = Join-Path $env:LOCALAPPDATA 'ForceCraft'
    $binDir = Join-Path $userRoot 'bin'
    $cliExe = Join-Path $binDir 'fcc.exe'
    $guiExe = Join-Path $binDir 'forcecraft-gui.exe'
    $iconFile = Join-Path $binDir 'forcecraft.ico'
    $shortcutFile = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\ForceCraft.lnk'
    $normalizedBin = $binDir.TrimEnd('\', '/')

    Assert-True (Test-Path -LiteralPath (Join-Path $SourceDir 'fcc.exe') -PathType Leaf) 'source archive provides fcc.exe'
    Assert-True (Test-Path -LiteralPath (Join-Path $SourceDir 'forcecraft-gui.exe') -PathType Leaf) 'source archive provides forcecraft-gui.exe'

    # 1. -WhatIf is side-effect free.
    $preview = Invoke-Installer @('-WhatIf', '-SourceDir', $SourceDir)
    Assert-True ($preview.ExitCode -eq 0) 'default -WhatIf exits 0'
    Assert-True ($preview.Text -match 'What if:') 'default -WhatIf prints planned actions'
    Assert-True (-not (Test-Path -LiteralPath $binDir)) 'default -WhatIf creates no bin directory'
    Assert-True (-not (Test-Path -LiteralPath $shortcutFile)) 'default -WhatIf creates no shortcut'
    Assert-True ((Get-UserEnvPath) -ceq [string]$origPathValue) 'default -WhatIf leaves user Path unchanged'

    $previewUninstall = Invoke-Installer @('-Uninstall', '-WhatIf')
    Assert-True ($previewUninstall.ExitCode -eq 0) '-Uninstall -WhatIf exits 0'
    Assert-True ((Get-UserEnvPath) -ceq [string]$origPathValue) '-Uninstall -WhatIf leaves user Path unchanged'

    # 2. Default real install.
    $install = Invoke-Installer @('-SourceDir', $SourceDir)
    Assert-True ($install.ExitCode -eq 0) 'default install exits 0'
    Assert-True (Test-Path -LiteralPath $cliExe -PathType Leaf) 'default install placed fcc.exe'
    Assert-True ((Get-Item -LiteralPath $cliExe).Length -gt 0) 'installed fcc.exe is non-empty'
    Assert-True (Test-Path -LiteralPath $guiExe -PathType Leaf) 'default install placed forcecraft-gui.exe'
    Assert-True ((Get-Item -LiteralPath $guiExe).Length -gt 0) 'installed forcecraft-gui.exe is non-empty'
    Assert-True (Test-Path -LiteralPath $iconFile -PathType Leaf) 'default install wrote the icon file'
    $iconBytes = [System.IO.File]::ReadAllBytes($iconFile)
    Assert-True ($iconBytes.Length -gt 22 -and $iconBytes[0] -eq 0 -and $iconBytes[1] -eq 0 -and
        $iconBytes[2] -eq 1 -and $iconBytes[3] -eq 0) 'icon file has a valid ICO header'
    Assert-True (Test-Path -LiteralPath $shortcutFile -PathType Leaf) 'default install created the Start Menu shortcut'
    $shell = New-Object -ComObject WScript.Shell
    try {
        $link = $shell.CreateShortcut($shortcutFile)
        Assert-True ($link.TargetPath -ieq $guiExe) 'shortcut targets the installed desktop client'
        Assert-True ($link.IconLocation -like "*$iconFile*") 'shortcut references the written icon'
    } finally {
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($shell)
    }
    $pathParts = @(Get-PathParts (Get-UserEnvPath) | ForEach-Object { $_.TrimEnd('\', '/') })
    Assert-True (@($pathParts | Where-Object { $_ -ceq $normalizedBin }).Count -eq 1) 'user Path contains the bin directory exactly once'
    $pathKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $false)
    try {
        Assert-True ($pathKey.GetValueKind('Path') -eq [Microsoft.Win32.RegistryValueKind]::ExpandString) 'user Path keeps REG_EXPAND_SZ'
    } finally {
        if ($pathKey) { $pathKey.Dispose() }
    }

    # Re-running the default install does not duplicate the Path entry.
    $again = Invoke-Installer @('-SourceDir', $SourceDir)
    Assert-True ($again.ExitCode -eq 0) 'repeat default install exits 0'
    $pathParts = @(Get-PathParts (Get-UserEnvPath) | ForEach-Object { $_.TrimEnd('\', '/') })
    Assert-True (@($pathParts | Where-Object { $_ -ceq $normalizedBin }).Count -eq 1) 'repeat install keeps a single Path entry'

    # 3. Default uninstall removes everything it added.
    $uninstall = Invoke-Installer @('--uninstall')
    Assert-True ($uninstall.ExitCode -eq 0) 'default --uninstall exits 0'
    Assert-True (-not (Test-Path -LiteralPath $cliExe)) 'default uninstall removed fcc.exe'
    Assert-True (-not (Test-Path -LiteralPath $guiExe)) 'default uninstall removed forcecraft-gui.exe'
    Assert-True (-not (Test-Path -LiteralPath $iconFile)) 'default uninstall removed the icon'
    Assert-True (-not (Test-Path -LiteralPath $shortcutFile)) 'default uninstall removed the shortcut'
    Assert-True (-not (Test-Path -LiteralPath $binDir)) 'default uninstall removed the empty user bin directory'
    Assert-True (-not (Test-Path -LiteralPath $userRoot)) 'default uninstall removed the empty ForceCraft user directory'
    $pathParts = @(Get-PathParts (Get-UserEnvPath) | ForEach-Object { $_.TrimEnd('\', '/') })
    Assert-True (@($pathParts | Where-Object { $_ -ceq $normalizedBin }).Count -eq 0) 'default uninstall removed the added Path entry'

    # 4. Scoped -NoGui (CLI only) install and --uninstall --no-gui removal.
    $cliOnly = Invoke-Installer @('--no-gui', '-SourceDir', $SourceDir)
    Assert-True ($cliOnly.ExitCode -eq 0) '--no-gui install exits 0'
    Assert-True (Test-Path -LiteralPath $cliExe -PathType Leaf) '--no-gui install placed fcc.exe'
    Assert-True (-not (Test-Path -LiteralPath $guiExe)) '--no-gui install skipped forcecraft-gui.exe'
    Assert-True (-not (Test-Path -LiteralPath $shortcutFile)) '--no-gui install skipped the shortcut'
    Assert-True (-not (Test-Path -LiteralPath $iconFile)) '--no-gui install skipped the icon'
    $pathParts = @(Get-PathParts (Get-UserEnvPath) | ForEach-Object { $_.TrimEnd('\', '/') })
    Assert-True (@($pathParts | Where-Object { $_ -ceq $normalizedBin }).Count -eq 1) '--no-gui install added the Path entry once'
    $cliRemove = Invoke-Installer @('--uninstall', '--no-gui')
    Assert-True ($cliRemove.ExitCode -eq 0) '--uninstall --no-gui exits 0'
    Assert-True (-not (Test-Path -LiteralPath $cliExe)) '--uninstall --no-gui removed fcc.exe'
    Assert-True (-not (Test-Path -LiteralPath $binDir)) '--uninstall --no-gui removed the empty user bin directory'
    $pathParts = @(Get-PathParts (Get-UserEnvPath) | ForEach-Object { $_.TrimEnd('\', '/') })
    Assert-True (@($pathParts | Where-Object { $_ -ceq $normalizedBin }).Count -eq 0) '--uninstall --no-gui removed the Path entry'

    # 5. Scoped -NoCli (GUI only) install and -NoCli uninstall removal.
    $guiOnly = Invoke-Installer @('-NoCli', '-SourceDir', $SourceDir)
    Assert-True ($guiOnly.ExitCode -eq 0) '-NoCli install exits 0'
    Assert-True (Test-Path -LiteralPath $guiExe -PathType Leaf) '-NoCli install placed forcecraft-gui.exe'
    Assert-True (-not (Test-Path -LiteralPath $cliExe)) '-NoCli install skipped fcc.exe'
    Assert-True (Test-Path -LiteralPath $shortcutFile -PathType Leaf) '-NoCli install created the shortcut'
    Assert-True (Test-Path -LiteralPath $iconFile -PathType Leaf) '-NoCli install wrote the icon'
    $pathParts = @(Get-PathParts (Get-UserEnvPath) | ForEach-Object { $_.TrimEnd('\', '/') })
    Assert-True (@($pathParts | Where-Object { $_ -ceq $normalizedBin }).Count -eq 0) '-NoCli install left user Path unchanged'
    $guiRemove = Invoke-Installer @('-Uninstall', '-NoCli')
    Assert-True ($guiRemove.ExitCode -eq 0) '-Uninstall -NoCli exits 0'
    Assert-True (-not (Test-Path -LiteralPath $guiExe)) '-Uninstall -NoCli removed forcecraft-gui.exe'
    Assert-True (-not (Test-Path -LiteralPath $shortcutFile)) '-Uninstall -NoCli removed the shortcut'
    Assert-True (-not (Test-Path -LiteralPath $iconFile)) '-Uninstall -NoCli removed the icon'
    Assert-True (-not (Test-Path -LiteralPath $userRoot)) '-Uninstall -NoCli removed the empty user directory'

    # 6. Fail-closed guards.
    $outsideBin = Join-Path ([System.IO.Path]::GetTempPath()) 'forcecraft-outside-bin'
    $badBin = Invoke-Installer @('-BinDir', $outsideBin, '-WhatIf')
    Assert-True ($badBin.ExitCode -ne 0) 'installer refuses a bin directory outside the ForceCraft user root'
    Assert-True ($badBin.Text -match 'refusing bin directory outside') 'installer reports the bin directory guard'
    $badShortcut = Invoke-Installer @('-ShortcutPath', (Join-Path $sandbox 'Elsewhere.lnk'), '-WhatIf')
    Assert-True ($badShortcut.ExitCode -ne 0) 'installer refuses a shortcut outside Start Menu Programs'
    Assert-True ($badShortcut.Text -match 'refusing shortcut path outside') 'installer reports the shortcut guard'
} catch {
    $failure = $_
} finally {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    try {
        if ($null -ne $origPathValue) {
            $key.SetValue('Path', $origPathValue, $origPathKind)
        } else {
            $key.DeleteValue('Path', $false)
        }
    } finally {
        if ($key) { $key.Dispose() }
    }
    $env:LOCALAPPDATA = $origLocalAppData
    $env:APPDATA = $origAppData
    if (Test-Path -LiteralPath $sandbox) {
        Remove-Item -LiteralPath $sandbox -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Write-Host "test-user-installer-windows: $($script:PassCount) passed, $($script:FailCount) failed"
if ($null -ne $failure) {
    Write-Host "test-user-installer-windows: exception: $($failure | Out-String)"
    exit 1
}
if ($script:FailCount -gt 0) {
    exit 1
}
exit 0
