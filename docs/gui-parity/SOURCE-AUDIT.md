# ForceCraft GUI — source audit and parity gap inventory

Status: static audit · 2026-11-26 · read-only (no build, no run, no GUI/server started)
Target: `Gui/src/main.rs` (10,340 lines) against `docs/gui-parity-roadmap.md`
Companion data: `action-inventory.csv`, `dialog-view-inventory.csv`

This document maps the shipped GUI source to the parity roadmap. It separates
**live client-core wiring** from **cosmetic toggles**, **mock dialogs** and
**empty shells**. Line numbers are from the audited revision; because the file
is expected to move, every anchor is also given by function name.

---

## 1. Counts at a glance

| Measure | Count |
|---|---|
| `Action` variants | **63** |
| Variants with a real client-core/file/UI effect | **38** |
| Variants that are partial or demo | **5** |
| Variants that are cosmetic or misrouted | **19** |
| Variants that are a pure stub (`Noop`) | **1** |
| Menu/toolbar/context/filter action rows inventoried | **338** |
| …with `wired=yes` | 148 |
| …with `wired=no` | 190 |
| …in a genuinely live state (`live`, `live-dialog`, `live-command`) | 109 |
| Main-tab views (`MainTab`) | **10** (6 live lists + 4 shells/placeholder) |
| Bottom tabs | **2** (Log live, Dashboard static) |
| Navigation trees | **2** (Depot, Workspace — both live, both cwd-limited) |
| Detail panes across all views | **25** (3 live read-only, 3 partial/demo, 4 cosmetic, 11 header-only stubs, 3 empty shells, 1 broken) |
| Dialog functions (`egui::Window`) | **12** |
| Live preference pages | **3** of 22 selectable page entries (Connections, Display, Fonts); the other 19 are stubs, plus 2 section headers |
| Settings keys read and written | **5** (`server`, `user`, `client`, `cwd`, `insecure`) |
| UI/preference state fields held in memory but never persisted | ~45 |
| Filter field sets | 5 (Pending/Submitted, Workspaces, Branches/Labels, Streams, default) |
| Filter operator sets | 4 (5 / 5 / 8 / 1 operators) |
| Filter flags stored | 8 (`show_shelved`, `show_stream_check`, `stream_contains`, `workspace_only`, `match_case`, `show_deleted`, `whitespace`, `context_lines`) |
| Roadmap IDs with at least one source anchor | 32 of 34 |
| Roadmap IDs with no source anchor | **P2-3** (image/folder diff), **P2-5** (DVCS) |

`wired=yes` in the CSV means a handler exists. `status` is the honest state:
`live` / `live-dialog` / `live-command` / `partial` / `demo` / `cosmetic` /
`miswired` / `disabled` / `stub`.

---

## 2. Action wiring matrix (all 63 variants)

Handler line refers to `App::handle_action` unless stated. Context-only actions
are dispatched by `apply_context_action`.

| # | Variant | Handler | State | Primary exposure | Notes |
|---|---|---|---|---|---|
| 1 | `Noop` | 2224 | **STUB** | every unwired menu item | Also used for disabled placeholders |
| 2 | `Exit` | 2225 | LIVE | File > Exit | Sets `exit_requested`; update sends Close |
| 3 | `OpenConnection` | 2226 | LIVE | Connection > Open/Set Up | Opens dialog; OK alone does not connect |
| 4 | `Preferences` | 2227 | LIVE (dialog) | Edit > Preferences | 3 of 22 selectable pages live; no persistence |
| 5 | `Search` | 2228 | PARTIAL | Search > Find | Writes text to the address bar and lists files |
| 6 | `FindFile` | 2228 | PARTIAL | Search > Find File, tree context | Same dialog/behaviour as Find |
| 7 | `About` | 2229 | LIVE | Help > About | Static product dialog |
| 8 | `Info` | 2230 | LIVE | Help > System Info | `user-info`, output to Log |
| 9 | `Refresh` | 2231 | LIVE | View > Refresh, toolbar, context | `refresh_active` picks the command from active tab |
| 10 | `RefreshAll` | 2232 | PARTIAL | View > Refresh All | Aliases `refresh_active`; only the active tab |
| 11 | `GetLatest` | 2328 | LIVE | Actions, toolbar, context | `user-sync -f <target>` |
| 12 | `SubmitDialog` | 2333 | LIVE (dialog) | Actions, toolbar, pending context, details Edit | Opens description-only Submit |
| 13 | `Checkout` | 2364 | LIVE | Actions, toolbar | `user-edit <target>` |
| 14 | `Add` | 2369 | LIVE (dialog) | Toolbar (Add Files) | Opens Add Files; tree context uses `CtxMarkAdd` |
| 15 | `Delete` | 2378 | LIVE | Toolbar; Edit > Delete Stream label | `user-delete` on `selection_path`; stream label is misrouted |
| 16 | `Revert` | 2383 | LIVE | Actions, toolbar, context | `user-revert <target>` |
| 17 | `Diff` | 2388 | LIVE-COMMAND | Tools, toolbar, many contexts | `user-diff`; no viewer, output to Log |
| 18 | `Lock` | 2393 | LIVE | Actions, context | `user-lock` |
| 19 | `Unlock` | 2398 | LIVE | Actions, context | `user-unlock` |
| 20 | `ReconcileDialog` | 2403 | LIVE (dialog) | Actions, contexts | `user-reconcile [-n] //...`; dialog options ignored |
| 21 | `RevertAll` | 2404 | LIVE | Actions > Revert Unchanged | `user-revert -a` with no paths |
| 22 | `Logout` | 2405 | LIVE | Connection > Log Off | `user-logout` |
| 23 | `EditClientSpec` | 2406 | LIVE | Connection > Switch/Edit Workspace | Opens raw client-spec editor and loads `-o` |
| 24 | `SelectTab(MainTab)` | 2233 | LIVE | View menu, tab strip, + popup | Refreshes the tab |
| 25 | `SelectLeft(LeftTab)` | 2234 | LIVE | View > Depot/Workspace Tree | Switches tree |
| 26 | `CloseTab(MainTab)` | 2244 | LIVE | Window > Close Tab, tab ×, tab context | Removes from `open_tabs` |
| 27 | `AddTab(MainTab)` | 2253 | LIVE | + popup | Opens a secondary tab |
| 28 | `CloseLog` | 2254 | COSMETIC | Log tab context | Hides the log region |
| 29 | `ToggleLog` | 2260 | COSMETIC | View > Log | Shows/hides region |
| 30 | `ToggleToolbar` | 2268 | COSMETIC | View > Show/Hide | Not persisted |
| 31 | `ToggleAddress` | 2269 | COSMETIC | View > Show/Hide | Not persisted |
| 32 | `ToggleLeft` | 2270 | COSMETIC | View > Show/Hide | Not persisted |
| 33 | `ToggleDetailsPane` | 2271 | COSMETIC | View > Show/Hide | Not persisted |
| 34 | `ToggleTabs` | 2272 | COSMETIC | View > Show/Hide | Not persisted |
| 35 | `ToggleTearOff` | 2273 | COSMETIC | Window > Tear Off | Boolean only; no floating window |
| 36 | `ToggleShowShelved` | 2274 | COSMETIC | Pending filter | Flag never applied to rows |
| 37 | `ToggleShowStreamCheck` | 2278 | COSMETIC | Pending/Submitted filter | Flag never applied |
| 38 | `ToggleWorkspaceOnly` | 2282 | COSMETIC | Workspaces filter | Flag never applied |
| 39 | `ToggleMatchCase` | 2286 | COSMETIC | Workspaces/Branches/Labels filter | Flag never applied |
| 40 | `ToggleShowDeletedStreams` | 2290 | COSMETIC | Streams filter | Flag never applied |
| 41 | `FileViewList` | 2294 | COSMETIC | View > Show Files As | Boolean never read by the table |
| 42 | `StreamViewList` | 2295 | COSMETIC | View > Show Streams As | Boolean never read |
| 43 | `StreamViewTree` | 2296 | COSMETIC | View > Show Streams As | Boolean never read |
| 44 | `ClearFilter` | 2297 | COSMETIC | Filter bar | Clears values; filtering is not applied |
| 45 | `RefreshFilter` | 2303 | MISWIRED | Filter bar | Calls `refresh_active`, not a filter refresh |
| 46 | `ClearLog` | 2304 | LIVE | Log context | Clears `self.log` |
| 47 | `CopyLog` | 2305 | LIVE | Log context | Clipboard copy |
| 48 | `LogFilterDialog` | 2314 | LIVE | Log context | Substring filter dialog |
| 49 | `WorkspaceChoice(usize)` | 2315 | LIVE | Workspace combo | Switches client, persists, refreshes |
| 50 | `DepotType(usize)` | 2323 | COSMETIC | Search > Filter Depot | Stored; tree builder ignores it |
| 51 | `ShowDashboard` | 2324 | LIVE | View > Dashboard | Opens the static dashboard tab |
| 52 | `NewWorkspace` | 2357 | LIVE | Connection, workspace combo, stream context | Creates root and saves a fixed spec |
| 53 | `ShowUnloadedStreams` | 2363 | DEMO | View > Unloaded > Task Streams | Static dialog, always No Items Available |
| 54 | `NewChange` | 2334 | DEMO | File > New, pending context | Dialog Save does nothing |
| 55 | `CtxOpen` | 2335 (no-op) / 7597 | LIVE | File/tree/pending context | Reasonable dispatch; raw no-op if misrouted |
| 56 | `CtxMarkAdd` | 2335 (no-op) / 7602 | LIVE | Tree/file context | `user-add` |
| 57 | `CtxMarkDelete` | 2335 (no-op) / 7610 | LIVE | Tree/file context | `user-delete` |
| 58 | `CtxCheckout` | 2335 (no-op) / 7618 | LIVE | Tree/file context | `user-edit` |
| 59 | `CtxDeleteLocal` | 2335 (no-op) / 7626 | LIVE | Tree/file context | Raw `remove_file`, no confirmation |
| 60 | `CtxRevertSelected` | 2335 (no-op) / 7637 | LIVE | File/pending context | `user-revert` on selected paths |
| 61 | `CtxRevertUnchangedSelected` | 2335 (no-op) / 7637 | LIVE | File/pending context | `user-revert -a` on selected paths |
| 62 | `ShowIn(LeftTab)` | 2342 | LIVE | File/tree context | Expands tree to the target |
| 63 | `ShowInBrowser` | 2352 | LIVE | File/tree context | Launches the OS file manager |

Important dispatch detail: `handle_action` contains an **empty arm** for all
seven `Ctx*` variants (2335–2341). They only work because context menus route
through `apply_context_action`. If a future menu/toolbar item reuses them, it
will silently do nothing.

---

## 3. Menu surface map

There are nine top-level menus, matching the reference labels. Menu rows in the
CSV are exhaustive per item and per submenu child.

| Menu | Rows | Wired yes | Wired no | Dominant state |
|---|---:|---:|---:|---|
| File | 17 | 5 | 12 | disabled/stub (print, open, export, New children) |
| Edit | 10 | 2 | 8 | stub/disabled except Preferences |
| Search | 30 | 3 | 27 | stub filter submenus |
| View | 35 | 25 | 10 | mostly live tab/nav switches; cosmetic filters |
| Actions | 29 | 8 | 21 | live get/submit/check-out/revert/lock; shelve/resolve absent |
| Connection | 14 | 6 | 8 | connection/workspace live; recents/favourites absent |
| Tools | 11 | 1 | 10 | only Diff command |
| Window | 5 | 2 | 3 | close tab live; tear-off cosmetic |
| Help | 6 | 2 | 4 | info/about live |
| Toolbar | 11 | 8 | 3 | 2 stubs (Timelapse, Revgraph), Cancel disabled |

Submenus present: `New`, `Open With` (disabled), `Show In`, `Filter Depot`,
`Filter Workspace`, nine empty `* Filters` submenus, `Sort By`, `Show Files As`,
`Show Streams As`, `Show Stream Graph As`, `Show/Hide`, `Unloaded`, `Resolving`,
`Shelving`, `Open Recent` (empty), `Favorite Connections`, `Bookmarks`,
`Manage Tools`.

Context menus exist for 11 kinds: tree folder, tree file, Files row, pending
changelist row, pending file row, stream row, main tab, revision cell, log tab,
log body, table header. Their item-level wiring is in the CSV.

---

## 4. Views

### 4.1 Main tabs (`MainTab`)

| View | Data source | State | Notes |
|---|---|---|---|
| Files | `self.files` ← `user-files` | live list | 6 columns only; no local/depot path, status, checked-out, lock or action columns |
| Pending | `self.pending` ← `user-opened` | live list, partial | Grouped by changelist; description/date/stream blank; shelved node always `(0)` |
| History | `self.changes` ← `user-changes` | live list, partial | Folder mode lists all changes; file mode is a fake single-row root |
| Workspaces | `self.workspaces` ← `user-clients` | live list, partial | Owner falls back to current user, host to local hostname; root/stream/options missing |
| Submitted | `self.changes` ← `user-changes` | live list | No client/stream/files/jobs and no actions |
| Streams | `self.streams` ← `user-streams` | live list | Flat only; List/Tree toggle inert |
| Branches | `empty_items_row(3)` | empty shell | Always No Items Available |
| Labels | `empty_items_row(3)` | empty shell | Always No Items Available |
| Jobs | `empty_items_row(3)` | empty shell | Keyword/path fields exist, never queried |
| Stream Graph | painted literals | placeholder | Combos/Apply are painted, not wired |

The reference has 23 view families (roadmap §4). The GUI implements 6 live
lists (one of which, `History`, is a non-reference view), 3 empty shells and 1
placeholder.

### 4.2 Bottom tabs and navigation

| Surface | Source | State |
|---|---|---|
| Log | `self.log` (every server line) | live, substring filter, copy/clear |
| Dashboard | hardcoded strings | demo: fixed timestamp, fixed “all latest”, no counts |
| Depot tree | `build_live_tree(depot=true)` over flat file list | live, but ignores the client view |
| Workspace tree | `build_live_tree(depot=false)` + local scan of `cwd` | live but capped at 10k files and ignores the client view |

### 4.3 Details strip

25 pane variants exist (`detail_labels`). Only three are fully data-bearing
(Files Details and folder change Details in History/Submitted); three more
(Workspaces, Streams, Pending) mix live rows with hardcoded values. Eleven are
header-only stubs, four are inert
Diff Summary combos, three are empty shells, one (file History Details) is
broken by construction: `history_file_rows` emits one 1-cell row while the pane
requires at least 6 cells, so every field renders blank.

---

## 5. Dialogs

Twelve `egui::Window` functions, three live preference pages.

| Dialog | Function | State | Key limitations |
|---|---|---|---|
| Open Connection | `connection_dialog` | live-partial | **OK only closes**; connect/login/trust/logoff are hidden under the `Connections` dropdown. Browse buttons inert |
| Preferences | `preferences_dialog` | live shell | 22 selectable pages; 19 delegate to “not available in this build”; 2 section headers |
| Connections page | `pref_connections_page` | cosmetic | Binds memory only; no launch/reconnect/update behaviour |
| Display page | `pref_display_page` | live-partial | Theme, date/time layout, icon mode/scale and item counts apply and persist; language/charset controls stay disabled with reasons |
| Fonts page | `pref_fonts_page` | live | Application/content/log family, style and size pickers apply live and persist; missing faces fall back with a warning |
| Find | `search_dialog` | partial | Not a query; rewrites the address bar |
| Add Files | `add_files_dialog` | live | Single path, no wizard/preview |
| Submit | `submit_dialog` | live-minimal | Description + optional `-c`; no files/jobs/options/progress |
| Reconcile Offline Work | `reconcile_dialog` | live-minimal | Checkboxes ignored; always `-n` or `//...` |
| Workspace (client spec) | `client_spec_dialog` | live | Raw text only; no mapping editor/validation |
| About ForceCraft | `about_dialog` | live | Static |
| New Workspace | `new_workspace_dialog` | live | Fixed `//depot/...` view and fixed options; overwrites spec |
| Pending Changelist: New | `new_change_dialog` | **demo** | Save as Numbered Changelist only closes; no server call |
| Unloaded Streams | `unloaded_dialog` | **static** | Always no matches; painted controls |
| Filter Log | `log_filter_dialog` | live | Substring only |
| Activity popup | `draw_activity_popup` | **demo** | Seven hardcoded `fcc` lines when the log is empty |

The reference exposes 60+ dialog/editor classes (roadmap §5). The high-value
missing ones are: real submit/pending editors, shelving, resolve/integrate/
merge, integrated diff, revision graph, TLV, file preview, structured workspace
editor, generic spec editors, rename/move, filetype/properties, add wizard,
progress/cancel, and the per-page preference editors.

---

## 6. Filter model (as implemented)

`FilterState` (1332–1401) stores rows plus eight flags. The field and operator
sets are static:

| View(s) | Fields | Operators |
|---|---|---|
| Pending, Submitted | User, Workspace, Files | is, match any of, starts with, contains, ends with |
| Workspaces | Owner, Name, Stream | is, is empty, starts with, contains, ends with |
| Branches, Labels | Owner, Name | is, is empty, starts with, contains, ends with |
| Streams | Stream Root, Owner, Name, Parent, Type, Depot | contains, does not contain, is, is not, starts with, does not start with, ends with, does not end with |
| default (Files/History/Jobs/Stream Graph) | Name | is |

Reality check:

* `draw_condition_rows` renders the field and operator cells with
  `draw_combo_box`, which **paints but never opens**; the user cannot change
  either. Only the value text field and the row +/− controls mutate state.
* `table_rows`, `pending_rows` and `sorted_rows` **never consult
  `FilterState.rows`**. No list is filtered.
* `filter_count` computes a count, but only Workspaces and Streams use the first
  value (case-insensitive name substring). Pending counts changelists
  regardless of values; Submitted returns `changes.len()` regardless. The
  advertised count therefore can contradict the visible rows.
* `filter_summary` substitutes the current user/workspace for empty values, so
  it reads as an applied filter that is not applied.
* `show_shelved`, `show_stream_check`, `stream_contains`, `workspace_only`,
  `match_case`, `show_deleted`, `whitespace` and `context_lines` do not affect
  data; the last two only pick a label in the inert Diff Summary combos.
* Jobs uses separate `jobs_keyword` / `jobs_paths` fields; no query is issued,
  and the `+`/`−` buttons are painted only.

This is the largest single facade in the UI: it looks like the reference filter
builder but is display-only.

---

## 7. Settings and persistence

### 7.1 Read/written keys

`settings_path` = `$FORCECRAFT_GUI_SETTINGS` or `$HOME/.forcecraft_gui.conf`.
`load_settings` parses flat `key=value`; `save_settings` rewrites the whole file
and chmods 0600.

| Key | Read | Written | Used for |
|---|---|---|---|
| `server` | yes | yes | default `$P4PORT` or `localhost:1666` |
| `user` | yes | yes | default `$P4USER`/`$USER` |
| `client` | yes | yes | default `$P4CLIENT`/`workspace` |
| `cwd` | yes | yes | default process cwd |
| `insecure` | yes | yes | TLS policy |

That is the entire GUI persistence surface. `insecure` is written but not
exposed in any dialog. `P4PASSWD` seeds the in-memory password but is never
persisted.

### 7.2 What is *not* persisted

Window geometry/size, `left_width`, `bottom_height`, visible/current tab set,
`open_tabs`, `detail_tab`, `details_expanded`, column widths
(`col_widths`, `history_file_widths`), column visibility/order, sort column and
direction, all ten `FilterState`s, expanded tree/changelist nodes, `depot_type`,
`file_view_list`, `stream_view_tree`, `workspace_choice`, `tear_off`,
`dashboard_open`, `bottom_tab`, and all 19 `pref_*` controls. No recent
workspaces/connections, no saved filters, no custom shortcuts, no per-view
state.

### 7.3 Persistence hazards

* `persist_settings` passes a fixed five-key slice to `save_settings`, which
  truncates and rewrites the file. Adding a key anywhere else will be lost on
  the next persist unless this function is updated in lockstep.
* The format is flat, not the reference’s structured XML-like store. P0-1 will
  either extend this format or introduce a new store; either way migration must
  preserve unknown keys.
* Client specs are saved to the server via `user-client -i`, not locally.
  `new_workspace_dialog` also creates the local root directory.
* Trust pins and tickets live in the client library’s paths
  (`net::trust_path`, `net::tickets_path`), outside this file.

### 7.4 Environment switches (test hooks)

Beyond the four p4-compatible variables and `HOME`/`USERPROFILE`, the GUI honours:
`FORCECRAFT_GUI_SETTINGS`, `_TAB`, `_LEFT`, `_DETAILS`, `_PREF_PAGE`,
`_ACTIVITY`, `_MENU`, `_CONTEXT`, `_DIALOG`. These force tabs, menus, context
menus and dialogs at startup for capture/testing; they are not user settings.

---

## 8. Demo-only, mock and cosmetic implementations

`demo_mode()` is hard-coded `false`, so the demo tables/trees are currently
**dead code**, not runtime demo data:

1. `demo_files`, `demo_changes`, `demo_workspaces`, `demo_streams`,
   `demo_workspace_tree`, `demo_depot_tree` and the demo branch of
   `pending_rows` are unreachable.
2. `DEMO_USER`/`DEMO_HOST`/`DEMO_ROOT`/`DEMO_DEPOT_CONFIG` remain, but the
   live forms use current user/client/address values; `DEMO_ROOT` is referenced
   only in the demo branch of the dashboard.
3. Dashboard: fixed `2026-11-23T22:18:05`, fixed “All files are at the latest
   revision”, fixed “No tasks available”, one empty row. `live_data` is always
   true and never consulted.
4. Activity popup: seven hardcoded `fcc …` rows when the log is empty.
5. New Pending Changelist: fully painted; Save closes; no `user-change` call.
6. Unloaded Streams: painted filter and table; always “No Items Available”.
7. Stream Graph: painted toolbar, picker, mainline and canvas; Apply has no
   click handler; combos cannot open.
8. Pending details: description/date/stream blank; user is current user.
9. Workspace details: `Options` = `nomodtime,noclobber,rmdir`,
   `Submit Options` = `submitunchanged`, `Line Endings` = `local` (literals).
   Owner/host may be local fallbacks rather than server values.
10. Stream details: `Options` = `allsubmit unlocked`, `ParentView` = `none` and
    several empty literals.
11. Change details: `Access type` = `public` literal; Edit is painted disabled.
12. File history: one placeholder root row; details pane always blank.
13. Column chooser: every entry is `item_check(..., Action::Noop)`; visibility
    never changes, widths are draggable but not persisted.
14. Filter bar: see §6.
15. Sort By menu: disabled for all views except Stream Graph; entries are Noop.
16. Thumbnail modes: Noop (List only sets an unused bool).
17. Tear-off: bool only.
18. Cut/Copy/Paste/Select All: Noop.
19. Jobs keyword/path fields: never queried.
20. Find/Find File: address-bar jump, not search.
21. Toolbar Timelapse/Revgraph/Cancel: Noop/disabled.
22. Connection dialog: OK does not connect; Browse buttons inert.
23. Preferences: 19 of 22 selectable pages are placeholders; live pages mutate
    memory only.
24. Diff Summary: whitespace/context combos cannot open.

Genuinely live client-core calls (for contrast): info, files, opened, have,
changes, clients, streams, sync, add, edit/check-out, delete, revert (incl.
`-a`), submit, diff, lock/unlock, reconcile, login, logout, client spec
get/save. All go through `Session::open(...).run(func, args)`.

---

## 9. Roadmap cross-reference and anchors

`IMPLEMENTED` = a real anchor with live behaviour. `PARTIAL` = anchor exists but
the acceptance check cannot pass. `NONE` = only Noop/disabled menu rows, or no
source anchor at all.

| Roadmap | Anchor(s) | State | Gap |
|---|---|---|---|
| P0-1 Persist UI state | `settings_path`, `load_settings`, `save_settings`, `persist_settings` | PARTIAL | Only 5 keys; all layout/column/sort/filter/tab state is memory-only |
| P0-2 Real Submit window | `submit_dialog`, `Action::SubmitDialog` | PARTIAL | Description only; no file list/jobs/shelved/options/progress |
| P0-3 Pending editing | `pending_rows`, `draw_pending_details`, `new_change_dialog`, `CtxRevert*` | PARTIAL | Read-only list; New dialog is a mock; no describe/move/jobs |
| P0-4 Integrated diff | `Action::Diff` | PARTIAL | Command fires; no viewer, modes, toggles or chunk navigation |
| P0-5 Shelve/unshelve | menu stubs only | NONE | All Noop/disabled |
| P0-6 Resolve | menu stubs only | NONE | All Noop/disabled |
| P0-7 Workspace editor | `new_workspace_dialog`, `client_spec_dialog` | PARTIAL | Fixed mapping; raw spec text only; no structured editor/validate |
| P0-8 Rename/filetype/properties | menu stubs only | NONE | All Noop/disabled |
| P0-9 Selection/keyboard | `draw_table` Ctrl toggle | PARTIAL | No Shift range, Ctrl+A, arrows/Home/End; **no key handler at all** |
| P0-10 Refresh/activity/errors | `start`, `poll`, `push`, `draw_activity_popup` | PARTIAL | No timer, queue, cancel, progress, error window; single-flight gate |
| P0-11 Saved filters | `FilterState`, `draw_filter_bar`, `filter_count` | PARTIAL | Facade only; no filtering, no store, fields/ops cannot change |
| P0-12 Labels/tab lifecycle | `draw_tab_strip`, `MainTab::label` | PARTIAL | Close/reopen works; labels differ; no per-tab state/persistence |
| P1-1 Revision Graph | none | NONE | No tab/function |
| P1-2 Time-lapse View | none | NONE | No tab/function |
| P1-3 Preview pane | `Preview` placeholder | NONE | Always “No preview available” |
| P1-4 Groups/Remotes/Repos/Git refs | shell rows only | PARTIAL | No view for any of the four; the separate Branches/Labels/Jobs tabs are also empty shells |
| P1-5 Generic spec editor | none | NONE | No label/job/branch/stream/depot/user/group editor |
| P1-6 Stream actions | `Streams` list/details | PARTIAL | No create/edit/delete/populate/sparse/unload/switch |
| P1-7 Connection manager | `connection_dialog`, `mfa_management_dialog` | PARTIAL | Recents/favourites/environment/password/reconnect still absent; MFA login and management are live, charset is fixed UTF-8 (#466) |
| P1-8 Multi-window/docking | `tear_off` bool | PARTIAL | Cosmetic only |
| P1-9 Bookmarks/Go To | menu stubs | NONE | No store, menu, or navigation |
| P1-10 Custom tools/HTML | menu stubs | NONE | No manager/surface |
| P1-11 Print/export | disabled items | NONE | No implementation |
| P1-12 Dashboard/notifications | `draw_dashboard`, status update icon | PARTIAL | Static text; MOTD/What’s New/update check absent |
| P2-1 Unloaded surface | `unloaded_dialog` | PARTIAL | Streams only and static; no workspaces/labels/reload |
| P2-2 Job view builder | `draw_jobs_filter_fields` | PARTIAL | Fields exist, no query/store |
| P2-3 Image/folder diff | **none** | NONE | No source anchor at all |
| P2-4 Thumbnails | `file_view_list` | PARTIAL | Cosmetic bool only |
| P2-5 DVCS | **none** | NONE | No source anchor at all |
| P2-6 Administration | Noop item | NONE | No `reference admin tool` launch |
| P2-7 Theming | `pref_display_page` | PARTIAL | Controls are cosmetic |
| P2-8 reference search/code review service | Find in Streams Noop | NONE | No chooser, review or status links |
| P2-9 Localization/encoding/time | `pref_display_page`, charset disabled | PARTIAL | Controls are cosmetic |
| P2-10 Update check/analytics | Noop items | NONE | No implementation |

### 9.1 Roadmap items with no source anchor

**P2-3** (image diff / folder diff) and **P2-5** (DVCS init/clone/fetch/push)
have no matching variant, function, dialog, or even a menu row. P0-5, P0-6,
P0-8, P1-1, P1-2, P1-5, P1-9, P1-10, P1-11, P2-6 and P2-10 have menu shells
(Noop/disabled) but no implementation behind them. P1-3 and P2-8 have only a
placeholder pane or a Noop item respectively.

### 9.2 Missing views and dialogs vs roadmap §4–§5

*Missing views:* Groups, Remote Mappings, Repos, Git References, Revision
Graph, Time-lapse, File viewer/preview, Diff/Merge, Find File results,
Administration, unloaded workspaces/labels, multi-window/tear-off.
*Missing high-value dialogs:* real submit, pending change editor, shelve,
resolve/integrate/merge, integrated diff, history viewer, revgraph, TLV,
structured workspace editor, generic spec editor, rename/move,
filetype/properties, add wizard, progress/cancel, sync/progress, password/MFA/
charset/trust pages, print/export, custom tools/HTML.

---

## 10. Ownership anchors (workstream map)

Use function names, not just lines. All are in `Gui/src/main.rs` unless noted.

| Area | Functions / blocks | Lines | Workstreams that will touch it |
|---|---|---|---|
| Action vocabulary | `enum Action`, `MenuNode`, item helpers | 342–407, 775–923 | every command workstream |
| Tab model/columns | `impl MainTab` (`ALL`, `SECONDARY`, `columns`, `label`), `history_file_columns` | 111–310 | P0-12, P0-1, column/table |
| Filter model | `FilterState`, `FilterRow`, `FilterState::new`, `fields_for`, `operators_for` | 1326–1401, 9681–9711 | P0-11, P2-2 |
| App state | `struct App`, `App::new` | 1407–1765 | P0-1, every feature adding state |
| Settings/persistence | `settings_path`, `load_settings`, `save_settings`, `persist_settings` | 483–524, 1800–1811 | P0-1, P1-7, P2-7 |
| Command plumbing | `enum Job`, `ChannelUi`, `start`, `start_with`, `poll` | 83–109, 415–441, 1813–2072 | P0-2/3/4/5/6/10 |
| View refresh | `refresh_active`, `begin_initial_load` | 2074–2103 | P0-10, P0-12 |
| Dispatch | `handle_action`, `apply_context_action` | 2222–2411, 7595–7680 | every workstream (hotspot) |
| Menus | `menu_defs`, `menu_bar`, `draw_main_menu`, `paint_menu_popup` | 2417–2834, 2868–2998, 995–1186 | every command workstream |
| Toolbar/address/status | `toolbar`, `address_bar`, `status_bar` | 3004–3347 | P0-10, P1-7, P1-12 |
| Navigation | `navigation_panel`, `draw_nav_tabs`, `draw_workspace_combo`, `draw_tree`, `build_live_tree`, `collect_local_files` | 3353–3767, 10119–10295 | P0-10, P0-11, P0-7 |
| Tab strip/lifecycle | `right_panel`, `draw_tab_strip`, `draw_combo_popups` (add-tab) | 3773–4061, 7756–7924 | P0-12, P1-8 |
| Filters UI | `draw_filter_bar`, `draw_jobs_filter_fields`, `draw_condition_rows`, `draw_stream_checkbox`, `filter_summary`, `filter_count` | 4310–4844 | P0-11, P2-2 |
| Tables | `draw_table`, `draw_table_header`, `column_widths`, `column_inventory`, `sorted_rows`, `table_rows`, `pending_rows`, `history_file_rows`, `on_row_selected` | 4850–5690 | P0-1, P0-9, P0-12, P1-4 |
| Details | `detail_labels`, `draw_details_strip`, `draw_details_content`, `draw_*_details`, `draw_diff_summary` | 5867–6845 | P0-2/3/4/7, P1-3/4/6 |
| Bottom panes | `bottom_panel`, `draw_log_body`, `draw_dashboard`, `draw_activity_popup` | 6851–7271 | P0-10, P1-12 |
| Context menus | `context_entries`, `CtxKind`, `CtxMenu` | 7327–7593 | every command workstream |
| Dialogs | `connection_dialog`, `preferences_dialog`, `pref_*_page`, `search_dialog`, `add_files_dialog`, `submit_dialog`, `reconcile_dialog`, `client_spec_dialog`, `about_dialog`, `new_workspace_dialog`, `new_change_dialog`, `unloaded_dialog`, `log_filter_dialog` | 7930–9224 | one workstream per dialog family |
| Shell/theme | `update`, `main`, `initial_tab`, `install_fonts`, `configure_style` | 9227–9503 | P0-1, P2-7 |
| Shared widgets | `paint_menu_popup`, `paint_table_header`, `checkbox`, `draw_combo_box`, `paint_button` | 995–1186, 4737–4767, 9521–9651 | all UI workstreams |
| Status overlays | `file_status`, `file_status.rs` | 5541–5562, `Gui/src/file_status.rs` | P0-12 |

---

## 11. Risks and conflicts (ranked)

1. **Destructive misrouting in `Action::Delete`.** `Edit > Delete Stream '<name>'`
   and the toolbar Delete both map to `Action::Delete`, which sends
   `user-delete` on `selection_path()` (a file/depot path), not a stream spec.
   A stream-labelled command can mark files for delete. Severity: high.
   *Fix:* split stream-spec actions from file actions; never infer target type
   from a dynamic label.
2. **Pending “Edit” opens Submit.** `draw_pending_details` (6239) and the
   pending context item `Edit Pending Changelist` (7457) both open
   `submit_dialog`, whose primary button submits. Users intending to describe a
   changelist can submit it. Combined with the mock New-Pending dialog, P0-3 is
   both missing and unsafe. Severity: high.
3. **Unconfirmed local delete.** `CtxDeleteLocal` calls `std::fs::remove_file`
   directly (7631), enabled for untracked files, with no confirmation and no
   undo. Severity: high.
4. **Persistence is a trap for P0-1.** Only five keys are written and
   `save_settings` rewrites the whole file from the caller’s slice. Any new
   preference written elsewhere is silently discarded on the next persist.
   Severity: high (blocks P0-1/P1-7/P2-7).
5. **New Workspace overwrites a client spec with a fixed mapping.** The dialog
   always submits `//depot/... //name/...` plus fixed options via `user-client
   -i`. Editing an existing workspace this way can destroy mappings. Severity:
   high (P0-7).
6. **Filter facade.** The UI presents conditions, operators, per-view toggles
   and a match count, but applies none of them and cannot change field/operator.
   Users will believe rows are filtered when they are not. Severity: high
   (P0-11).
7. **No keyboard input at all.** Only Escape (menus/context) and Enter (address
   bar) are read. Every displayed shortcut (Ctrl+S, Ctrl+E, F2, F5, Ctrl+1…7,
   Alt+L, Ctrl+Shift+…) is cosmetic; no Ctrl+A, arrows, Shift-range. Severity:
   high (P0-9).
8. **Single-flight command model.** `self.busy` blocks every new command; the
   Cancel toolbar button is permanently disabled; there is no queue, progress,
   cancellation, or error window, and no timed refresh. Severity: high
   (P0-10).
9. **Diff/Resolve/Shelve are command-only or absent.** Diff text goes to the
   Log; resolve/shelve have no dialog or workflow. Together these are P0-4/5/6,
   the core daily path. Severity: high.
10. **Misleading forms.** Workspace/stream/change details mix live rows with
    hardcoded options (`nomodtime,…`, `allsubmit unlocked`, `public`), and file
    history is structurally blank. Severity: medium (trust).
11. **False affordances.** 19 stub preference pages, 3 empty views, 9 empty
    filter submenus, column chooser, thumbnails, tear-off, bookmarks, tools,
    revgraph and TLV all present interactive-looking UI with no effect. Severity:
    medium (perceived parity vs real parity).
12. **Merge-conflict hotspots.** `App`, `handle_action`, `menu_defs`,
    `context_entries`, `table_rows`, `draw_table` and `draw_details_content`
    are shared by nearly every roadmap workstream in one 10k-line file.
    Severity: high for parallel delivery. Recommend extracting modules
    (`actions`, `menu`, `views/*`, `filters`, `dialogs`, `settings`) before
    parallel P0 work, or serialising ownership of the hot functions.
13. **Dead demo code.** `demo_mode()` is constant-false but ~600 lines of demo
    tables/trees and `DEMO_*` constants remain, along with `live_data` which is
    always true and never used. Risk of accidental reactivation or wasted
    maintenance. Severity: low/medium.
14. **No tests in the GUI crate.** `Gui` has only `main.rs` and
    `file_status.rs`; there is no test module. Severity: medium for regression
    safety on P0 work.

---

## 12. Suggested workstream cuts (from the anchors)

1. **Foundation (blocks most others):** extract modules and extend the settings
   store with forward-compatible keys; add keyboard/selection infrastructure.
   Touches `App`, `settings_*`, `draw_table`, `handle_action`.
2. **Command safety:** split stream/file actions, add confirmations, fix the
   pending Edit/Delete misroutes. Touches `handle_action`, `menu_defs`,
   `context_entries`, `apply_context_action`.
3. **Table/view model:** real per-view column definitions, row models, filters,
   sorting, column visibility and persistence. Touches `MainTab::columns`,
   `table_rows`, `draw_table`, `column_*`, `FilterState`.
4. **Daily dialogs:** real Submit, Pending editor, Shelve, Resolve, Diff viewer.
   Touches their dialog functions plus `Job`/`poll`.
5. **Missing surfaces:** Groups/Remotes/Repos/Git refs, RevGraph, TLV, preview,
   bookmarks, tools/HTML, print/export.

---

## 13. Limitations

* Static read only: no binary, GUI, server or test was run; behaviour claims are
  source-derived.
* Server-side command names/semantics were checked only far enough to confirm
  that each live `Job` maps to an existing `user-*` handler; protocol details are
  out of scope.
* Line numbers are for this revision and will drift.
* “Live” means the GUI issues the command; it does not assert the server reply
  or the resulting UX is correct.
* The roadmap itself is static/clean-room; its reference-behaviour claims were
  not re-verified here.
