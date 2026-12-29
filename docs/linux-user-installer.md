# Linux user installer and uninstall cleanup

This document describes the per-user Linux client installer and the complete
uninstall path of the Linux server installer. Both are test-stage installers:
they are shell scripts shipped beside the unpacked release binaries, not system
packages, and they make no claim of distribution-wide integration. Linux
x86_64 is the supported target.

## End-user client installer

[`scripts/install-client-linux.sh`](../scripts/install-client-linux.sh) installs
the `fcc` command-line client and the `forcecraft-gui` desktop client for the
account that runs it. Root privileges are not required. Unpack the Linux
release archive and run the script from that directory, or invoke it from a
source checkout after building the release binaries:

```sh
cd forcecraft-linux-x86_64
./install-client-linux.sh
./install-client-linux.sh --dry-run
./install-client-linux.sh --uninstall
```

By default both clients are installed. Binary lookup checks the directory
beside the script first, so an unpacked release always registers its own
binaries; when `--source-dir DIR` is given, that directory is checked before
the script directory, and `target/release` is the final fallback in a source
checkout. If a requested binary is missing, the script stops before changing
anything.

### Options and default locations

| Option | Effect |
|---|---|
| `--source-dir DIR` | Check `DIR` first when resolving `fcc` and `forcecraft-gui`. |
| `--bin-dir DIR` | User binary directory; default `$HOME/.local/bin`. |
| `--desktop-dir DIR` | XDG application directory; default `$HOME/.local/share/applications`. |
| `--icon-dir DIR` | Scalable icon directory; default `$HOME/.local/share/icons/hicolor/scalable/apps`. |
| `--no-gui` | Install or remove only the CLI and its PATH block. |
| `--no-cli` | Install or remove only the GUI binary, desktop entry and icon. |
| `--uninstall` | Remove what this installer created (both clients by default). |
| `--dry-run` | Print every action without writing or deleting anything. |
| `-h`, `--help` | Show the usage summary. |

Unknown options, missing values and `--no-cli --no-gui` combined all fail
closed. Every managed directory must be an absolute path that resolves strictly
inside `$HOME` without traversing `..` or a symlink out of the home directory.
`--bin-dir` must additionally avoid `:` and the shell glob characters `*`, `?`
and `[` so the generated PATH block stays unambiguous.

### PATH block

The CLI install copies `fcc` into the binary directory and adds a bounded,
marked block to `$HOME/.profile` and to `$HOME/.bashrc` when that file already
exists. The block checks whether the binary directory is already on `PATH` and
prepends it only when absent, then exports `PATH`:

```sh
# >>> ForceCraft user installer >>>
case ":$PATH:" in
    *:"$HOME/.local/bin":*) ;;
    *) PATH="$HOME/.local/bin":$PATH ;;
esac
export PATH
# <<< ForceCraft user installer <<<
```

Reinstalling leaves the block byte-identical instead of adding another copy.
Lines outside the two marker lines are never rewritten, and `--no-cli` never
opens either shell file. On uninstall only the marked block is removed; if a
shell file contained nothing else, that file is removed as well. When `.bashrc`
was absent at install time, the installer never creates it.

### Desktop entry and icon

The GUI install copies `forcecraft-gui` into the binary directory, writes
`forcecraft.desktop` in the XDG application directory and writes
`forcecraft.svg` in the scalable icon directory. The desktop entry sets
`Name=ForceCraft`, `Exec="<bin-dir>/forcecraft-gui" %f`, `Terminal=false`,
`Categories=Utility;Development;`, `Icon=forcecraft` and the same `MimeType`
list advertised by
[`scripts/install-gui-desktop-linux.sh`](../scripts/install-gui-desktop-linux.sh):
plain text, Markdown, Rust, Python, shell, C source and header, JSON, YAML and
PNG. It does not change any default file handler. When
`update-desktop-database` is available, the script refreshes the local desktop
cache and removes an empty generated cache on uninstall.

The original ForceCraft SVG mark is embedded as a heredoc in the installer so
the release tarball keeps its no-icon and no-desktop-file policy described in
[`ASSETS.md`](../ASSETS.md) while installed sessions still show an icon. The
desktop entry carries an installer comment and the icon is compared byte for
byte before deletion, so uninstall refuses to remove a user-edited icon or an
unmarked desktop entry of the same name.

Uninstall removes the managed files and then prunes empty directories down to
`$HOME/.local/share` and `$HOME/.local/bin`, stopping before `$HOME/.local`
itself. `--uninstall --no-gui` removes only the CLI half;
`--uninstall --no-cli` removes only the GUI half; plain `--uninstall` removes
both. See [`docs/os-integration.md`](os-integration.md) for the separate
opt-in desktop registration helper.

## Server installer cleanup

[`scripts/install-server-linux.sh`](../scripts/install-server-linux.sh) runs
with root privileges on a dedicated server host and writes a systemd unit, a
service account, configuration, environment and optional TLS files, a binary
and a state directory. `--dry-run --uninstall` prints the complete cleanup plan
without touching the host.

`--uninstall` now performs complete cleanup of everything the install created:

1. Stops and disables the service, removes the systemd unit and reloads systemd.
2. Removes the firewall port rule opened by `--open-firewall` for the port
   recorded in the environment file (or the `--port` value), querying the live
   firewalld or ufw rule first so unrelated rules are left alone.
3. Removes the installed binary, environment file, installed TLS certificate
   and key, configuration directory and data directory.
4. Removes the service user and group.

`--keep-state` is an explicit opt-in for operators who want to retain the data
directory, configuration directory, environment file, TLS files and service
account for a later reinstall; the unit, binary and firewall rule are still
removed. `--purge` is still accepted with `--uninstall` for compatibility and
prints a note that it is redundant. Path options (`--prefix`, `--data-dir`,
`--config-dir`, `--unit-dir`) refuse unsafe roots such as `/`, `/etc`, `/usr`,
`/var/lib` and `/tmp`.

## Verification

The targeted suites cover default and scoped installs, dry runs, idempotent
reinstalls, PATH restoration, desktop and icon ownership checks, unsafe paths
and complete server cleanup:

- [`scripts/tests/test-install-client-linux.sh`](../scripts/tests/test-install-client-linux.sh)
- [`scripts/tests/test-install-server-linux.sh`](../scripts/tests/test-install-server-linux.sh)

Both use throwaway directories and stubbed system commands; no host account,
service, desktop session or shell startup file is modified.
