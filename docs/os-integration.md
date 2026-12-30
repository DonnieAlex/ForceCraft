# OS integration and platform support

Status: **Linux x86_64 is the supported deployment target and the only
platform with the desktop integration artifact.** The release also publishes
the flat 17-entry Windows x86_64 archive `forcecraft-windows-x86_64.zip` with
the same five release executables, SBOM and notice set as the Linux tarball,
built as x86_64 PE binaries. Each platform ships exactly two installers: one
for the server and one for the clients (GUI and CLI). All five are PE-checked
and string-scanned; the
`forcecraft.exe`/`fcc.exe` service path and the per-user
`install-user-windows.ps1` install/uninstall path are live-smoke tested from
the unpacked archive in CI on `windows-latest`, and the checksum is published
without a detached signature. Windows desktop association and the
single-instance listener remain unsupported, and the Windows installers are not
in the Linux tarball. macOS is not supported; the scope and the prerequisites for any future
support are recorded in [decision 0007](decisions/0007-macos-support.md).

This page records what the desktop client and the installers actually do with
the operating system: file associations, launch paths, the in-app Open With
map, Show In and single-instance focus. It separates implemented behaviour from
the remaining packaging gaps so a launcher is not promised something the client
cannot do.

## 1. Platform support

| Target | Status | What ships |
|---|---|---|
| Linux x86_64 | Supported | `forcecraft-linux-x86_64.tar.gz` (17 flat entries) with the server, proxy, broker, `fcc`, `forcecraft-gui`, `install-server-linux.sh`, `install-client-linux.sh`, the original `forcecraft.svg`, installation guide, SBOM and notice set; the only archive with desktop registration. CI builds and tests on Rocky Linux 9. |
| Windows x86_64 | Release archive with five PE binaries; service path live-smoke tested | `forcecraft-windows-x86_64.zip` (17 flat entries) is published beside the Linux tarball with `forcecraft.exe`, `forcecraft-proxy.exe`, `forcecraft-broker.exe`, `fcc.exe`, `forcecraft-gui.exe`, `install-server-windows.ps1`, `install-user-windows.ps1`, the installation guide and service checklist, SBOM and notice set. All five binaries are release-built, PE-checked and string-scanned; only the `forcecraft.exe`/`fcc.exe` service path and the per-user `install-user-windows.ps1` flow are live-smoke tested from the unpacked archive on `windows-latest`, and the checksum is checksum-only. Windows desktop association and the single-instance listener remain unsupported, and the Windows installers are not in the Linux tarball. |
| macOS | Not supported | No build, package, installer, service definition, association metadata or CI target. The few platform branches in the source are unmaintained fallbacks, not a support claim. See [decision 0007](decisions/0007-macos-support.md). |

The server guide states the same support boundary for service installation:
[`Server/INSTALLATION_INSTRUCTIONS.md`](../Server/INSTALLATION_INSTRUCTIONS.md).
The Windows service checklist, including the live CI validation record, is
[`windows-service-smoke.md`](windows-service-smoke.md).
Release packaging and the notice set are described in
[`docs/release-clean-room.md`](release-clean-room.md).

## 2. File associations

The desktop client still does not register OS associations by itself. That is a
deliberate boundary: a running application should not edit the user's MIME
database behind their back, and the server installer is server-only. Linux has
one explicit, per-user client installer that also performs desktop
registration; the former separate registration helper has been removed and its
options now live in `install-client-linux.sh`.

### Linux desktop registration (implemented; opt-in from the tarball)

[`scripts/install-client-linux.sh`](../scripts/install-client-linux.sh) is
shipped beside `forcecraft-gui` in the release tarball. Besides installing
`fcc` and `forcecraft-gui` and writing the PATH block, it writes one
`.desktop` entry and the scalable icon for the current user:

- default directory:
  `$HOME/.local/share/applications` (override with `--desktop-dir`);
- with no `--source-dir`, it resolves the binaries beside the script first, so
  an unpacked tarball installs the GUI that came with it; `--source-dir DIR`
  checks `DIR` first, then the script directory and `target/release`;
- `Exec` names the installed binary and appends `%f`, so the desktop passes
  exactly one selected file;
- the default `MimeType=` line advertises the types ForceCraft can actually
  open as local paths. Installing the entry is an **Open With** advertisement;
  it never changes a default. The supported set is:

  | MIME type | Why the client handles it |
  |---|---|
  | `text/plain` | Line-based text preview and diff; the original advertised type. |
  | `text/markdown` | Markdown documents are opened as workspace text. |
  | `text/x-rust`, `text/x-python`, `text/x-shellscript` | Source and script files are previewed and diffed as text. |
  | `text/x-csrc`, `text/x-chdr` | C source and headers are opened as workspace text. |
  | `application/json`, `application/yaml` | Configuration files are read as text; the GUI does not parse their structure. |
  | `image/png` | PNG is the one format this build decodes for preview, thumbnails, image diff and time lapse. |

  `--mime LIST` accepts a subset of that set, for example
  `--mime "text/plain;text/x-rust;"`. A well-formed type outside the set is
  refused with a reason rather than silently advertised:

  | Refused type | Reason given |
  |---|---|
  | JPEG, GIF, BMP, WebP, TIFF, SVG | The image paths measure other formats' headers but only decode PNG pixels in this build. |
  | PDF and PostScript | The GUI has no document renderer. |
  | Audio and video | The GUI has no audio or video preview. |
  | Binary and executable types | Binary bodies are not previewed; an external Open With program is the honest route. |
  | `inode/directory` | Folders are selected by workspace path, not by a desktop document association. |
  | Any other well-formed type | It is not a text/config type or PNG that the GUI previews or diffs. |

- `--default` runs `xdg-mime default forcecraft.desktop <type>` only for a type
  whose current default is empty or already this entry. An existing default is
  kept with an explicit message; an unreadable default is treated as owned by
  another handler;
- `--dry-run` prints the entry and every planned command without writing
  anything, changing a default or querying one;
- `--uninstall` removes the binaries, marked PATH block, desktop entry and
  matching icon, and leaves defaults alone. A default this script set for a
  previously unset type is not rewritten; with the entry gone, the desktop
  resolves that type from its remaining handlers.

The script requires no root. It validates managed directories against `$HOME`,
the syntax of every MIME type and its membership in the supported set, quotes
the `Exec` token, refreshes the desktop database when the tool exists, and
fails closed on a missing binary, an invalid value or an unsupported type with
a reason. No display, session manager or `xdg-mime` is needed for the plain
install, so the step is safe in a headless install. `--no-gui` installs only
the CLI, and `--no-cli` installs only the GUI binary, desktop entry and icon.

After unpacking the tarball, installation is a separate, user-run step:

```sh
mkdir forcecraft-package
tar -xzf forcecraft-linux-x86_64.tar.gz -C forcecraft-package
cd forcecraft-package                 # the archive is flat, not versioned
./install-client-linux.sh             # install both clients and advertise the supported types
# ./install-client-linux.sh --dry-run
# ./install-client-linux.sh --mime "text/plain;image/png;"
# ./install-client-linux.sh --default
# ./install-client-linux.sh --uninstall
```

Unpacking alone writes no association; the server installer remains
server-only and never acts as a desktop hook. The
[`scripts/tests/test-install-client-linux.sh`](../scripts/tests/test-install-client-linux.sh)
check covers the dry run, the generated entry, every registered type, invalid
MIME, refusal reasons, `--default` behaviour, uninstall and icon ownership
checks, idempotent reinstall and a headless install. The packaged path is
covered by
[`scripts/tests/test-release-tarball-desktop.sh`](../scripts/tests/test-release-tarball-desktop.sh).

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

### Windows (release archive; desktop integration unsupported)

Windows has no socket listener, so each GUI launch would be a separate process
and window, and a launch path would be applied in that new process. No Windows
desktop association file or registry fragment exists, and Windows
single-instance focus is not supported. For binary/package parity with the
Linux archive, the flat 17-entry `forcecraft-windows-x86_64.zip` release archive
ships all five Windows x86_64 PE executables — `forcecraft.exe`,
`forcecraft-proxy.exe`, `forcecraft-broker.exe`, `fcc.exe` and
`forcecraft-gui.exe` — beside the two Windows installers (`install-server-windows.ps1`
for the server and the per-user `install-user-windows.ps1` for the clients;
the former elevated-prompt wrapper has been removed). The client installer puts
the CLI in the user bin directory on
Path, desktop client with a Start Menu shortcut and an embedded original icon;
no desktop association), the installation guide, the service checklist, the
SBOM and the notice set. Every
binary is release-built, PE-checked and string-scanned, but the runtime
behaviour of `forcecraft-proxy.exe`, `forcecraft-broker.exe` and
`forcecraft-gui.exe` on Windows is not live-smoke tested; the packaged
`forcecraft.exe`/`fcc.exe` service install/start/stop/protocol/uninstall path is
live-smoke tested from the unpacked archive in CI (see the table above and
[`windows-service-smoke.md`](windows-service-smoke.md)). The archive has no
desktop association and its checksum is not accompanied by a detached
signature.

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

Each platform ships exactly two installer scripts: `install-server-linux.sh`
and `install-client-linux.sh` on Linux, `install-server-windows.ps1` and
`install-user-windows.ps1` on Windows. The Linux tarball (17 flat entries)
carries the five binaries, those two Linux installers, the original
`forcecraft.svg` icon, `INSTALLATION_INSTRUCTIONS.md`, `USER-GUIDE.md`, the SBOM
and the notice set. It carries no prebuilt `.desktop` file, icon theme entry or MIME XML, and
no package hook runs on unpack. Running the client installer is the documented,
opt-in per-user step; the server installer stays server-only and creates no
association.

The single allowed icon in the archive is `forcecraft.svg`, a release copy of
the original ForceCraft mark (`assets/logo/forcecraft-mark.svg`, provenance in
[`ASSETS.md`](../ASSETS.md)), verified byte for byte by the packaging gate.
`install-client-linux.sh` installs it into
`$HOME/.local/share/icons/hicolor/scalable/apps/forcecraft.svg` and writes
`Icon=forcecraft` in the generated `.desktop` entry; `--uninstall` removes
the icon only when it matches the shipped original. Other image/icon files
remain refused by the release gate.

The packaging check
[`scripts/check-release-tarball.sh`](../scripts/check-release-tarball.sh)
verifies the exact 17-entry flat layout, the notice set, `USER-GUIDE.md`, both Linux installer
scripts, the original `forcecraft.svg`, every type the client installer
advertises, its `--mime` and `--default` options, refusal reasons and
`--uninstall`, and the absence of extra icon, association or nested files.
It does not claim that anyone ran the script. The behaviour checks are
[`scripts/tests/test-install-client-linux.sh`](../scripts/tests/test-install-client-linux.sh)
and
[`scripts/tests/test-release-tarball-desktop.sh`](../scripts/tests/test-release-tarball-desktop.sh).

## 5. What remains for association packaging

The client and script now cover the runtime path:

1. parse local file/folder arguments without treating unknown flags as paths —
   done;
2. forward those paths to the running instance over the existing socket
   protocol — done;
3. select the path after the workspace mapping resolves it, with a visible error
   when it is outside the workspace or missing — done;
4. add the `.desktop` `MimeType=` line, `%f` and `Icon=forcecraft` — done in
   the per-user client installer, with only the supported text/config types and
   PNG, plus `--mime` and `--default`;
5. ship that installer in the tarball and document the opt-in post-install
   step — done, with the packaged path verified by the tarball test for every
   type.

Still open:

- automatic registration on unpack, which is deliberately not done: a desktop
  database change stays an explicit per-user action;
- provide a Windows registry/installer association fragment, which would need
  Windows GUI runtime support and testing first (the packaged server/CLI
  service path is CI-verified from the unpacked archive);
- provide a macOS document type or UTI, which is out of scope because macOS is
  unsupported;
- ship a system-wide icon theme or automatic association hook — deliberately
  out of scope for this test-stage installer.

The tarball is honest about shipping the binary and an opt-in registration
script: no menu entry exists until the user runs it.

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

Windows and macOS GUI single-instance behaviour is not tested: Windows desktop
association and the single-instance listener remain unsupported, and macOS is
unsupported. The packaged Windows service path has its own live check,
`scripts/tests/test-windows-service-smoke.ps1`, run by
`.github/workflows/windows.yaml`; it uses only `forcecraft.exe` and `fcc.exe`
and does not claim desktop or proxy/broker runtime behaviour. The
Linux client installer has its own shell check,
`scripts/tests/test-install-client-linux.sh`: dry run, install, every registered
type, a narrow subset, invalid MIME, a refusal for each unsupported category,
`--default` with an existing default kept in place, an unreadable default left
alone and an unclaimed default that is set, uninstall and icon ownership
checks, idempotent reinstall and a headless install. The packaged path has a
second shell check,
`scripts/tests/test-release-tarball-desktop.sh`: a throwaway 17-entry archive,
missing-installer failures, extra-icon, nested-path and substituted-icon
failures, the unpacked client installer finding the shipped binaries,
advertising every type and installing the packaged icon, a packaged refusal,
`--mime` and `--default` behaviour, and uninstall removing the entry, icon and
PATH block without changing defaults. No test claims a Windows or macOS
association.
