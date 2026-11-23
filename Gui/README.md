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
- Commands: **Info**, **Depots**, **Files** (`//...`), **Opened**, **Changes**,
  and **Sync selected** from the depot file list.
- Streaming output pane with error highlighting; commands run on a worker
  thread so the UI stays responsive.
- TLS uses the same trust-on-first-use pin store as `fcc`; run
  `fcc trust -y` once for a self-signed server.
- Tickets use the same ticket file as `fcc`; log in with `fcc login` (or enter
  the password in the panel for password-based commands).

## Not yet implemented

- Spec editing forms (`client`, `label`, `branch`, `stream`, …) and `-i` input.
- Diff viewer, changelist editing, shelve/submit workflows.
- File tree grouped by directory (flat list for now), icons, and drag/drop.
- Trust management UI and progress bars for large transfers.

The core already supports these protocol paths; the GUI is a thin layer and can
grow feature by feature. P4V is used only as a black-box visual reference for
layout ideas; no vendor assets or code are copied.
