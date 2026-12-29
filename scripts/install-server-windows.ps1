#Requires -Version 5.1
<#
.SYNOPSIS
Install the ForceCraft server as a native Windows service.

.DESCRIPTION
Status: shipped in the flat `forcecraft-windows-x86_64.zip` release archive and
CI-verified from the unpacked archive on windows-latest. The archive ships all
five release executables, but only the server/CLI service path is live-smoke
tested on Windows; Windows desktop association and the single-instance listener
remain unsupported, and the archive checksum is checksum-only.

Copies forcecraft.exe, creates the data/config directories, writes the service
environment, installs the service with automatic start and restart-on-failure,
and optionally opens the firewall. The service runs the binary with --service,
which uses the Windows service dispatcher built into ForceCraft.

-Uninstall removes the service, firewall rule, installed binary, environment
file, data and configuration directories by default, undoing the install.
Use -KeepState with -Uninstall to retain the data and configuration directories.
-Purge is accepted for compatibility and is redundant with the default full
cleanup.

Use -WhatIf to inspect every action without changing the host. Run from an
elevated PowerShell window unless -WhatIf is used.

.PARAMETER Source
Path to forcecraft.exe. Defaults to forcecraft.exe beside this script (the flat
release archive layout), then ..\target\release\forcecraft.exe in a source
checkout, then forcecraft.exe on PATH.

.PARAMETER Account
Service account. Defaults to NT AUTHORITY\LocalSystem. A custom account needs
the Log on as a service right and a password.

.EXAMPLE
.\install-server-windows.ps1 -Bind 0.0.0.0 -SuperUser admin -OpenFirewall

.EXAMPLE
.\scripts\install-server-windows.ps1 -Source .\target\release\forcecraft.exe -Bind 0.0.0.0 -SuperUser admin -OpenFirewall

.EXAMPLE
.\install-server-windows.ps1 -WhatIf

.EXAMPLE
.\install-server-windows.ps1 -Uninstall

.EXAMPLE
.\install-server-windows.ps1 -Uninstall -KeepState
#>
[CmdletBinding(SupportsShouldProcess = $true, ConfirmImpact = 'Low')]
param(
    [string]$Source = '',
    [string]$InstallDir = (Join-Path $env:ProgramFiles 'ForceCraft'),
    [string]$DataDir = (Join-Path $env:ProgramData 'ForceCraft\data'),
    [string]$ConfigDir = (Join-Path $env:ProgramData 'ForceCraft\config'),
    [string]$ServiceName = 'ForceCraft',
    [string]$Account = 'NT AUTHORITY\LocalSystem',
    [Security.SecureString]$Password,
    [ValidateRange(1, 65535)][int]$Port = 1666,
    [string]$Bind = '127.0.0.1',
    [string]$SuperUser = 'admin',
    [string]$SslCert,
    [string]$SslKey,
    [string]$Advertise,
    [string]$ReplSecret,
    [switch]$NoStart,
    [switch]$NoAutoStart,
    [switch]$OpenFirewall,
    [switch]$Force,
    [switch]$Uninstall,
    [switch]$KeepState,
    [switch]$Purge
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Write-Step([string]$Message) {
    Write-Host "install-server-windows: $Message"
}

function Assert-Administrator {
    if ($WhatIfPreference) {
        return
    }
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Run this script from an elevated PowerShell window (Run as administrator).'
    }
}

function Get-SourceBinary {
    param([string]$Path)
    $candidates = @()
    if ($Path) {
        $candidates += $Path
    } else {
        $candidates += (Join-Path $PSScriptRoot 'forcecraft.exe')
        $candidates += (Join-Path $PSScriptRoot '..\target\release\forcecraft.exe')
    }
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            return (Resolve-Path -LiteralPath $candidate).Path
        }
    }
    $command = Get-Command forcecraft.exe -ErrorAction SilentlyContinue
    if ($command) {
        return $command.Source
    }
    throw 'forcecraft.exe not found; pass -Source with the release binary.'
}

function Test-SystemAccount {
    param([string]$Name)
    return $Name -match '^(NT AUTHORITY\\)?(SYSTEM|LocalSystem)$'
}

function Set-RestrictedAcl {
    param(
        [string]$Path,
        [string]$Rights = 'F',
        [switch]$Directory
    )
    $entries = @()
    if ($Directory) {
        $entries += '*S-1-5-18:(OI)(CI)F'
        $entries += '*S-1-5-32-544:(OI)(CI)F'
        if (-not (Test-SystemAccount $Account)) {
            $entries += "${Account}:(OI)(CI)$Rights"
        }
    } else {
        $entries += '*S-1-5-18:F'
        $entries += '*S-1-5-32-544:F'
        if (-not (Test-SystemAccount $Account)) {
            $entries += "${Account}:$Rights"
        }
    }
    & icacls $Path /inheritance:r /grant:r @entries | Out-Null
}

function Read-EnvironmentFile {
    param([string]$Path)
    $values = @()
    foreach ($raw in Get-Content -LiteralPath $Path) {
        $line = $raw.Trim()
        if ($line.Length -eq 0 -or $line.StartsWith('#')) {
            continue
        }
        $values += $line
    }
    return $values
}

function Get-EnvironmentValue {
    param(
        [string[]]$Values,
        [string]$Key
    )
    $prefix = "$Key="
    foreach ($value in $Values) {
        if ($value.StartsWith($prefix, [System.StringComparison]::OrdinalIgnoreCase)) {
            return $value.Substring($prefix.Length)
        }
    }
    return $null
}

function Invoke-Sc {
    param([string[]]$Arguments)
    & sc.exe @Arguments | Out-Null
    if ($LASTEXITCODE -ne 0) {
        throw "sc.exe $($Arguments -join ' ') failed with exit code $LASTEXITCODE"
    }
}

function Remove-ServiceIfPresent {
    [CmdletBinding(SupportsShouldProcess = $true)]
    param()
    $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    if (-not $service) {
        return
    }
    if ($PSCmdlet.ShouldProcess($ServiceName, 'Stop the existing service')) {
        Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
    }
    if ($PSCmdlet.ShouldProcess($ServiceName, 'Delete the existing service')) {
        Invoke-Sc -Arguments @('delete', $ServiceName)
        for ($attempt = 0; $attempt -lt 20; $attempt++) {
            if (-not (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue)) {
                break
            }
            Start-Sleep -Milliseconds 500
        }
    }
}

Assert-Administrator

$ExePath = Join-Path $InstallDir 'forcecraft.exe'
$EnvPath = Join-Path $ConfigDir 'forcecraft.env'
$FirewallPort = $Port
$FirewallName = "ForceCraft ($FirewallPort)"

if ($Purge -and -not $Uninstall) {
    throw '-Purge is only valid with -Uninstall.'
}

if ($Uninstall) {
    # Remove the firewall rule for the port the installed service actually used,
    # even when the operator does not repeat -Port on the uninstall command.
    if (Test-Path -LiteralPath $EnvPath -PathType Leaf) {
        $savedPort = Get-EnvironmentValue -Values (Read-EnvironmentFile $EnvPath) -Key 'FORCECRAFT_PORT'
        if ($savedPort -match '^\d+$' -and [int]$savedPort -ge 1 -and [int]$savedPort -le 65535) {
            $FirewallPort = [int]$savedPort
            $FirewallName = "ForceCraft ($FirewallPort)"
        }
    }
    Remove-ServiceIfPresent
    if ($FirewallName -and (Get-Command Get-NetFirewallRule -ErrorAction SilentlyContinue) -and
        (Get-NetFirewallRule -DisplayName $FirewallName -ErrorAction SilentlyContinue)) {
        if ($PSCmdlet.ShouldProcess($FirewallName, 'Remove the firewall rule')) {
            Remove-NetFirewallRule -DisplayName $FirewallName
        }
    }
    if ($PSCmdlet.ShouldProcess($InstallDir, 'Remove installed binaries')) {
        if (Test-Path -LiteralPath $InstallDir) {
            Remove-Item -LiteralPath $InstallDir -Recurse -Force
        }
    }
    if ($Purge) {
        Write-Step '-Purge is accepted for compatibility; full cleanup is now the default.'
    }
    if ($KeepState) {
        Write-Step "state kept in $DataDir and $ConfigDir"
    } else {
        if ($PSCmdlet.ShouldProcess($DataDir, 'Remove server state')) {
            if (Test-Path -LiteralPath $DataDir) {
                Remove-Item -LiteralPath $DataDir -Recurse -Force
            }
        }
        if ($PSCmdlet.ShouldProcess($ConfigDir, 'Remove server configuration')) {
            if (Test-Path -LiteralPath $ConfigDir) {
                Remove-Item -LiteralPath $ConfigDir -Recurse -Force
            }
        }
        Write-Step 'removed server state and configuration'
    }
    Write-Step "uninstalled $ServiceName"
    exit 0
}

$Source = Get-SourceBinary $Source
if ([string]::IsNullOrWhiteSpace($SuperUser)) {
    throw '-SuperUser cannot be empty.'
}
if ([bool]$SslCert -ne [bool]$SslKey) {
    throw '-SslCert and -SslKey must be supplied together.'
}
if ($SslCert -and -not (Test-Path -LiteralPath $SslCert -PathType Leaf)) {
    throw "TLS certificate not found: $SslCert"
}
if ($SslKey -and -not (Test-Path -LiteralPath $SslKey -PathType Leaf)) {
    throw "TLS private key not found: $SslKey"
}

Write-Step "source=$Source"
Write-Step "service=$ServiceName account=$Account"
Write-Step "data=$DataDir config=$ConfigDir"

foreach ($directory in @($InstallDir, $DataDir, $ConfigDir)) {
    if ($PSCmdlet.ShouldProcess($directory, 'Create directory')) {
        New-Item -ItemType Directory -Path $directory -Force | Out-Null
    }
}
if ($PSCmdlet.ShouldProcess($DataDir, 'Restrict data directory permissions')) {
    Set-RestrictedAcl -Path $DataDir -Rights 'M' -Directory
}
if ($PSCmdlet.ShouldProcess($ConfigDir, 'Restrict configuration directory permissions')) {
    Set-RestrictedAcl -Path $ConfigDir -Rights 'RX' -Directory
}

$sourceFull = (Resolve-Path -LiteralPath $Source).Path
$destinationFull = [System.IO.Path]::GetFullPath($ExePath)
if ($sourceFull -ne $destinationFull) {
    if ($PSCmdlet.ShouldProcess($ExePath, 'Install forcecraft.exe')) {
        Copy-Item -LiteralPath $Source -Destination $ExePath -Force
    }
} else {
    Write-Step "$ExePath is already the source binary"
}

$envValues = @()
$writeEnvironment = $true
if ((Test-Path -LiteralPath $EnvPath) -and -not $Force) {
    Write-Step "keeping existing $EnvPath (use -Force to replace)"
    $envValues = Read-EnvironmentFile $EnvPath
    $writeEnvironment = $false
    if ($SslCert) {
        Write-Step 'TLS options were not added because the environment file is kept; use -Force to rebuild it.'
    }
} else {
    $envValues += "FORCECRAFT_PORT=$Port"
    $envValues += "FORCECRAFT_BIND=$Bind"
    $envValues += "FORCECRAFT_ROOT=$DataDir"
    $envValues += "FORCECRAFT_SUPERUSER=$SuperUser"
    if ($Advertise) {
        $envValues += "FORCECRAFT_ADVERTISE_ADDR=$Advertise"
    }
    if ($ReplSecret) {
        $envValues += "FORCECRAFT_REPL_SECRET=$ReplSecret"
    }
    if ($SslCert) {
        $certDest = Join-Path $ConfigDir (Split-Path -Leaf $SslCert)
        $keyDest = Join-Path $ConfigDir (Split-Path -Leaf $SslKey)
        if ($PSCmdlet.ShouldProcess($certDest, 'Install TLS certificate')) {
            Copy-Item -LiteralPath $SslCert -Destination $certDest -Force
            Set-RestrictedAcl -Path $certDest -Rights 'R'
        }
        if ($PSCmdlet.ShouldProcess($keyDest, 'Install TLS private key')) {
            Copy-Item -LiteralPath $SslKey -Destination $keyDest -Force
            Set-RestrictedAcl -Path $keyDest -Rights 'R'
        }
        $envValues += "FORCECRAFT_SSL_CERT=$certDest"
        $envValues += "FORCECRAFT_SSL_KEY=$keyDest"
    }
}
if (-not ($envValues | Where-Object { $_ -like 'FORCECRAFT_SERVICE_NAME=*' })) {
    $envValues += "FORCECRAFT_SERVICE_NAME=$ServiceName"
}

if (-not $writeEnvironment) {
    foreach ($pair in @(
        @('FORCECRAFT_BIND', $Bind),
        @('FORCECRAFT_PORT', "$Port"),
        @('FORCECRAFT_ROOT', $DataDir)
    )) {
        $have = Get-EnvironmentValue -Values $envValues -Key $pair[0]
        if ($have -and $have -ne $pair[1]) {
            Write-Warning "keeping existing $($pair[0])=$have in $EnvPath; requested '$($pair[1])' is NOT applied without -Force"
        }
    }
}

$effectivePort = Get-EnvironmentValue -Values $envValues -Key 'FORCECRAFT_PORT'
if ($effectivePort -match '^\d+$' -and [int]$effectivePort -ge 1 -and [int]$effectivePort -le 65535) {
    $FirewallPort = [int]$effectivePort
    $FirewallName = "ForceCraft ($FirewallPort)"
}

if ($writeEnvironment -and $PSCmdlet.ShouldProcess($EnvPath, 'Write the environment file')) {
    $envValues | Set-Content -LiteralPath $EnvPath -Encoding UTF8
    Set-RestrictedAcl -Path $EnvPath
}

if ($PSCmdlet.ShouldProcess($ServiceName, 'Create or replace the Windows service')) {
    Remove-ServiceIfPresent
    $binaryPath = '"{0}" --service' -f $ExePath
    $startup = if ($NoAutoStart) { 'Manual' } else { 'Automatic' }
    $serviceParams = @{
        Name = $ServiceName
        BinaryPathName = $binaryPath
        DisplayName = 'ForceCraft version-control server'
        StartupType = $startup
    }
    if (-not (Test-SystemAccount $Account)) {
        if (-not $Password) {
            $credential = Get-Credential -UserName $Account -Message "Password for $Account"
        } else {
            $credential = New-Object System.Management.Automation.PSCredential($Account, $Password)
        }
        $serviceParams.Credential = $credential
    }
    New-Service @serviceParams | Out-Null
    Invoke-Sc -Arguments @('description', $ServiceName, 'ForceCraft version-control server')
    Invoke-Sc -Arguments @('failure', $ServiceName, 'reset=', '86400', 'actions=', 'restart/5000/restart/5000/restart/5000')

    $serviceKey = "HKLM:\SYSTEM\CurrentControlSet\Services\$ServiceName"
    New-ItemProperty -Path $serviceKey -Name Environment -PropertyType MultiString `
        -Value $envValues -Force | Out-Null
}

if ($OpenFirewall) {
    $existingRule = Get-NetFirewallRule -DisplayName $FirewallName -ErrorAction SilentlyContinue
    if (-not $existingRule -and $PSCmdlet.ShouldProcess($FirewallName, "Allow TCP port $FirewallPort")) {
        New-NetFirewallRule -DisplayName $FirewallName -Direction Inbound -Protocol TCP `
            -LocalPort $FirewallPort -Action Allow | Out-Null
    }
}

if (-not $NoStart) {
    if ($PSCmdlet.ShouldProcess($ServiceName, 'Start the service')) {
        Start-Service -Name $ServiceName
        Start-Sleep -Milliseconds 750
        $started = Get-Service -Name $ServiceName
        $started | Format-Table -AutoSize
        if ($started.Status -ne 'Running') {
            throw "service $ServiceName is $($started.Status) after start; check the service events and configuration."
        }
    }
}

Write-Step 'installed.'
Write-Host "  binary:  $ExePath"
Write-Host "  env:     $EnvPath"
Write-Host "  data:    $DataDir"
Write-Host "  service: $ServiceName"
Write-Host ''
Write-Host 'Next steps:'
Write-Host "  1. Review $EnvPath and the service environment (registry)."
Write-Host "  2. Restart:  Restart-Service $ServiceName"
Write-Host "  3. Status:   Get-Service $ServiceName"
Write-Host '  4. Set the super-user password with the official client before raising security.'
