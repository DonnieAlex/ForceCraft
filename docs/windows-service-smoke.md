# Windows service install smoke checklist

Status: **The flat 17-entry Windows x86_64 release archive
`forcecraft-windows-x86_64.zip` is published beside the Linux tarball with the
same five release executables, SBOM and notice set, PE-checked and
string-scanned. Its `forcecraft.exe`/`fcc.exe` service path and the per-user
`install-user-windows.ps1` install/uninstall path are live-smoke tested from
the unpacked archive on `windows-latest` in CI. The archive checksum is
published without a detached signature. Windows desktop association and the
single-instance listener remain unsupported, and the runtime behaviour of the
proxy, broker and GUI executables on Windows is not live-smoke tested.** Linux x86_64 remains the
supported deployment target and the only archive with Linux desktop
registration. This page records the repeatable checklist and
separates what the live runs verified from what remains open.

In the release archive the files are flat at the root: `forcecraft.exe`,
`forcecraft-proxy.exe`, `forcecraft-broker.exe`, `fcc.exe`,
`forcecraft-gui.exe`, `install-server-windows.ps1`,
`install-user-windows.ps1`,
`INSTALLATION_INSTRUCTIONS.md`, this checklist as `WINDOWS-SERVICE-SMOKE.md`,
the SBOM and the notice set (17 entries). Paths such as
`scripts/...`, `target\release\...` and `docs/...` in this page describe a
source checkout; the archive contains the matching flat files. The installer
defaults `-Source` to `forcecraft.exe` beside the script.

The source-checkout live Windows smoke is in section 14: GitHub Actions
`windows-latest` run 52569376538, job `windows-smoke`, success. It ran
`scripts/tests/test-windows-service-smoke.ps1` after building release
`forcecraft.exe` and `fcc.exe`. The same script accepts `-ServerExe`,
`-ClientExe` and `-InstallerPath` (or `FORCECRAFT_WINDOWS_SERVER_EXE`,
`FORCECRAFT_WINDOWS_CLIENT_EXE` and `FORCECRAFT_WINDOWS_INSTALLER_PATH`) so the
Windows CI packaging workflow extracts `forcecraft-windows-x86_64.zip` and runs
the full smoke against the packaged files. The off-Windows validation record in
section 13 is kept as history; it ran on Linux with PowerShell 7.4.6 and could
not touch the Service Control Manager, ACLs, the registry, the firewall or the
service dispatcher.

macOS is not supported: there is no build, package, installer or service
integration. Do not use this checklist there.

## 1. What the script actually does

`install-server-windows.ps1` is the Windows service installer shipped in the
flat `forcecraft-windows-x86_64.zip` archive; in a source checkout it lives at
`scripts/install-server-windows.ps1`. On an elevated Windows host it:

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
| Host | Windows 10/11 or Windows Server 2019 or newer, x86_64. The packaged archive and source-checkout smoke are CI-tested on the `windows-latest` image (Windows NT 10.0.26100.0). |
| Shell | Windows PowerShell 5.1 or PowerShell 7, elevated for a real install. `-WhatIf` does not require elevation. CI runs the smoke under PowerShell 7.6.11. |
| Build | Release archive: none, unpack `forcecraft-windows-x86_64.zip`. Source checkout: Rust toolchain with the Windows MSVC target and `cargo build --release -p forcecraft -p forcecraft-client -p forcecraft-gui`; CI uses the stable toolchain. |
| Binary | Archive: `forcecraft.exe` and `fcc.exe` at the unpacked root, or another server path passed with `-Source`. Source checkout: `target\release\forcecraft.exe` and `target\release\fcc.exe`. |
| Client | The packaged `fcc.exe` (CI-verified) or a compatibility client for the protocol check. `forcecraft-gui.exe` ships for binary parity but its Windows runtime is not live-smoke tested. |
| Network | Loopback is enough for the service smoke. A remote-client check needs a non-loopback bind and a firewall rule. |
| Optional | A TLS certificate and key if the service should terminate TLS. |

Do not run the real install on a host that already owns a production state
directory or a service named `ForceCraft`.

## 3. Build and syntax check

Release archive route: fetch `forcecraft-windows-x86_64.zip` and its `.sha256`
file, verify the checksum as described in
`INSTALLATION_INSTRUCTIONS.md`, then unpack it to a fresh directory:

```powershell
Expand-Archive .\forcecraft-windows-x86_64.zip -DestinationPath .\forcecraft-windows
Set-Location .\forcecraft-windows
Get-ChildItem | Select-Object Name,Length
```

Expected: the flat archive contains `forcecraft.exe`, `forcecraft-proxy.exe`,
`forcecraft-broker.exe`, `fcc.exe`, `forcecraft-gui.exe`,
`install-server-windows.ps1`, `install-user-windows.ps1`,
`INSTALLATION_INSTRUCTIONS.md`, `WINDOWS-SERVICE-SMOKE.md`,
`forcecraft-sbom.cdx.json` and the notice files (17 entries). All five
executables are release-built x86_64 PE binaries; the archive has no
subdirectories, desktop association, image, icon or registry fragment.

The service smoke below uses only `forcecraft.exe` and `fcc.exe`; the proxy,
broker and GUI executables are PE-checked and string-scanned in CI, but their
runtime behaviour on Windows is not live-smoke tested.

Source checkout route, from the repository root in a normal PowerShell window:

```powershell
cargo build --release -p forcecraft -p forcecraft-client -p forcecraft-gui
Get-Item .\target\release\forcecraft.exe, .\target\release\forcecraft-proxy.exe, `
    .\target\release\forcecraft-broker.exe, .\target\release\fcc.exe, `
    .\target\release\forcecraft-gui.exe | Select-Object FullName,Length,LastWriteTime
```

Expected: the build finishes and `Get-Item` shows non-zero `Length` values for
all five `target\release\*.exe` executables. A missing file stops the smoke
here. The committed script
`scripts/tests/test-windows-service-smoke.ps1` runs these checks together with
the rest of sections 3-11 (see section 14).

Parse the installer without running it (archive path shown; in a source
checkout use `.\scripts\install-server-windows.ps1`):

```powershell
$tokens = $null
$errors = $null
[System.Management.Automation.Language.Parser]::ParseFile(
    (Resolve-Path .\install-server-windows.ps1),
    [ref]$tokens,
    [ref]$errors) | Out-Null
$errors
```

Expected: no output from `$errors` (an empty array). Any parser error is a
failure; record it with the exact line and message.

## 4. Dry run (`-WhatIf`)

From the unpacked release archive (`-Source` defaults to `forcecraft.exe`
beside the script):

```powershell
.\install-server-windows.ps1 -WhatIf
```

In a source checkout use `.\scripts\install-server-windows.ps1 -WhatIf
-Source .\target\release\forcecraft.exe`; the published lines then name the
source binary path.

Expected: the three status lines

```text
install-server-windows: source=...\forcecraft.exe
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

Open an elevated PowerShell in the unpacked archive directory and run:

```powershell
.\install-server-windows.ps1 `
    -Bind 127.0.0.1 `
    -SuperUser admin
```

In a source checkout run `.\scripts\install-server-windows.ps1` and pass
`-Source .\target\release\forcecraft.exe`. The live CI runs used the same
options with `-Port 1666 -OpenFirewall` added.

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

The service is a custom binary TCP protocol, not HTTP. Use the release
`fcc.exe` from the unpacked archive (or `target\release\fcc.exe` in a source
checkout, or a compatibility client) on the same host for the loopback smoke:

```powershell
.\fcc.exe -p 127.0.0.1:1666 -u admin info
.\fcc.exe -p 127.0.0.1:1666 -u admin protect -o
```

Expected: `info` names the user `admin`, the server address `127.0.0.1:1666`
and the server root `C:\ProgramData\ForceCraft\data`; `protect -o` exits 0 and
prints the protections specification. A fresh server keeps the protections
table empty; `admin` is a super user because the installer sets
`FORCECRAFT_SUPERUSER=admin` in the service environment, so do not expect a
seeded `super user admin * //...` rule line. The `protect` command is
super-user-only, so a successful specification is the super-user check. If TLS
was configured, trust the endpoint first and use `ssl:` in both commands.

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

In the unpacked archive the installer is `.\install-server-windows.ps1`; in a
source checkout use `.\scripts\install-server-windows.ps1`.

| Command | Expected result |
|---|---|
| `.\install-server-windows.ps1 -Purge` | Throws `-Purge is only valid with -Uninstall.` and changes nothing. |
| `.\install-server-windows.ps1 -SslCert C:\tmp\cert.pem` | Throws `-SslCert and -SslKey must be supplied together.` |
| `.\install-server-windows.ps1 -SslCert C:\missing.pem -SslKey C:\missing.key` | Throws `TLS certificate not found: C:\missing.pem`. |
| `.\install-server-windows.ps1` from a normal shell | Throws `Run this script from an elevated PowerShell window (Run as administrator).` |
| `.\install-server-windows.ps1 -Source C:\missing\forcecraft.exe` | Throws `forcecraft.exe not found; pass -Source with the release binary.` |
| Start with the configured port already occupied | `Start-Service` may throw, or the service may start and then stop; the installer prints the status table and throws `service ForceCraft is Stopped after start`. `Get-Service` is not `Running` and the system log has `7000`/`7009`/`7011`. Free the port, then `Restart-Service ForceCraft`. |

## 10. Change the paths, port or account

Reinstall with `-Force` to rebuild the environment file (use
`.\scripts\install-server-windows.ps1` and add
`-Source .\target\release\forcecraft.exe` in a source checkout):

```powershell
.\install-server-windows.ps1 `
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
.\install-server-windows.ps1 -Uninstall
```

Expected: the service is stopped and deleted, the firewall rule for the
recorded port is removed, `C:\Program Files\ForceCraft` is removed, and the
environment file, data and configuration directories are removed with the
message `removed server state and configuration`. Plain `-Uninstall` now undoes
the whole install by default.

Verify:

```powershell
Get-Service ForceCraft -ErrorAction SilentlyContinue
Get-NetFirewallRule -DisplayName 'ForceCraft (1666)' -ErrorAction SilentlyContinue
Test-Path 'C:\Program Files\ForceCraft'
Test-Path 'C:\ProgramData\ForceCraft\data'
Test-Path 'C:\ProgramData\ForceCraft\config\forcecraft.env'
```

Expected: no service, no firewall rule, and `False` for the install directory,
data directory and environment file. The uninstall reads `FORCECRAFT_PORT` from
the environment file in the configured `-ConfigDir`; with the default config
path it removes the rule without repeating `-Port`. Repeat `-ServiceName`,
`-InstallDir`, `-DataDir` and `-ConfigDir` if they were changed at install time.

To retain data and configuration, pass `-KeepState`:

```powershell
.\install-server-windows.ps1 -Uninstall -KeepState
```

Expected: the service, firewall rule and install directory are removed, while
the data/config directories and environment file stay with the message
`state kept in ...`. `-Purge` is accepted with `-Uninstall` for compatibility
and is redundant with the default full cleanup. Confirm the port is no longer
listening with `Get-NetTCPConnection -LocalPort 1666`.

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

This was the only validation before the live CI run on 2026-12-29. It was run
on Linux, not on Windows, and is kept as the off-Windows record.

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

Not validated at that time: `sc.exe`, the Service Control Manager, Windows
ACLs, the registry, Windows Firewall, the service dispatcher, a native Windows
build and link, the protocol handshake from a Windows service, reboot
persistence and uninstall cleanup. Section 14 now records the live CI pass for
the default LocalSystem loopback path; the remaining operator paths stay open.

## 14. Live CI validation record (2026-12-29)

The first live Windows run is GitHub Actions workflow `Windows smoke`
(`.github/workflows/windows.yaml`):

| Item | Value |
|---|---|
| Run | [52569376538](https://github.com/DonnieAlex/ForceCraft/actions/runs/52569376538), event `pull_request`, PR #722, branch `issue/235-windows-support` |
| Tested code commit | `60aed71694aa8cdab65694373176356ba272f225` (functional slice; docs/evidence commit follows on the same branch) |
| Job | `windows-smoke` (162657128488), runner `windows-latest` / `GitHub Actions 1000002636`, host Windows NT 10.0.26100.0, PowerShell 7.6.11 |
| Result | **success**; all steps green |
| Build step | `cargo build --release -p forcecraft -p forcecraft-client`, `CARGO_BUILD_JOBS=4`; `Finished release profile [optimized] target(s) in 15m 13s` |
| Smoke step | `./scripts/tests/test-windows-service-smoke.ps1`, 21 seconds, `RESULT: PASS` |

An earlier run 52566199416 on commit `e8bdf94` built the release binaries but
the smoke script failed before its checks on a StrictMode `.Count` access to an
empty listener query; commit `60aed71` wrapped the listener calls in `@(...)`
and the rerun passed. The script and installer outputs are recorded in EV-010
records 1734-1738.

The release-archive validation in the same workflow builds all five release
binaries, generates the notices and SBOM, runs
`scripts/package-release-windows.ps1`, verifies the 17-entry zip with
`scripts/check-release-windows-zip.ps1` and its test script, scans all five
`.exe` files, extracts `forcecraft-windows-x86_64.zip` to a temporary directory
and runs `scripts/tests/test-windows-service-smoke.ps1` with `-ServerExe`,
`-ClientExe` and `-InstallerPath` pointing at the unpacked archive, followed by
`scripts/tests/test-user-installer-windows.ps1` against
`install-user-windows.ps1`. EV-010 records 1739-1743 hold the earlier archive
layout, workflow, live transcript, local checks and summary; records 1750-1754
cover binary/package parity and the user installer. The archive and its
checksum are checksum-only; no detached signature is published for the Windows
archive.

### Verified live in the baseline archive run (before complete-cleanup default)

- release build of all five `.exe` binaries, PE x86_64 checks and string scans
  for all five;
- installer parser 0 errors;
- fresh `-WhatIf -OpenFirewall` planned all ten actions including
  `Allow TCP port 1666` on `ForceCraft (1666)`, printed the summary, and left
  no install/data/config directory, service, service registry key or firewall
  rule;
- elevated install with default LocalSystem, `-Bind 127.0.0.1`, `-Port 1666`,
  `-SuperUser admin`, `-OpenFirewall`, using `target\release\forcecraft.exe`;
  service Running, install layout and firewall rule present;
- `sc.exe qc`: own-process type, auto start, binary path
  `"C:\Program Files\ForceCraft\forcecraft.exe" --service`, display name,
  LocalSystem; `sc.exe qfailure`: reset period 86400 and three 5000 ms restart
  actions; `sc.exe queryex`: RUNNING, exit code 0, PID 7480;
- `forcecraft.env` and registry `Environment` match exactly for port, bind,
  root, super user and service name;
- data, config and `forcecraft.env` ACLs contain only SYSTEM and
  Administrators FullControl with no inherited entries;
- listener `127.0.0.1:1666` owned by the service PID, TCP connect succeeds,
  `metadata.db` created under the configured root;
- `fcc info` reports admin/`127.0.0.1:1666`/`C:\ProgramData\ForceCraft\data`;
  `fcc protect -o` exits 0 with the protections specification (empty table on
  the fresh server; admin is super through `FORCECRAFT_SUPERUSER`);
- stop/start changes the PID from 7480 to 4676 in 0.28 s, the port stops
  listening while stopped, the listener follows the new PID and `fcc info`
  still succeeds;
- plain `-Uninstall` removes service, registry key, install directory and
  firewall rule, keeps data/config/env and prints `state kept in ...`;
  `-Uninstall -Purge` removes data and config;
- `-Purge` without `-Uninstall` and a missing `-Source` fail closed with the
  expected messages and no directories; the `finally` cleanup left no service,
  rule or directories.

### Verified live in the parity run (2026-12-29)

Windows run 52619327276 on commit `0bc362e70933` in
`.github/workflows/windows.yaml` built all five `.exe` binaries, packaged the
then-current 17-entry archive (17 flat entries after consolidation), passed the
62-case archive test suite, the read-only gate,
the checksum check and the five-binary string scan, and ran both packed
installer smokes:

- `scripts/tests/test-windows-service-smoke.ps1`: RESULT PASS (including
  `-Uninstall -KeepState` retaining data/config/env, plain `-Uninstall`
  removing service, firewall rule, install dir, env file, data and config,
  and `-Uninstall -Purge` compatibility).
- `scripts/tests/test-user-installer-windows.ps1`: 56 passed, 0 failed
  (`-WhatIf`, default install, single user Path entry with `REG_EXPAND_SZ`,
  Start Menu shortcut and icon, default uninstall, `-NoGui`/`-NoCli` scoped
  paths, and fail-closed path guards).

See EV-010 records 1750-1754 for the design, live transcript, local checks
and summary.

### Still missing or not exercised

- **Signing and platform scope:** the Windows archive checksum is published
  without a detached signature; signing covers only the Linux tarball and
  source archive checksum files. The Windows installer is not in the Linux
  tarball. All five Windows binaries are release-built, PE-checked and
  string-scanned for binary/package parity with the Linux archive.
- **GUI and desktop integration:** `forcecraft-gui.exe` ships for binary
  parity, but Windows desktop association, a registry fragment and a
  single-instance listener remain unsupported, and the proxy, broker and GUI
  runtime behaviour on Windows is not live-smoke tested.
- **Operator paths not in the CI smoke:** custom service accounts, TLS
  certificate/key installation, non-loopback bind with remote firewall
  reachability, starting with an occupied port, durable service log capture,
  and reboot persistence. Use sections 2-11 on a disposable host to check
  those.
- **Version label:** the server still prints
  `ForceCraft/LINUX26X86_64/0.2.0` in `info` on Windows; not changed here.

## 15. Related documents

In the release archive, `INSTALLATION_INSTRUCTIONS.md`,
`install-server-windows.ps1` and `install-user-windows.ps1` are the flat
files beside this checklist; the links below point at the same material in the
source repository.

- [`../Server/INSTALLATION_INSTRUCTIONS.md`](../Server/INSTALLATION_INSTRUCTIONS.md)
  — the installation guide, including the Windows status and manual steps.
- [`os-integration.md`](os-integration.md) — platform support, file
  associations and single-instance behaviour.
- [`CROSS_MACHINE_TEST.md`](CROSS_MACHINE_TEST.md) — the bare-metal server and
  client acceptance path.
- [`../scripts/install-server-windows.ps1`](../scripts/install-server-windows.ps1)
  and [`../scripts/install-user-windows.ps1`](../scripts/install-user-windows.ps1)
  — the two Windows installers (server and clients).
