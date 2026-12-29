# Bare-metal cross-machine test

This is the acceptance path for a real server and a separate client machine.
It uses plain TCP first so DNS, TLS and proxies cannot hide basic problems.

## 1. Server host

Build or unpack the release, then install the service.

Linux:

```sh
cargo build --release -p forcecraft
sudo scripts/install-server-linux.sh \
  --bind 0.0.0.0 \
  --superuser admin \
  --open-firewall \
  --data-dir /srv/forcecraft \
  --port 1666
```

`--data-dir` and `--port` are optional; omit them for the defaults
`/var/lib/forcecraft` and `1666`. Use a distinct data dir and port when several
servers share a host (for example a container series). `--config-dir` likewise
defaults to `/etc/forcecraft`.

On Windows the server (`forcecraft.exe`), CLI client (`fcc.exe`) and native
service installer are published in the flat
`forcecraft-windows-x86_64.zip` release archive; the packaged archive's
install/start/stop/protocol/uninstall path is live-smoke tested from its
unpacked files on `windows-latest`. The checksum is published without a
detached signature, and there is no Windows GUI or desktop association. Run the
following in an elevated PowerShell after unpacking the archive (the installer
defaults `-Source` to `forcecraft.exe` beside the script):

```powershell
Expand-Archive .\forcecraft-windows-x86_64.zip -DestinationPath .\forcecraft-windows
cd .\forcecraft-windows
.\install-server-windows.ps1 -Bind 0.0.0.0 -SuperUser admin -OpenFirewall
```

From a source checkout, build and point the script at the built binaries
instead:

```powershell
cargo build --release -p forcecraft -p forcecraft-client
.\scripts\install-server-windows.ps1 -Source .\target\release\forcecraft.exe `
    -Bind 0.0.0.0 -SuperUser admin -OpenFirewall
```

The full service checklist, including expected results, the live CI validation
record and remaining unverified operator paths, is in the archive as
`WINDOWS-SERVICE-SMOKE.md` and in the repository as
[`docs/windows-service-smoke.md`](windows-service-smoke.md).

Verify the service and make a note of the server address:

```sh
systemctl status forcecraft --no-pager
journalctl -u forcecraft -n 50 --no-pager
```

or on Windows:

```powershell
Get-Service ForceCraft
```

The default state root and environment are documented in
[`Server/INSTALLATION_INSTRUCTIONS.md`](../Server/INSTALLATION_INSTRUCTIONS.md).
The default depot named `depot` is created by the server on first use.

## 2. First client machine

The Linux release archive `forcecraft-linux-x86_64.tar.gz` contains the server,
proxy, broker, fcc and `forcecraft-gui`, plus the installer and installation
guide. The Windows release archive `forcecraft-windows-x86_64.zip` contains the
server (`forcecraft.exe`), CLI client (`fcc.exe`) and service installer for a
Windows server host; it has no GUI. Unpack the archive for the host and use
its flat binaries. To build the desktop client from source instead (the
desktop GUI is supported only on Linux; a Windows GUI source build is not
supported, while the Windows server and CLI client archive is published and
validated in CI):

```sh
cargo build --release -p forcecraft-gui
```

Start the client and open **Connection > Open Connection...**:

| Field | Example |
|---|---|
| Server | `SERVER-HOST:1666` (or `ssl:SERVER-HOST:1666` with TLS) |
| User | `admin` |
| Workspace | `admin-ws` |
| Password | leave empty for the initial `security=0` bootstrap |

Click **OK**. If the workspace does not exist, use **Connection > New
Workspace...**, enter `admin-ws`, the local root (`/home/admin/admin-ws`) and
the `//depot/...` mapping, then save the workspace.

Populate the depot:

1. Create a local file under the workspace root.
2. Select it in the workspace tree, right-click, and choose **Mark for Add...**
   (new files are never added with Check Out).
3. Open **Pending**. Create a numbered changelist with **New Pending
   Changelist...** (or Ctrl+N), give it a description, and **Save**.
4. Right-click the **default** changelist and choose **Move All Files to
   Another Changelist...**, select the numbered changelist, and **Move**.
   The default changelist cannot be submitted.
5. Select the numbered changelist and use **Submit...** with a description.
6. Open **Files** and confirm the new revision appears.
7. Select the file and use **Get Latest Revision** to verify a round trip.

Action semantics: **Check Out** is for files that already exist in the depot
and have revisions; **Mark for Add** is only for untracked files not in the
depot; **Mark for Delete** is only for tracked depot files.

## 3. Second client machine

Connect to the same server with a different identity:

| Field | Example |
|---|---|
| Server | `SERVER-HOST:1666` |
| User | `alice` |
| Workspace | `alice-ws` |
| Workspace root | `/home/alice/alice-ws` or `C:\work\alice-ws` |

Create the workspace if needed, then use **Files** and **Get Latest Revision**
to sync the depot. Add and submit a second file. Both machines should now see
each other's submitted revisions.

Use a **different workspace name** on every machine. Workspace names are global
on the server and the `have` list belongs to the workspace, so reusing the first
machine's name makes sync report `file(s) up-to-date` on the second machine
without transferring anything (and the stored root points at the first machine).
The same applies to two workspaces on one host: give each its own name and root.

## 4. Reset the first super user and security

This test deliberately starts at `security=0`, which lets clients claim a user
name. Before using the server for anything real:

```sh
p4 -p SERVER-HOST:1666 -u admin passwd
p4 -p SERVER-HOST:1666 -u admin login
```

Then raise security through `p4 configure set security=2` (or the GUI's client
core command path) and confirm an unauthenticated user is refused. See the
installation guide for TLS, reverse proxies and user creation.

## 5. Expected result

- The server service starts automatically and survives a reboot.
- Two separate client workspaces can connect to the same depot.
- Add, submit, timestamped history, and forced sync work from both machines.
- The GUI shows only real server data; no sample workspace or depot rows.

## Troubleshooting

- Connection refused: confirm the service is running, the configured bind
  address is `0.0.0.0` or the server's LAN address, and the TCP port is allowed
  through the host firewall.
- Workspace root errors: use an absolute path that exists and is writable by
  the user running the GUI.
- TLS trust: use **Connection > Trust** once for a self-signed certificate, or
  run `p4 -p ssl:SERVER-HOST:1666 trust -y` from the official client.
