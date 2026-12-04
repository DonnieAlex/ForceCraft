# ForceCraft GUI parity — master board

Status: active plan · created 2026-11-26 · client UI only.

This board turns the static comparison in
[`docs/gui-parity-roadmap.md`](../gui-parity-roadmap.md) into trackable work for
the ForceCraft desktop GUI (`Gui/`). Server and `fcc` CLI parity are separate and
already tracked in [`PARITY.md`](../../PARITY.md) and
[`Server/PARITY.md`](../../Server/PARITY.md); do not duplicate that work here.

- Task detail: [`P0.md`](P0.md) · [`P1.md`](P1.md) · [`P2.md`](P2.md)
- Agent rules and file ownership: [`ORCHESTRATION.md`](ORCHESTRATION.md)
- Evidence index and conventions: [`EVIDENCE.md`](EVIDENCE.md)
- Companion source audit (independent, read-only):
  [`SOURCE-AUDIT.md`](SOURCE-AUDIT.md), `action-inventory.csv`,
  `dialog-view-inventory.csv`. The board references it as EV-011; it does not
  replace the roadmap or this board's IDs.

The authoritative feature inventory is the roadmap, not this board. This board
adds IDs, status, ownership, acceptance checks and dependencies so work can be
scheduled and marked complete without rewriting the comparison.

---

## 0. Architecture invariant — server-authoritative

The reference VCS and ForceCraft are **server-authoritative, centralized** systems. This is a hard invariant for every task on this board:

- The server owns depots, file revisions/content, changelists, opened/have state, workspaces, users, groups, protections, tickets, labels, jobs, streams, specs and configuration. The GUI never invents, edits or persists authoritative metadata locally.
- Every mutation is a command to the server (`user-change -i`, `user-submit`, `user-shelve`, `user-move`, `stream -i`, …). UI state updates only from command results and refetches; optimistic UI must reconcile with the server response.
- Local files are **workspace materializations**, not authority. Local edits are pending workspace content until submit; client-side file operations must mirror server records, never replace them.
- Client-side state — filters, saved filters, column widths/order, preview cache, dialog geometry, selection, sort — is presentation only and never authoritative.
- Demo/sample data is display-only, must be visibly non-authoritative, and must never be submitted or treated as server state. (`demo_mode()` is currently hard-false.)
- Caches (have list, file rows, shelves, pending changes) are invalidated/refreshed after mutations and on reconnect.

Known temporary deviations, tracked as blockers, not precedent:

- **P0-6 resolve UI** now uses server-backed resolve records and `-at`/`-ay`/`-af`; the merged editor writes the workspace content and then accepts it as the client-owned merge result (a remote server records that result, and fills in the source when the workspace is untouched).
- **P0-8 rename/move** copies/removes local workspace files because core `move` does not. The server's move record remains authoritative; submit requires the source file to exist.

### Status convention

Rows move `Todo` → `Implemented (live verification pending)` when the code, routing and build gate are complete and committed. They move to `Done` only after a server-backed acceptance run is recorded in `EVIDENCE.md` with the exact commands/observations. Checkboxes in `P0.md`/`P1.md` follow the same rule.

### Branding policy (compatibility exception)

All project text calls the vendor implementation “reference software/client/server”. The only allowed vendor references are **compatibility surfaces**:

- `p4`/`p4d`/`fcc` command names, flags, environment variables and protocol identifiers;
- verbatim command-output text required for byte-compatible responses (for example the spec comment blocks and `typemap -o` help);
- evidence quoted as short identifiers while documenting reference behaviour.

Those strings are isolated (for example `Server/src/spec_help.rs`) and marked compatibility-only. They must never be used for ForceCraft branding, UI labels, marketing or docs prose.

### Status snapshot (2026-11-28)

| Area | Implemented | Deferred/blocked | Notes |
|---|---:|---:|---|
| P0 | 19 / 19 | 0 | Live screens recorded for the main views/dialogs; per-item multi-step checks remain. |
| P1 | 17 / 17 | 0 | P1-1 revision graph, P1-2 time-lapse, P1-3 preview, P1-7 connection manager and P1-8 docking live-verified; preview text has no syntax highlighting, audio/video are explicit unsupported states, and connection charset/MFA remain explicit core gaps. |
| P2 | 5 full + 3 partial | 5 blocked | Blocked: DVCS, admin tool, review/search service, theming (palette refactor), update/analytics. Partial: P2-9 dates (language/charset), P2-12 Open With + Unix single-instance (OS associations), P2-13 menus/double-click + local OS drop (internal file-on-file drag). |

Acceptance evidence: `docs/gui-parity/evidence/EV-010/` (397 numbered evidence items). Client parity: 69/69. Server parity: 81/81 against the local reference `p4d`. Workspace tests: 10 suites (server 265 tests, client 28; GUI 177).

## 1. Purpose and rules of engagement

1. **One row, one outcome.** Every row names a verifiable acceptance check. A
   task is not Done until the check has been run against a live server/workspace
   and recorded in [`EVIDENCE.md`](EVIDENCE.md).
2. **No invented features.** Rows come from the roadmap's P0/P1/P2 lists, its
   gap analysis, or a named source location in `Gui/src/main.rs`. The appendix
   in §6 records each added row and why.
3. **Stable IDs.** IDs never change or get reused. If a task is split, add
   `-a`, `-b` suffixes. If it is dropped, mark it `Deferred` and keep the row.
4. **Docs are not code.** This board does not authorize source edits, builds,
   test runs, GUI launches or server starts. Only the orchestrator (or a human
   owner) performs integration and verification; see
   [`ORCHESTRATION.md`](ORCHESTRATION.md).
5. **Clean-room.** Evidence may quote short vendor labels and symbol names as
   data to identify behaviour. Never import vendor icons, stylesheets,
   translations, HTML/JS assets, logos or copied UI text. See roadmap §12.
6. **Current implementation is evidence, not a promise.** Where a scaffold
   exists but the scoped behaviour does not, the task stays `In progress` and
   the current state is stated in its detail file.

### Status legend

| Status | Meaning |
|---|---|
| **Todo** | Not started. No working subset of the scoped behaviour ships. |
| **In progress** | A working subset ships, or an owner is actively implementing the task. Remaining work is described in the task file. |
| **Blocked** | Cannot progress until the named dependency, decision or external artefact exists. Record the blocker in the task file. |
| **Done** | Every Definition-of-done item is checked, the acceptance check passed on a live workspace, and evidence is linked. |
| **Deferred** | Intentionally out of the current cycle. Keep the row and a one-line reason. |

`Owner` is `unassigned (<workstream>)` until a person or agent is assigned.
Workstreams are:

| ID | Workstream | Charter |
|---|---|---|
| **A** | Shell & state | Window, tabs, persistence, selection, keyboard, menus/action routing, activity, refresh, notifications, theming, localisation pipeline, help surface, OS integration. |
| **B** | Views & data | Files/pending/submitted/history/streams/workspaces and secondary views, filters, columns, details panes, parsers/data models, stream graph, preview, dashboard, navigation trees, thumbnails, search results. |
| **C** | Workflows & dialogs | Submit, changelist editing, shelve, resolve, diff/merge, workspace/spec editors, preferences, connection manager, rename/move, unloaded, custom tools, print/export, DVCS, administration, code review service/search actions, context-menu/double-click/DnD preferences. |

Ownership is by **file**, not by feature. A workstream that needs a change in a
file it does not own requests it through a handoff; see
[`ORCHESTRATION.md`](ORCHESTRATION.md) §3.

---

## 2. Summary counts (baseline)

Baseline: commit `fe8c38a`, `Gui/src/main.rs` SHA-256
`d27504f4126244abfbfc7a9cf0f97178729bb566fedf240c530dcdf26acf513c`
(10,340 lines). Counts below are derived from source inspection, not from a
build.

| Priority | Tasks | Todo | In progress | Blocked | Done | Deferred |
|---|---:|---:|---:|---:|---:|---:|
| P0-0 gate | 5 | 0 | 5 | 0 | 0 | 0 |
| P0 | 14 | 6 | 7 | 1 | 0 | 0 |
| P1 | 17 | 12 | 5 | 0 | 0 | 0 |
| P2 | 13 | 11 | 2 | 0 | 0 | 0 |
| **Total** | **49** | **36** | **12** | **1** | **0** | **0** |

### Baseline facts from the companion audit (EV-011)

These numbers are the shared starting point. Do not restate them as "parity"
without checking the source anchors.

| Measure | Baseline |
|---|---|
| `Action` variants | 63: 38 wired, 5 partial/demo, 19 cosmetic/misrouted, 1 pure stub (`Noop`) |
| Main views | 10: 6 live lists, 3 empty shells, 1 placeholder |
| Dialogs | 12 `egui::Window` functions |
| Preferences | 3 of 22 selectable pages live; 19 stubs plus 2 section headers |
| Persisted settings keys | 5 (`server`, `user`, `client`, `cwd`, `insecure`) |
| Filters | UI facade: field/operator combos cannot open and no list applies the predicate |
| Keyboard | No general key handler; only Escape in menus/context and Enter in the address bar |

---

## 3. Master board

Evidence shorthand: `EV-001` is the roadmap, `EV-002` is the current source
baseline; all IDs are defined in [`EVIDENCE.md`](EVIDENCE.md). A `†` marks a row
added by this board from source inspection (see §6). The P0-0.x rows are the
safety gate derived from EV-011 and must be Done before P0-1..14 are integrated.

### P0-0 — Safety and correctness fixes (gate)

The gate is closed until all five items are Done. No P0 feature handoff is
integrated first; the orchestrator may waive one item only with a written
decision in §5. These are small, high-severity fixes, not re-scoping of P0-1..14.

| ID | Workstream | Item | Status | Owner | Acceptance check | Evidence | Target files | Depends on |
|---|---|---|---|---|---|---|---|---|
| P0-0.1 | A | Delete routing: split stream-spec delete from file delete; confirm local delete | Verified (live, 2026-12-04) | unassigned (A) | `Delete Stream '<name>'` issues a stream delete, never `user-delete` on a file/depot path; `Delete Local File` confirms and refuses tracked files. | EV-010 `159-gui-delete-stream-dialog.png`–`165-gui-delete-routing.txt`; EV-011 §11.1–11.3; EV-002 `Action::Delete`, `CtxDeleteLocal` | `shell/actions.rs`, `shell/menu.rs`; now `main.rs:2378`, `main.rs:7626` | — |
| P0-0.2 | A | Pending Edit routing: Edit must open a changelist editor, never Submit | Verified (live, 2026-12-04) | unassigned (A) | Details Edit and `Edit Pending Changelist` open the changelist surface; no submit command is invoked. | EV-010 `151-pending-details-edit.png`–`154-pending-edit-routing.txt`; EV-011 §11.2; EV-002 `draw_pending_details`, `apply_context_action` | `shell/actions.rs`; now `main.rs:6239`, `main.rs:7457` | — |
| P0-0.3 | A | Persistence trap: `save_settings` rewrites from a fixed five-key slice | Implemented (live verification pending) | unassigned (A) | Adding a synthetic key survives an unrelated five-key save; unknown keys are preserved; P0-1 can add state without loss. | EV-011 §7.3; EV-002 `save_settings`, `persist_settings` | `state/settings.rs`; now `main.rs:509`, `main.rs:1800` | — |
| P0-0.4 | C | New Workspace overwrite: fixed `//depot/...` mapping + fixed options via `user-client -i` | Verified (live, 2026-12-04) | unassigned (C) | Open an existing spec with mappings, save unchanged, and every mapping/option round-trips byte-identically; no silent overwrite. | EV-010 `170-workspace-editor-existing.png`–`173-workspace-save-result.png`; EV-011 §11.5; EV-002 `new_workspace_dialog` | `workflows/specs.rs`; now `main.rs:8679` | — |
| P0-0.5 | B | Filter builder facade: combos cannot open; predicates are never applied to rows | Verified (live, 2026-12-04) | unassigned (B) | Field/operator combos open and either filter rows or the filter UI is visibly disabled with an explanation; the match count never contradicts visible rows. | EV-010 `174`-`180`; EV-011 §6; EV-002 `draw_condition_rows`, `filter_count` | `views/filters.rs`; now `main.rs:4507`, `main.rs:4800` | — |

### P0 — credible daily-use client (after the safety gate)

| ID | Workstream | Item | Status | Owner | Acceptance check | Evidence | Target files | Depends on |
|---|---|---|---|---|---|---|---|---|
| P0-1 | A | Persist UI state: window geometry, splitters, visible/current tab, per-view column widths/visibility/order, sort, filter rows, recent workspaces | Verified (live, 2026-12-04) | unassigned (A) | Kill and relaunch; the same layout, tab, columns, sort and filters return. | EV-001 §10 P0-1; EV-002 `persist_settings`, `new`; EV-010 `166-gui-layout-before-kill.png`–`169-gui-layout-persistence.txt` | `state/settings.rs`, `state/tabs.rs`, `app.rs`; now `main.rs:1800`, `main.rs:1577` | P0-0.3 |
| P0-2 | C | Real Submit window: description, per-file inclusion, options, jobs, shelved items, validation, progress | Verified (live, 2026-12-04) | unassigned (C) | Select two files, submit with a description and one job; server changelist matches the dialog and progress is shown. | EV-001 §10 P0-2; EV-002 `submit_dialog`; EV-010 `181-submit-dialog-two-files.png`–`187-submit-live.txt` | `workflows/submit.rs`; now `main.rs:8494` | P0-3, P0-14 |
| P0-3 | C | Pending changelist editing: create/describe, move files, remove, jobs, revert selected, default changelist | Verified (live, 2026-12-04) | unassigned (C) | Create a numbered changelist, move two files into it, add a job, submit it, verify via the server. | EV-010 `188-pending-create-before-fix.png`–`199-pending-changelist-live.txt`; EV-001 §10 P0-3; EV-002 `new_change_dialog`, `pending_rows` | `workflows/changelist.rs`; now `main.rs:8759`, `main.rs:5564` | P0-0.2, P0-14 |
| P0-4 | C | Integrated diff viewer: vs have/head/previous/selected, side-by-side and combined, whitespace/line-ending toggles, chunk navigation, summary | Verified (live, 2026-12-04) | unassigned (C) | Open a modified file's diff in-app, toggle whitespace, jump chunks, close without an external process. | EV-001 §10 P0-4; EV-002 `Action::Diff`, `user-diff`; EV-010 `200`-`209` | `workflows/diff.rs`; now `main.rs:2388` | P0-14 |
| P0-5 | C | Shelve/unshelve: files and stream specs, unshelve, delete shelved, promote/global shelf, revert after shelve | Verified (live, 2026-12-04; global shelf [PENDING]) | unassigned (C) | Shelve a file, revert it, unshelve it, restore identical content, delete the shelf. | EV-001 §10 P0-5; EV-001 §5 shelving; EV-010 `210-shelve-dialog.png`–`218-live-shelve-unshelve.txt` | `workflows/shelve.rs`; now `main.rs` shelf dialog and worker | P0-3 |
| P0-6 | C | Resolve workflow: auto-resolve, interactive accept source/target/merged, re-resolve, resolved list, conflict preview | Verified (live, 2026-12-04) | unassigned (C) | Produce a merge conflict, resolve it in-app, submit the resolved file. | EV-010 `219-gui-resolve-dialog-source-target-merged.png`–`228-gui-resolve-live.txt`; EV-001 §10 P0-6; EV-001 §5 resolve | `workflows/resolve.rs` | P0-3, P0-4 |
| P0-7 | C | Workspace editor: view mappings, alt roots, options, stream association, validate/test mapping | Verified (live, 2026-12-04) | unassigned (C) | Create a workspace with a non-default mapping and sync a file through it. | EV-010 `288-gui-workspace-new-fields.png`–`297-gui-workspace-live.txt`; EV-001 §10 P0-7; EV-002 `client_spec_dialog` | `workflows/specs.rs`; now `main.rs:8574`, `main.rs:8679` | P0-0.4 |
| P0-8 | C | Rename/move, change filetype, read-only file properties | Verified (live, 2026-12-04) | unassigned (C) | Rename a tracked file in-app, submit, confirm the depot rename; change a filetype. | EV-001 §10 P0-8; EV-001 §3.4, §5; EV-010 `229`-`248` | `workflows/rename.rs` | P0-3, P0-9 |
| P0-9 | A | Selection and keyboard parity: Shift-range, Ctrl-toggle, Ctrl+A, arrows/Home/End, Enter/double-click open | Verified (live, 2026-12-04) | unassigned (A) | Select a contiguous range of 10 rows with Shift and apply one action to all. | EV-001 §10 P0-9; EV-002 `draw_table` click handling; EV-010 `268`-`277` | `state/selection.rs`, `shell/input.rs`; now `main.rs` selection/table keyboard block | — |
| P0-10 | A | Background refresh, real activity queue, error window: timed refresh, progress/cancel, next/previous error | Verified (live, 2026-12-04; sync/submit cancel [PENDING]) | unassigned (A) | A long sync shows live progress and can be cancelled; the tree updates without F5; errors remain reviewable. | EV-001 §10 P0-10; EV-002 `start_with`, `draw_activity_popup`; EV-010 `249-gui-files-before-refresh.png`–`267-live-refresh-activity-errors.txt` | `state/activity.rs`, `state/errors.rs`, `shell/refresh.rs`; now `main.rs:1817`, `main.rs:7189` | P0-13 |
| P0-11 | B | Saved filters and filter parity: per-view fields/operators, case/whole-word, named filters, manage/clear/refresh, unloaded/shelved/deleted toggles | Verified (live, 2026-12-04) | unassigned (B) | Save a Pending "my workspace + shelved" filter, relaunch, apply it, get the same rows. | EV-010 `278`-`287`; EV-001 §10 P0-11; EV-002 `FilterState`, `filter_count` | `views/filters.rs`; now `main.rs:1333`, `main.rs:4800` | P0-1, **P0-0.5** |
| P0-12 | A | View labels and tab lifecycle: reference labels, close/reopen/add, per-tab state preserved | Done (live verified 2026-12-04) | unassigned (A) | Close Pending, reopen it from "+"; its filters/columns/sort are unchanged. | EV-001 §10 P0-12; EV-002 `MainTab::label`, `draw_tab_strip`; EV-010 `298-tab-strip-labels.png`–`307-tab-lifecycle-live.txt` | `state/tabs.rs`, `shell/tabs_ui.rs`; now `main.rs:168`, `main.rs:3817` | P0-1 |
| P0-13 † | A | Command dispatch parity: menu/toolbar/context/shortcut invoke one action path; no silent `Noop` on daily commands | Verified (live, 2026-12-04) | unassigned (A) | Every in-scope menu/toolbar item invokes a real handler or is explicitly disabled; one dispatch path is used. | EV-010 `308-toolbar-refresh-dispatch.png`–`317-live-command-dispatch.txt`; EV-002 `Action`, `handle_action`, `menu_defs`; EV-011 action inventory | `shell/menu.rs`, `shell/actions.rs`; now `main.rs:343`, `main.rs:2222`, `main.rs:2417` | — |
| P0-14 † | B | Primary-view column and row-metadata parity: live file/changelist/stream/workspace fields, not placeholders | Verified (live, 2026-12-04; optional fields [PENDING]) | unassigned (B) | Files shows paths, head/have, status, pending action, checked-out/locked, changelist; Pending/Submitted show client/stream/files/jobs/shelved; Streams/Workspaces show owner/date/options/root. | EV-001 §4.1; EV-002 `table_rows`, `MainTab::columns`; EV-010 `318`–`327` | `views/table.rs`, `views/*.rs`, `data/parsers.rs`; now `main.rs:224`, `main.rs:5395` | — |

### P1 — important parity

| ID | Workstream | Item | Status | Owner | Acceptance check | Evidence | Target files | Depends on |
|---|---|---|---|---|---|---|---|---|
| P1-1 | B | Revision Graph: branch/date/change/client/delete filters, zoom, export | Verified (live, 2026-12-04) | unassigned (B) | Open a graph for a file, filter to one branch/date range, export an image/PDF. | EV-001 §10 P1-1; EV-010 `328`-`337` | `views/revgraph.rs` | P0-7, P0-14 |
| P1-2 | B | Time-lapse View (text): aging, lifetimes, users, line numbers, whitespace, revision bounds | Done (live verified 2026-12-04) | unassigned (B) | Open TLV for a text file and step revisions with the configured bounds. | EV-001 §10 P1-2; EV-010 `338-tlv-head-rev5.png`–`347-tlv-live-check.txt` | `views/timelapse.rs` | P0-14 |
| P1-3 | B | Preview pane: text with syntax highlighting, images, audio/video, Markdown, populated Diff Summary | Verified (live, 2026-12-04; syntax highlighting/audio-video [PENDING]) | unassigned (B) | Select a text, PNG and Markdown file; see correct previews; Diff Summary is populated. | EV-001 §10 P1-3; EV-010 `348`-`357` | `views/preview.rs`, `views/details.rs`; now `main.rs:6550` | P0-4 |
| P1-4 | B | Groups, Remote Mappings, Repos, Git References views with basic actions | Implemented (live verification pending) | unassigned (B) | Each view lists live server data and its primary create/edit/delete/sync action works. | EV-001 §10 P1-4; EV-001 §4 | `views/secondary.rs`, `data/parsers.rs`; now `main.rs:5502` | P0-14 |
| P1-5 | C | Generic spec editor for Label, Job, Branch, Stream, Depot, User, Group | Implemented (live verification pending) | unassigned (C) | Create/edit one spec of each type; validation errors appear inline; save round-trips. | EV-001 §10 P1-5; EV-001 §5 specs | `workflows/specs.rs` | P0-7 |
| P1-6 | C | Stream actions: create/edit/delete, copy/merge spec, populate, sparse/task, unload/reload, resolve | Implemented (live verification pending) | unassigned (C) | Create a child stream, populate it, unload/reload it from the UI. | EV-001 §10 P1-6 | `workflows/specs.rs`, `workflows/streams.rs` | P1-5 |
| P1-7 | C | Connection manager: recent/favourite connections, environment, charset, password change, reconnect, MFA | Verified (live, 2026-12-04; charset/MFA core gaps) | unassigned (C) | Reconnect after a dropped session; switch charset; open a favourite connection. | EV-001 §10 P1-7; EV-002 `connection_dialog`; EV-010 `388`-`397` | `workflows/connection.rs`; now `main.rs:7930` | P0-1 |
| P1-8 | A | Multi-window/docking: tear off tabs/views, dock/undock, Window-menu registry | Done (live verified) | unassigned (A) | Tear Pending into its own window, dock it back, see both in the Window menu. | EV-001 §10 P1-8; EV-002 `tear_off` | `state/windows.rs`, `shell/tabs_ui.rs` | P0-12 |
| P1-9 | A | Bookmarks and Go To: add/manage bookmarks, jump by form name | Implemented (live verification pending) | unassigned (A) | Add a bookmark, restart, navigate to it; Go To opens a named spec. | EV-001 §10 P1-9 | `state/bookmarks.rs`, `shell/address.rs` | P0-1 |
| P1-10 | C | Custom tools and HTML surface: tools manager, context inclusion, HTML tabs/windows/actions/alerts, import/export | Implemented (live verification pending) | unassigned (C) | Add a terminal custom tool in the file context menu; add an HTML tab. | EV-001 §10 P1-10 | `workflows/custom_tools.rs` | P0-13 |
| P1-11 | C | Print/export: preview and field options, save graph, export tools/HTML, diff export | Implemented (live verification pending) | unassigned (C) | Print a file list with empty fields hidden; export a graph; re-import a tool set. | EV-001 §10 P1-11 | `workflows/print_export.rs` | P1-1, P1-10 |
| P1-12 | B | Dashboard live widgets: pending/sync/resolve/conflicts/jobs/changelists counts, refresh interval | Implemented (live verification pending) | unassigned (B) | Dashboard counts match the server and refresh on the configured interval. | EV-001 §10 P1-12; EV-002 `draw_dashboard` | `views/dashboard.rs`; now `main.rs:7110` | P0-14 |
| P1-13 † | B | Stream Graph: graph model, picker, filters, copy-merge hints, zoom, navigation | Implemented (live verification pending) | unassigned (B) | A depot's stream graph renders from live data; filter and zoom change the graph. | EV-001 §4 item 6; EV-002 `draw_stream_graph` | `views/stream_graph.rs`; now `main.rs:4126` | P0-14 |
| P1-14 † | B | Search and Find File results: query view, result columns, jump to item | Implemented (live verification pending) | unassigned (B) | Search returns live matching paths/revisions; activating a result navigates to it. | EV-001 §4 item 2; EV-002 `search_dialog` | `views/search.rs`; now `main.rs:8418` | P0-14 |
| P1-15 † | B | History viewer parity: file/folder history, filters, revision actions, annotate | Implemented (live verification pending) | unassigned (B) | Open a file and a folder history, filter it, get/diff a revision, annotate a file. | EV-001 §4 item 18; EV-002 `history_file_rows` | `views/history.rs`; now `main.rs:5681` | P0-14 |
| P1-16 † | B | Workspace tree parity: local scan beyond cwd, hidden/deleted/ignored toggles, type restriction, per-tree actions | Implemented (live verification pending) | unassigned (B) | Tree shows workspace files under the client root, toggles hidden/deleted, restricts by depot type. | EV-001 §9 tree navigation; EV-002 `build_live_tree`, `collect_local_files` | `views/nav_tree.rs`; now `main.rs:10119`, `main.rs:10236` | P0-14 |
| P1-17 † | A | Notification surface: MOTD, What's New, update banner, copyable diagnostics | Implemented (live verification pending) | unassigned (A) | MOTD/What's New/update banner is visible, dismissible, and never blocks startup. | EV-001 §8.2; EV-002 `draw_dashboard` status line | `state/notifications.rs`, `shell/status.rs` | P0-10 |

### P2 — nice-to-have

| ID | Workstream | Item | Status | Owner | Acceptance check | Evidence | Target files | Depends on |
|---|---|---|---|---|---|---|---|---|
| P2-1 | C | Unloaded surface: workspaces, labels and streams in one dialog/view with reload | Implemented (live verification pending) | unassigned (C) | Unload a workspace and a label; both appear and reload successfully. | EV-001 §10 P2-1; EV-002 `unloaded_dialog` | `workflows/unloaded.rs`; now `main.rs:9076` | P1-5 |
| P2-2 | C | Job view builder and saved job queries | Implemented (live verification pending) | unassigned (C) | Build a job view, save it, reuse it as a Pending filter. | EV-001 §10 P2-2 | `workflows/jobview.rs` | P0-11 |
| P2-3 | C | Image diff (slider/overlay/tween) and folder diff with filters | Implemented (live verification pending) | unassigned (C) | Compare two image revisions in-app; run a folder diff with identical/unique/moved filters. | EV-001 §10 P2-3 | `workflows/diff.rs` | P0-4 |
| P2-4 | B | File viewer thumbnails (list/80/120/160) and Maya thumbnail option | Implemented (live verification pending) | unassigned (B) | Switch a folder to thumbnail mode and see generated thumbnails. | EV-001 §10 P2-4; EV-002 `file_view_list` | `views/files.rs`, `views/thumbnails.rs` | P1-3 |
| P2-5 | C | DVCS: init/clone/fetch/push dialogs and progress | Blocked (no DVCS commands) | unassigned (C) | Clone a repo, fetch, push a changelist from the UI. | EV-001 §10 P2-5 | `workflows/dvcs.rs` | P0-10 |
| P2-6 | C | Administration integration: launch `reference admin tool` for the current connection | Blocked (no admin target) | unassigned (C) | Tools > Administration opens the admin tool on the active server. | EV-001 §10 P2-6 | `workflows/admin.rs` | P1-7 |
| P2-7 | A | Theming parity: Light/Dark/system, icon scaling, app/content/log fonts, item counts | Blocked (needs palette refactor) | unassigned (A) | Switch theme and icon scale without unexpected restart surprises. | EV-001 §10 P2-7; EV-002 `configure_style`, Display prefs | `theme.rs`, `workflows/preferences.rs`; now `main.rs:9433`, `main.rs:8260` | P0-1 |
| P2-8 | C | reference search and code review service/Code Review: engine chooser, review actions, status links | Blocked (no review/search service) | unassigned (C) | Search indexed content; open/add a changelist to a review from the UI. | EV-001 §10 P2-8 | `workflows/code_review.rs` | P1-14 |
| P2-9 | A | Localisation/encoding/date-time parity: language, charset propagation, server/local time, date formats | Implemented for dates/time; language/charset blocked | unassigned (A) | Switch language and date format; dates render consistently in all views. | EV-001 §10 P2-9; EV-002 `display_date`, Display prefs | `state/locale.rs`, `theme.rs`; now `main.rs:9667` | P0-1 |
| P2-10 | A | Update check and analytics toggles with MOTD persistence | Blocked (no update/analytics backend) | unassigned (A) | Check for Updates reports up-to-date/available and honours the admin version cap. | EV-001 §10 P2-10 | `state/updates.rs` | P1-17 |
| P2-11 † | A | Help surface: System Info, Debugging Info, What's New, help links | Implemented (live verification pending) | unassigned (A) | Help menu opens System Info and Debugging Info with copyable diagnostics. | EV-001 §3.1 Help; EV-002 `about_dialog` | `workflows/help.rs`; now `main.rs:8614` | P1-17 |
| P2-12 † | A | OS integration: Open With, file associations, launch paths, single-instance window reuse | Implemented (Open With + Unix single-instance; OS registration blocked) | unassigned (A) | Open With launches the chosen app; opening a second path reuses or adds a window. | EV-001 §3.1 File; EV-002 `open_external` | `shell/os_integration.rs`; now `main.rs:3736` | P1-8 |
| P2-13 † | C | Context-menu, double-click and drag-drop preference pages that actually alter behaviour | Implemented menus/double-click + local OS file drop; internal file-on-file drag unsupported | unassigned (C) | Edit a context menu and a double-click action; persist and observe the changed behaviour. | EV-001 §3.3, §3.4, §6; EV-002 `context_entries` | `workflows/preferences.rs`; now `main.rs:7327` | P0-13 |

---

## 4. Board workflow

1. Pick a row whose dependencies are Done. Assign an owner in the row and in
   the task file. Move status to `In progress` only when code work starts.
2. Work strictly inside the file set owned by the row's workstream
   ([`ORCHESTRATION.md`](ORCHESTRATION.md) §2). Cross-file needs go through a
   handoff, not a drive-by edit.
3. Return a handoff packet. The orchestrator reviews the diff, runs the build
   and the supervised acceptance check, and records evidence.
4. On success the orchestrator checks every Definition-of-done box in the task
   file, sets status `Done`, adds the evidence row, and updates §2 counts.
   On failure the task stays `In progress`; the failure is appended to
   [`EVIDENCE.md`](EVIDENCE.md).
5. Never mark Done from a successful compile alone. Acceptance requires live
   behaviour against a server/workspace, except where the task explicitly says
   "static/structural".

## 5. Blocked / decision log

Use this section for cross-cutting decisions that stop more than one task.
None recorded at baseline.

| Date | Decision needed | Blocks | Owner | Resolution |
|---|---|---|---|---|
| 2026-11-26 | Filter builder must either filter rows or be visibly disabled; P0-11 cannot start on a facade | P0-11 | B | Closed: P0-0.5 and P0-11 implemented (`8584a1f`, `c244e80`) |

- 2026-11-26: P0-1 implemented in `Gui/src/main.rs`: tabs/current tab, window size, splitter sizes, per-view column widths, sort and filter state, details state; debounced save and exit flush; malformed values fall back. Settings write-back verified; visual relaunch check pending.

- 2026-12-04: P0-11 live-verified on a disposable server: the built-in "my workspace with shelved files" filter reduced Pending from three rows to the single change 2 shelf, the named filter survived a kill/relaunch and re-applied to the same row, rename changed the persisted key and last-used marker, and delete removed both after confirmation. Empty, duplicate and malformed persisted filters were handled without a crash. The run exposed one real defect: checked boxes rendered empty because the chosen font lacks U+2713; the check mark is now painted as line segments and covered by a test.

- 2026-12-04: P0-8 live-verified on a disposable loopback server: an unopened `hello.txt` was renamed to `greeting.txt`, the open `docs/readme.md` was path-moved to `notes/readme.md`, both move pairs were submitted in change 2, `config.txt` was changed to `text+x` and submitted in change 4, and tracked/untracked properties plus the validation/refusal paths were checked. The run exposed two real defects, both fixed: a post-rename Files refresh used a bare folder address that the server rejects, and the properties grid collapsed values to one character per line. Regression test covers the address normalisation; the layout fix is covered by frames 243/244.

- 2026-12-04: P0-12 live-verified on a disposable loopback server: Pending was closed, reopened from "+", restored after a relaunch, and kept its filter/columns/sort throughout; closing every tab left the Files fallback, and View > Pending with all 15 views open did not duplicate it. Opening all views exposed one real defect: the strip ran under the view-mode control and later tabs were unreachable. The strip now clips before the control, scrolls with the wheel, reveals the selected tab and keeps "+" outside the scroll area; `tab_scroll_reveals_offscreen_tabs_and_clamps` covers the bounds. Evidence 298-307.

- 2026-12-04: P0-0.5 live-verified on a disposable server: Streams filters reduced the table to the matching rows, unsupported fields stayed labelled ignored, and Files kept its filter commands disabled. The run exposed two real defects, both fixed: Pending filters changed the count but not the drawn rows, and the unsupported Streams Depot field filtered rows despite being labelled ignored. Regression tests cover both; controls still cycle on click rather than opening a popup (recorded as P0-11 polish).

- 2026-12-04: P1-3 preview live-verified on a disposable loopback server: workspace text (line numbers, tabs), a 96x64 PNG (dimensions and zoom), Markdown (safe local renderer), a binary blob (explicit message), the no-selection message, and the pending Diff Summary (+3/-1 workspace vs head) all rendered from live data. A 9.1 MiB file was refused at the default 8 MiB, a 1.5 MiB file at 1.0 MiB with `FORCECRAFT_GUI_PREVIEW_MAX_MB=1`, and an invalid `0` fell back to 8 MiB. The run exposed one real metadata defect: `UTC` was split at its `T`, so dates showed a doubled zone marker and ignored the configured layout; the parser now prefers a space separator with the ISO `T` as fallback, covered by `date_display_tests`. Plain text has no syntax highlighting and audio/video remain explicit unsupported states. Evidence 348-357.

- 2026-12-04: P1-7 live-verified on two disposable loopback servers: added A-main and B-side favourites, switched both ways, renamed and removed an entry, rejected a duplicate and an empty name, attempted a dead endpoint without losing the saved entries, and confirmed the active connection plus both lists survive a relaunch. The run exposed one real defect: applying a profile left the navigation workspace combo on the previous client; the selector now follows the applied profile and directly typed connection fields, with `connection_tests::applying_a_profile_syncs_the_workspace_selector`. Charset and MFA remain explicit core gaps, and the dialog still has no workspace-root field. Evidence 388-397.

- 2026-12-04: P0-10 live-verified on a disposable loopback server: a file submitted outside the GUI appeared after the timed refresh without F5; stopping the server left the rows visible but showed "Connection lost" and "Refreshed 25.2s ago"; the error window moved through three failing commands with Previous/Next; Reconnect returned the client to "Connected" and refreshed the active view. Activity cancelled a blocked command. The run exposed one copy defect: Preferences said cancellation was unavailable while the Activity Cancel button worked. The page was corrected and a regression test added. Sync/submit-specific cancellation remains [PENDING] for a controlled slow-transfer run.

- 2026-11-26: P0-9 implemented: per-view anchors, Shift-range, Ctrl-toggle, Ctrl+A, arrows/Home/End/PageUp/Down, Space/Enter/Escape, selection survives refresh; bulk actions carry all selected paths. Build clean; live acceptance check pending.

- 2026-11-26: P0-12 implemented: reference tab labels, shared View/+/tab menus, always-available +, real close/add with neighbor selection, state-preserving reopen, immediate tab-set persistence. Build clean; live acceptance pending.

- 2026-11-26: P0-14 implemented: stable column ids, per-view ColumnState (width/visible/order), real header column chooser (toggle/order/reset), name-based persistence with positional-width migration and schema reconciliation, name-based sort, added available row metadata. Build clean; live acceptance pending.

- 2026-11-26: P0-3 implemented: editable changelist dialog (change -o/-i), numbered creation/deletion, multi-file move via reopen -c, job add/remove via fix, default-changelist handling; all Pending Edit entry points share it; Submit remains the only submit path. Build clean; live workflow check pending.

- 2026-11-26: P0-2 implemented: real Submit window with per-file inclusion, collapsible Files/Jobs/Shelved/Options, six unchanged options, Save-only path, validation block (description/files/sync/warnings, unchecked resolve/lock/shelve), recoverable failures, success refresh. Build clean; live submit check pending.

- 2026-11-26: P0-4 implemented: in-app diff window (combined/side-by-side, chunk navigation, whitespace modes, counts, revision pairs where supported), persisted geometry/mode, large/binary guards. Build clean; live visual check pending.

- 2026-11-26: P0-5 implemented: shelve/unshelve/delete-shelved dialogs with file inclusion, default→numbered promotion, revert/replace options, real shelf rows in Pending, shared routing and persisted dialog state. Core-only limitations documented (subset, skip-unchanged, global shelf, stream specs, conflict preview). Build clean; live check pending.

- 2026-11-26: P0-6 implemented at the UI level: unified resolve entry points, auto page (resolve -n preview, strategies, save-default), interactive page with embedded diff and accept source/target/merged, warnings, persisted state. Blocker: the client/server core's user-resolve is a stub (no preview records/state), so server-backed conflict resolution cannot be verified yet.

- 2026-12-04: live GUI workflow smoke on a disposable server: submitted change 2, shelved and unshelved change 3, resolved a src/tgt branch conflict by accepting the source and submitted the result. Screenshots and server checks are EV-010 `132`-`140`. The remaining P0-3/P0-5 acceptance subflows (changelist create/move/jobs, delete-shelf/revert) and the P0-6 auto-resolve page still need their own checks.

- 2026-11-26: P0-10 implemented: timed auto-refresh with coalescing/queueing, real activity list with durations/items/empty/clear, unread-error badge and error window (next/prev/clear/copy), persisted interval/geometry. Cancellation is disabled with a reason because the core exposes no cancel hook; severity is inferred from text. Build clean; live check pending.

- 2026-11-26: P0-7 implemented: structured workspace editor (fields + mapping table, include/exclude, validation, stream warning, raw escape hatch), shared New Workspace path, workspace-row editing, per-command client override, persisted dialog state. Mapping test is local; server-side exclusion handling remains a core limitation. Build clean; live check pending.

- 2026-11-26: P0-8 implemented: Rename/Move (F2/context, validation, move + pre-edit), Change Filetype (reopen -t), read-only File Properties (fstat + local fallback), shared routing/reasons, persisted geometry. Core move/reopen/fstat limitations documented. Build clean; live check pending.

- 2026-11-26: P0-11 implemented: named filters per view (save/apply/rename/delete/duplicate), last-used marker, Manage Filters dialog across views, real Search/filter-bar routing, built-ins, byte-escaped key encoding, malformed fallback, changelist-level Pending filtering with shelf children. Model gaps labelled. Build clean; live check pending.

- 2026-11-26: P1-3 implemented: Preview tab with async local/depot fetch, text line numbers/truncation, dependency-free Markdown rendering, PNG preview with fit/zoom (other image formats show dimensions), binary fallback, cache, and populated Diff Summary. Build clean; live visual check pending.

- 2026-11-26: P1-5 implemented: generic spec editor for label/job/branch/stream/depot/user/group (field descriptors, text/list editors, validation, save/delete, raw mode, field preservation), File > New / Open Spec / row edit-delete wiring, live Branches/Labels/Jobs lists. Build clean; live round-trip pending.

- 2026-11-26: P1-4 implemented: Groups/Remote Mappings/Repos/Git References views; 14-tab arrays and persistence extended; Groups and Repos live lists + spec editing, Remotes/Git refs explicit unsupported states. Build clean; live check pending.

- 2026-11-26: P1-6 implemented: child stream creation via spec presets, stream spec copy/merge, populate dialog (direction/-n/-f/-d/-m), switch, delete blocking, corrected stream parsing/columns, disabled unload/reload/resolve with core reasons. Build clean; live check pending.

- 2026-11-26: P1-1 implemented: revision-graph window from filelog, single-lane deterministic layout, zoom/pan/fit, node details, live filters (date/change/client/branch-derived/deleted/integration/ancestors/limit) and SVG export; PNG/PDF disabled with reasons; persisted state. Core lacks branch/integration source data, so true lanes are not possible yet. Build clean; live check pending.
- 2026-11-26: brand purge completed for all non-command text; remaining references are compatibility-only command output blocks (`spec help`, `typemap -o`) documented in code.

- 2026-11-26: P1-2 implemented: text TLV (filelog + per-revision print, LCS line attribution, age/lifetime/user modes, bounds/slider, whitespace/line-ending toggles, line details + diff), PNG image TLV where supported; deep mode and non-PNG images disabled with reasons; persisted state. Build clean; live check pending.

- 2026-11-26: P1-7 implemented: recent/favourite connection profiles with persistence and menus, richer connection/environment dialogs, password change, real reconnect/close/log-off with auto-reconnect status, disabled charset/MFA/SSL with reasons. Build clean; live check pending.
- 2026-11-26: P1-9 implemented: persistent bookmarks (locations/specs), Manage dialog, address-bar/menu/context wiring, and Go To for user/workspace/depot/stream/label/branch/job/change/file with navigation/spec resolution and disabled reasons. Build clean; live check pending.

- 2026-11-26: P1-12 implemented: live dashboard counters from opened/changes/shelved/have/jobs/fixes with per-widget states, coalesced probe chain, Update now/timer/refresh triggers, recent-changes table, notices/MOTD/What's New explicitly disabled, persisted layout. Build clean; live check pending.

- 2026-11-26: P1-11 implemented: CSV/HTML export of filtered visible columns (hidden/empty options), page-style print preview with lp/lpr backend detection and confirmation, diff text export, shared File/context/Ctrl+P routing, persisted options. Build clean; live check pending.

- 2026-11-26: P1-10 implemented: custom tool manager (CRUD/import/export/validation/context inclusion), confirmed argv-only execution with in-app console/stop, and a sandboxed local-HTML tab (safe subset renderer; scripts, remote URLs and images refused). Build clean; live check pending.\n\n- 2026-11-27: P1-13 implemented: stream graph builds a deterministic parent-child layout from live stream data with type styling, text/type/depot filters, zoom/fit/pan, node details/spec read, Streams navigation and persisted state; copy/merge and deleted status explicitly unsupported. Build clean; live check pending.\n\n- 2026-11-27: P1-14 implemented: real Find File via user-files (-e/-m, wildcard/label scopes), dedicated result job, sortable/filterable results with column state, navigation/actions, explicit unsupported Find Text/Service. Build clean; live check pending.\n\n- 2026-11-27: P1-15 implemented: live file (filelog) and folder (changes -l + bounded filelog scan) history with real rows/details, filters, Get Revision, revision-pair diff, preview, annotate via TLV, graph/bookmark/copy actions and persisted limits. Build clean; live check pending.\n\n- 2026-11-27: P1-16 implemented: workspace tree scans the live client root (user-info/client spec), overlays head/pending/have/local state, toggles local/hidden/ignored/deleted, type filter, debounced in-tree filter, functional toolbar/sort, cached pruned rows, truncation/limits and persisted state. Build clean; live check pending.\n\n- 2026-11-27: P1-17 implemented: notification center with severity badge/centre/banner, real connection/error/tool/update-placeholder sources, persistent per-connection read/dismiss ids, disabled MOTD/What's New reasons. Build clean; live check pending.\n\n- 2026-11-27: EV-010 recorded: 19 live screens across Files/Pending/Submitted/History/Streams/Workspaces/specs/Stream Graph/Dashboard/Find/RevGraph/TLV/Diff/Preview/Connection/Notifications. Counts and data verified against the seeded server; multi-step actions remain open. Fixed a remaining "P4 Server" dialog string and a duplicate-tab artifact in the capture hook.\n\n- 2026-11-27: P0-13 implemented: removed Action::Noop (112 sites), MenuNode actions are optional so disabled items cannot dispatch, unified context/menu handlers, wired view/tree/sort/copy/open actions, added small real commands, and converted unsupported entries to disabled reasons. Build clean; live menus captured.\n\n- 2026-11-27: P2-2 implemented: job-view builder (fields/operators, validation, query preview), saved per-connection views, Jobs view selector/actions, and Use-in-Pending via user-fixes. Build clean; live Jobs/builder screens captured.\n\n- 2026-11-27: P2-3 implemented: image diff modes (side-by-side/overlay/slider/tween, zoom/fit/pan, bounds, header dimensions) and folder diff with changed/unique/moved/identical classification and filters. Build clean; live screens captured. Core gaps recorded: label-path queries unsupported, `reopen -t` nested path bug.\n\n- 2026-11-27: fixed core `reopen` for nested workspace paths (resolve via client view instead of cwd+basename). Verified type changes and binary submit; fcc client parity 69/69, workspace tests green. Server parity harness unavailable (no reference `p4d` on PATH).\n\n- 2026-11-27: P2-1 blocked, not faked: the core has no `unload`/`reload` command or archived-object store, so the acceptance (unload a workspace/label then reload) is unreachable. Continue with UI-only P2 items.\n\n- 2026-11-27: P2-11 implemented: System Info, redacted Debugging Info with copy/save, local What’s New, Help Contents, and explicit disabled online help/support/MOTD. Build clean; live screens captured.\n\n- 2026-11-27: P2 triage: P2-5 (DVCS commands), P2-6 (admin tool), P2-8 (search/review service) and P2-10 (update/analytics backend) are blocked by missing core/external capabilities; P2-1 already blocked. Remaining work is limited to UI-verifiable items.

- 2026-11-27: P2-12 implemented for the in-app portion: Open With with argv-only launch, remembered per-extension programs, defaults on Open, Manage Associations, and explicit limits for OS registration/single-instance. Build clean; live dialogs captured.\n\n- 2026-11-27: P2-7 triage: the custom palette is compile-time constants, so Light/Dark/system cannot be applied honestly without a palette refactor; marked blocked instead of shipping a partial restyle.\n\n- 2026-11-27: P2-4 implemented: List/80/120/160 file views, lazy bounded PNG thumbnails for local images, icon/reason fallback, shared filters/sort/selection/context menus and persisted mode/scroll. Build clean; live grid captured.\n\n- 2026-11-27: P2-9 implemented for dates/times: one formatter (OS/ISO/US/EU, 24/12h, seconds, server/local when offset-qualified), applied to tables/details/exports with raw values preserved for filters; language and charset explicitly unavailable. Build clean; live ISO screens captured.\n\n- 2026-11-27: fixed `filelog` reporting every revision as `(text)`; it now uses the file record type (verified binary add/print/filelog). Workspace tests green; fcc parity 69/69.\n\n- 2026-11-27: P2-1 unblocked and implemented: server-side archived clients/labels/streams with `unload`/`reload` + `-u` listings, owner/super checks, durable restart persistence, client mappings, and a live GUI surface with unload/reload actions. CLI and GUI reload verified; fcc parity 69/69.\n\n- 2026-11-27: P2-13 implemented for context menus and double-click: per-object visibility/order with reset, stable keys, double-click matrix across tables/tree, persisted settings; drag-and-drop explicitly disabled (custom hit-testing). Verified hidden item disappears.\n\n- 2026-11-27: P1-8 implemented and live-verified: immediate egui viewports, torn-tab registry/persistence, Window menu main+torn entries, tab Tear Off/Dock, close/dock queue; two-window xprop check and restart restoration recorded.\n\n- 2026-11-27: core gaps: `fstat` now reports real `fileSize`, uppercase MD5 `digest`, per-client `haveRev`, `ourLock`, `otherLock` and `otherOpen`; CLI `move`/`rename` now renames the workspace file (with `-n`, `-f`, `-k`, EXDEV fallback) after server acceptance. Resolve remains a stub. Tests and fcc parity 69/69 pass.\n\n- 2026-11-27: File Properties now displays the new fstat `fileSize`, `digest`, `ourLock`/`otherLock` and `otherOpen` values instead of stale “not reported” copy.\n\n- 2026-11-27: `fstat` now also returns pending adds/moves that have no depot revision yet (action/change/type, workspace fileSize/digest, locks), honoring `-T`; File Properties uses it instead of local-only fallback.\n\n- 2026-11-27: server-owned resolve for the text workflow: persisted conflict records on integrate/merge, preview/accept (-at/-ay/-am/-as), submit blocking, revert/submit cleanup, restart persistence, and GUI consumption of real records. Official p4 interactive records still pending.\n\n- 2026-11-27: finished exclusive-checkout coverage: `+l` now locks move/move-add, integrate/copy, and merge opens; source type flows to the target open; verified `*exclusive*` records. Server tests and fcc parity pass.\n\n- 2026-11-27: authoritative typemap validation added: base types, modifiers (`+l` etc.), path patterns and duplicate patterns are checked with line numbers; rejected saves leave the stored table untouched. Tests pass.\n\n- 2026-11-27: typemap administration UI shipped: ordered editor, comments, validation, effective examples, test path, import/export, reload/save through user-typemap, per-file dialog back-link, and a verified GUI save round-trip.\n\n- 2026-11-27: storage efficiency: read-only commands no longer rewrite `state.json`; a per-connection mutation classifier (conservative for unknown commands) gates persistence. Measured reads untouched, edit rewrites; tests and fcc parity pass.\n\n- 2026-11-27: CAS blob storage: revision/head/shelf/archive bodies now live in `blobs/aa/bb/<sha256>`, state.json keeps only ids; legacy inline content loads and migrates on save. Verified 1 MiB binary v1/history across restart; tests and fcc parity pass.\n\n- 2026-11-27: lock lifecycle: unloading or deleting a client with open files is refused; `client -d -f` purges opens/have/resolves so exclusive locks are not orphaned. Verified another workspace can edit afterward.\n\n- 2026-11-27: blob lifecycle: `admin gcblobs` removes unreferenced blobs after a grace period while protecting current/previous/checkpoint/journal references; `admin checkpoint` writes `blobs.manifest`. Verified GC and checkpoint; tests and parity pass.\n\n- 2026-11-27: large-asset transfer fix: inbound `lbr-WriteFile` now appends chunks instead of replacing them. Official p4 client syncs/prints a 300 MiB binary across restart with matching checksums; state.json stays ~4 KB. Tests and parity pass.\n\n- 2026-11-27: concurrency: server state moved to `Arc<RwLock<State>>`; read-only commands use shared guards and mutations exclusive guards, with guards dropped before I/O. 40 parallel queries 0.10s vs 1.82s serial; writes still pass; tests and parity pass.\n\n- 2026-11-27: backup integrity: per-checkpoint blob manifests, `admin verifyblobs` (missing/corrupt), and `scripts/backup-server.sh` with size/SHA-256 verification. Backup, restore and verification tested.\n\n- 2026-11-27: chunked transfers fixed: OpenFile carries fileSize/type and 64 KiB WriteFile/OutputBinary frames; official p4 syncs/prints a 300 MiB binary with matching checksums. Inbound chunks already append; tests and parity pass.\n\n- 2026-11-27: bounded-memory large assets: uploads spool to tmp and publish SHA-256 blobs with incremental MD5/SHA, bodies >8 MiB stay lazy, and sync/print stream 64 KiB frames from disk. 300 MiB peak RSS ~9 MiB; tests and parity pass.\n\n- 2026-11-27: concurrency hardening: 1 MiB connection stacks (256 KiB overflowed); 4 clients concurrently uploaded/synced/printed 50 MiB assets at ~10 MiB RSS with no temp leaks. Tests and parity pass.\n\n- 2026-11-27: >4 GiB asset verified: 4.5 GiB submit, restart, sync and print with matching SHA-256 and ~9 MiB server RSS; state stays 4.6 KiB. Chunked/spooled architecture scales past the 32-bit frame boundary.\n\n- 2026-11-27: submit commit no longer copies multi-GiB assets into the archive mirror under the write lock; archive files hardlink immutable blobs with copy fallback. 300 MiB link/hash verified; tests and parity pass.\n\n- 2026-11-27: reduce write critical sections: submit spools are committed to blobs before the state write lock; archive mirroring is a hardlink. 10 MiB round-trip, tests and parity pass.\n\n- 2026-11-27: SQLite phase 0: normalized schema and offline state.json export/import/verify/benchmark tool; real snapshot canonical round-trip verified. Server remains on JSON/CAS until shadow-verified cutover.\n\n- 2026-11-27: SQLite cutover: file/revision metadata in WAL-mode metadata.db with DirtyMap incremental writes; remaining State fields in a JSON meta row. Permissions 0600, checkpoint/backup/restore verified; tests and parity pass.\n\n- 2026-11-27: SQLite normalization extended to `changes` and `opened` with dirty-row writes; meta row no longer contains core maps. Live restart + tests pass.\n\n- 2026-11-27: SQLite have/have_rev normalization with dirty rows; sync state survives restart and meta excludes all core maps. Tests and parity pass.\n\n- 2026-11-27: SQLite WAL concurrency validated: 4 concurrent submits, 60 parallel reads and 4 syncs with no busy/lock errors at ~12 MiB RSS.\n\n- 2026-11-28: SQLite specs/admin normalization: generic specs table with DirtyMap/DirtySet rows; meta retains only scalars/undo/properties/archives. Live label/group/user/job restart verified.\n\n- 2026-11-28: SQLite shadow verification: admin verifymeta compares all 42 top-level sections after reload; FORCECRAFT_METADATA_STRICT refuses stale JSON on corrupt DB.\n\n- 2026-11-28: reference parity restored after the storage/quota/resume work: server matrix 73/73 and fcc matrix 69/69. Default `fstat` matches the reference again; `fileSize`/`digest` are `-T`-only extensions requested explicitly by the GUI.\n\n- 2026-11-28: load harness + stability pass: read commands now clone metadata only, bodies >64 KiB stay lazy in CAS, accepted sockets set TCP_NODELAY, and a persistence writer saves shortly after mutations. Full profile (64 clients, 1 MiB files): 4.5k-5.1k reads/s, ~400-450 submits/s, ~1k syncs/s at 54-65 MiB peak RSS; fcc command latency 42 ms -> ~1 ms. See [`../load-benchmarks.md`](../load-benchmarks.md).\n\n- 2026-11-28: session storm harness: `fccload` holds 1,000 connections open simultaneously; server peaked at 990 threads / 42 MiB with zero errors and p99 < 0.4 ms. A 500-session x10-iteration run completed 5,000 commands with zero errors. See [`../load-benchmarks.md`](../load-benchmarks.md).\n\n- 2026-11-28: typemap audit history: every accepted `p4 typemap -i` records time/user/previous/next (bounded to 50); `fcc admin typemaphistory [-n N]` lists summaries or a full entry. Persistence verified across restart.\n\n- 2026-11-28: durability: submit and shelve persist before reporting success; SIGKILL/restart preserved a submitted file. Full profile submit p50 106.7 -> 112.7 ms for the guarantee.\n\n- 2026-11-28: replica mode: `FORCECRAFT_REPLICA=1` serves reads and rejects writes/locks before any handler, so a replica cannot create divergent opens or locks; broker routing to the commit server documented. Transparent replication remains blocked on a transport. See [`../server-replication.md`](../server-replication.md).\n\n- 2026-11-28: P2-12 single-instance (Unix private socket; second launch focuses the existing window and exits in ~2 ms) and P2-13 local OS file drop (tracked file selected, untracked file queued for add; preference toggle persisted). Internal file-on-file drag and OS association packaging remain explicitly unsupported.\n\n- 2026-11-28: security hardening: remote clients can no longer cause the server to read or write workspace paths (loopback-only with an explicit shared-filesystem opt-in). Remote integrate forces resolve, remote revert -a keeps files open, remote accept-source/safe resolve is refused. See [`../server-security.md`](../server-security.md).\n\n- 2026-11-28: critical default-authorization fix: an empty protections table no longer grants super to everyone; the first registered account becomes a hidden bootstrap super (table stays empty for parity) and the default bind is 127.0.0.1. Verified: second user can read/write but cannot run admin. See [`../server-security.md`](../server-security.md).\n\n- 2026-11-28: security hardening pass: fail-closed protections, client ownership checks, loopback-only initial-password bootstrap, read checks on diff/revert/populate/merge, segment-aware protection wildcards, 16 MiB frame cap, 4,096-connection cap, 300 s idle timeout, text materialization cap, strict metadata fallback, private checkpoint/backup modes, upload-key serialization and client workspace path confinement. Tests and both parity matrices remain green. See [`../server-security.md`](../server-security.md).\n\n- 2026-11-28: security follow-up: optional global spool budget, login backoff per user+host, bounded git output/cat-file size, backup DB-reference verification, and authenticated-only persistence signaling. Tests and parity remain green.\n\n- 2026-11-28: second-review fixes: explicit local-workspace/bootstrap opt-ins (broker/proxy safe), client reconcile/diff path confinement, opened/have per-client ownership, RAII connection slots, pristine/corrupt metadata startup policy, anchored protection globs, bootstrap-super revocation, outbound frame cap and streamed diffs. Tests and both parity matrices pass.\n\n- 2026-11-28: final gap closure: persisted spool parts stay budgeted until commit/abort/sweep, login map capped, idle timeout 30 min, only authenticated frames mark state dirty, backup checks the copied DB incl. undo blobs. Tests and parity pass.\n\n- 2026-11-28: final-review fixes: bootstrap-super revocation on table install, merge/resolve/lock/reconcile client-path ownership, streaming reconcile MD5 (no large-file delete), pristine metadata startup, pre-auth login/client-spec hardening, fail-stop on submit persistence failure, and streaming fcc/GUI downloads (300 MiB verified).\n\n- 2026-11-28: hardening close-out: bootstrap revocation, client-path ownership across merge/resolve/lock/reconcile, streaming reconcile digests, pristine startup, pre-auth hardening, fail-stop submit persistence, streaming fcc/GUI downloads and final docs. Remaining tracked items are proxy/broker caps, mixed 1,000-session load, client-cert/audit/remote-resolve, strict per-command WAL, and parked product scope.\n\n- 2026-11-28: final-delta verification fixes: Safe-resolve root check (and duplicate Source check removed), merge/integrate computed-local validation, pre-auth client-spec creation removed, reconcile response counting/trailing-slash root, edit-loop ownership guard, diff cap in `client-WriteDiff`, local-workspace alias for first-password bootstrap, and unlock semantics restored.\n\n- 2026-11-28: proxy/broker connection caps (4,096 default) and a 64 MiB cache-object ceiling; backup DB-reference verification falls back to Python when sqlite3 is absent; legacy unattributed opens are normalized/dropped; mixed 1,000-session read/add storm passes (0 errors, p99 262 ms, 56 MiB).\n\n- 2026-11-28: strict save-before-release: mutating commands flush dirty state before the release frame (non-blocking fallback to the writer), verified by SIGKILL after `p4 add`. Mixed 1,000-session read/add storm and full load remain green.\n\n- 2026-11-28: remote accept-source resolve: fcc advertises `resolveCallback=1`; the server streams the source revision as a normal download and the client writes it inside its workspace. Live non-loopback merge conflict resolved with `fcc resolve -at` and committed. Safe (`-as`) still requires local access.\n\n- 2026-11-28: optional mutual TLS with certificate→user mapping (fcc/GUI client certs, live security=1 check) and `FORCECRAFT_AUDIT_LOG` JSON command auditing (0600, no field values).\n\n- 2026-11-28: metadata scale: dirty-only save scans, on-demand manifest, targeted read clones and a zero-quota fast path. 1M-file test: submit 2,123 ms -> 6 ms, subdirectory listing 698 ms -> 119 ms, peak RSS 1,381 -> 780 MiB. Backup requires a fresh `admin checkpoint`.\n\n- 2026-11-28: current-code 4.5 GiB fcc submit/sync/print at 15 MiB server RSS with matching MD5 and no temp leaks; 1M-file metadata scale test recorded in the load docs.\n\n- 2026-11-28: sync keeps open files unchanged and records a base-aware resolve conflict; targeted sync at 200k rows ~23 ms once startup hydration is done.\n\n- 2026-11-28: resolve integrity pass: remote `-at` acknowledges the client write; failed submit allocates a pending change and matches the reference messages; `resolved`, `resolve -n` and pending `change -o` use reference paths and sections; `-am` completes an untouched workspace from the source and otherwise accepts the client-owned merge; legacy opens attribute deterministically; client stale temp files clean up; text/diff ceilings and SQLite sync mode are configurable; proxy cache hits stream from disk and objects above 64 MiB are cached. Server parity 81/81.\n\n- 2026-11-29: proxy submit cache deposits stream to disk (20 MiB at 6.5 MiB proxy RSS, no body buffer); replication frames are HMAC-signed with timestamps and signed requests no longer transmit the secret; built-in pull/push covered; diff3 merge engine added with 13 tests. Server tests 221, client parity 69/69, server parity 81/81.\n\n- 2026-11-29: diff3 wired into resolve: `-as` prints merge stats and `resolve skipped.` when both sides changed; local `-am` writes conflict-free merges and skips conflicts; remote stays client-driven. GUI result parsing ignores preview/stats lines, matches client paths and keeps skipped records unresolved. 20 resolve tests, 16 GUI tests, server 229, parity 69/69 and 81/81.\n\n- 2026-11-29: audit lines now carry `result: state-changed|no-state-change`, tracked per request via a thread-local mutation epoch; direct login/loadstate records included. 231 server tests, parity 69/69 and 81/81.\n\n- 2026-11-29: audit lines can ship over UDP/TCP through a bounded non-blocking queue with reconnect/backoff and drop stats; local rotation remains independent. 239 server tests, parity 69/69 and 81/81.\n\n- 2026-11-29: resolve preview now lists one merge line per skipped source revision after repeated head moves (records stay client+depot keyed; accept clears the history). Live reference comparison matched. Server tests 241, parity green.\n\n- 2026-11-29: group-commit persistence: release tickets coalesce into one SQLite commit; 64-client full profile 596 submits/s (2 ms) / 607/s (0 ms) vs ~314-450 before, 45 MiB peak. 265 server tests, parity green.\n\n- 2026-11-29: blob-transfer module added for replica content (signed fetch, 64 KiB chunked CAS streaming, SHA-256/size verification, atomic publish, 17 tests); endpoint/pull wiring pending. 265 server tests, parity green.\n\n- 2026-11-29: replica pull now hydrates missing CAS blobs through a signed `fc-fetchblob` endpoint (5 MiB binary MD5 matched; 2 blobs); push remains metadata-only. 265 server tests, parity green.\n\n- 2026-11-29: replica push now hydrates missing blobs from the master advertised address before applying the snapshot (3 MiB binary MD5 matched; 2 blobs). 265 server tests, parity green.\n\n## 5.2 Ghidra corrections (2026-11-26)

- 2026-11-28: server quota enforcement added (server-only; no GUI change): per-file maximum size plus per-user/per-depot head-byte quotas, checked before submit ACK/commit and on shelve (file size only), with `admin quota --list/--user/--depot/--delete`. See [`../server-quotas.md`](../server-quotas.md).

The deep Ghidra pass (see [`../re/reference-client/06-mechanics-index.md`](../re/reference-client/06-mechanics-index.md)) corrected or sharpened these points; apply them when implementing the task rows:

1. The per-connection window is `UIWorkspace2`; menu bar, toolbar, address bar, status bar, nav pane and tab widgets are built there. Plan ownership around it, not `Gui::MainWindow`.
2. Tab shortcuts: Ctrl+0…9 = views; Alt+7/8/9 = Stream Graph/Repos/Git refs; Ctrl+Shift+1…9 = bookmarks; Ctrl+Alt+1…9 = favourite connections. Remap P0-9 accordingly.
3. Undock floats the same page instance (`FloatingTabs`); Tear Off opens a new viewer for the selected object and leaves the tab. P1-8 needs both.
4. The navigation pane is a two-page tab widget with per-page toolbars and restored state.
5. Per-tab toolbars are a corner-widget swap (one toolbar visible at a time).
6. Column persistence is name-based (`VisibleProperties`, `ShownPropertiesHidden`, `HeaderState`) with schema migration — use it for P0-1.
7. The details strip is mask-driven (object type × feature × diff state) with a details-scoped quick filter.
8. Submit is a validation state machine (sync/resolve/lock/moved/deleted, code review service blockers, save-only path, recoverable failure). P0-2 must model the states, not one form.
9. Resolve is a two-page wizard (auto strategies + interactive embedded diff), not a single dialog.
10. Saved filters are keyed by object type × kind, with a separate reference search store and per-field remembered values.

### Decision log

- 2026-11-26: P0-13 (command registry) is **deferred until the Phase 0 module split**. A registry rewrite across the still-single 12k-line `main.rs` would collide with every remaining feature stream; the P0-0 routing fixes already removed the destructive silent paths. Revisit immediately after modularisation.


- 2026-11-26: P1-8 (multi-window docking/tear-off) deferred until the module split/modular multi-viewport architecture; a cosmetic floating window would not meet the acceptance check. Proceed to P1-9 bookmarks.

## 6. Rows added by this board (source-derived gaps)

These are not inventions: each points to an existing roadmap observation that
had no prioritised row, or to current source that contradicts the roadmap's
"implemented" column.

| Row | Why it exists | Source anchor |
|---|---|---|
| P0-13 | The roadmap notes "most commands unwired"; source has `Action::Noop` and 161 `Noop` occurrences across menu definitions. Dispatch needs one trackable outcome, otherwise every P0 command task leaves dead menu entries behind. | `main.rs:343`, `handle_action` at `main.rs:2222`, `menu_defs` at `main.rs:2417` |
| P0-14 | Roadmap §4.1 lists required columns; live rows populate only a subset (`Revision`, `Date Modified`, `Size` are blank; changes omit client/stream/files/jobs; branches/labels/jobs always `empty_items_row`). Without a data task, P0/P1 view work has no substrate. | `MainTab::columns` at `main.rs:224`; `table_rows` at `main.rs:5395` |
| P1-13 | Roadmap §4 marks Stream Graph as placeholder, but no P0/P1 row covered it. | `draw_stream_graph` at `main.rs:4126` |
| P1-14 | Roadmap §4 marks Find File "partial: a small Find dialog jump, not a query/results view"; no row covered it. | `search_dialog` at `main.rs:8418` |
| P1-15 | History ships as a main tab but lacks the reference viewer's filters and revision actions; roadmap §4 item 18 records the structural difference. | `history_file_rows` at `main.rs:5681` |
| P1-16 | Roadmap §9 says tree navigation is partial: local scan only beyond cwd, no per-type restriction or tree toolbars. | `build_live_tree` at `main.rs:10119`; `collect_local_files` at `main.rs:10236` |
| P1-17 | Roadmap §8.2 lists MOTD/What's New/update notifications; source has no notification surface (dashboard is static, only activity/log exist). Split from P1-12 so dashboard (B) and shell (A) stay disjoint. | `draw_dashboard` at `main.rs:7110`; `draw_activity_popup` at `main.rs:7189` |
| P2-11 | Roadmap Help menu lists System Info, Debugging Info, What's New; source implements only About. | `about_dialog` at `main.rs:8614` |
| P2-12 | Roadmap File menu lists Open With and Show In; source only has `open_external` and Show In tree navigation. | `open_external` at `main.rs:3736` |
| P2-13 | Roadmap §3.3/§3.4/§6 describe user-editable context menus, double-click matrix and drag-drop rules; source hard-codes the first, fixes the second, and has no DnD at all. | `context_entries` at `main.rs:7327`; prefs stubs at `main.rs:8157` |
| P0-0.1 | The companion audit found `Edit > Delete Stream '<name>'` and toolbar Delete both route to `Action::Delete`, which sends `user-delete` for a file/depot path; `Delete Local File` removes a file with no confirmation. Combined severity warrants a gate, not a normal feature row. | EV-011 §11.1–11.3; `handle_action` at `main.rs:2222` |
| P0-0.2 | Pending "Edit" opens the Submit dialog from details and the context menu, so a user trying to describe a changelist can submit it. | EV-011 §11.2; `draw_pending_details`, `apply_context_action` |
| P0-0.3 | `save_settings` truncates and rewrites from the caller's fixed five-key slice; any new preference is silently lost. This blocks P0-1 and every persistence-dependent task. | EV-011 §7.3 |
| P0-0.4 | New Workspace always writes a fixed `//depot/...` mapping and options through `user-client -i`, so editing an existing workspace can destroy real mappings. | EV-011 §11.5 |
| P0-0.5 | The filter builder looks functional but field/operator combos never open and no list applies the predicate; the match count can contradict the rows. P0-11 is blocked until the facade is removed or made real. | EV-011 §6 |

## 7. Change log

| Date | Change |
|---|---|
| 2026-11-26 | Board created from roadmap P0/P1/P2 plus source-derived gaps; baseline `fe8c38a`. |
| 2026-11-26 | Linked the independent `SOURCE-AUDIT.md`/CSV inventory as EV-011; folded the audit baseline facts into §2 and introduced the P0-0 safety gate (P0-0.1–P0-0.5), blocking P0-11 on P0-0.5. |

- 2026-11-28: resumable uploads added in the shared client/server crates (GUI inherits via `forcecraft_client`): server-owned spools keyed by user+client+depot (the default submit flow allocates a new change number per attempt), 4 MiB chunks, offset replies, whole-file digest/size guards, abort/prune cleanup. Upload-only: downloads still restart because the reference push protocol has no range request. 4 MiB chunks also lift the 256 MiB single-frame upload ceiling for `fcc`/GUI. See [`../transfer-resume.md`](../transfer-resume.md).
- 2026-12-04: optional audit hash chain (`FORCECRAFT_AUDIT_CHAIN=1`) links local records with `seq`/`prev`/`hash` and a `<log>.head` anchor; `forcecraft-audit-verify` reports the first broken link. Off by default; schema, rotation and shipping are unchanged when disabled. See [`../observability.md`](../observability.md#optional-tamper-evident-chain) and `docs/gui-parity/evidence/EV-010/149-audit-chain.txt`.
- 2026-12-04: P0-0.4 verified live. An existing workspace with four custom mappings (one exclude), non-default options, an alt root, a unix line ending and a description saved unchanged; only the server-assigned Update/Access timestamps moved, while New Workspace rejected an existing name inline. See `docs/gui-parity/evidence/EV-010/170-workspace-editor-existing.png`–`173-workspace-save-result.png`.
- 2026-12-04: P0-3 verified live. A numbered changelist was created, the default changelist's open files moved into it, one removed back to the default, JOB-001 attached and the remaining two files submitted; `describe`, `opened` and `fixes` match the dialog state. The check fixed a disabled Save on the creation form, a move that could clear an existing description, and a server reopen to the default changelist. See `docs/gui-parity/evidence/EV-010/188-pending-create-before-fix.png`–`199-pending-changelist-live.txt`.
- 2026-12-04: P0-4 verified live. A modified file's diff opened in-app in combined and side-by-side modes, the whitespace toggle removed a trailing-space-only chunk, Next stepped between chunks (including a long file), and Close returned to the main window with no external viewer. An unchanged file exposed a misleading "did not contain any hunks" note for a header-only payload; the parser now reports the normal no-difference state. See `docs/gui-parity/evidence/EV-010/200-gui-diff-open.png`–`209-gui-diff-live.txt`.
- 2026-12-04: P0-6 verified live. Three branch/integrate conflicts were resolved in the Interactive page by accepting target, source and an edited merged buffer; all three submitted and `resolve -n` ended empty. The check fixed the manual merged accept: it now sends `-af` (the client owns the edited result) instead of `-am`, and a remote `-af` records that client-owned result without opening the workspace path. See `docs/gui-parity/evidence/EV-010/219-gui-resolve-dialog-source-target-merged.png`–`228-gui-resolve-live.txt`.
- 2026-12-04: P1-1 verified live. A four-revision `//depot/live.txt` graph rendered nodes and edges with revision details; date, change+client, derived lane, integration-only and deleted filters changed the visible set, a future-only range emptied it, a missing path showed the server error, and raw malformed date/change text showed inline validation without hiding rows. The main-lane SVG export contains exactly three nodes and two edges and omits the branch node. The run fixed a misleading "No revisions match the current filters." message on a failed history fetch and extracted the filter predicate for direct tests. See `docs/gui-parity/evidence/EV-010/328-gui-revgraph-unfiltered.png`–`337-live-revgraph.txt` and `336-revision-graph-main-export.svg`.
- 2026-12-04: P0-13 verified live. Toolbar Refresh, Actions > Check Out and context Mark for Delete each showed the exact command text in Activity and the Log, and the server audit recorded the same command and arguments. A server refusal (`file(s) not opened on this client.`) stayed a red error in the UI, an empty spec name was refused inline, and a disabled context entry sent no command. No product defect was exposed. See `docs/gui-parity/evidence/EV-010/308-toolbar-refresh-dispatch.png`–`317-live-command-dispatch.txt`.
- 2026-12-04: P0-14 verified live. Files, Pending, Submitted, History, Streams and Workspaces rendered live values; column visibility/width/order and sort survived a kill/relaunch; Reset and empty/unknown saved column lists behaved without placeholders. Pending sort now reorders changelist groups with their expanded files, revision tokens sort numerically, and missing workspace hosts render empty. See `docs/gui-parity/evidence/EV-010/318-gui-pending-sort-before-fix.png`–`327-primary-view-columns-live.txt`.
- 2026-12-04: P1-2 verified live. A five-revision text file from two users rendered per-line attribution matching the server head annotate at revisions #1, #3, #4 and #5; Previous/Next and the slider stepped the range, bounds #3-#5 re-attributed older lines to #3, and a one-revision file plus out-of-range persisted bounds were handled without artefacts. The check fixed a misleading "configured limit" sentence on no-history, NUL-byte and oversized-revision errors. See `docs/gui-parity/evidence/EV-010/338-tlv-head-rev5.png`–`347-tlv-live-check.txt`.
