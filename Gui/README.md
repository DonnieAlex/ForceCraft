# ForceCraft GUI

Desktop client for ForceCraft, built with [egui/eframe](https://github.com/emilk/egui)
on the same clean-room client core as `fcc`.

## Build and run

From the repository root:

```sh
cargo build --release -p forcecraft-gui
./target/release/forcecraft-gui
```

The window works on Wayland or X11. It needs no system GUI toolkits beyond the
usual Wayland/X11 client libraries.

## Current scope (MVP)

- Connection panel: server (`host:port` or `ssl:host:port`), user, client,
  password, workspace root, insecure-TLS toggle.
- Commands: **Info**, **Login**, **Logout**, **Trust server**, **Depots**,
  **Files** (`//...`), **Opened**, **Changes**, **Sync all/selected**,
  **Print**, **Diff**, **Edit**, **Revert**, **Revert all**, **Submit** with a
  change description, and **Describe change**.
- Collapsible depot file tree; selection drives print/diff/edit/sync/revert.
- Pending change numbers parsed from `opened`, selectable for submit/describe.
- Editable client spec (`Load`/`Save` through `-o`/`-i`).
- Settings persisted in `~/.forcecraft_gui.conf` (0600, password never saved);
  output pane is monospace with copy and clear.
- Original flat SVG icons (128×128, in `assets/icons/`) on toolbar actions,
  workspace tabs, panel headings, and the file tree; P4V is only a visual
  reference, no vendor assets are used.
- Streaming output pane with error highlighting; commands run on a worker
  thread so the UI stays responsive.
- TLS uses the same trust-on-first-use pin store as `fcc`; run
  `fcc trust -y` once for a self-signed server.
- Tickets use the same ticket file as `fcc`; log in with `fcc login` (or enter
  the password in the panel for password-based commands).

## Not yet implemented

- Spec editing for `label`, `branch`, `stream`, `depot`, and other types
  (only the client spec has an editor).
- Side-by-side diff viewer and syntax coloring (diff text appears in output).
- Shelve/unshelve, resolve, and multi-file selection.
- Progress bars and cancel for large transfers.

The core already supports these protocol paths; the GUI is a thin layer and can
grow feature by feature. P4V is used only as a black-box visual reference for
layout ideas; no vendor assets or code are copied.
