# OS integration and platform support

Status: **Linux x86_64 is the supported target.** Windows has build groundwork
but no supported artifact. macOS is not supported.

This page records what the desktop client and the installers actually do with
the operating system: file associations, the in-app Open With map, Show In and
single-instance focus. It separates implemented behaviour from the packaging
gaps so a launcher is not promised something the client cannot do.

## 1. Platform support

| Target | Status | What ships |
|---|---|---|
| Linux x86_64 | Supported | The only published artifact: `forcecraft-linux-x86_64.tar.gz` with the server, proxy, broker, `fcc`, `forcecraft-gui` and the Linux systemd installer. CI builds and tests on Rocky Linux 9. |
| Windows x86_64 | Build groundwork only, not a supported target | A native-service PowerShell installer and Windows-specific source branches exist in the tree. No release archive is published, the Windows installer is not in the tarball, and no CI job builds or runs it. Treat any Windows result as unverified work in progress. |
| macOS | Not supported | No build, package, installer, service definition, association metadata or CI target. The few platform branches in the source are unmaintained fallbacks, not a support claim. |

The server guide states the same support boundary for service installation:
[`Server/INSTALLATION_INSTRUCTIONS.md`](../Server/INSTALLATION_INSTRUCTIONS.md).
The operator-run Windows service smoke checklist, with its current
`[PENDING]` live status, is [`windows-service-smoke.md`](windows-service-smoke.md).
Release packaging and the notice set are described in
[`docs/release-clean-room.md`](release-clean-room.md).

## 2. File associations

No installer, package or post-install step registers a file association:

- the Linux tarball and `scripts/install-server-linux.sh` write no
  `.desktop` file, MIME definition or `xdg-mime` default;
- there is no Windows registry association or installer fragment;
- there is no macOS document type, UTI or `Info.plist` entry.

The running client cannot change OS associations either. The File menu item
**Register File Associations with the OS…** is present but disabled, and the
System Info page reports associations as **In-app only**. This is deliberate,
not an unfinished packaging checkbox: the client does not read path arguments
at launch and a second launch forwards only a focus request (section 3). An OS
association would therefore start or raise the window without opening the
chosen file, which is worse than an honest gap.

What does exist is an in-app map:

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

These entries are private to ForceCraft. Other applications are not affected,
and ForceCraft is not offered as a handler for any file type.

### Manual menu launcher (optional)

A user who wants the client in the application menu can add a launcher by hand.
This starts the client only; it claims no file types:

```ini
[Desktop Entry]
Type=Application
Name=ForceCraft
Comment=Version control client
Exec=/usr/local/bin/forcecraft-gui
Terminal=false
Categories=Development;
```

Save it as `~/.local/share/applications/forcecraft-gui.desktop`. An `Icon=` key
may point at an installed copy of the project mark; the release tarball does
not install an icon theme file. Do not add `MimeType=`, `%f` or `%U` until the
client consumes launch paths (section 5).

## 3. Single-instance behaviour

### Unix (implemented)

On Linux and other Unix targets the client is single-instance by focus, not by
document:

1. At startup the process derives a socket path. `FORCECRAFT_GUI_SOCKET`
   overrides it. Otherwise it is
   `<XDG_RUNTIME_DIR or the system temp directory>/forcecraft-gui-<user>.sock`,
   where `<user>` is `USER`, falling back to `USERNAME` and then `user`, with
   characters outside `[A-Za-z0-9]` replaced by `_`.
2. The process tries to connect. If an existing instance accepts, it writes the
   single line `focus`, flushes, and exits successfully. The running instance
   receives the line and focuses its main viewport.
3. If the connect fails, the socket file is unlinked and a listener is bound in
   its place. The socket is restricted to mode `0600`. A bind or listener
   failure is not fatal: the client continues and opens a normal window.
4. The listener reads one line per connection and forwards non-empty lines to
   the UI thread. Only `focus` has an effect; other messages are ignored.

A stale socket from a crashed process is handled by the unlink-then-bind step,
so it never blocks a launch. Two first launches that start at the same instant
are best effort and may both open a window; the instance that ends up owning
the socket path receives later focus requests.

Windows has no listener, so each launch is a separate process and window.
macOS is not supported: the source shares the Unix `cfg` path, but no build,
package or test covers it, and it is not a support claim. The Window menu keeps **Reuse Existing Instance…** disabled on every
platform; its tooltip and the System Info row state the Unix socket mechanism
and the non-Unix fallback.

The settings file and socket are per user. On a shared host, the `0600` mode
and per-user name keep another account from sending focus requests, and
`XDG_RUNTIME_DIR` keeps the socket out of a world-writable directory when the
session sets it.

### Launch path arguments (not forwarded)

The client reads no command-line path arguments. `main` does not inspect
`std::env::args`, and the second-launch message is the fixed literal `focus`;
there is no path channel over the socket. Opening a file or folder by dragging
it onto the window is the supported local workflow (the OS drop path), and
**Open** inside the client uses the workspace selection.

Consequently:

- `forcecraft-gui /path/to/file` opens the normal window and ignores the path;
- a second launch while a window is open focuses that window and discards the
  path;
- an OS file association would appear to open files but would not.

## 4. Packaging contents

The Linux tarball carries the binaries and the server installer only. It does
not carry a `.desktop` file, icon theme entry, MIME XML, `update-desktop-database`
hook or association script, and the installer does not create one. That is the
explicit gap this issue records; the in-app Open With and Show In paths are the
supported substitutes.

The packaging check [`scripts/check-release-tarball.sh`](../scripts/check-release-tarball.sh)
verifies the archive layout and notice set, not desktop integration.

## 5. What would make associations possible

Registering ForceCraft as a handler needs all of the following, in order:

1. parse local file/folder arguments in `main` without treating unknown flags
   as paths;
2. forward those paths to the running instance over the existing socket
   protocol instead of sending only `focus`;
3. open or reveal the path after the workspace mapping resolves it, with a
   visible error when it is outside the workspace;
4. only then add a `.desktop` `MimeType=` line and `%f`/`%U`, a Windows
   association fragment and a macOS document type, and ship those files in the
   tarball.

Until step 1 exists, no installer should register an association.

## 6. Test coverage

The Unix single-instance round-trip is covered by GUI tests under
`instance_socket_tests` in `Gui/src/main.rs`:

- the focus line is delivered to the listener;
- the socket file is created with mode `0600`;
- an absent socket reports no existing instance, so startup proceeds.

Windows and macOS single-instance behaviour is not tested because those targets
are not supported. File-association registration has no test because no code
implements it.
