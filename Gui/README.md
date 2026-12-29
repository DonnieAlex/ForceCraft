# ForceCraft GUI

Desktop client for ForceCraft, built with egui/eframe on the same client core
as `fcc`.

## Build and run

From the repository root:

```sh
cargo build --release -p forcecraft-gui
./target/release/forcecraft-gui
```

The window works on Wayland or X11 and needs no system GUI toolkits beyond the
usual Wayland/X11 client libraries.

## Platform support and OS integration

Linux x86_64 is the supported target for the desktop GUI, and
`forcecraft-linux-x86_64.tar.gz` is the only release archive that includes it.
The Windows release archive (`forcecraft-windows-x86_64.zip`) ships the server,
CLI client and service installer only; the desktop GUI is not built, packaged
or supported on Windows, and no Windows GUI artifact or desktop association
exists. macOS is not supported. See
[decision 0007](../docs/decisions/0007-macos-support.md) for the scope and the
prerequisites for any future macOS support.

The client can open a selected local file through a chosen program (**Open
With…**), remember that choice per extension, and reveal a path in the tree or
the desktop file manager (**Show In**). It does not register a file association
by itself: the **Register File Associations with the OS…** menu item is
disabled. Linux has an explicit per-user desktop-entry script that advertises
Open With without changing the default, but no installer or package hook ships
it yet, and there is no registry or macOS document-type registration.
`forcecraft-gui [--] PATH...` accepts a local launch path and selects it in the
running window.

On Unix a second launch focuses the running window through a private per-user
socket (mode `0600`, path derived from `XDG_RUNTIME_DIR` or overridable with
`FORCECRAFT_GUI_SOCKET`); a stale socket or a failed bind starts a new window.
Windows has no single-instance listener, so each launch is a separate process;
macOS is unsupported and untested. See
[`docs/os-integration.md`](../docs/os-integration.md) for the full behaviour and
the optional manual menu launcher.

## Layout

- Region stack: 24 px menu bar, 66 px toolbar, 39 px address bar, a 789 px
  repository/worktree pane with an 8 px splitter, the tabbed content pane, a
  38 px details strip (35 px tabs), a 273 px log pane and a 24 px status bar.
- Nine menus: File, Edit, Search, View, Actions, Connection, Tools, Window,
  Help, with nested submenus, shortcuts, check marks, disabled items and dynamic
  labels such as `Refresh '<name>'` and `Edit Stream '<name>'`.
- Toolbar with Refresh, Get Latest, Submit, Checkout, Add, Delete, Revert, Diff,
  Timelapse, Revgraph and Cancel.
- Six primary views: Files, Pending, History, Workspaces, Submitted and Streams,
  plus optional Branches, Labels, Jobs and Stream Graph views opened from the
  tab strip.
- Per-view filter bars, sortable tables, expandable changelist rows, a
  collapsible details strip and a Log/Dashboard bottom pane.
- Tree navigation: click a folder's side triangle to expand or collapse it;
  double-click a file to open it in the system-defined editor.
- Tree context menus: Mark for Add (untracked files only), Mark for Delete
  (tracked files only), Check Out (tracked files only), and Delete Local File
  (untracked files only), plus **Show In > Depot / Workspace / File Browser**.
- Multi-select changelist files with Ctrl/Cmd-click (`Shift` range selection is
  not yet implemented). Right-click **Revert Files** or **Revert Unchanged
  Files** reverts only the selected file rows; the same action on a changelist
  row reverts all files in that changelist.
- Workspace and depot file icons, Files-table rows and expanded pending
  changelist files show overlays: green check (current), amber triangle (not
  latest), red check (checked out), red plus (marked for add), and red minus
  (marked for delete). Checked-out files that are no longer at head show both
  the red check and amber triangle. These overlays come from the server's
  `files`, `opened`, and `have` records, not from static decoration.
- Dialogs: Preferences, Open Connection, New Workspace, New Pending Changelist,
  About and Unloaded Streams. The connection, workspace, add, submit and client
  spec dialogs are live; secondary pages are marked as stubs.

## Data

The GUI starts with empty tables and no workspace state. The depot tree, file
list, pending changelists, history, workspaces and streams are populated only
after a successful connection and command against the configured server and
workspace. There is no built-in demo workspace or sample depot data.

On a new connection, use **Connection > New Workspace** to create the client
spec and local root, then use **Files**, **Add** and **Submit** to populate the
depot. Settings are stored per user in `~/.forcecraft_gui.conf` (0600).

See [`docs/CROSS_MACHINE_TEST.md`](../docs/CROSS_MACHINE_TEST.md) for the
server/client acceptance path.

## Assets

All icons are original SVGs in `assets/icons/` drawn on a 128×128 grid with a
flat, high-contrast style. No third-party client artwork, logos or branding is
included.

## Current scope

Implemented: connection/trust/ticket handling, background command worker,
streaming log with filtering/copy/clear, settings persistence, the main-window
layout and the primary/secondary views, context menus, column chooser, details
forms, live workspace creation, add/submit, and client-spec editing.

Not yet implemented: mapping editing in New Workspace beyond the default
`//depot/...` view, live data in the New Pending Changelist tables, non-primary
Preferences pages, column visibility toggles, thumbnail view modes, saved
filters, side-by-side diff and multi-file selection.
