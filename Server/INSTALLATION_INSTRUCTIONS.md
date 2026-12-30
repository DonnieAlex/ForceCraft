# ForceCraft Installation & First-Run Guide

This guide takes a clean server host to a ForceCraft server that is:

- running under systemd on Linux, the supported deployment target,
- protected by TLS,
- administered by an explicit super user,
- populated with real users/groups and an access-control table,
- ready to sit behind a TCP/SNI reverse proxy for Internet access.

### Supported platforms

| Target | Status |
|---|---|
| Linux x86_64 | **Supported.** The primary deployment target; `forcecraft-linux-x86_64.tar.gz` (16 flat entries) is the only release archive with the desktop GUI and Linux desktop registration. |
| Windows x86_64 | **Release archive with five PE binaries.** The flat 16-entry `forcecraft-windows-x86_64.zip` is published beside the Linux tarball with `forcecraft.exe`, `forcecraft-proxy.exe`, `forcecraft-broker.exe`, `fcc.exe`, `forcecraft-gui.exe`, the two Windows installers `install-server-windows.ps1` and `install-user-windows.ps1`, `INSTALLATION_INSTRUCTIONS.md`, `WINDOWS-SERVICE-SMOKE.md`, the SBOM and notice set. All five binaries are release-built, PE-checked and string-scanned; only the `forcecraft.exe`/`fcc.exe` service path and the `install-user-windows.ps1` user install/uninstall path are live-smoke tested from the unpacked files in GitHub Actions on `windows-latest`, and the checksum is published without a detached signature. Windows desktop association and the single-instance listener remain unsupported, and the proxy, broker and GUI runtime behaviour on Windows is not live-smoke tested. |
| macOS | **Not supported.** There is no build, package, installer or service integration. See [decision 0007](../docs/decisions/0007-macos-support.md). |

The Windows release archive is flat: every file sits at the archive root beside
`INSTALLATION_INSTRUCTIONS.md`; the service checklist is named
`WINDOWS-SERVICE-SMOKE.md`. In this guide, repository paths such as
`docs/...`, `scripts/...` and `target\release\...` describe a source checkout;
the archive contains the matching flat files listed above.

The desktop client follows the same boundary. Its launch paths, per-user Linux
desktop registration, Open With and single-instance behaviour are documented in
[`docs/os-integration.md`](../docs/os-integration.md). The server installer
remains server-only and does not write a desktop entry.

## Automated installation

The release ships two installer scripts per platform: `install-server-linux.sh`
and `install-client-linux.sh` in `forcecraft-linux-x86_64.tar.gz`, and
`install-server-windows.ps1` and `install-user-windows.ps1` in
`forcecraft-windows-x86_64.zip`. The former elevated-prompt wrapper and the
separate Linux desktop registration helper have been removed; their behaviour
lives in the consolidated server and client installers. The Linux
installer creates the service account, directories, environment file and
autostart service. Both installers support a dry-run mode that changes
nothing. The Linux tarball includes the server, proxy, broker, client and
desktop GUI; the Windows archive ships the same five executables as
Windows x86_64 PE binaries, plus the installer, installation guide, service
checklist, SBOM and notice set. All five Windows binaries are release-built,
PE-checked and string-scanned, but only the server/CLI service path is
live-smoke tested on Windows; desktop association and the single-instance
listener remain unsupported. Build from source with
`cargo build --release -p forcecraft -p forcecraft-client -p forcecraft-gui`
for all five Windows executables.

### Verify the release download

Every published Linux tarball and Windows archive has a SHA-256 checksum file
beside it. Download the archive and its checksum into the same directory and
check the archive before unpacking:

```sh
sha256sum -c forcecraft-linux-x86_64.tar.gz.sha256
sha256sum -c forcecraft-windows-x86_64.zip.sha256
```

An `OK` line means the bytes match the published digest. On Windows without
`sha256sum`, compare the published digest with:

```powershell
Get-FileHash .\forcecraft-windows-x86_64.zip -Algorithm SHA256
```

If the release also publishes `forcecraft-linux-x86_64.tar.gz.sha256.asc`,
verify it and compare the key fingerprint with the value in the release notes:

```sh
gpg --verify forcecraft-linux-x86_64.tar.gz.sha256.asc \
  forcecraft-linux-x86_64.tar.gz.sha256
```

The Windows checksum file is published without a detached signature
(checksum-only) until signing coverage is extended to it. Do not unpack or
install an archive whose checksum fails. The release checklist in
[`docs/release-clean-room.md`](../docs/release-clean-room.md) explains the
optional signing and key handling. The full procedure for obtaining the public
key, checking a fingerprint across a key rotation and re-verifying an older
release is in
[`docs/release-signing.md`](../docs/release-signing.md).

Linux (from a checkout; a release tarball puts the script at the archive root):

```sh
sudo scripts/install-server-linux.sh --bind 0.0.0.0 --superuser admin --open-firewall
# custom state directory and port (defaults: /var/lib/forcecraft and 1666):
sudo scripts/install-server-linux.sh --bind 0.0.0.0 --superuser admin \
  --data-dir /srv/forcecraft --port 1666
# or preview only:
scripts/install-server-linux.sh --dry-run --bind 0.0.0.0
```

`--data-dir`, `--config-dir` and `--port` are optional. The values are written
to the environment file on the first install and preserved on reinstall; pass
`--force` to rewrite that file. A reinstall that requests a different bind,
port or data dir prints a warning naming the preserved value, because without
`--force` the request is not applied. Use distinct values when several servers
share one host.

`--open-firewall` adds the TCP port through firewalld or ufw when available.
Omit it if another firewall manager owns the host.

Windows (release archive or source checkout; use an elevated PowerShell). From
`forcecraft-windows-x86_64.zip`, unpack the flat archive and run the installer
from that directory; `-Source` defaults to `forcecraft.exe` beside the script:

```powershell
Expand-Archive .\forcecraft-windows-x86_64.zip -DestinationPath .\forcecraft-windows
cd .\forcecraft-windows
.\install-server-windows.ps1 -WhatIf
.\install-server-windows.ps1 -Bind 0.0.0.0 -SuperUser admin -OpenFirewall
```

From a source checkout, build the binaries and pass the server binary
explicitly:

```powershell
cargo build --release -p forcecraft -p forcecraft-client
.\scripts\install-server-windows.ps1 -Source .\target\release\forcecraft.exe -WhatIf
.\scripts\install-server-windows.ps1 -Source .\target\release\forcecraft.exe `
    -Bind 0.0.0.0 -SuperUser admin -OpenFirewall
```

`install-server-windows.ps1` is the single Windows server installer; run it
from an elevated PowerShell prompt (`-WhatIf` previews every action).

The Linux installer writes `/etc/systemd/system/forcecraft.service`; the
Windows installer creates a native service named `ForceCraft`. Both default to
binding `127.0.0.1` so a TCP/SNI reverse proxy can be the only public listener.
Use `0.0.0.0` only when the server is intentionally exposed.

The manual steps below remain the reference for every option and for hosts
where you prefer to install the unit/service by hand.

> **Important:** the `p4` protocol is a custom binary TCP protocol, **not HTTP**.
> A normal HTTP virtual-host reverse proxy will not work. Use a **Layer-4 TCP**
> proxy (HAProxy `mode tcp`, nginx `stream { ... }`, or equivalent), either
> passing TLS through or terminating TLS at the proxy. The end-to-end guide is
> [`docs/tls-reverse-proxy.md`](../docs/tls-reverse-proxy.md).

---

## 1. Requirements

| Component | Notes |
|---|---|
| Linux | x86_64, supported target. CI builds and tests in a Rocky Linux 9 container; the released tarball targets Rocky 9 / glibc 2.34 or newer. |
| Windows | x86_64. The flat 16-entry `forcecraft-windows-x86_64.zip` release archive ships the server, proxy, broker, CLI client and desktop client as Windows x86_64 PE executables, plus the two Windows installers `install-server-windows.ps1` and `install-user-windows.ps1`, installation guide, service checklist, SBOM and notice set. All five binaries are release-built, PE-checked and string-scanned; the packaged `forcecraft.exe`/`fcc.exe` service install/start/stop/protocol/uninstall path is live-smoke tested from the unpacked archive on `windows-latest`, and the checksum is checksum-only. Windows desktop association and the single-instance listener remain unsupported, and the proxy, broker and GUI runtime behaviour on Windows is not live-smoke tested. |
| macOS | Not supported: no build, package, installer or service integration ([decision 0007](../docs/decisions/0007-macos-support.md)). |
| Rust toolchain | Only when building from source (`cargo`, `rustc`). |
| Official `p4` client | Needed on the admin workstation for every administrative command. |
| OpenSSL | To create certificates or inspect them. |
| Git | Required only for graph-depot repositories. |
| DNS name | e.g. `p4.example.com`; must match the TLS certificate. |

Build prerequisites on Debian/Ubuntu:

```sh
sudo apt-get update
sudo apt-get install -y build-essential pkg-config perl git openssl curl ca-certificates
```

On Rocky/Alma/RHEL:

```sh
sudo dnf groupinstall -y "Development Tools"
sudo dnf install -y perl git openssl curl ca-certificates
```

Install Rust if needed:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
```

---

## 2. Build and install the binary

```sh
git clone https://github.com/DonnieAlex/ForceCraft.git
cd ForceCraft
cargo build --release -p forcecraft
./target/release/forcecraft --help 2>/dev/null || true
```

Install the binary and create the service account/directories:

```sh
sudo install -m 0755 target/release/forcecraft /usr/local/bin/forcecraft

sudo useradd --system \
  --home-dir /var/lib/forcecraft \
  --create-home \
  --shell /usr/sbin/nologin \
  forcecraft

sudo install -d -m 0700 -o forcecraft -g forcecraft /var/lib/forcecraft
sudo install -d -m 0700 -o root -g root /etc/forcecraft
```

ForceCraft writes its state to `FORCECRAFT_ROOT`:

- `metadata.db` — authoritative metadata (SQLite/WAL): files, revisions, other
  server state
- `state.json`/`state.json.prev` — legacy snapshots, used as read-only
  migration input after the first start
- `blobs/` — content-addressed depot file content
- `blobs.manifest` — checksums/sizes of referenced blobs
- `checkpoint.N.db`, `journal` — admin snapshots (SQLite checkpoint and JSON
  journal respectively)

The server enforces `0700` on the state root and `0600` on state/archive files.

---

## 3. TLS certificates

Use a certificate whose **CN/SAN matches the public hostname**, for example
`p4.example.com`. A CA-signed certificate is recommended.

### Option A — CA-signed certificate

Install the certificate chain and key:

```sh
sudo install -m 0644 fullchain.pem /etc/forcecraft/fullchain.pem
sudo install -m 0640 -g forcecraft privkey.pem /etc/forcecraft/privkey.pem
```

### Option B — self-signed certificate (testing only)

```sh
sudo openssl req -x509 -newkey rsa:2048 -sha256 -nodes -days 365 \
  -keyout /etc/forcecraft/privkey.pem \
  -out /etc/forcecraft/fullchain.pem \
  -subj "/CN=p4.example.com" \
  -addext "subjectAltName=DNS:p4.example.com"

sudo chmod 0644 /etc/forcecraft/fullchain.pem
sudo chmod 0640 /etc/forcecraft/privkey.pem
sudo chgrp forcecraft /etc/forcecraft/privkey.pem
```

ForceCraft serves **TLS 1.2**, which is the interoperable mode for current
`p4` clients.

---

## 4. Server environment file

Create `/etc/forcecraft/forcecraft.env`:

```sh
sudo install -m 0600 /dev/null /etc/forcecraft/forcecraft.env
sudoedit /etc/forcecraft/forcecraft.env
```

### 4a. ForceCraft terminates TLS (direct or TCP-passthrough proxy)

```ini
FORCECRAFT_PORT=1666
FORCECRAFT_BIND=127.0.0.1
FORCECRAFT_ROOT=/var/lib/forcecraft
FORCECRAFT_SUPERUSER=admin

FORCECRAFT_SSL_CERT=/etc/forcecraft/fullchain.pem
FORCECRAFT_SSL_KEY=/etc/forcecraft/privkey.pem
```

With `FORCECRAFT_BIND=127.0.0.1`, only the local reverse proxy can reach the
server. Use `0.0.0.0` or a specific interface IP only when exposing ForceCraft
directly.

### 4b. The reverse proxy terminates TLS

Run ForceCraft as plain TCP on loopback, and advertise the public address:

```ini
FORCECRAFT_PORT=1666
FORCECRAFT_BIND=127.0.0.1
FORCECRAFT_ROOT=/var/lib/forcecraft
FORCECRAFT_SUPERUSER=admin
FORCECRAFT_ADVERTISE_ADDR=p4.example.com:1666

# No FORCECRAFT_SSL_* variables in this mode.
```

`FORCECRAFT_ADVERTISE_ADDR` is the address ForceCraft reports in login/ticket
and `p4 info` responses; it must match what clients use (`P4PORT` without the
`ssl:` prefix).

### 4c. Replication (optional)

Set the same strong secret on every peer. Internal state endpoints are
disabled when this is unset.

```ini
FORCECRAFT_REPL_SECRET=replace-with-a-long-random-secret

# Optional: accepted clock skew for signed state frames (default 300 seconds).
# FORCECRAFT_REPL_WINDOW_SECONDS=300

# Rolling upgrade only: accept unsigned legacy frames (logs a warning).
# FORCECRAFT_REPL_ALLOW_LEGACY=1

# Replica that pulls from a TLS master:
# FORCECRAFT_MASTER=ssl:p4-master.example.com:1666
# FORCECRAFT_SSL_CA=/etc/forcecraft/master-ca.pem
#
# Server that pushes to a TLS edge:
# FORCECRAFT_EDGE=ssl:p4-edge.example.com:1666
# FORCECRAFT_SSL_CA=/etc/forcecraft/edge-ca.pem
```

Replicated frames carry `ts` (Unix seconds) and `mac` (HMAC-SHA256 over
`ASCII(ts) + ":" + payload`, lowercase hex): the JSON `data` for state frames,
or the fixed literal `fc-dumpstate` for dump requests. Signed frames do not
carry the secret. Peers must keep their clocks synchronized; a frame outside
`FORCECRAFT_REPL_WINDOW_SECONDS` (default 300) is rejected. Use
`scripts/repl-sign.py sign|verify` from the repository root to produce or check
a frame by hand:

```sh
FORCECRAFT_REPL_SECRET=... scripts/repl-sign.py sign --payload-file snapshot.json
FORCECRAFT_REPL_SECRET=... scripts/repl-sign.py sign --payload fc-dumpstate
```

Replication is plaintext unless the peer address begins with `ssl:`; use
`ssl:` plus `FORCECRAFT_SSL_CA` on production links.

---

## 5. systemd service

Create `/etc/systemd/system/forcecraft.service`:

```ini
[Unit]
Description=ForceCraft version-control server
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=forcecraft
Group=forcecraft
EnvironmentFile=/etc/forcecraft/forcecraft.env
ExecStart=/usr/local/bin/forcecraft
Restart=on-failure
RestartSec=2
LimitNOFILE=65536

# Hardening. ForceCraft needs write access only to its state root.
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/var/lib/forcecraft

[Install]
WantedBy=multi-user.target
```

> If you use server-side triggers, they run as `forcecraft` and may need access
> to additional paths or programs. Adjust `ProtectSystem`/`ReadWritePaths` for
> those trusted triggers only.

Enable and start:

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now forcecraft
sudo systemctl status forcecraft --no-pager
sudo journalctl -u forcecraft -n 100 --no-pager
```

Look for:

```text
forcecraft: listening on 127.0.0.1:1666 (root /var/lib/forcecraft, TLS)
```

or, in proxy-terminates-TLS mode, without `, TLS`.

---

### 5a. Windows native service (release archive and source checkout)

The Windows server (`forcecraft.exe`), CLI client (`fcc.exe`) and native
service install/start/stop/protocol/uninstall path are published in the flat
16-entry `forcecraft-windows-x86_64.zip` and live-smoke tested from its unpacked
files on `windows-latest` in GitHub Actions. The archive also ships
`forcecraft-proxy.exe`, `forcecraft-broker.exe` and `forcecraft-gui.exe` for
binary/package parity with the Linux tarball; all five executables are
release-built, PE-checked and string-scanned, but the runtime behaviour of the
three added binaries on Windows is not live-smoke tested. The archive checksum
is published without a detached signature; Windows desktop association and the
single-instance listener remain unsupported. Unpack the archive and run the
installer from the flat directory in an elevated PowerShell (`-Source` defaults
to `forcecraft.exe` beside the script):

```powershell
Expand-Archive .\forcecraft-windows-x86_64.zip -DestinationPath .\forcecraft-windows
cd .\forcecraft-windows
.\install-server-windows.ps1 -WhatIf                 # inspect actions only
.\install-server-windows.ps1 -Bind 0.0.0.0 `
    -SuperUser admin -OpenFirewall
```

From a source checkout with the release binaries built
(`cargo build --release -p forcecraft -p forcecraft-client -p forcecraft-gui`), use the
repository paths instead:

```powershell
.\scripts\install-server-windows.ps1 -Source .\target\release\forcecraft.exe -WhatIf
.\scripts\install-server-windows.ps1 -Source .\target\release\forcecraft.exe `
    -Bind 0.0.0.0 -SuperUser admin -OpenFirewall
pwsh -NoLogo -NoProfile -File .\scripts\tests\test-windows-service-smoke.ps1 `
    -ServerExe .\target\release\forcecraft.exe `
    -ClientExe .\target\release\fcc.exe `
    -InstallerPath .\scripts\install-server-windows.ps1
```

For a final user who only needs the command-line client and the desktop client
without administrator rights, run `install-user-windows.ps1` from the same
unpacked archive. It installs `fcc.exe` and `forcecraft-gui.exe` into
`%LOCALAPPDATA%\ForceCraft\bin`, adds that directory once to the user `Path`,
writes an embedded original ForceCraft icon, and creates a Start Menu shortcut;
`-NoGui` / `--no-gui`, `-NoCli` / `--no-cli` and `-Uninstall` / `--uninstall`
scope the action, and `-WhatIf` previews it. It does not register a desktop file
association or a single-instance listener.

Defaults:

- binary: `C:\Program Files\ForceCraft\forcecraft.exe`
- state: `C:\ProgramData\ForceCraft\data`
- config/environment: `C:\ProgramData\ForceCraft\config`
- service: `ForceCraft`, automatic start, restart on failure
- account: `NT AUTHORITY\LocalSystem`

The service runs the binary with `--service`, which uses the Windows service
dispatcher. The installer stores `FORCECRAFT_*` values in the service's
environment registry and also writes `forcecraft.env` for reference. Use
`-Force` to rebuild the environment file after changing options. Without
`-Force` a reinstall keeps the existing file and warns when `-Bind`, `-Port` or
`-DataDir` differs from the preserved value; the firewall rule follows the port
recorded in the preserved file, and `-Uninstall` reads that port back so the
rule is removed without repeating `-Port`.

For a dedicated account, pass `-Account 'DOMAIN\svc-forcecraft'`; the account
needs the *Log on as a service* right and you will be prompted for its password.
The installer restricts the state and config directories to the service
account and Administrators.

Operate it with `Get-Service ForceCraft`, `Restart-Service ForceCraft`, and
`Stop-Service ForceCraft`. Remove it with:

```powershell
# remove the service, firewall rule, binary, env file, data and config:
.\install-server-windows.ps1 -Uninstall
# keep data and config instead:
.\install-server-windows.ps1 -Uninstall -KeepState
```

`-Purge` is accepted with `-Uninstall` for compatibility and is redundant with
the default full cleanup.

From a source checkout, use `.\scripts\install-server-windows.ps1` for the same
commands.

A native Windows service has no console attached to it. For startup
diagnostics, run `forcecraft.exe` with the same environment from an elevated
console; use your normal Windows log collector or a wrapper if you need durable
service logs.

The install/start/stop/uninstall checklist, including exact commands, expected
output, the live CI validation record and the remaining unverified operator
paths (custom service account, TLS, non-loopback firewall reachability, an
occupied startup port and reboot persistence), is in the archive as
`WINDOWS-SERVICE-SMOKE.md` (source repository:
[`docs/windows-service-smoke.md`](../docs/windows-service-smoke.md)). The
default LocalSystem loopback service path is live-verified from source and
from the unpacked release archive in GitHub Actions; the Windows archive is
checksum-only, has no desktop association, and does not live-smoke test the
proxy, broker or GUI runtime on Windows.

## 6. First super user

Before the first client connects, make sure `FORCECRAFT_SUPERUSER=admin` is in
the environment file. If it is unset, the first user that creates a workspace
while `security=0` becomes the hidden bootstrap super user and the protections
table stays empty. Setting `FORCECRAFT_SUPERUSER` chooses that account
deliberately; do not rely on the first-caller fallback for an exposed server.

The examples below assume direct TLS on `p4.example.com:1666`. For a local
bootstrap before DNS/proxy is ready, temporarily use `localhost:1666`.

### 6a. Establish TLS trust

```sh
p4 -p ssl:p4.example.com:1666 trust -y
p4 -p ssl:p4.example.com:1666 trust -l
```

For a self-signed certificate, inspect the fingerprint shown by the first
command before accepting it.

### 6b. Register and verify the super user

```sh
p4 -p ssl:p4.example.com:1666 -u admin info

p4 -p ssl:p4.example.com:1666 -u admin protect -o
```

The protections table is empty on a fresh server. At `security=0` an empty table
allows ordinary read/write but only the configured super user (or the hidden
first-workspace bootstrap identity) is super; at `security>=1` it denies
ordinary access until a table is installed. Confirm that `admin` can print the
form. If that is refused, stop and check `FORCECRAFT_SUPERUSER` and the service
environment. Section 9 installs the first table and must include the final
`super` rule for `admin`.

### 6c. Set the super-user password

```sh
p4 -p ssl:p4.example.com:1666 -u admin passwd
```

Use a strong, unique password. The client prompts twice without echo.

Then log in to obtain a ticket:

```sh
p4 -p ssl:p4.example.com:1666 -u admin login
p4 -p ssl:p4.example.com:1666 -u admin login -s
```

`login -s` should report a ticket expiry.

---

## 7. Create users

Create users while the super user has an active ticket:

```sh
p4 -p ssl:p4.example.com:1666 -u admin user -i <<'EOF'
User:	alice
Email:	alice@example.com
FullName:	Alice Anderson
EOF
```

ForceCraft stores the user spec without a password. Set passwords centrally as
the super user:

```sh
p4 -p ssl:p4.example.com:1666 -u admin passwd alice
p4 -p ssl:p4.example.com:1666 -u admin passwd bob
```

Alternatively each user can set their own password before `security` is raised:

```sh
p4 -p ssl:p4.example.com:1666 -u alice passwd
```

> Set every user's password **before** increasing `security` above 0.
> At `security=0` the server trusts the client-supplied user name, so anyone who
> can reach the port can act as any existing account, including a passwordless
> one. At `security>=1` the initial-password bootstrap is **off by default**: a
> passwordless account cannot set a first password over the network until an
> administrator sets it, or an operator explicitly enables
> `FORCECRAFT_ALLOW_INITIAL_PASSWORD_BOOTSTRAP=1` (or
> `FORCECRAFT_ALLOW_LOCAL_WORKSPACE_IO=1`) for a loopback peer, or
> `FORCECRAFT_ALLOW_REMOTE_INITIAL_PASSWORD=1` for a remote peer).
> `dm.user.setinitialpasswd=0` disables the bootstrap even when those variables
> are set. Never enable a bootstrap opt-in behind a broker or reverse proxy:
> forwarded remote clients appear to come from loopback.

Verify:

```sh
p4 -p ssl:p4.example.com:1666 -u admin users
```

---

## 8. Create groups (optional but recommended)

```sh
p4 -p ssl:p4.example.com:1666 -u admin group -i <<'EOF'
Group:	developers
Description:
	Development team
Owners:
	admin
Users:
	alice
	bob
EOF
```

Nested groups are supported through `Subgroups:` in the group spec.

---

## 9. Configure protections

ForceCraft evaluates protection rules in file order; the **last matching rule
wins**. A practical table is:

```text
Protections:
	read user * * //...
	write user developers * //depot/...
	super user admin * //...
```

Apply it:

```sh
p4 -p ssl:p4.example.com:1666 -u admin protect -i <<'EOF'
Protections:
	read user * * //...
	write user developers * //depot/...
	super user admin * //...
EOF
```

Check it:

```sh
p4 -p ssl:p4.example.com:1666 -u admin protects
```

Notes:

- `super` is required for administrative commands (`protect`, `triggers`,
  `configure`, depots, streams, servers, repos, groups, admin, archive/restore,
  keys/properties).
- Put broad `read`/`write` rules first and the `super` rule last.
- Restrict depot subtrees with paths such as `//depot/team-a/...`.
- A host-specific super rule is only effective from that reported client host;
  avoid relying on host restrictions as a security boundary.

---

## 10. Raise authentication requirements

Once every user has a password and protections are in place:

```sh
p4 -p ssl:p4.example.com:1666 -u admin configure set security=2
```

`security=1` requires authentication for commands; `security=2` and above
challenge every command for a valid ticket. Only `super` may change
protections, triggers, configuration, or server specs; `admin` covers metadata
administration but is not `super`.
Confirm the super user still works:

```sh
p4 -p ssl:p4.example.com:1666 -u admin files //...
p4 -p ssl:p4.example.com:1666 -u admin login -s
```

Then verify a normal user:

```sh
p4 -p ssl:p4.example.com:1666 -u alice login
p4 -p ssl:p4.example.com:1666 -u alice files //...
```

Logout/remove a ticket with:

```sh
p4 -p ssl:p4.example.com:1666 -u alice logout
```

---

## 11. Reverse proxy configuration

Only the proxy needs a public listener. ForceCraft should stay on
`127.0.0.1:1666`.

### 11a. TLS passthrough (recommended)

ForceCraft terminates TLS using its certificate. The proxy forwards raw TCP.

HAProxy example:

```haproxy
frontend p4_front
    bind *:1666
    mode tcp
    default_backend p4_back

backend p4_back
    mode tcp
    server forcecraft 127.0.0.1:1666 check
```

nginx `stream` example:

```nginx
stream {
    upstream forcecraft {
        server 127.0.0.1:1666;
    }

    server {
        listen 1666;
        proxy_pass forcecraft;
        proxy_timeout 1h;
    }
}
```

In this mode, keep the `FORCECRAFT_SSL_*` variables enabled and do **not** set
`FORCECRAFT_ADVERTISE_ADDR` unless the backend address differs from the public
name.

### 11b. Proxy terminates TLS

ForceCraft runs plain TCP on loopback. The proxy serves the certificate.

nginx `stream` example:

```nginx
stream {
    upstream forcecraft_plain {
        server 127.0.0.1:1666;
    }

    server {
        listen 1666 ssl;
        ssl_certificate     /etc/nginx/tls/p4.example.com/fullchain.pem;
        ssl_certificate_key /etc/nginx/tls/p4.example.com/privkey.pem;
        ssl_protocols       TLSv1.2;
        proxy_pass forcecraft_plain;
        proxy_timeout 1h;
    }
}
```

Then:

- omit `FORCECRAFT_SSL_CERT` / `FORCECRAFT_SSL_KEY` from the service env,
- set `FORCECRAFT_ADVERTISE_ADDR=p4.example.com:1666`,
- restart ForceCraft and the proxy.

### 11c. Firewall and DNS

- Publish `p4.example.com` to the proxy.
- Allow TCP `1666` only on the proxy.
- Keep the backend port closed externally (loopback binding does this).
- On SELinux hosts, permit nginx to connect locally if needed, e.g.
  `setsebool -P httpd_can_network_connect 1`.

---

## 12. Client setup and final verification

On the admin workstation:

```sh
export P4PORT=ssl:p4.example.com:1666

p4 trust -y
p4 -u admin login
p4 -u admin info
p4 -u admin login -s
p4 -u admin protect -o
p4 -u admin files //...
```

Expected:

- `p4 info` shows the public server address.
- `p4 login -s` shows a ticket.
- `p4 protect -o` shows the expected table.
- `p4 files //...` succeeds inside the ACL.

If this server will host streams, continue with the
[fresh-server stream operator runbook](../docs/streams-runbook.md) after these
checks. It covers stream depot and mainline creation, child streams, workspace
association, stream permissions, and the backup/restore and upgrade checks that
apply to stream records.

Server-side checks:

```sh
sudo systemctl status forcecraft --no-pager
sudo journalctl -u forcecraft -n 50 --no-pager
sudo stat -c '%a %U:%G %n' /var/lib/forcecraft /var/lib/forcecraft/state.json
sudo find /var/lib/forcecraft/archive -type f -printf '%m %u:%g %p\n' | head
```

Expected permissions:

```text
700 forcecraft:forcecraft /var/lib/forcecraft
600 forcecraft:forcecraft /var/lib/forcecraft/state.json
600 forcecraft:forcecraft .../archive/...
```

Create a checkpoint:

```sh
p4 -u admin admin checkpoint
sudo ls -l /var/lib/forcecraft/checkpoint.*
```

---

## 13. Backups

With the service running:

```sh
p4 -u admin admin checkpoint
```

With the service stopped (for a cold copy):

```sh
sudo systemctl stop forcecraft
sudo tar -C /var/lib -czf /root/forcecraft-$(date +%F).tar.gz forcecraft
sudo systemctl start forcecraft
```

Protect backups like the live state: they contain file content, password
hashes, and tickets.

Restore while the service is stopped, then start it and verify with `p4 info`,
`p4 files`, and `p4 login -s`.

The authoritative metadata store is `metadata.db` (SQLite, WAL); back up that
file (or a consistent `sqlite3 metadata.db ".backup"` copy) together with
`blobs/`. `state.json`/`state.json.prev` are read-only migration inputs after
the first start; a restored JSON-only backup is migrated automatically.

---

## 14. Replication (optional)

On all peers, set the same strong `FORCECRAFT_REPL_SECRET`, then:

- replica: `FORCECRAFT_MASTER=ssl:master.example.com:1666` and
  `FORCECRAFT_SSL_CA=/etc/forcecraft/master-ca.pem`
- edge/master: `FORCECRAFT_EDGE=ssl:edge.example.com:1666` and
  `FORCECRAFT_SSL_CA=/etc/forcecraft/edge-ca.pem`

Run:

```sh
p4 -u admin pull    # on the replica
p4 -u admin push    # on the server that pushes to its edge
```

`FORCECRAFT_REPL_SECRET` is mandatory; without it the internal state endpoints
are disabled. Each frame must also carry `ts` and `mac` (HMAC-SHA256 over
`ASCII(ts) + ":" + payload`, lowercase hex), where the payload is the JSON
`data` or the fixed literal `fc-dumpstate` for dump requests. Signed frames do
not carry the secret. Frames outside `FORCECRAFT_REPL_WINDOW_SECONDS` (default
300) are stale and rejected; keep peer clocks on NTP. The built-in pull/push
paths sign outgoing frames and verify incoming ones automatically. During a
rolling upgrade only, `FORCECRAFT_REPL_ALLOW_LEGACY=1` also sends/accepts the old
plain `secret` field and logs a warning; remove it once all peers are upgraded.

---

## 15. Troubleshooting

| Symptom | Check |
|---|---|
| `Connect to server failed` | Service running? Correct bind address/port? Firewall/proxy? |
| TLS handshake or fingerprint failure | Certificate CN/SAN, TLS 1.2 support, `p4 trust -l`, `P4TRUST` file. |
| `Password must be set before access can be granted` | Set the user's password before raising `security`. |
| `You don't have permission for this operation` | User is not super, or protections table denies it. |
| `Your session has expired, please login again` | Ticket missing/removed; run `p4 login`. |
| `Partner exited unexpectedly` | Read `journalctl -u forcecraft`; usually TLS/trust or a protocol error. |
| Proxy connects but client fails | The proxy must be L4 TCP, not HTTP; TLS passthrough/termination must match env settings. |
| `p4 info` shows wrong server address | Set `FORCECRAFT_ADVERTISE_ADDR` to the public `host:port`. |

---

## 16. Security checklist before exposure

- [ ] `FORCECRAFT_SUPERUSER` set explicitly before first start.
- [ ] TLS certificate valid for the public hostname; key mode `0600`/`0640`.
- [ ] ForceCraft bound to `127.0.0.1` behind a proxy, or firewalled.
- [ ] Proxy is L4 TCP, not HTTP.
- [ ] Super-user password set; all users have passwords.
- [ ] `security=2` (or higher) enabled.
- [ ] Protections table reviewed with a final `super` rule.
- [ ] `state.json`/archive permissions are `0600`; root is `0700`.
- [ ] `FORCECRAFT_REPL_SECRET` set if replication is used.
- [ ] Backups configured and tested.
- [ ] `p4 admin checkpoint` succeeds as the super user.
