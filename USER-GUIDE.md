# ForceCraft user guide

> **Testing only — not for production or important data.** Every release tag is a
> test build for compatibility probing and evaluation. Do not store important or
> irreplaceable data in ForceCraft, and do not rely on it as a system of record.
> See [`README.md`](README.md) for the full caveat and platform scope.

This guide covers installing the two user programs (`fcc` and `forcecraft-gui`),
finding the files where they keep their state, and removing that state for a
fresh start or machine disposal.

## 1. Operating the client installer

Both installers run as an ordinary user; no root or administrator rights are
needed. They install into your account's own directories and do not change
system-wide defaults.

### Linux

Unpack the Linux release archive and run the installer from the unpacked
directory:

```sh
cd forcecraft-linux-x86_64
./install-client-linux.sh --dry-run    # preview every action
./install-client-linux.sh             # installs fcc and forcecraft-gui
```

By default both `fcc` and `forcecraft-gui` are installed into `$HOME/.local/bin`.
For the CLI the installer adds a marked PATH block to `$HOME/.profile` and to
`$HOME/.bashrc` when that file exists; the block prepends the binary directory
only when it is not already on `PATH`, and reinstalling never duplicates it.
For the GUI it writes `$HOME/.local/share/applications/forcecraft.desktop` with
`Icon=forcecraft` and installs the original `forcecraft.svg` icon to
`$HOME/.local/share/icons/hicolor/scalable/apps/forcecraft.svg`. The entry
advertises the file types the GUI can open, without taking over any default
handler.

| Option | Effect |
|---|---|
| `--no-gui` | Install or remove only `fcc` and the PATH block. |
| `--no-cli` | Install or remove only `forcecraft-gui`, the `.desktop` entry and the icon. |
| `--uninstall` | Remove what this installer created (both programs by default). |
| `--dry-run` | Print every action without writing or deleting anything. |
| `--source-dir DIR` | Search `DIR` first for the binaries (before the script directory and `target/release`). |
| `--bin-dir DIR` | Binary directory; default `$HOME/.local/bin`. |
| `--desktop-dir DIR` | XDG application directory; default `$HOME/.local/share/applications`. |
| `--icon-dir DIR` | Scalable icon directory; default `$HOME/.local/share/icons/hicolor/scalable/apps`. |
| `-h`, `--help` | Show usage. |

Custom directories must be absolute paths inside `$HOME`, and `--bin-dir` must
not contain `:` or shell glob characters.

The companion helper `./install-gui-desktop-linux.sh` shipped beside the release
controls MIME advertisement separately:

```sh
./install-gui-desktop-linux.sh --mime "text/plain;image/png;"   # narrow the list
./install-gui-desktop-linux.sh --default                       # claim unclaimed types only
./install-gui-desktop-linux.sh --uninstall                     # leave defaults alone
```

`--mime LIST` accepts a semicolon-separated subset of the advertised types and
refuses unsupported types. `--default` sets this entry as the handler only for
types with no current default (or already owned by this entry); it never
replaces another handler's default. See [`docs/os-integration.md`](docs/os-integration.md)
for the supported type list.

### Windows

Unpack the Windows release archive and run PowerShell in that directory:

```powershell
.\install-user-windows.ps1 -WhatIf        # preview every action
.\install-user-windows.ps1                # installs fcc.exe and forcecraft-gui.exe
```

Both executables go into `%LOCALAPPDATA%\ForceCraft\bin`. The installer adds
that directory once to the user `Path` in `HKCU:\Environment` (preserving the
existing value), writes the embedded original ForceCraft icon, and creates
`%APPDATA%\Microsoft\Windows\Start Menu\Programs\ForceCraft.lnk` pointing at
`forcecraft-gui.exe`. Windows desktop file associations and the single-instance
listener are not implemented in this build.

| Option | Effect |
|---|---|
| `-NoGui` / `--no-gui` | Install or remove only the command-line client. |
| `-NoCli` / `--no-cli` | Install or remove only the desktop client, shortcut and icon. |
| `-Uninstall` / `--uninstall` | Remove what this installer created (both programs by default). |
| `-WhatIf` | Preview actions with no side effects. |
| `-SourceDir`, `-BinDir`, `-ShortcutPath` | Override source lookup or the managed user locations. |

### Scoped uninstall and file safety

`--no-gui` and `--no-cli` (or `-NoGui` / `-NoCli`) apply to removal as well as
installation, so you can remove one half while keeping the other:

```sh
./install-client-linux.sh --uninstall --no-gui   # keep fcc, remove GUI registration
./install-client-linux.sh --uninstall --no-cli   # keep GUI registration, remove fcc
```

```powershell
.\install-user-windows.ps1 -Uninstall -NoGui    # keep fcc.exe
.\install-user-windows.ps1 -Uninstall -NoCli    # keep forcecraft-gui.exe
```

Uninstall removes only installer-owned entries and empty directories it created.
It refuses to delete an edited icon, an unmarked desktop entry, or anything
outside the managed user locations; non-empty directories are kept.

## 2. Where ForceCraft stores its state

ForceCraft keeps its own settings in the named files below, plus project-local
configuration files and, when keyring mode is enabled, one operating-system
keyring item. It does not create separate per-application hidden data directory
trees.

### GUI settings and connection data

The GUI's single settings file is `$HOME/.forcecraft_gui.conf` on Linux and
`%USERPROFILE%\.forcecraft_gui.conf` on Windows (set `FORCECRAFT_GUI_SETTINGS`
to use another path). It is a flat `key=value` store, written with mode `0600`
on Unix, holding:

- `conn.recent.v1` — recent connections; `conn.favorites.v1` — favorites.
- `server`, `user`, `client`, `cwd`, `workspace_choice`, `insecure` — the
  current connection fields.
- `ui.bookmarks.v1` — bookmarks, and `ui.*` keys for tabs, window geometry,
  column layouts, filters, fonts, display preferences, diff/print/export
  settings, custom tools and remembered Open With programs.
- Any other `ui.*` or `conn.*` keys written by a newer build are preserved on
  save.

To clear recent connections without deleting the file, use **Connection >
Clear Recent Connections** in the GUI.

### CLI and shared client state

| Purpose | Default location | Overrides |
|---|---|---|
| Per-directory settings | `.fccconfig` or `.p4config`, searched upward from the working directory | `P4CONFIG` / `FCCCONFIG`; `P4ENVIRO` / `FCCENVIRO` selects a single settings file (home default `.fccenviro`, or existing `.p4enviro` on Unix) |
| Authentication tickets | `$HOME/.forcecraft_tickets` (mode `0600` on Unix) | `P4TICKETS` / `FCCTICKETS` / `FORCECRAFT_TICKETS`; `FORCECRAFT_TICKET_STORE=keyring` or `--ticket-store keyring` stores all tickets in one OS keyring item (`forcecraft-client` / `ticket-store`) with the private file as fallback |
| TLS certificate pins | `$HOME/.forcecraft_trust` | `FORCECRAFT_TRUST` / `P4TRUST` |
| Command aliases | First existing of `$HOME/.forcecraft_aliases`, `$HOME/.fccaliases`, `$HOME/.p4aliases` | `P4ALIASES` |
| Remote records | `.fcc/remotes` inside a local clone; otherwise `$HOME/.fcc/remotes` | `FORCECRAFT_REMOTES` |

On Unix, the GUI also uses a private single-instance socket named
`$XDG_RUNTIME_DIR/forcecraft-gui-<user>.sock`, or
`$TMPDIR/forcecraft-gui-<user>.sock` when `XDG_RUNTIME_DIR` is unset. Override
it with `FORCECRAFT_GUI_SOCKET`.

## 3. Thorough cleanup, fresh start, or machine disposal

### Before you remove anything

1. Close `forcecraft-gui` and stop any `fcc` processes.
2. Back up anything you want to keep. Removing server state is irreversible
   without a backup.

### Remove the installed programs

```sh
./install-client-linux.sh --uninstall
```

```powershell
.\install-user-windows.ps1 -Uninstall
```

These remove the binaries, the PATH block or user `Path` entry, the `.desktop`
entry or Start Menu shortcut, and the icon. Use the scoped `--no-gui` /
`--no-cli` forms from section 1 if you are only removing one component.

### Remove your client state

**Linux** (replace `$HOME` paths if you used custom overrides):

```sh
rm -f "$HOME/.forcecraft_gui.conf" \
      "${FORCECRAFT_GUI_SETTINGS:-}" \
      "$HOME/.forcecraft_tickets" \
      "$HOME/.forcecraft_trust" \
      "$HOME/.forcecraft_aliases" \
      "$HOME/.fccaliases" \
      "$HOME/.p4aliases" \
      "$HOME/.fccenviro" \
      "$HOME/.p4enviro"
# Remote records only if you used them:
rm -rf "$HOME/.fcc/remotes"
# Stale Unix single-instance socket, if present:
rm -f "${XDG_RUNTIME_DIR:-${TMPDIR:-/tmp}}/forcecraft-gui-${USER:-user}.sock"
# Project-local config files: review before deleting, keep unrelated files.
find /path/to/your/project -name .fccconfig -o -name .p4config
```

**Windows** (PowerShell; remove only files you actually created or used):

```powershell
$files = @(
  "$env:USERPROFILE\.forcecraft_gui.conf",
  "$env:USERPROFILE\.forcecraft_tickets",
  "$env:USERPROFILE\.forcecraft_trust",
  "$env:USERPROFILE\.forcecraft_aliases",
  "$env:USERPROFILE\.fccaliases",
  "$env:USERPROFILE\.p4aliases",
  "$env:USERPROFILE\.fccenviro",
  "$env:USERPROFILE\.p4enviro"
)
if ($env:FORCECRAFT_GUI_SETTINGS) { $files += $env:FORCECRAFT_GUI_SETTINGS }
foreach ($file in $files) { Remove-Item -LiteralPath $file -Force -ErrorAction SilentlyContinue }
# Remote records only if you used them:
if ($env:FORCECRAFT_REMOTES) { Remove-Item -LiteralPath $env:FORCECRAFT_REMOTES -Recurse -Force -ErrorAction SilentlyContinue }
else { Remove-Item -LiteralPath "$env:USERPROFILE\.fcc\remotes" -Recurse -Force -ErrorAction SilentlyContinue }
# Project-local config files: review before deleting, keep unrelated files.
Get-ChildItem -Path C:\path\to\your\project -Recurse -Force `
  -Include .fccconfig,.p4config | Select-Object -ExpandProperty FullName
```

If you ever ran `fcc --ticket-store keyring` or set
`FORCECRAFT_TICKET_STORE=keyring`, delete the keyring item for service
`forcecraft-client` and account `ticket-store` from your system's credential
manager as well; also remove the fallback `.forcecraft_tickets` file if it
exists.

Search project and workspace trees for `.fccconfig` and `.p4config`, and delete
only those belonging to this project. Leave unrelated configuration alone.

### If you are also retiring the server

Run the server uninstaller **only when the server is no longer needed**. By
default it deletes server data and state, so back up first:

```sh
sudo ./install-server-linux.sh --uninstall          # full cleanup by default
sudo ./install-server-linux.sh --uninstall --keep-state  # retain data/config
```

```powershell
# Elevated PowerShell:
.\install-server-windows.ps1 -Uninstall             # deletes server state
.\install-server-windows.ps1 -Uninstall -KeepState  # retains data/config
```

### Verify clean

- `fcc` and `forcecraft-gui` are no longer found on `PATH`, and no GUI process
  is running.
- The marked PATH block or user `Path` entry, the `.desktop` entry or Start
  Menu shortcut, and the installed icon are gone.
- The GUI settings file (or its `FORCECRAFT_GUI_SETTINGS` path), ticket/trust/
  alias files and any keyring item are gone (or were cleared in-app).
- Only this project's `.fccconfig` / `.p4config` files were removed; other
  projects' configuration is untouched.
- The stale `forcecraft-gui-<user>.sock` socket is gone on Unix.
- The server is still running if you did not retire it.

## Further reading

- [`Client/README.md`](Client/README.md) — `fcc` commands, tickets, trust and keyring mode.
- [`docs/linux-user-installer.md`](docs/linux-user-installer.md) — Linux installer details and server cleanup.
- [`docs/os-integration.md`](docs/os-integration.md) — desktop registration and in-app association map.
- [`Server/INSTALLATION_INSTRUCTIONS.md`](Server/INSTALLATION_INSTRUCTIONS.md) — server installer notes.
- [`ASSETS.md`](ASSETS.md) — provenance of the original ForceCraft icon.
