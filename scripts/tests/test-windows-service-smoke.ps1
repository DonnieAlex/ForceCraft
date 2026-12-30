#Requires -Version 7.0
<#
.SYNOPSIS
Live smoke test for the ForceCraft server and CLI client on Windows.

.DESCRIPTION
Runs on a fresh, elevated Windows host (the CI runner provides both). It parses
the installer, checks a -WhatIf dry run for side effects, installs the native
service against the selected forcecraft.exe, verifies the service
configuration, environment, ACLs, listener and protocol, restarts the service
and checks the PID changes, then verifies -Uninstall -KeepState, plain -Uninstall
(complete cleanup) and the -Uninstall -Purge compatibility path.
Failure-path checks and a finally cleanup keep the runner clean.

The script exits 0 only when every check passes. Run from a source checkout:

  pwsh -NoLogo -NoProfile -File scripts/tests/test-windows-service-smoke.ps1

`install-server-windows.ps1` is the single Windows server installer; the
former elevated-prompt wrapper has been removed. Or from an unpacked 16-entry
release archive, passing the flat archive files:

  pwsh -NoLogo -NoProfile -File scripts/tests/test-windows-service-smoke.ps1 `
    -ServerExe C:\path\to\forcecraft.exe `
    -ClientExe C:\path\to\fcc.exe `
    -InstallerPath C:\path\to\install-server-windows.ps1

.PARAMETER ServerExe
Path to forcecraft.exe. Defaults to FORCECRAFT_WINDOWS_SERVER_EXE, then
target\release\forcecraft.exe relative to the repository root.

.PARAMETER ClientExe
Path to fcc.exe. Defaults to FORCECRAFT_WINDOWS_CLIENT_EXE, then
target\release\fcc.exe relative to the repository root.

.PARAMETER InstallerPath
Path to install-server-windows.ps1. Defaults to
FORCECRAFT_WINDOWS_INSTALLER_PATH, then scripts\install-server-windows.ps1
relative to the repository root.
#>
param(
    [string]$ServerExe = $env:FORCECRAFT_WINDOWS_SERVER_EXE,
    [string]$ClientExe = $env:FORCECRAFT_WINDOWS_CLIENT_EXE,
    [string]$InstallerPath = $env:FORCECRAFT_WINDOWS_INSTALLER_PATH
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
if (Get-Variable -Name PSNativeCommandUseErrorActionPreference -ErrorAction SilentlyContinue) {
    $PSNativeCommandUseErrorActionPreference = $false
}

$repoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
if ([string]::IsNullOrWhiteSpace($InstallerPath)) {
    $InstallerPath = Join-Path $repoRoot 'scripts\install-server-windows.ps1'
}
if ([string]::IsNullOrWhiteSpace($ServerExe)) {
    $ServerExe = Join-Path $repoRoot 'target\release\forcecraft.exe'
}
if ([string]::IsNullOrWhiteSpace($ClientExe)) {
    $ClientExe = Join-Path $repoRoot 'target\release\fcc.exe'
}
$installerPath = [System.IO.Path]::GetFullPath($InstallerPath)
$sourceExe = [System.IO.Path]::GetFullPath($ServerExe)
$fccExe = [System.IO.Path]::GetFullPath($ClientExe)

$serviceName = 'ForceCraft'
$port = 1666
$bind = '127.0.0.1'
$superUser = 'admin'
$installDir = Join-Path $env:ProgramFiles 'ForceCraft'
$dataBase = Join-Path $env:ProgramData 'ForceCraft'
$dataDir = Join-Path $dataBase 'data'
$configDir = Join-Path $dataBase 'config'
$envFile = Join-Path $configDir 'forcecraft.env'
$serviceKey = "HKLM:\SYSTEM\CurrentControlSet\Services\$serviceName"
$firewallName = "ForceCraft ($port)"

function Write-Step([string]$Message) {
    Write-Host "[smoke] $Message"
}

function Write-Pass([string]$Message) {
    Write-Host "[PASS] $Message"
}

function Assert-True {
    param([bool]$Condition, [string]$Message)
    if (-not $Condition) {
        throw "assertion failed: $Message"
    }
    Write-Pass $Message
}

function Invoke-Captured {
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [string[]]$Arguments = @()
    )
    $lines = @(& $FilePath @Arguments 2>&1 | ForEach-Object { "$_" })
    $exitCode = $LASTEXITCODE
    return [pscustomobject]@{
        ExitCode = $exitCode
        Lines = $lines
        Text = ($lines -join "`n")
    }
}

function Invoke-Installer {
    param([string[]]$Arguments = @())
    $pwshName = if ($IsWindows) { 'pwsh.exe' } else { 'pwsh' }
    $pwshPath = Join-Path $PSHOME $pwshName
    if (-not (Test-Path -LiteralPath $pwshPath)) {
        $pwshPath = (Get-Command pwsh -ErrorAction Stop).Source
    }
    $all = @(
        '-NoLogo', '-NoProfile', '-NonInteractive',
        '-ExecutionPolicy', 'Bypass',
        '-File', $installerPath
    ) + $Arguments
    return Invoke-Captured -FilePath $pwshPath -Arguments $all
}

function Show-Output {
    param([string]$Label, $Result)
    Write-Host "--- $Label (exit $($Result.ExitCode)) ---"
    foreach ($line in $Result.Lines) {
        Write-Host "  $line"
    }
}

function Assert-ExitZero {
    param($Result, [string]$What)
    if ($Result.ExitCode -ne 0) {
        throw "$What exited with code $($Result.ExitCode): $($Result.Text)"
    }
    Write-Pass "$What exited 0"
}

function Wait-ServiceStatus {
    param([string]$Name, [string]$Status, [int]$TimeoutSeconds = 30)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while ($true) {
        $service = Get-Service -Name $Name -ErrorAction SilentlyContinue
        if ($service -and [string]$service.Status -eq $Status) {
            return $true
        }
        if ((Get-Date) -ge $deadline) {
            return $false
        }
        Start-Sleep -Milliseconds 250
    }
}

function Get-Listeners {
    param([int]$Port)
    return @(Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)
}

function Wait-Listeners {
    param([int]$Port, [int]$TimeoutSeconds = 30)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while ($true) {
        $listeners = @(Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)
        if ($listeners.Count -gt 0) {
            return $listeners
        }
        if ((Get-Date) -ge $deadline) {
            return @()
        }
        Start-Sleep -Milliseconds 250
    }
}

function Get-QueryEx {
    param([string]$Name)
    $result = Invoke-Captured -FilePath 'sc.exe' -Arguments @('queryex', $Name)
    if ($result.ExitCode -ne 0) {
        throw "sc.exe queryex $Name failed: $($result.Text)"
    }
    $servicePid = $null
    if ($result.Text -match '(?m)^\s*PID\s*:\s*(\d+)\s*$') {
        $servicePid = [int]$Matches[1]
    }
    return [pscustomobject]@{
        Result = $result
        ServicePid = $servicePid
    }
}

function Test-AceSid {
    param($Ace, [string]$Sid)
    if ($Ace.IdentityReference -is [System.Security.Principal.SecurityIdentifier]) {
        return $Ace.IdentityReference.Value -eq $Sid
    }
    try {
        $resolved = $Ace.IdentityReference.Translate([System.Security.Principal.SecurityIdentifier]).Value
        return $resolved -eq $Sid
    } catch {
        return $false
    }
}

Write-Step "host=$([System.Environment]::OSVersion.VersionString)"
Write-Step "pwsh=$($PSVersionTable.PSVersion) user=$([Security.Principal.WindowsIdentity]::GetCurrent().Name)"
Write-Step "repo=$repoRoot"
Write-Step "installer=$installerPath"
Write-Step "source=$sourceExe fcc=$fccExe"

if (-not (Test-Path -LiteralPath $sourceExe -PathType Leaf)) {
    Write-Host "[FAIL] missing release server binary: $sourceExe"
    Write-Host 'RESULT: FAIL'
    exit 1
}
if (-not (Test-Path -LiteralPath $fccExe -PathType Leaf)) {
    Write-Host "[FAIL] missing release client binary: $fccExe"
    Write-Host 'RESULT: FAIL'
    exit 1
}
if (-not (Test-Path -LiteralPath $installerPath -PathType Leaf)) {
    Write-Host "[FAIL] missing installer script: $installerPath"
    Write-Host 'RESULT: FAIL'
    exit 1
}
Write-Pass 'release server and client binaries exist'

$preexisting = @()
if (Test-Path -LiteralPath $installDir) { $preexisting += "install dir $installDir" }
if (Test-Path -LiteralPath $dataDir) { $preexisting += "data dir $dataDir" }
if (Test-Path -LiteralPath $configDir) { $preexisting += "config dir $configDir" }
if (Get-Service -Name $serviceName -ErrorAction SilentlyContinue) { $preexisting += "service $serviceName" }
if (@(Get-NetFirewallRule -DisplayName $firewallName -ErrorAction SilentlyContinue).Count -gt 0) {
    $preexisting += "firewall rule $firewallName"
}
if (@(Get-Listeners -Port $port).Count -gt 0) { $preexisting += "listener on port $port" }
if ($preexisting.Count -gt 0) {
    Write-Host "[FAIL] refusing to run on a host with existing ForceCraft artifacts: $($preexisting -join '; ')"
    Write-Host 'RESULT: FAIL'
    exit 1
}
Write-Pass "host is fresh: no install/data/config dirs, service, firewall rule or listener on port $port"

$failure = $null
try {
    # 1. Parser check.
    Write-Step "parser check on $installerPath"
    $tokens = $null
    $parseErrors = $null
    [System.Management.Automation.Language.Parser]::ParseFile(
        $installerPath, [ref]$tokens, [ref]$parseErrors) | Out-Null
    $parseErrorList = @($parseErrors)
    if ($parseErrorList.Count -ne 0) {
        $details = ($parseErrorList | ForEach-Object { $_.Message } | Out-String).Trim()
        throw "installer parser reported $($parseErrorList.Count) error(s): $details"
    }
    Assert-True ($parseErrorList.Count -eq 0) 'installer parser reported 0 errors'

    # 2. Fresh -WhatIf dry run, including the planned firewall rule.
    Write-Step 'dry run: install-server-windows.ps1 -WhatIf -OpenFirewall'
    $whatIf = Invoke-Installer @(
        '-WhatIf', '-Source', $sourceExe,
        '-Bind', $bind, '-Port', "$port", '-SuperUser', $superUser,
        '-OpenFirewall'
    )
    Show-Output 'WhatIf dry run' $whatIf
    Assert-ExitZero $whatIf 'WhatIf dry run'
    Assert-True ($whatIf.Text -match "install-server-windows: source=") 'WhatIf names the source binary'
    Assert-True ($whatIf.Text -match 'install-server-windows: service=ForceCraft account=NT AUTHORITY\\LocalSystem') 'WhatIf names the service and LocalSystem account'
    Assert-True ($whatIf.Text -match 'What if: Performing the operation "Create directory".*ForceCraft') 'WhatIf plans directory creation'
    Assert-True ($whatIf.Text -match 'What if: Performing the operation "Restrict data directory permissions"') 'WhatIf plans data ACL restriction'
    Assert-True ($whatIf.Text -match 'What if: Performing the operation "Restrict configuration directory permissions"') 'WhatIf plans config ACL restriction'
    Assert-True ($whatIf.Text -match 'What if: Performing the operation "Install forcecraft\.exe"') 'WhatIf plans binary install'
    Assert-True ($whatIf.Text -match 'What if: Performing the operation "Write the environment file"') 'WhatIf plans environment file write'
    Assert-True ($whatIf.Text -match 'What if: Performing the operation "Create or replace the Windows service"') 'WhatIf plans service creation'
    $firewallPlan = 'What if: Performing the operation "Allow TCP port {0}" on target "ForceCraft ({0})"' -f $port
    Assert-True ($whatIf.Text.Contains($firewallPlan)) 'WhatIf plans the firewall rule for the configured port'
    Assert-True ($whatIf.Text -match 'What if: Performing the operation "Start the service"') 'WhatIf plans service start'
    Assert-True ($whatIf.Text -match 'install-server-windows: installed\.') 'WhatIf prints the install summary'
    Assert-True (-not (Test-Path -LiteralPath $installDir)) 'WhatIf left no install directory'
    Assert-True (-not (Test-Path -LiteralPath $dataDir)) 'WhatIf left no data directory'
    Assert-True (-not (Test-Path -LiteralPath $configDir)) 'WhatIf left no config directory'
    Assert-True (-not (Get-Service -Name $serviceName -ErrorAction SilentlyContinue)) 'WhatIf left no service'
    Assert-True (-not (Test-Path -LiteralPath $serviceKey)) 'WhatIf left no service registry key'
    Assert-True (@(Get-NetFirewallRule -DisplayName $firewallName -ErrorAction SilentlyContinue).Count -eq 0) 'WhatIf left no firewall rule'

    # 3. Real elevated install with the default LocalSystem account.
    Write-Step 'real install: install-server-windows.ps1 -Bind 127.0.0.1 -SuperUser admin -OpenFirewall'
    $install = Invoke-Installer @(
        '-Source', $sourceExe,
        '-Bind', $bind, '-Port', "$port", '-SuperUser', $superUser,
        '-OpenFirewall'
    )
    Show-Output 'real install' $install
    Assert-ExitZero $install 'real install'
    $service = Get-Service -Name $serviceName -ErrorAction SilentlyContinue
    Assert-True ($null -ne $service -and [string]$service.Status -eq 'Running') 'service ForceCraft is Running after install'
    Assert-True (Test-Path -LiteralPath $installDir) 'install directory exists'
    Assert-True (Test-Path -LiteralPath (Join-Path $installDir 'forcecraft.exe') -PathType Leaf) 'installed forcecraft.exe exists'
    Assert-True (Test-Path -LiteralPath $envFile -PathType Leaf) 'environment file exists'
    Assert-True (Test-Path -LiteralPath $dataDir -PathType Container) 'data directory exists'
    Assert-True (Test-Path -LiteralPath $configDir -PathType Container) 'config directory exists'
    $rule = @(Get-NetFirewallRule -DisplayName $firewallName -ErrorAction SilentlyContinue)
    Assert-True ($rule.Count -eq 1) "firewall rule '$firewallName' exists"

    # 4. Service configuration.
    Write-Step 'service configuration: sc.exe qc / qfailure / queryex'
    $qc = Invoke-Captured -FilePath 'sc.exe' -Arguments @('qc', $serviceName)
    Show-Output 'sc.exe qc ForceCraft' $qc
    Assert-ExitZero $qc 'sc.exe qc'
    Assert-True ($qc.Text -match '(?m)^SERVICE_NAME:\s*ForceCraft\s*$') 'qc reports SERVICE_NAME ForceCraft'
    Assert-True ($qc.Text -match '(?m)^\s*TYPE\s*:\s*10\s+WIN32_OWN_PROCESS\s*$') 'qc reports TYPE 10 WIN32_OWN_PROCESS'
    Assert-True ($qc.Text -match '(?m)^\s*START_TYPE\s*:\s*2\s+AUTO_START\s*$') 'qc reports START_TYPE 2 AUTO_START'
    $expectedBinaryPath = '"' + (Join-Path $installDir 'forcecraft.exe') + '" --service'
    Assert-True ($qc.Text.Contains($expectedBinaryPath)) "qc reports BINARY_PATH_NAME $expectedBinaryPath"
    Assert-True ($qc.Text -match '(?m)^\s*DISPLAY_NAME\s*:\s*ForceCraft version-control server\s*$') 'qc reports the ForceCraft display name'
    Assert-True ($qc.Text -match '(?m)^\s*SERVICE_START_NAME\s*:\s*(?:NT AUTHORITY\\)?LocalSystem\s*$') 'qc reports the LocalSystem service account'

    $qfailure = Invoke-Captured -FilePath 'sc.exe' -Arguments @('qfailure', $serviceName)
    Show-Output 'sc.exe qfailure ForceCraft' $qfailure
    Assert-ExitZero $qfailure 'sc.exe qfailure'
    Assert-True ($qfailure.Text -match 'RESET_PERIOD \(in seconds\)\s*:\s*86400') 'qfailure reports reset period 86400'
    $restartMatches = [regex]::Matches($qfailure.Text, 'RESTART\s+--\s+Delay\s*=\s*5000\s+milliseconds')
    Assert-True ($restartMatches.Count -eq 3) 'qfailure reports three restart actions with 5000 ms delay'

    $query1 = Get-QueryEx -Name $serviceName
    Show-Output 'sc.exe queryex ForceCraft' $query1.Result
    Assert-True ($query1.Result.Text -match '(?m)^\s*STATE\s*:\s*4\s+RUNNING\s*$') 'queryex reports STATE 4 RUNNING'
    Assert-True ($query1.Result.Text -match '(?m)^\s*WIN32_EXIT_CODE\s*:\s*0\b') 'queryex reports WIN32_EXIT_CODE 0'
    Assert-True ($null -ne $query1.ServicePid -and $query1.ServicePid -gt 0) "queryex reports a positive PID ($($query1.ServicePid))"
    $servicePid1 = $query1.ServicePid

    # 5. Environment file and registry Environment value.
    Write-Step 'environment file and registry Environment value'
    $expectedEnv = @(
        "FORCECRAFT_PORT=$port",
        "FORCECRAFT_BIND=$bind",
        "FORCECRAFT_ROOT=$dataDir",
        "FORCECRAFT_SUPERUSER=$superUser",
        "FORCECRAFT_SERVICE_NAME=$serviceName"
    )
    $fileLines = @(Get-Content -LiteralPath $envFile | ForEach-Object { $_.Trim() } | Where-Object { $_ -and -not $_.StartsWith('#') })
    Write-Host '  forcecraft.env:'
    foreach ($line in $fileLines) { Write-Host "    $line" }
    $registryItem = Get-ItemProperty -LiteralPath $serviceKey -Name Environment
    if ($null -eq $registryItem.PSObject.Properties['Environment']) {
        throw 'service registry Environment value is missing'
    }
    $registryLines = @($registryItem.Environment | ForEach-Object { "$_".Trim() })
    Write-Host '  registry Environment:'
    foreach ($line in $registryLines) { Write-Host "    $line" }
    Assert-True (($fileLines -join "`n") -ceq ($expectedEnv -join "`n")) 'environment file has the expected ordered FORCECRAFT_* lines'
    Assert-True (($registryLines -join "`n") -ceq ($fileLines -join "`n")) 'registry Environment matches the environment file'

    # 6. Directory and environment file ACLs.
    Write-Step 'ACLs on data, config and forcecraft.env'
    $checkAcl = {
        param([string]$Path)
        Assert-True (Test-Path -LiteralPath $Path) "ACL target exists: $Path"
        $acl = Get-Acl -LiteralPath $Path
        $aces = @($acl.Access)
        Write-Host "  ACL ${Path}:"
        foreach ($ace in $aces) {
            Write-Host ("    {0} | {1} | {2} | inherited={3}" -f $ace.IdentityReference.Value, $ace.FileSystemRights, $ace.AccessControlType, $ace.IsInherited)
        }
        Assert-True ($aces.Count -ge 2) "ACL on $Path has SYSTEM and Administrators entries"
        $inherited = @($aces | Where-Object { $_.IsInherited })
        Assert-True ($inherited.Count -eq 0) "ACL on $Path has no inherited entries"
        foreach ($sid in @('S-1-5-18', 'S-1-5-32-544')) {
            $label = if ($sid -eq 'S-1-5-18') { 'NT AUTHORITY\SYSTEM' } else { 'BUILTIN\Administrators' }
            $matching = @($aces | Where-Object { (Test-AceSid $_ $sid) -and $_.AccessControlType -eq 'Allow' })
            Assert-True ($matching.Count -ge 1) "$label has an Allow ACE on $Path"
            $fullControl = [int][System.Security.AccessControl.FileSystemRights]::FullControl
            $full = @($matching | Where-Object {
                (([int]$_.FileSystemRights -band $fullControl) -eq $fullControl)
            })
            Assert-True ($full.Count -ge 1) "$label has FullControl on $Path"
        }
    }
    & $checkAcl $dataDir
    & $checkAcl $configDir
    & $checkAcl $envFile

    # 7. Listener bound to loopback and owned by the service process.
    Write-Step 'listener check on 127.0.0.1:1666'
    $listeners = @(Wait-Listeners -Port $port -TimeoutSeconds 30)
    Assert-True ($listeners.Count -gt 0) "listener appears on port $port"
    foreach ($listener in $listeners) {
        Write-Host ("  listener: local={0}:{1} state={2} owningPid={3}" -f $listener.LocalAddress, $listener.LocalPort, $listener.State, $listener.OwningProcess)
    }
    Assert-True (@($listeners | Where-Object { $_.LocalAddress -eq $bind -and [int]$_.OwningProcess -eq $servicePid1 }).Count -ge 1) "listener is bound to ${bind}:$port and owned by service PID $servicePid1"

    $tcp = [System.Net.Sockets.TcpClient]::new()
    try {
        $tcp.Connect($bind, $port)
        Assert-True ($tcp.Connected) "TCP connect to ${bind}:$port succeeds"
    } finally {
        $tcp.Dispose()
    }

    # 8. Protocol checks through the release CLI client.
    Write-Step 'protocol check: fcc.exe info and protect -o'
    $fccInfo = Invoke-Captured -FilePath $fccExe -Arguments @('-p', "${bind}:$port", '-u', $superUser, 'info')
    Show-Output 'fcc.exe -p 127.0.0.1:1666 -u admin info' $fccInfo
    Assert-ExitZero $fccInfo 'fcc info'
    Assert-True ($fccInfo.Text -match '(?m)^User name:\s*admin\s*$') 'fcc info names the admin user'
    Assert-True ($fccInfo.Text -match "(?m)^Server address:\s*127\.0\.0\.1:$port\s*$") 'fcc info reports the loopback server address'
    Assert-True ($fccInfo.Text.Contains("Server root: $dataDir")) 'fcc info reports the configured data root'

    $fccProtect = Invoke-Captured -FilePath $fccExe -Arguments @('-p', "${bind}:$port", '-u', $superUser, 'protect', '-o')
    Show-Output 'fcc.exe -p 127.0.0.1:1666 -u admin protect -o' $fccProtect
    Assert-ExitZero $fccProtect 'fcc protect -o'
    Assert-True ($fccProtect.Text -match 'Protections\s*:') 'fcc protect -o returns the protections specification'
    Assert-True ($fccProtect.Text -match 'ForceCraft Protections Specification') 'fcc protect -o returns the full specification form'

    Assert-True (Test-Path -LiteralPath (Join-Path $dataDir 'metadata.db') -PathType Leaf) 'service created metadata.db under the configured data root'

    # 9. Stop/start restart changes the PID and the protocol still works.
    Write-Step 'stop/start service and verify a new PID'
    $stopWatch = [System.Diagnostics.Stopwatch]::StartNew()
    Stop-Service -Name $serviceName -Force
    Assert-True (Wait-ServiceStatus -Name $serviceName -Status 'Stopped' -TimeoutSeconds 30) 'service reaches Stopped after Stop-Service'
    $stopWatch.Stop()
    Write-Host ("  stop elapsed: {0:N2}s" -f $stopWatch.Elapsed.TotalSeconds)
    $stopDeadline = (Get-Date).AddSeconds(10)
    while (@(Get-Listeners -Port $port).Count -gt 0 -and (Get-Date) -lt $stopDeadline) {
        Start-Sleep -Milliseconds 100
    }
    Assert-True (@(Get-Listeners -Port $port).Count -eq 0) "port $port stops listening while the service is stopped"

    Start-Service -Name $serviceName
    Assert-True (Wait-ServiceStatus -Name $serviceName -Status 'Running' -TimeoutSeconds 30) 'service reaches Running after Start-Service'
    $query2 = Get-QueryEx -Name $serviceName
    Show-Output 'sc.exe queryex ForceCraft (after restart)' $query2.Result
    Assert-True ($null -ne $query2.ServicePid -and $query2.ServicePid -gt 0) 'queryex reports a positive PID after restart'
    $servicePid2 = $query2.ServicePid
    Assert-True ($servicePid2 -ne $servicePid1) "restart changed the PID from $servicePid1 to $servicePid2"
    $listeners2 = @(Wait-Listeners -Port $port -TimeoutSeconds 30)
    Assert-True (@($listeners2 | Where-Object { $_.LocalAddress -eq $bind -and [int]$_.OwningProcess -eq $servicePid2 }).Count -ge 1) "listener is owned by the new service PID $servicePid2"
    $fccInfo2 = Invoke-Captured -FilePath $fccExe -Arguments @('-p', "${bind}:$port", '-u', $superUser, 'info')
    Assert-ExitZero $fccInfo2 'fcc info after restart'
    Assert-True ($fccInfo2.Text -match '(?m)^User name:\s*admin\s*$') 'fcc info still names admin after restart'

    # 10. -Uninstall -KeepState keeps data/config/env but removes the service,
    # firewall rule and installed binary.
    Write-Step 'uninstall with -KeepState: keeps data and config'
    $keep = Invoke-Installer @('-Uninstall', '-KeepState')
    Show-Output 'install-server-windows.ps1 -Uninstall -KeepState' $keep
    Assert-ExitZero $keep 'uninstall with -KeepState'
    Assert-True ($keep.Text -match "state kept in .*ForceCraft\\data and .*ForceCraft\\config") '-KeepState prints the state-retained message'
    Assert-True ($keep.Text -match 'install-server-windows: uninstalled ForceCraft') '-KeepState prints the uninstalled summary'
    Assert-True (-not (Get-Service -Name $serviceName -ErrorAction SilentlyContinue)) '-KeepState removed the service'
    Assert-True (-not (Test-Path -LiteralPath $serviceKey)) '-KeepState removed the service registry key'
    Assert-True (-not (Test-Path -LiteralPath $installDir)) '-KeepState removed the install directory'
    Assert-True (@(Get-NetFirewallRule -DisplayName $firewallName -ErrorAction SilentlyContinue).Count -eq 0) '-KeepState removed the firewall rule'
    Assert-True (Test-Path -LiteralPath $dataDir -PathType Container) '-KeepState kept the data directory'
    Assert-True (Test-Path -LiteralPath $configDir -PathType Container) '-KeepState kept the config directory'
    Assert-True (Test-Path -LiteralPath $envFile -PathType Leaf) '-KeepState kept the environment file'
    Assert-True (@(Get-Listeners -Port $port).Count -eq 0) "no listener remains on port $port after -KeepState"

    # 11. Plain -Uninstall performs complete cleanup by default.
    Write-Step 'plain uninstall: removes service, firewall, install and state'
    $uninstall = Invoke-Installer @('-Uninstall')
    Show-Output 'install-server-windows.ps1 -Uninstall' $uninstall
    Assert-ExitZero $uninstall 'plain uninstall'
    Assert-True ($uninstall.Text -match 'removed server state and configuration') 'plain uninstall prints the state-removal message'
    Assert-True ($uninstall.Text -match 'install-server-windows: uninstalled ForceCraft') 'plain uninstall prints the uninstalled summary'
    Assert-True (-not (Get-Service -Name $serviceName -ErrorAction SilentlyContinue)) 'plain uninstall removed the service'
    Assert-True (-not (Test-Path -LiteralPath $serviceKey)) 'plain uninstall removed the service registry key'
    Assert-True (-not (Test-Path -LiteralPath $installDir)) 'plain uninstall removed the install directory'
    Assert-True (@(Get-NetFirewallRule -DisplayName $firewallName -ErrorAction SilentlyContinue).Count -eq 0) 'plain uninstall removed the firewall rule'
    Assert-True (-not (Test-Path -LiteralPath $dataDir)) 'plain uninstall removed the data directory'
    Assert-True (-not (Test-Path -LiteralPath $configDir)) 'plain uninstall removed the config directory'
    Assert-True (-not (Test-Path -LiteralPath $envFile)) 'plain uninstall removed the environment file'
    Assert-True (@(Get-Listeners -Port $port).Count -eq 0) "no listener remains on port $port after uninstall"

    # 12. -Purge remains accepted for compatibility (redundant with default full cleanup).
    Write-Step 'compatibility: -Uninstall -Purge'
    $purge = Invoke-Installer @('-Uninstall', '-Purge')
    Show-Output 'install-server-windows.ps1 -Uninstall -Purge' $purge
    Assert-ExitZero $purge 'purge uninstall'
    Assert-True ($purge.Text -match '-Purge is accepted for compatibility; full cleanup is now the default\.') 'purge uninstall prints the compatibility message'
    Assert-True ($purge.Text -match 'install-server-windows: uninstalled ForceCraft') 'purge uninstall prints the uninstalled summary'
    Assert-True (-not (Test-Path -LiteralPath $dataDir)) 'purge uninstall left no data directory'
    Assert-True (-not (Test-Path -LiteralPath $configDir)) 'purge uninstall left no config directory'
    Assert-True (-not (Get-Service -Name $serviceName -ErrorAction SilentlyContinue)) 'purge uninstall left no service'

    # 12. Fast failure paths.
    Write-Step 'failure paths: -Purge without -Uninstall and missing -Source'
    $badPurge = Invoke-Installer @('-Purge')
    Show-Output 'install-server-windows.ps1 -Purge' $badPurge
    Assert-True ($badPurge.ExitCode -ne 0) '-Purge without -Uninstall exits non-zero'
    Assert-True ($badPurge.Text -match '-Purge is only valid with -Uninstall\.') '-Purge without -Uninstall reports the expected error'
    Assert-True (-not (Test-Path -LiteralPath $installDir)) '-Purge failure created no install directory'
    Assert-True (-not (Test-Path -LiteralPath $dataDir)) '-Purge failure created no data directory'

    $missingSource = Join-Path ([System.IO.Path]::GetTempPath()) "forcecraft-missing-$([guid]::NewGuid().ToString('N')).exe"
    $badSource = Invoke-Installer @('-WhatIf', '-Source', $missingSource)
    Show-Output 'install-server-windows.ps1 -WhatIf -Source <missing>' $badSource
    Assert-True ($badSource.ExitCode -ne 0) 'missing -Source exits non-zero'
    Assert-True ($badSource.Text -match 'forcecraft\.exe not found; pass -Source with the release binary\.') 'missing -Source reports the expected error'
    Assert-True (-not (Test-Path -LiteralPath $installDir)) 'missing -Source created no install directory'
} catch {
    $failure = $_
} finally {
    Write-Step 'cleanup of any remaining smoke artifacts'
    try {
        $leftover = Get-Service -Name $serviceName -ErrorAction SilentlyContinue
        if ($leftover) {
            Stop-Service -Name $serviceName -Force -ErrorAction SilentlyContinue
            & sc.exe delete $serviceName 2>&1 | Out-Null
            for ($attempt = 0; $attempt -lt 20; $attempt++) {
                if (-not (Get-Service -Name $serviceName -ErrorAction SilentlyContinue)) {
                    break
                }
                Start-Sleep -Milliseconds 500
            }
        }
    } catch {
        Write-Host "[cleanup] service cleanup: $($_.Exception.Message)"
    }
    try {
        if (@(Get-NetFirewallRule -DisplayName $firewallName -ErrorAction SilentlyContinue).Count -gt 0) {
            Remove-NetFirewallRule -DisplayName $firewallName -ErrorAction SilentlyContinue
        }
    } catch {
        Write-Host "[cleanup] firewall cleanup: $($_.Exception.Message)"
    }
    foreach ($path in @($installDir, $dataDir, $configDir)) {
        try {
            if (Test-Path -LiteralPath $path) {
                Remove-Item -LiteralPath $path -Recurse -Force -ErrorAction SilentlyContinue
            }
        } catch {
            Write-Host "[cleanup] remove $path`: $($_.Exception.Message)"
        }
    }
    try {
        if (Test-Path -LiteralPath $dataBase) {
            $remaining = @(Get-ChildItem -LiteralPath $dataBase -Force -ErrorAction SilentlyContinue)
            if ($remaining.Count -eq 0) {
                Remove-Item -LiteralPath $dataBase -Force -ErrorAction SilentlyContinue
            }
        }
    } catch {
        Write-Host "[cleanup] remove $dataBase`: $($_.Exception.Message)"
    }
    Write-Step 'cleanup finished'
}

if ($null -ne $failure) {
    Write-Host "[FAIL] $($failure.Exception.Message)"
    Write-Host 'RESULT: FAIL'
    exit 1
}

Write-Host 'RESULT: PASS'
exit 0
