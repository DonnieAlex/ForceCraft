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
  --open-firewall
```

Windows (from a source checkout, elevated PowerShell; Windows release archives
are not published):

```powershell
cargo build --release -p forcecraft
.\scripts\install-server-windows.ps1 -Bind 0.0.0.0 -SuperUser admin -OpenFirewall
```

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

Use `forcecraft-gui-linux-x86_64.tar.gz` from the Linux release artifacts, or
build the desktop client from source (required on Windows):

```sh
cargo build --release -p forcecraft-gui
```

Start the client and open **Connection > Open Connection**:

| Field | Example |
|---|---|
| Server | `SERVER-HOST:1666` (or `ssl:SERVER-HOST:1666` with TLS) |
| User | `admin` |
| Workspace | `admin-ws` |
| Workspace root | `/home/admin/admin-ws` or `C:\work\admin-ws` |
| Password | leave empty for the initial `security=0` bootstrap |

Click **OK**. If the workspace does not exist, use **Connection > New
Workspace...**, enter `admin-ws` and the local root, then click **Create**.

Populate the depot:

1. Create a local file under the workspace root.
2. Use **Add** on the toolbar, enter the file path, and confirm.
3. Open **Pending**, select the default changelist, and use **Submit** with a
   description.
4. Open **Files** and confirm the new revision appears.
5. Select the file and use **Get Latest** to verify a round trip.

## 3. Second client machine

Connect to the same server with a different identity:

| Field | Example |
|---|---|
| Server | `SERVER-HOST:1666` |
| User | `alice` |
| Workspace | `alice-ws` |
| Workspace root | `/home/alice/alice-ws` or `C:\work\alice-ws` |

Create the workspace if needed, then use **Files** and **Get Latest** to sync
the depot. Add and submit a second file. Both machines should now see each
other's submitted revisions.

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
