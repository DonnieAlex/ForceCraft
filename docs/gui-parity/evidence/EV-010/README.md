# EV-010 — live GUI acceptance run (2026-11-27)

Disposable server-backed run of the `forcecraft-gui` client against a fresh
ForceCraft server and a real workspace. The run verifies that the views and
dialogs render live server state rather than demo rows; it does not replace the
per-task acceptance checks that need multi-step interaction (noted below).

## Environment

- Server: `target/release/forcecraft` with
  `FORCECRAFT_PORT=17772`, `FORCECRAFT_ROOT=/tmp/opencode/fc-gui/root`
- Client workspace: `accept-ws`, user `accept`, root `/tmp/opencode/fc-gui/ws`
- View: `//depot/... //accept-ws/...`
- GUI: `target/debug/forcecraft-gui` (build clean), settings file containing
  only `server`, `user`, `client`, `cwd`, `insecure`, `ui.version`.

## Seeded data

- Initial submit: `src/hello.txt`, `src/util.rs`, `docs/readme.md`,
  `assets/pixel.png`.
- Second submit: `hello.txt` revision 2 (`Update hello text`).
- Pending: `hello.txt` revision 3 edit in numbered changelist 3
  (`Pending work for acceptance`), plus a `util.rs` edit.
- Specs: label `LAB-1`, branch `BR-1`, job `JOB-001`, group `accept-group`,
  user `tester`, stream depot `streams`, streams `//streams/main` (mainline)
  and `//streams/dev` (development, parent `//streams/main`).

Commands used are ordinary `fcc` client commands (`client -i`, `add`,
`submit`, `edit`, `change -i`, `label -i`, `branch -i`, `job -i`, `group -i`,
`user -i`, `depot -i`, `stream -i`). The server and workspace are disposable;
no system services were created.

## Capture mechanism

The GUI has acceptance-only environment hooks (documented in
`ORCHESTRATION.md`): `FORCECRAFT_GUI_SCREENSHOT` writes the rendered frame as a
PPM and optionally exits, and `FORCECRAFT_GUI_SELECT`, `_OPEN` and `_FIND`
select a path / open a selection-driven view / run a Find File query. These are
inert in normal use.

## Observed results

| Screenshot | Task | Observation |
|---|---|---|
| `01-files-workspace.png` | P0-14, P1-16 | Files lists four depot files with head revision, have revision, type, status, pending action and changelist. The workspace tree is the live client root `/tmp/opencode/fc-gui/ws`, with `#2 <text> · edit` overlays. |
| `02-pending.png` | P0-3, P0-9 | Pending view shows the default and numbered pending changelists, the edited file, filters and details tabs. |
| `03-submitted.png` | P1-15 / P0-14 | Submitted changes list live history. |
| `04-history.png` | P1-15 | File history shows revisions `#2` and `#1` with change, date, user, filetype, action and description; filters and Get Rev / Diff Prev / Diff 2 / Preview / Annotate / Copy actions are present. |
| `05-streams.png` | P1-6 | Streams lists `//streams/dev` (development, parent `//streams/main`) and `//streams/main` (mainline). |
| `06-workspaces.png` | P0-7, P1-16 | Workspaces lists `accept-ws` with owner, date and the real root `/tmp/opencode/fc-gui/ws`. |
| `07-branches.png` | P1-5 | Branches lists `BR-1` from the live spec list. |
| `08-labels.png` | P1-5 | Labels lists `LAB-1` with date and owner. |
| `09-jobs.png` | P1-5 | Jobs lists `JOB-001`, status `open`, user and description. |
| `10-groups.png` | P1-4 | Groups lists `accept-group` with users and description. |
| `11-stream-graph.png` | P1-13 | Stream Graph renders the live `main → dev` hierarchy, type styling, picker/filters, hint note, zoom/width controls and legend. |
| `12-dashboard.png` | P1-12 | Dashboard counts match the server: 1 pending changelist, 2 open files, 4 recent submitted changes, 4 have revisions, 1 job, 0 fixes, 0 out-of-sync; resolve-needed is explicitly unsupported, MOTD/What’s New are explicitly unavailable, update check is marked a local placeholder. |
| `13-find-file.png` | P1-14 | Find File ran `*.txt` against `//depot/...` and returned one live row with path, revision, action, change and filetype. Date/size show `—` with the note that `files` does not report them. Find Text/Search Service are disabled with reasons. |
| `14-revision-graph.png` | P1-1 | Revision Graph shows `#1 add` and `#2 edit` nodes/edges, filters, node details, SVG export enabled, PNG/PDF disabled with reasons. |
| `15-time-lapse.png` | P1-2 | Time-lapse View loaded revisions `#1–#2`, rendered line numbers, per-line attribution, legend and revision/line details. |
| `16-diff.png` | P0-4 | In-app diff of head vs workspace for `hello.txt` with combined/side-by-side, chunk navigation, whitespace control and export. |
| `17-preview.png` | P1-3 | Preview pane renders the workspace text of `hello.txt` with line numbers. |
| `18-connection.png` | P1-7 | Connection dialog shows the live profile, recent/favourite selectors, environment access and the saved-setting sources. |
| `19-notifications.png` | P1-17 | Notification Center shows the local update-check placeholder, severity filters, dismiss controls and explicitly unavailable MOTD/What’s New sources. |
| `20-menu-file.png` | P0-13 | File menu renders real commands and disabled items with no silent placeholders (`Print...` disabled without a backend, `Cancel Operation` disabled while idle). |
| `21-menu-actions.png` | P0-13 | Actions menu disables selection-dependent commands; no `Noop` entries. |
| `22-menu-view.png` | P0-13 | View menu: tree/view actions are wired or disabled with reasons. |
| `23-menu-tools.png` | P0-13 | Tools menu: custom tools, HTML tools and disabled administration entries. |
| `24-context-header.png` | P0-13 | Table-header context menu: column toggles, Export, Print Preview and the disabled print backend. |
| `25-jobs-views.png` | P2-2 | Jobs view selector, New/Save As/Edit/Rename/Delete/Use in Pending, query preview and note that file-path filtering is unavailable. |
| `26-job-view-builder.png` | P2-2 | New Job View builder with field/operator/value rows, query preview, Copy and inline name validation. |
| `27-image-diff-side-by-side.png` | P2-3 | PNG revision vs workspace in Side-by-side mode with dimensions, byte sizes and format/limits notes. |
| `28-image-diff-overlay.png` | P2-3 | Overlay mode at 50% opacity. |
| `29-image-diff-slider.png` | P2-3 | Slider mode with the draggable divider. |
| `30-image-diff-tween.png` | P2-3 | Tween mode (crossfade). |
| `31-folder-diff.png` | P2-3 | Folder Diff: changed/unique classification, counts, filters and pair actions. |
| `32-folder-diff-changed-filter.png` | P2-3 | Folder Diff filtered to Changed only. |
| `33-system-info.png` | P2-11 | System Info: app/server versions, connection, workspace root source, TLS/trust state, paths, OS and explicit unavailable fields; credential value never shown. |
| `34-debugging-info.png` | P2-11 | Debugging Info: bounded log, redaction notice, connection summary, active job/tabs/notifications, recent commands/errors, Copy/Save. |
| `35-whats-new.png` | P2-11 | Local What’s New notes, explicitly non-authoritative with no network feed. |
| `36-menu-help.png` | P2-11 | Help menu with System Info, Debugging Info, What’s New, local documentation, and disabled online help/support/MOTD with reasons. |
| `37-open-with.png` | P2-12 | Open With: resolved local target, extension key, program/arguments, remember/default options, and explicit OS-association/single-instance limits. |
| `38-manage-associations.png` | P2-12 | Manage Associations: per-extension program/args, default-on-open, save/remove/reset, and the in-app-only scope note. |
| `39-thumbnails-120.png` | P2-4 | Files in Thumbnails 120: real PNG thumbnails for local images; text/depot-only cells show icons with "not an image"/format reasons. |
| `40-thumbnails-160.png` | P2-4 | Thumbnails 160 mode. |
| `41-date-format-iso-submitted.png` | P2-9 | Submitted changes rendered with the ISO date format. |
| `42-date-format-iso-history.png` | P2-9 | File history dates use the same formatter. |
| `43-unloaded-surface.png` | P2-1 | Unloaded Workspaces tab shows the archived workspace with owner/root/date/description, filters, Reload and section tabs. |
| `44-unloaded-reloaded.png` | P2-1 | After Reload, the workspace is gone from the archived list (0 archived workspaces) and the server confirms `Client w reloaded.` |
| `45-context-menu-prefs.png` | P2-13 | Context Menus preference: object selector, per-item visibility, move up/down, reset, preview. |
| `46-double-click-prefs.png` | P2-13 | Double Click preference matrix per object type with unsupported actions explained. |
| `47-context-menu-default.png` | P2-13 | Default tree-folder context menu includes “Folder History”. |
| `48-context-menu-hidden.png` | P2-13 | Same menu with “Folder History” hidden via the persisted preference. |
| `49-torn-off-pending.png` | P1-8 | Pending torn off: it is absent from the main tab strip and the Window menu lists “Main Window” and “Pending Changelists — torn off”. `xprop` showed two separate ForceCraft windows. |
| `50-docked-pending.png` | P1-8 | After Dock: one window, “No torn-off windows” in the Window menu, Pending Changelists restored to the tab strip, and `ui.torn` cleared. Restart restored the torn window before docking. |

## Not covered by this run

These require input automation or multi-step interaction and remain open for a
supervised acceptance run:

- filtering/zooming/exporting from the revision graph and stream graph;
- stepping TLV revisions and changing color modes;
- activating a Find result, folder history, history filter and revision
  actions (Get Rev/Diff/Annotate);
- tree toggles (hidden/ignored/deleted/type) and expansion-survives-refresh;
- stream create/edit/populate/unload, spec create/edit/delete round-trips;
- submit/shelve/resolve workflows, bookmarks/Go To, custom tools and HTML,
  print/export dialogs;
- connection loss/reconnect and dismissal persistence across restarts.

Statuses therefore remain `Implemented (live verification pending)` until each
task’s own acceptance check is exercised and recorded.

| `54-typemap-editor.png` | Server typemap editor: ordered rows, comments, effective examples, test path. |
| `55-typemap-saved.png` | GUI save round-trip, accepted and reloaded. |
