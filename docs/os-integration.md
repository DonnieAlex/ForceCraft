# OS integration and platform support

Status: **Linux x86_64 is the supported target.** Windows has build groundwork
but no supported artifact. macOS is not supported; the scope and the
prerequisites for any future support are recorded in
[decision 0007](decisions/0007-macos-support.md).

This page records what the desktop client and the installers actually do with
the operating system: file associations, launch paths, the in-app Open With
map, Show In and single-instance focus. It separates implemented behaviour from
the remaining packaging gaps so a launcher is not promised something the client
cannot do.

## 1. Platform support

| Target | Status | What ships |
|---|---|---|
| Linux x86_64 | Supported | The only published artifact: `forcecraft-linux-x86_64.tar.gz` with the server, proxy, broker, `fcc`, `forcecraft-gui` and the Linux systemd installer. CI builds and tests on Rocky Linux 9. |
| Windows x86_64 | Build groundwork only, not a supported target | A native-service PowerShell installer and Windows-specific source branches exist in the tree. No release archive is published, the Windows installer is not in the tarball, and no CI job builds or runs it. Treat any Windows result as unverified work in progress. |
| macOS | Not supported | No build, package, installer, service definition, association metadata or CI target. The few platform branches in the source are unmaintained fallbacks, not a support claim. See [decision 0007](decisions/0007-macos-support.md). |

The server guide states the same support boundary for service installation:
[`Server/INSTALLATION_INSTRUCTIONS.md`](../Server/INSTALLATION_INSTRUCTIONS.md).
The operator-run Windows service smoke checklist, with its current
`[PENDING]` live status, is [`windows-service-smoke.md`](windows-service-smoke.md).
Release packaging and the notice set are described in
[`docs/release-clean-room.md`](release-clean-room.md).

## 2. File associations

The desktop client still does not register OS associations by itself. That is a
deliberate boundary: a running application should not edit the user's MIME
database behind their back, and the server installer is server-only. Linux has
a separate, explicit per-user registration path.

### Linux desktop registration (implemented)

[`scripts/install-gui-desktop-linux.sh`](../scripts/install-gui-desktop-linux.sh)
writes one `.desktop` entry for the current user:

- default directory:
  `$XDG_DATA_HOME/applications`, or `~/.local/share/applications`;
- `Exec` names the `forcecraft-gui` binary and appends `%f`, so the desktop
  passes exactly one selected file;
- default `MimeType=text/plain;` advertises ForceCraft as an **Open With**
  handler without changing the default;
- `--mime "text/plain;text/x-rust;"` widens or narrows the advertised types;
- `--default` additionally runs `xdg-mime default` for those types;
- `--dry-run` prints the entry and every command without writing anything;
- `--uninstall` removes the entry this script owns.

The script does not copy the binary and does not require root. It validates the
binary path and every MIME type, quotes the `Exec` token, refreshes the desktop
database when the tool exists, and fails closed on a missing binary or a bad
MIME value. The check
[`scripts/tests/test-install-gui-desktop.sh`](../scripts/tests/test-install-gui-desktop.sh)
covers the dry run, the generated entry, invalid MIME, a missing binary and
uninstall.

The release tarball currently carries the binaries and the server installer
only. Run the registration script from a checkout, or copy the script next to
the unpacked binary. Adding the script to the tarball is a packaging step, not
a client capability, and remains `[PENDING]` (section 4).

### In-app association map

What always exists inside the client is a private map:

- **Open With…** runs a chosen program with an explicit argument vector for the
  selected local file or folder. `%f` is replaced by the file and `%d` by its
  folder; the program is never passed through a shell.
- **Remember this program for .\<ext>** and **Set as default for .\<ext>**
  store a program and argument template per extension in the UI settings
  (`ui.openwith.v1.<ext>`). **Open** and double-click use the default when the
  default-on-open preference is enabled.
- **Manage Associations…** lists, edits and removes those remembered entries.
- **Show In > Depot / Workspace** selects the corresponding tree location;
  **Show In > File Browser** reveals the local file or its folder in the
  desktop file manager. These use the workspace mapping and do not depend on an
  OS association.

These entries are private to ForceCraft. They do not affect other applications,
and the disabled **Register File Associations with the OS…** menu item points
at the per-user script instead of pretending the running app can change the
desktop database.

### Manual menu launcher (optional)

A user can write the same entry by hand. The client now consumes launch paths,
so a manual launcher may claim a file type:

```ini
[Desktop Entry]
Type=Application
Name=ForceCraft
Comment=Version control client
Exec=/usr/local/bin/forcecraft-gui %f
Terminal=false
Categories=Development;
MimeType=text/plain;
```

Save it as `~/.local/share/applications/forcecraft-gui.desktop`, then run
`update-desktop-database ~/.local/share/applications` if the tool is installed.
An `Icon=` key may point at an installed copy of the project mark; the release
tarball does not install an icon theme file. Add `%f` only when the executable
is the client that parses launch paths.

## 3. Single-instance behaviour and launch paths

### Unix (implemented)

On Linux and other Unix targets the client is single-instance by window, not by
document:

1. At startup the process derives a socket path. `FORCECRAFT_GUI_SOCKET`
   overrides it. Otherwise it is
   `<XDG_RUNTIME_DIR or the system temp directory>/forcecraft-gui-<user>.sock`,
   where `<user>` is `USER`, falling back to `USERNAME` and then `user`, with
   characters outside `[A-Za-z0-9]` replaced by `_`.
2. The process parses its launch paths and tries to connect. If an existing
   instance accepts, it forwards one message per path and exits successfully.
   With no path it sends the historical `focus` line. The running instance
   receives each line, raises its window and applies the path.
3. If the connect fails, the socket file is unlinked and a listener is bound in
   its place. The socket is restricted to mode `0600`. A bind or listener
   failure is not fatal: the client continues and opens a normal window.
4. The listener reads one line per connection. `focus` raises the window;
   `open<TAB><path>` raises the window and queues the path for selection.
   Unknown or malformed lines are ignored. A malformed path is never joined to
   the workspace by guesswork.

A stale socket from a crashed process is handled by the unlink-then-bind step,
so it never blocks a launch. Two first launches that start at the same instant
are best effort and may both open a window; the instance that ends up owning
the socket path receives later requests. If the listener disappears after the
first path was delivered, the sender exits instead of opening a second window.

### Launch path arguments (implemented)

`forcecraft-gui [--] PATH...` accepts local files and folders:

- the executable name is skipped; leading-dash arguments are treated as
  unknown options, except that `--` makes the remaining arguments literal;
- duplicates are removed and the list is bounded to 16 paths of at most 4,096
  bytes; arguments with a newline, carriage return or NUL are refused;
- a relative path is resolved against the launch directory;
- each path is canonicalised before it can move the selection, so `..` and a
  symlink that leave the workspace are refused;
- a path that does not exist inside the workspace is reported as missing, and
  an unmapped depot path is reported as unmapped;
- the client applies the path after the first load settles, selects the file in
  the Files view, and leaves a visible status and log message on failure.

The depot tree is preferred for a tracked file; the workspace tree covers a
local, ignored or not-yet-added file. Opening a folder selects it in the
workspace tree. A path outside the workspace is never opened, added, moved or
deleted by this route.

### Windows (groundwork only)

Windows has no socket listener, so each launch is a separate process and
window. A launch path is applied in that new process. The native-service
installer does not ship, and no Windows desktop association file, registry
fragment or CI target exists. This is build groundwork, not a support claim.

### macOS (unsupported)

The source shares the Unix `cfg` branch, but no build, package, installer,
association metadata or test covers macOS. Do not describe the Unix socket as
a macOS feature.

The Window menu keeps **Reuse Existing Instance…** disabled on every platform;
its tooltip and the System Info row state the Unix socket mechanism and the
non-Unix fallback.

The settings file and socket are per user. On a shared host, the `0600` mode
and per-user name keep another account from sending focus or path requests, and
`XDG_RUNTIME_DIR` keeps the socket out of a world-writable directory when the
session sets it.

## 4. Packaging contents

The Linux tarball carries the binaries and the server installer only. It does
not carry a `.desktop` file, icon theme entry, MIME XML or a copy of the
registration script. The server installer stays server-only and creates no
association. The registration script in this repository is the supported
manual path for a checkout; shipping it in the archive and running it from a
package hook remain `[PENDING]`.

The packaging check
[`scripts/check-release-tarball.sh`](../scripts/check-release-tarball.sh)
verifies the archive layout and notice set, not desktop integration. The
desktop registration check is
[`scripts/tests/test-install-gui-desktop.sh`](../scripts/tests/test-install-gui-desktop.sh).

## 5. What remains for association packaging

The client and script now cover the runtime path:

1. parse local file/folder arguments without treating unknown flags as paths —
   done;
2. forward those paths to the running instance over the existing socket
   protocol — done;
3. select the path after the workspace mapping resolves it, with a visible error
   when it is outside the workspace or missing — done;
4. add the `.desktop` `MimeType=` line and `%f` — done in the per-user script.

Still open:

- carry the registration script and a desktop entry in the release tarball or a
  package post-install hook;
- provide a Windows registry/installer association fragment, which would need
  a supported Windows artifact first;
- provide a macOS document type or UTI, which is out of scope because macOS is
  unsupported.

Until the packaging step lands, the tarball is honest about shipping the binary
without a menu entry.

## 6. Test coverage

The Unix single-instance and launch-path round-trip is covered by GUI tests
under `instance_socket_tests` and `os_integration_tests` in `Gui/src/main.rs`:

- the focus line and an `open` path are delivered to the listener;
- a path request with no listener reports no existing instance;
- argument parsing skips unknown options, honours `--`, de-duplicates, and
  refuses newline/oversized values;
- the instance protocol keeps `focus` and round-trips one path, including
  spaces and a tab;
- a workspace file is selected in the tree and the Files view;
- a sibling directory, a missing file and an unmapped depot path are refused
  with distinct reasons.

Windows and macOS single-instance behaviour is not tested because those targets
are not supported. The desktop entry generator has its own shell check,
`scripts/tests/test-install-gui-desktop.sh`; no test claims a Windows or macOS
association.
