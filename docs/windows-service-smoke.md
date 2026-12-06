# Windows service install smoke checklist

Status: **Windows is unsupported build groundwork with no shipped artifact.**
Linux x86_64 is the supported deployment target. This page is an operator-run
checklist for the native Windows service script in the tree; it is not a
support promise and it does not describe a published Windows package.

The live Windows run is **`[PENDING]`**. The validation recorded at the bottom
of this page was performed on Linux with PowerShell 7.4.6 and does not touch
the Windows Service Control Manager, ACLs, the registry, the firewall or the
Windows service dispatcher. Do not report a Windows install as working until a
Windows operator has run the steps below and attached the output.

macOS is not supported: there is no build, package, installer or service
integration. Do not use this checklist there.

## 1. What the script actually does

`scripts/install-server-windows.ps1` is source material, not a release
installer. On an elevated Windows host it:

- copies `forcecraft.exe` to `C:\Program Files\ForceCraft\forcecraft.exe`;
- creates `C:\ProgramData\ForceCraft\data` and
  `C:\ProgramData\ForceCraft\config`;
- restricts those directories with `icacls`;
- writes `C:\ProgramData\ForceCraft\config\forcecraft.env` and stores the same
  `FORCECRAFT_*` values in the service's `Environment` registry value;
- creates the `ForceCraft` service with automatic start, restart-on-failure and
  the command line `"C:\Program Files\ForceCraft\forcecraft.exe" --service`;
- optionally opens the inbound TCP port with
  `New-NetFirewallRule -DisplayName 'ForceCraft (<port>)'`;
- starts the service unless `-NoStart` is passed, and throws if the service is
  not `Running` afterwards.

`--service` enters the Windows service dispatcher in
`Server/src/main.rs`. The service is `WIN32_OWN_PROCESS`, accepts only the
`Stop` control, and reports `Stopped` after the server thread drains.

The installer's `-WhatIf` path is implemented with `SupportsShouldProcess` and
`$PSCmdlet.ShouldProcess`. It still reads an existing environment file, but it
does not create directories, copy files, write the registry or start a service.

## 2. Preconditions

| Item | Requirement |
|---|---|
| Host | Windows 10/11 or Windows Server 2019 or newer, x86_64. No version is CI-tested. |
| Shell | Windows PowerShell 5.1 or PowerShell 7, elevated for a real install. `-WhatIf` does not require elevation. |
| Build | Rust toolchain with the MSVC target; `cargo build --release -p forcecraft` from the checkout. |
| Binary | `target\release\forcecraft.exe`, or another path passed with `-Source`. |
| Client | The official `p4` client (or a locally built `fcc`) for the protocol check. A Windows client build is not supported. |
| Network | Loopback is enough for the service smoke. A remote-client check needs a non-loopback bind and a firewall rule. |
| Optional | A TLS certificate and key if the service should terminate TLS. |

Do not run the real install on a host that already owns a production state
directory or a service named `ForceCraft`.

## 3. Build and syntax check

From the repository root in a normal PowerShell window:

```powershell
cargo build --release -p forcecraft
Get-Item .\target\release\forcecraft.exe | Select-Object FullName,Length,LastWriteTime
```

Expected: the build finishes and `Get-Item` shows a non-zero `Length` for
`target\release\forcecraft.exe`. A missing file stops the smoke here.

Parse the installer without running it:

```powershell
$tokens = $null
$errors = $null
[System.Management.Automation.Language.Parser]::ParseFile(
    (Resolve-Path .\scripts\install-server-windows.ps1),
    [ref]$tokens,
    [ref]$errors) | Out-Null
$errors
```

Expected: no output from `$errors` (an empty array). Any parser error is a
failure; record it with the exact line and message.

## 4. Dry run (`-WhatIf`)

```powershell
.\scripts\install-server-windows.ps1 -WhatIf `
    -Source .\target\release\forcecraft.exe
```

Expected: the three status lines

```text
install-server-windows: source=...\target\release\forcecraft.exe
install-server-windows: service=ForceCraft account=NT AUTHORITY\LocalSystem
install-server-windows: data=C:\ProgramData\ForceCraft\data config=C:\ProgramData\ForceCraft\config
```

then one `What if:` line for each action, in this order:

```text
Create directory            C:\Program Files\ForceCraft
Create directory            C:\ProgramData\ForceCraft\data
Create directory            C:\ProgramData\ForceCraft\config
Restrict data directory permissions
Restrict configuration directory permissions
Install forcecraft.exe
Write the environment file
Create or replace the Windows service
Start the service
```

then `install-server-windows: installed.` and the four-line summary. On the
fresh smoke host, no directory, file, registry value, firewall rule or service
may exist afterwards. Check with:

```powershell
Test-Path 'C:\Program Files\ForceCraft'
Test-Path 'C:\ProgramData\ForceCraft'
Get-Service ForceCraft -ErrorAction SilentlyContinue
```

Expected: `False`, `False`, and no service object.

Add `-OpenFirewall` to the dry run and expect one more line before the start
action:

```text
What if: Performing the operation "Allow TCP port 1666" on target "ForceCraft (1666)".
```

## 5. Real install

Open an elevated PowerShell in the repository root and run:

```powershell
.\scripts\install-server-windows.ps1 `
    -Source .\target\release\forcecraft.exe `
    -Bind 127.0.0.1 `
    -SuperUser admin
```

Expected: the same step lines, `install-server-windows: installed.`, the summary,
and a service table with `Status=Running`, `Name=ForceCraft`,
`DisplayName=ForceCraft version-control server`.

If the host cannot start the service, `Start-Service` throws, or the script
prints the service table and then throws `service ForceCraft is <state> after
start`. Do not treat either as a successful install; go to the failure-path
checks in section 9.

### 5a. Service configuration

```powershell
sc.exe qc ForceCraft
sc.exe qfailure ForceCraft
sc.exe queryex ForceCraft
```

The key `sc.exe qc` lines must be:

```text
SERVICE_NAME: ForceCraft
        TYPE               : 10  WIN32_OWN_PROCESS
        START_TYPE         : 2   AUTO_START
        BINARY_PATH_NAME   : "C:\Program Files\ForceCraft\forcecraft.exe" --service
        DISPLAY_NAME       : ForceCraft version-control server
        SERVICE_START_NAME : LocalSystem
```

Your Windows build may print the account as `NT AUTHORITY\LocalSystem`; both
spellings identify the same built-in account. `START_TYPE` must be
`AUTO_START` unless `-NoAutoStart` was passed.

The key `sc.exe qfailure` lines must be:

```text
        RESET_PERIOD (in seconds)    : 86400
        FAILURE_ACTIONS              : RESTART -- Delay = 5000 milliseconds.
                                       RESTART -- Delay = 5000 milliseconds.
                                       RESTART -- Delay = 5000 milliseconds.
```

Expected `sc.exe queryex`: `STATE` is `4 RUNNING` and `WIN32_EXIT_CODE` is `0`.
Record the `PID`.

### 5b. Environment and paths

```powershell
Get-Content 'C:\ProgramData\ForceCraft\config\forcecraft.env'
(Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\ForceCraft' -Name Environment).Environment
```

Expected file lines (order is the installer's, not a contract):

```text
FORCECRAFT_PORT=1666
FORCECRAFT_BIND=127.0.0.1
FORCECRAFT_ROOT=C:\ProgramData\ForceCraft\data
FORCECRAFT_SUPERUSER=admin
FORCECRAFT_SERVICE_NAME=ForceCraft
```

Expected registry value: the same lines as a `REG_MULTI_SZ` array, including
`FORCECRAFT_SERVICE_NAME=ForceCraft`. The service reads its configuration from
this registry value, not from the file; the file is the operator-readable
reference copy. A mismatch between the two is a failure.

```powershell
Get-ChildItem 'C:\Program Files\ForceCraft'
Get-ChildItem 'C:\ProgramData\ForceCraft\data'
```

Expected: `forcecraft.exe` in the install directory; after the first successful
start the data directory contains `metadata.db`. `blobs\` and `blobs.manifest`
appear when content is first stored; a legacy root may also show
`state.json`/`state.json.prev` as read-only migration input. The server does not
create a data directory outside `FORCECRAFT_ROOT`.

### 5c. ACLs

```powershell
(Get-Acl 'C:\ProgramData\ForceCraft\data').Access |
    Select-Object IdentityReference,FileSystemRights,AccessControlType,IsInherited
(Get-Acl 'C:\ProgramData\ForceCraft\config').Access |
    Select-Object IdentityReference,FileSystemRights,AccessControlType,IsInherited
(Get-Acl 'C:\ProgramData\ForceCraft\config\forcecraft.env').Access |
    Select-Object IdentityReference,FileSystemRights,AccessControlType,IsInherited
```

Expected:

- every entry has `IsInherited=False`;
- `NT AUTHORITY\SYSTEM` and `BUILTIN\Administrators` have `FullControl`;
- with a custom `-Account`, the data directory grants that account `Modify`,
  the config directory `ReadAndExecute`, the environment file `FullControl`
  and a copied TLS private key only `Read`;
- with the default `NT AUTHORITY\LocalSystem` account, the service already runs
  as `SYSTEM`, so no separate account entry is expected beyond the SYSTEM and
  Administrators entries.

Repeat the file check for the TLS files when they were installed; the copied
key keeps only the service account's `Read` right. A custom account also needs
the *Log on as a service* right; the installer prompts for its password unless
`-Password` is supplied as a secure string.

Windows ACLs replace the Unix `0700`/`0600` mode enforcement. The server's
per-file mode calls are Unix-only; on Windows the state files inherit the ACL
of the restricted data directory. Do not describe a Windows install as having
Unix file modes.

## 6. Start, stop and restart

```powershell
Start-Service ForceCraft
(Get-Service ForceCraft).Status
Stop-Service ForceCraft
(Get-Service ForceCraft).Status
Start-Service ForceCraft
(Get-Service ForceCraft).Status
Restart-Service ForceCraft
(Get-Service ForceCraft).Status
```

Expected status sequence: `Running`, `Stopped`, `Running`, `Running`.
`Stop-Service` may take a few seconds while in-flight requests finish. Record
the elapsed time; a stop that never completes is a failure, not a slow pass.

Expected additional observations:

- `sc.exe queryex ForceCraft` reports the new `PID` after a restart.
- `Get-Process forcecraft` has one process for the default service.
- `Get-NetTCPConnection -LocalPort 1666 -State Listen` shows local address
  `127.0.0.1` (not `0.0.0.0` by default) and an owning process ID that matches
  the service `PID`.
- `Test-NetConnection -ComputerName 127.0.0.1 -Port 1666` reports
  `TcpTestSucceeded : True`.

With the default loopback bind, a remote client must fail to connect. That is
the intended default. Reinstall with `-Bind 0.0.0.0 -OpenFirewall` only when a
remote client is part of the test; then repeat the TCP check from the client.

## 7. Protocol bootstrap

The service is a custom binary TCP protocol, not HTTP. Use the official client
(or `fcc`) on the same host for the loopback smoke:

```powershell
p4 -p 127.0.0.1:1666 -u admin info
p4 -p 127.0.0.1:1666 -u admin protect -o
```

Expected: `p4 info` names the user `admin` and the server address
`127.0.0.1:1666`; `p4 protect -o` contains a `super user admin * //...` rule
because the installer set `FORCECRAFT_SUPERUSER=admin`. If TLS was configured,
use `p4 -p ssl:127.0.0.1:1666 trust -y` first and then `ssl:` in both commands.

Set the super-user password before raising `security`:

```powershell
p4 -p 127.0.0.1:1666 -u admin passwd
p4 -p 127.0.0.1:1666 -u admin login
```

Expected: the password prompt appears twice without echo, and `login` returns
a ticket without an authentication error. This is a protocol bootstrap check;
it does not claim the Windows client is supported.

## 8. Log and event capture

A native service has no console. The server's startup line is written to
stderr:

```text
forcecraft: listening on 127.0.0.1:1666 (root C:\ProgramData\ForceCraft\data)
```

The Service Control Manager does not capture that line. Capture the system
events instead:

```powershell
$since = (Get-Date).AddMinutes(-15)
Get-WinEvent -FilterHashtable @{
    LogName = 'System'
    ProviderName = 'Service Control Manager'
    StartTime = $since
} | Where-Object { $_.Message -match 'ForceCraft' } |
    Format-List TimeCreated,Id,LevelDisplayName,Message
```

Example event IDs to look for (IDs can vary by Windows version, so read the
message rather than matching only the number):

- `7045` — a new service was installed;
- `7036` — the service entered the running or stopped state;
- `7000`, `7009`, `7011` — the service did not start or did not answer in time;
- `7034` — the service terminated unexpectedly.

Export the capture for the issue:

```powershell
Get-WinEvent -FilterHashtable @{
    LogName = 'System'
    ProviderName = 'Service Control Manager'
    StartTime = $since
} | Where-Object { $_.Message -match 'ForceCraft' } |
    Export-Csv .\forcecraft-service-events.csv -NoTypeInformation
```

To see the startup line, run the binary in an elevated console with the same
environment and stop it with Ctrl+C after it reports the listener:

```powershell
Get-Content 'C:\ProgramData\ForceCraft\config\forcecraft.env' |
    Where-Object { $_ -match '^\s*[^#].*=' } |
    ForEach-Object {
        $name, $value = $_ -split '=', 2
        Set-Item -Path "Env:$($name.Trim())" -Value $value
    }
& 'C:\Program Files\ForceCraft\forcecraft.exe'
```

Expected: the `forcecraft: listening on ...` line, with the configured bind,
port and root. A service that starts but never logs this line from the console
is not proven healthy.

There is no ForceCraft event-source registration and no built-in service log
file. Durable service logs need a wrapper that redirects stdout/stderr or an
external log collector. Record that gap rather than claiming the service logs
are complete.

## 9. Failure paths

Run these only on the disposable smoke host. Each is expected to fail closed
without leaving a half-installed service.

| Command | Expected result |
|---|---|
| `.\scripts\install-server-windows.ps1 -Purge` | Throws `-Purge is only valid with -Uninstall.` and changes nothing. |
| `.\scripts\install-server-windows.ps1 -SslCert C:\tmp\cert.pem` | Throws `-SslCert and -SslKey must be supplied together.` |
| `.\scripts\install-server-windows.ps1 -SslCert C:\missing.pem -SslKey C:\missing.key` | Throws `TLS certificate not found: C:\missing.pem`. |
| `.\scripts\install-server-windows.ps1` from a normal shell | Throws `Run this script from an elevated PowerShell window (Run as administrator).` |
| `.\scripts\install-server-windows.ps1 -Source C:\missing\forcecraft.exe` | Throws `forcecraft.exe not found; pass -Source with the release binary.` |
| Start with the configured port already occupied | `Start-Service` may throw, or the service may start and then stop; the installer prints the status table and throws `service ForceCraft is Stopped after start`. `Get-Service` is not `Running` and the system log has `7000`/`7009`/`7011`. Free the port, then `Restart-Service ForceCraft`. |

## 10. Change the paths, port or account

Reinstall with `-Force` to rebuild the environment file:

```powershell
.\scripts\install-server-windows.ps1 `
    -Source .\target\release\forcecraft.exe `
    -DataDir D:\ForceCraft\data `
    -ConfigDir D:\ForceCraft\config `
    -Port 1667 `
    -Force
```

Expected: new directories with restricted ACLs, an environment file and
registry value containing the new port and root, a recreated service, and the
old state directory left untouched. Verify with section 5b and
`Test-NetConnection -ComputerName 127.0.0.1 -Port 1667`.

Without `-Force`, an existing environment file is preserved. A request that
changes `-Bind`, `-Port` or `-DataDir` prints a warning naming the preserved
value, for example:

```text
WARNING: keeping existing FORCECRAFT_PORT=1666 in ...\forcecraft.env; requested '1777' is NOT applied without -Force
```

The firewall rule follows the port recorded in the preserved file, not the
rejected command-line value. Confirm with the port check above before assuming
the requested change took effect.

## 11. Uninstall

```powershell
.\scripts\install-server-windows.ps1 -Uninstall
```

Expected: the service is stopped and deleted, the firewall rule for the
recorded port is removed, `C:\Program Files\ForceCraft` is removed, and the data
and config directories are kept with the message `state kept in ...`.

Verify:

```powershell
Get-Service ForceCraft -ErrorAction SilentlyContinue
Get-NetFirewallRule -DisplayName 'ForceCraft (1666)' -ErrorAction SilentlyContinue
Test-Path 'C:\Program Files\ForceCraft'
Test-Path 'C:\ProgramData\ForceCraft\data'
```

Expected: no service, no firewall rule, `False` for the install directory, and
`True` for the kept data directory. The uninstall reads `FORCECRAFT_PORT` from
the environment file in the configured `-ConfigDir`; with the default config
path it removes the rule without repeating `-Port`. Repeat `-ServiceName`,
`-InstallDir`, `-DataDir` and `-ConfigDir` if they were changed at install time.

To remove state and configuration as well:

```powershell
.\scripts\install-server-windows.ps1 -Uninstall -Purge
```

Expected: the data and config directories are also removed. The parent
`C:\ProgramData\ForceCraft` may remain as an empty directory. Confirm the port
is no longer listening with `Get-NetTCPConnection -LocalPort 1666`.

## 12. Acceptance record

Attach these artifacts to the issue:

| Artifact | What it proves |
|---|---|
| `install-whatif.txt` | The dry run parsed, planned every action and changed nothing. |
| `install.txt` | The real install output, service table and `sc.exe qc`/`qfailure`. |
| `environment.txt` | The env file and `Environment` registry value agree. |
| `acl.txt` | Data/config/env/key ACLs and no inherited entries. |
| `start-stop.txt` | Status sequence, stop elapsed time, PID changes and listener. |
| `protocol.txt` | `p4 info`, `p4 protect -o` and login output. |
| `events.csv` | Service Control Manager events for install/start/stop. |
| `uninstall.txt` | Service, firewall rule, install directory and retained state. |
| `residual.txt` | Anything skipped, any failure, and the exact Windows build. |

A pass requires every expected result above. A skipped step is not a pass;
write `[PENDING] <reason>` in `residual.txt` and leave the issue open.

## 13. Off-Windows validation record (2026-12-06)

This is the only validation that exists in this tree. It was run on Linux, not
on Windows.

| Check | Command | Result |
|---|---|---|
| PowerShell parse | `[System.Management.Automation.Language.Parser]::ParseFile` on `scripts/install-server-windows.ps1` | 0 errors. |
| Service wiring | Read `Server/src/main.rs` (`--service`, `FORCECRAFT_SERVICE_NAME`) and `Server/Cargo.toml` (`windows-service` under `cfg(windows)`) | Present; the checklist's command line and service name match the source. |
| Fresh dry run | `install-server-windows.ps1 -WhatIf -Source <dummy>` with temporary `ProgramFiles`/`ProgramData` | All nine planned actions printed, summary printed, no files or service created. |
| Preserved-env warning | Same dry run with an existing `forcecraft.env` at port 1666 and `-Port 1777 -Bind 0.0.0.0` | Two warnings (bind and port) naming the preserved values; no write. |
| Firewall port source | Same dry run with fake `Get-NetFirewallRule`/`New-NetFirewallRule` under `-WhatIf` | The rule name/port followed the preserved 1666, not the rejected 1777. |
| Uninstall rule lookup | `-WhatIf -Uninstall` with fake `Get-Service`/`Get-NetFirewallRule`, env port 1666 then 1777 | Queried `ForceCraft (1666)` then `ForceCraft (1777)`; no removal under `-WhatIf`. |
| Windows cross-compile | `cargo check -p forcecraft --target x86_64-pc-windows-gnu` | **Blocked:** no `x86_64-w64-mingw32-gcc`; `libsqlite3-sys` build script stopped before the crate graph was checked. This is a host toolchain gap, not a source error. |
| Prose check | `./scripts/check-original-prose.sh` | Pass (see the PR/issue evidence). |
| Relative links | Link scan over this page and the changed pages | Pass (see the PR/issue evidence). |
| Shell syntax | `bash -n` on changed shell files | No shell files changed. |

Not validated: `sc.exe`, the Service Control Manager, Windows ACLs, the
registry, Windows Firewall, the service dispatcher, a native Windows build and
link, the `p4` handshake from a Windows service, reboot persistence and
uninstall cleanup. All of those remain `[PENDING]` until a Windows operator
runs sections 3–11 and attaches the artifacts.

## 14. Related documents

- [`../Server/INSTALLATION_INSTRUCTIONS.md`](../Server/INSTALLATION_INSTRUCTIONS.md)
  — the installation guide, including the Windows status and manual steps.
- [`os-integration.md`](os-integration.md) — platform support, file
  associations and single-instance behaviour.
- [`CROSS_MACHINE_TEST.md`](CROSS_MACHINE_TEST.md) — the bare-metal server and
  client acceptance path.
- [`../scripts/install-server-windows.ps1`](../scripts/install-server-windows.ps1)
  and [`../scripts/install-server-windows.cmd`](../scripts/install-server-windows.cmd)
  — the installer and its elevated-prompt wrapper.
