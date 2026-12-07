# GUI parity — orchestration and ownership

Parent board: [`README.md`](README.md) · Tasks: [`P0.md`](P0.md) ·
[`P1.md`](P1.md) · [`P2.md`](P2.md) · Evidence: [`EVIDENCE.md`](EVIDENCE.md)

This document defines how agents work on the GUI without colliding. It is
normative for any agent spawned for a `docs/gui-parity` task.

Baseline: commit `fe8c38a`, `Gui/src/main.rs` 10,340 lines, SHA-256
`d27504f4126244abfbfc7a9cf0f97178729bb566fedf240c530dcdf26acf513c`.

---

0. **Server-authoritative rule.** Each workstream must keep the server as the sole source of truth. No feature may add a local metadata store for depots/changelists/opens/protections/etc.; all mutations go through client-core commands and are followed by refetch/reconcile. Client-side caches are presentation-only and invalidated after mutations. Known workarounds (resolve local writes, move local copy) remain blockers to remove, not patterns to copy.

### Acceptance hooks (test-only, inert by default)

The GUI exposes environment hooks used by EV-010. They change nothing unless
set, and must never be used as product features:

- `FORCECRAFT_GUI_SCREENSHOT=<path>` captures the rendered frame as PPM;
  `FORCECRAFT_GUI_SCREENSHOT_EXIT=1` closes afterwards;
  `FORCECRAFT_GUI_SCREENSHOT_DELAY=<frames>` controls when to capture.
  `FORCECRAFT_GUI_SCREENSHOT_READY=1` instead captures once the initial load
  and any selection hook have drained; `FORCECRAFT_GUI_READY_FILE=<path>`
  writes a `ready` marker at that point so a driver can wait without guessing
  a frame count. Older binaries ignore the readiness flags and keep the delay.
- `scripts/gui-screenshot.sh` is the repeatable driver for the hooks: it starts
  a disposable loopback server, seeds a workspace, launches one view or a set,
  and writes a PPM or PNG to a caller-selected path or numbered output
  directory. Its prerequisites, smoke test and limitations are documented in
  [`scripts/README.md`](../../scripts/README.md#gui-screenshot-evidence).
- `FORCECRAFT_GUI_SELECT=<depot-or-workspace-path>` selects a path after load.
- `FORCECRAFT_GUI_OPEN=history|revgraph|tlv|diff|preview` opens the matching
  selection-driven view.
- `FORCECRAFT_GUI_FIND=<pattern>` (and optional `FORCECRAFT_GUI_FIND_SCOPE`)
  runs a Find File query for capture.
- `FORCECRAFT_GUI_REVGRAPH_FILTERS=<key=value;…>` overrides the revision
  graph filter fields after the history loads. It accepts raw text (including
  malformed input the settings loader would reject) so the inline validation
  can be captured.
- `FORCECRAFT_GUI_REVGRAPH_EXPORT=<path>` writes the filtered graph to that SVG
  path once the history loads.
- Existing `FORCECRAFT_GUI_TAB`, `_LEFT`, `_DIALOG`, `_MENU`, `_CONTEXT`,
  `_DETAILS`, `_ACTIVITY`, `_PREF_PAGE` open views/dialogs for capture.
- `FORCECRAFT_GUI_LOGIN=1` starts the explicit `user-login` flow instead of
  the initial workspace load, so a capture can show the MFA prompt without a
  prior unauthenticated command. `FORCECRAFT_GUI_MFA_ACTION=submit|cancel|
  wrong-retry` acts on the first MFA prompt; `submit` and the second half of
  `wrong-retry` read the one-time value from `FORCECRAFT_GUI_MFA_CODE`. The
  value is acceptance-only, is never saved to settings and is never logged.
- `FORCECRAFT_GUI_DIALOG=environment` opens the Connection Environment dialog
  for capture.

## 1. Non-negotiables

1. **Exactly three feature workstreams** — A (Shell & state), B (Views & data),
   C (Workflows & dialogs). No fourth stream, no "misc" owner.
2. **Disjoint file ownership.** A file belongs to exactly one workstream. If a
   task needs a change in another stream's file, use a handoff (§6). Do not
   edit it "just this once".
3. **Only the orchestrator runs builds, tests or the app.** Subagents must not
   run `cargo`, `rustc`, `cargo fmt`, `cargo clippy`, `./target/...`, GUI
   binaries, test servers, or parity scripts. They may read files, search, and
   inspect diffs. See §8.
4. **No silent scope expansion.** A subagent implements only the task IDs named
   in its assignment. New work is proposed as a board row, not smuggled in.
5. **No vendor assets or copied UI text.** Names/labels/symbols are evidence
   only. See roadmap §12 and [`EVIDENCE.md`](EVIDENCE.md).
6. **Docs ownership.** Subagents do not edit `docs/gui-parity/*`; they return a
   handoff and the orchestrator updates status, evidence and counts. Roadmap and
   status refreshes are batched: the orchestrator refreshes them in a separate
   docs-only PR after every 10 completed jobs (issues closed as fixed) and
   before the next batch is claimed, or before a release if one is near. A
   subagent that finds a stale roadmap claim reports it in its handoff; it does
   not correct the roadmap itself.
7. **One integration lane.** The orchestrator integrates one workstream at a
   time (A → B → C or a dependency-driven order). Agents may work in parallel,
   but only one handoff is merged/built at a time.

---

## 2. Modularisation prerequisite — split `Gui/src/main.rs` before feature work

`main.rs` currently holds every region, dialog and data parser in one file.
Parallel agents editing it would conflict constantly. Phase 0 is a
**behaviour-preserving** move, owned by the orchestrator (a single refactor
agent may execute it), with **no feature work running concurrently**.

### Target layout

```
Gui/src/
  main.rs                 entry point, module declarations, eframe run      [A]
  app.rs                  App struct, App::new, update loop, window title     [A]
  model.rs                shared IDs/types: Job, MainTab, LeftTab,
                          BottomTab, Action/CommandId, Column, row keys       [A]
  theme.rs                palette tokens, fonts, icon sizing, configure_style [A]
  widgets.rs              menu popup painter, table header, buttons,
                          checkbox, disclosure, truncate/measure helpers      [A]
  state/
    settings.rs           settings schema, load/save, migration, recents      [A]
    tabs.rs               open tabs, current tab, lifecycle, per-tab state    [A]
    selection.rs          selection model + range/anchor operations           [A]
    activity.rs           job queue, progress, cancellation, activity entries [A]
    errors.rs             error list model + Error window                     [A]
    windows.rs            torn-off window registry                            [A]
    bookmarks.rs          bookmarks + Go To history                           [A]
    notifications.rs      MOTD/What's New/update model                        [A]
    locale.rs             date/time/language/charset service                  [A]
    updates.rs            update check + analytics policy                     [A]
  shell/
    menu.rs               menu model + menu bar + action registry             [A]
    actions.rs            dispatch, enablement predicates, coverage report    [A]
    toolbar.rs            main toolbar                                        [A]
    address.rs            address bar + bookmarks + Go To entry               [A]
    status.rs             status bar, notification badge                      [A]
    tabs_ui.rs            tab strip, add-view menu, tear-off affordance       [A]
    input.rs              keyboard routing, shortcuts, focus rules            [A]
    refresh.rs            refresh timers/coalescing                          [A]
    os_integration.rs     Open With, associations, single instance            [A]
    dnd.rs                drag-and-drop routing                              [C]
  views/
    table.rs              table shell, headers, sort, selection integration   [B]
    files.rs              Files view + columns + rows                        [B]
    pending.rs            Pending view                                        [B]
    submitted.rs          Submitted view                                      [B]
    history.rs            History/File History view                           [B]
    workspaces.rs         Workspaces view                                     [B]
    streams.rs            Streams view                                        [B]
    secondary.rs          Branches/Labels/Jobs/Groups/Remotes/Repos/GitRefs   [B]
    stream_graph.rs       Stream Graph model + render                         [B]
    filters.rs            predicates, operators, saved/named filters          [B]
    details.rs            details strip + forms + Diff Summary shell          [B]
    preview.rs            text/image/media/Markdown preview                    [B]
    dashboard.rs          dashboard widgets                                   [B]
    nav_tree.rs           depot/workspace trees, local scan, toolbars         [B]
    revgraph.rs           revision graph                                      [B]
    timelapse.rs          time-lapse view                                     [B]
    search.rs             Find/Search results                                 [B]
    thumbnails.rs         thumbnail modes                                     [B]
    image_diff.rs         image diff renderer                                 [C]
  data/
    commands.rs           command invocation/args and refresh queries          [B]
    parsers.rs            typed parsing of fcc output                         [B]
  workflows/
    changelist.rs         create/describe/move/jobs/revert                    [C]
    submit.rs             Submit window                                       [C]
    shelve.rs             shelve/unshelve/delete/promote                      [C]
    resolve.rs            resolve preview and accept actions                  [C]
    diff.rs               text diff, folder diff, export                      [C]
    specs.rs              workspace + generic spec editors                    [C]
    streams.rs            stream actions                                      [C]
    connection.rs         profiles/recents/favourites/reconnect/charset/MFA   [C]
    rename.rs             rename/move/filetype/properties                     [C]
    unloaded.rs           unified unloaded surface                            [C]
    jobview.rs            job view builder                                    [C]
    custom_tools.rs       tools + HTML host                                   [C]
    print_export.rs       print/export                                        [C]
    dvcs.rs               init/clone/fetch/push                               [C]
    admin.rs              administration launch                                [C]
    code_review.rs              reference search/code review service                                      [C]
    preferences.rs        Preferences dialog + pages                          [C]
    help.rs               System/Debugging Info, What's New                   [A]
  file_status.rs          status overlay (existing)                          [B]
```

`Gui/Cargo.toml` and `assets/` are **orchestrator-owned**; agents request
dependency/icon changes. `docs/gui-parity/**` is orchestrator-owned.

### 2.1 Shared hotspots that force the split

These functions are touched by every workstream and are the reason feature work
cannot start in the 10k-line file. EV-011 counts 63 `Action` variants, 12
dialogs and 10 main views in this file, with 5 persisted keys and no general
keyboard handler; all of those surfaces collide in the hotspots below. They must
be moved by the Phase 0 refactor, not edited concurrently.

| Hotspot | Baseline anchor | Why it blocks parallelism | Moves to |
|---|---|---|---|
| `App` + `App::new` | 1407–1765 | Every feature adds fields/state; three streams would edit one struct | `app.rs` + per-stream substructs composed by A |
| `handle_action` + `apply_context_action` | 2222–2411, 7595–7680 | All commands and context menus dispatch here; highest conflict rate | `shell/actions.rs` |
| `menu_defs` + `menu_bar` + popup painting | 2417–3003, 776–1192 | Menu entries for every feature; A/B/C all add rows | `shell/menu.rs`, `widgets.rs` |
| `context_entries` | 7327–7593 | Per-object menus for files, pending, streams, tabs, headers | `shell/menu.rs`, `shell/actions.rs` |
| `table_rows` + `sorted_rows` | 5395–5505 | Every view's data shape and sorting | `views/*`, `data/parsers.rs` |
| `draw_table` | 4850–5135 | Selection, columns, context menus and row rendering intersect | `views/table.rs` |
| `draw_details_content` + `draw_*_details` | 6017–6850 | Details panes for every workflow | `views/details.rs` |
| Dialog block | 7930–9224 | Twelve dialogs with different owners | `workflows/*` |

### 2.2 Merge order for the refactor

One refactor agent, no feature branches open, orchestrator builds and smokes at
every step. Merge order is dependency-driven, not alphabetical:

1. **Leaf utilities** — palette/theme, fonts, icon helpers, widget painters.
2. **Shared model/IDs** — `Job`, `MainTab`, `Action/CommandId`, `Column`, row
   keys. No behaviour change; this is the stable vocabulary.
3. **Data/views** — parsers, row models, table/filter/details/nav-tree modules.
4. **Shell** — menu, action dispatch, context menus, tabs, address/status,
   input. This is the hotspot step; expect the largest mechanical diff.
5. **Dialogs/workflows** — move each dialog into its owning `workflows/*` file,
   preserving function bodies.
6. **App assembly** — `app.rs`, `update`, `main`, module wiring, remove dead
   demo code only if the orchestrator explicitly approves it.

Do not reorder steps 2–4: later steps import earlier types. If a later step
needs a new shared type, add it in step 2 and rebuild before continuing.

### Phase 0 completion gate

- [ ] `cargo build -p forcecraft-gui` clean, no new warnings.
- [ ] Supervised smoke: window opens, all tabs render, no panic on a saved
      connection profile.
- [ ] Behaviour diff review: no intentional UI change; only moves/visibility.
- [ ] New module boundaries match the ownership table in §3.
- [ ] Orchestrator records the new baseline commit/hash in `EVIDENCE.md`.

After this gate, run the **P0-0 safety gate** (Phase 0.5 in §5). Do not start
P0-1..14 until both gates pass; P0-0.3 and P0-0.5 are hard dependencies of P0-1
and P0-11 respectively.

---

## 3. Workstreams and file ownership

### Workstream A — Shell & state

**Charter:** the application shell that every view depends on. Window and tab
lifecycle, persistence, menus/action routing, selection and keyboard, activity/
refresh/errors, notifications, theming, locale pipeline, help/OS integration.

**Owns (exclusive):**

| Area | Files |
|---|---|
| Entry/assembly | `Gui/src/main.rs`, `Gui/src/app.rs` |
| Shared types/surface | `Gui/src/model.rs`, `Gui/src/widgets.rs` |
| Theme | `Gui/src/theme.rs` |
| State | `Gui/src/state/settings.rs`, `tabs.rs`, `selection.rs`, `activity.rs`, `errors.rs`, `windows.rs`, `bookmarks.rs`, `notifications.rs`, `locale.rs`, `updates.rs` |
| Shell UI | `Gui/src/shell/menu.rs`, `actions.rs`, `toolbar.rs`, `address.rs`, `status.rs`, `tabs_ui.rs`, `input.rs`, `refresh.rs`, `os_integration.rs` |
| Help | `Gui/src/workflows/help.rs` |

**Owns tasks:** P0-0.1, P0-0.2, P0-0.3, P0-1, P0-9, P0-10, P0-12, P0-13,
P1-8, P1-9, P1-17, P2-7, P2-9, P2-10, P2-11, P2-12.

### Workstream B — Views & data

**Charter:** everything that turns client data into visible lists, trees,
details and graphs, plus the parsers and view models behind them. Includes
filters, columns, sorting, previews and per-view refresh queries.

**Owns (exclusive):**

| Area | Files |
|---|---|
| Views | `Gui/src/views/table.rs`, `files.rs`, `pending.rs`, `submitted.rs`, `history.rs`, `workspaces.rs`, `streams.rs`, `secondary.rs`, `stream_graph.rs`, `filters.rs`, `details.rs`, `preview.rs`, `dashboard.rs`, `nav_tree.rs`, `revgraph.rs`, `timelapse.rs`, `search.rs`, `thumbnails.rs` |
| Data | `Gui/src/data/commands.rs`, `parsers.rs` |
| Overlay | `Gui/src/file_status.rs` |

**Owns tasks:** P0-0.5, P0-11, P0-14, P1-1, P1-2, P1-3, P1-4, P1-12, P1-13, P1-14,
P1-15, P1-16, P2-4.

### Workstream C — Workflows & dialogs

**Charter:** write/mutating workflows and the dialogs/editors that drive them.
Submit, changelists, shelve, resolve, diff interaction, spec/workspace editors,
connection manager, rename/move, unloaded, tools/HTML, print/export, DVCS,
administration, code review service and the preference pages that alter behaviour.

**Owns (exclusive):**

| Area | Files |
|---|---|
| Workflows | `Gui/src/workflows/changelist.rs`, `submit.rs`, `shelve.rs`, `resolve.rs`, `diff.rs`, `specs.rs`, `streams.rs`, `connection.rs`, `rename.rs`, `unloaded.rs`, `jobview.rs`, `custom_tools.rs`, `print_export.rs`, `dvcs.rs`, `admin.rs`, `code_review.rs`, `preferences.rs` |
| Panes | `Gui/src/views/image_diff.rs` (renderer), `Gui/src/shell/dnd.rs` (routing) |

**Owns tasks:** P0-0.4, P0-2, P0-3, P0-4, P0-5, P0-6, P0-7, P0-8, P1-5, P1-6, P1-7,
P1-10, P1-11, P2-1, P2-2, P2-3, P2-5, P2-6, P2-8, P2-13.

### Shared-surface protocol

`model.rs`, `widgets.rs`, `app.rs` and `theme.rs` are A-owned because they are
touched by everything. B and C must not edit them. Instead:

- **Add a view or action ID:** request it in the handoff with the exact variant,
  label, icon and enablement predicate. A adds it in one batch.
- **Add an App field:** model it as a substruct in the requesting stream's file
  (e.g. `SubmitState` in `workflows/submit.rs`) and ask A to compose it into
  `App` with one field. Do not add ad-hoc fields directly.
- **Change a widget:** request a new function/parameter in `widgets.rs`; do not
  copy-paste a second painter into a view.
- **Theme colour:** never hard-code a colour in a view; request a token in
  `theme.rs`.

A batches shared-surface requests once per integration cycle to avoid churn.

---

## 4. Ownership map of the current `Gui/src/main.rs`

Line ranges are from the baseline commit and are **historical after Phase 0**.
They are a migration map, not permission to edit outside the owning files.
"Anchor" names are the stable reference.

| Baseline lines | Contents / anchor functions | Owner | Future file |
|---|---|---|---|
| 1–83 | imports, palette consts, depot types, demo consts | A | `theme.rs` / `model.rs` |
| 84–223 | `Job`, `MainTab` core/labels/icons/widths/row height | A | `model.rs` |
| 224–329 | `MainTab::columns`, `Column`, `tab_shortcut`, `history_file_columns` | B | `views/*` |
| 330–482 | `LeftTab`, `BottomTab`, `Action`, `UiEvent`, `ChannelUi`, row structs | A (IDs/enums), B (row structs) | `model.rs`, `data/parsers.rs` |
| 483–525 | `settings_path`, `load_settings`, `save_settings` | A | `state/settings.rs` |
| 526–619 | `icon_image`, `banner_image` | A | `theme.rs` |
| 620–645 | `paint_status_overlay` | B | `file_status.rs` |
| 646–659 | `trust_server` | C | `workflows/connection.rs` |
| 660–775 | `parse_file_entry`, `parse_have_entry`, `parse_change_entry`, `parse_workspace_entry`, `parse_stream_entry` | B | `data/parsers.rs` |
| 776–1192 | `MenuNode` + menu measurement/painting | A | `shell/menu.rs`, `widgets.rs` |
| 1193–1406 | `Cell`, `TableRow`, `TreeNode`, `TreeSelection`, `FilterRow`, `FilterState` | B | `views/*`, `views/filters.rs` |
| 1407–1766 | `App` struct + `App::new` | A | `app.rs` |
| 1767–1798 | `demo_mode` helpers + `config` | C (`config`), A (demo) | `workflows/connection.rs` |
| 1800–1941 | `persist_settings`, `start`, `start_with`, status strings | A | `state/activity.rs` |
| 1942–2221 | `push`, `poll`, `refresh_active`, `begin_initial_load`, selection/path helpers | A (shell), B (query list) | `shell/refresh.rs`, `state/selection.rs` |
| 2222–2416 | `handle_action` | A | `shell/actions.rs` |
| 2417–3003 | `menu_defs`, connection/window title, `menu_bar`, `draw_main_menu` | A | `shell/menu.rs` |
| 3004–3352 | `toolbar`, `address_bar`, `status_bar` | A | `shell/*` |
| 3353–3772 | `navigation_panel`, nav tabs, workspace combo, `draw_tree`, `open_external`, tree selection | B (`open_external` → P2-12, A) | `views/nav_tree.rs`, `shell/os_integration.rs` |
| 3773–4062 | `right_panel`, `draw_tab_strip` | A | `shell/tabs_ui.rs` |
| 4063–4310 | `draw_active_view`, `draw_stream_graph` | B | `views/*`, `views/stream_graph.rs` |
| 4310–4850 | filter bar, job fields, condition rows, combo, summary/count | B | `views/filters.rs` |
| 4850–5540 | `draw_table`, columns/inventory/widths/header, sort, rows, selection hooks | B | `views/table.rs` |
| 5541–5866 | file status, pending rows, history rows, demo rows | B | `views/*` |
| 5867–6850 | details strip/content + all detail forms + diff summary | B | `views/details.rs` |
| 6851–7188 | `bottom_panel`, splitter, log body, dashboard | B | `views/dashboard.rs` (log body may stay B) |
| 7189–7276 | `draw_activity_popup` | A | `state/activity.rs` |
| 7277–7726 | context menu render + entries + context actions | A (surface), C (commands) | `shell/menu.rs`, `shell/actions.rs` |
| 7727–7929 | nav popup, combo popups | A | `shell/*` |
| 7930–8066 | `connection_dialog` | C | `workflows/connection.rs` |
| 8067–8417 | `preferences_dialog` + Connections/Display/Fonts pages | C | `workflows/preferences.rs` |
| 8418–8448 | `search_dialog` | B | `views/search.rs` |
| 8449–8493 | `add_files_dialog` | C | `workflows/changelist.rs` |
| 8494–8613 | `submit_dialog`, `reconcile_dialog`, `client_spec_dialog` | C | `workflows/*` |
| 8614–8678 | `about_dialog` | A | `workflows/help.rs` |
| 8679–9204 | `new_workspace_dialog`, `new_change_dialog`, `unloaded_dialog` | C | `workflows/*` |
| 9205–9226 | `log_filter_dialog` | B | `views/details.rs` |
| 9227–9346 | `eframe::App::update` | A | `app.rs` |
| 9348–9432 | `main`, `initial_tab`, `bold_family`, `install_fonts` | A | `main.rs`, `theme.rs` |
| 9433–9520 | `configure_style`, `ctx`, `dialog_frame` | A | `theme.rs`, `widgets.rs` |
| 9521–9666 | table header, disclosure, buttons, checkbox, extension, file icon, `display_date` | A (`display_date` → locale) / B (icons) | `widgets.rs`, `state/locale.rs` |
| 9667–9716 | `fields_for`, `operators_for` | B | `views/filters.rs` |
| 9717–10340 | tree node constructors, demo/live trees, local scan, flatten/selection | B | `views/nav_tree.rs` |
| `Gui/src/file_status.rs` | overlay model | B | unchanged |

Rules for the map:

- A function that mixes ownership is split during Phase 0, not edited from two
  streams. If that is not possible, the orchestrator assigns the whole function
  to the stream that owns most of it and the other stream requests a change.
- Line numbers drift immediately after the first edit; always search by anchor
  name, not by line.
- Never move a function to another file as part of a feature task; moves belong
  to Phase 0 or an orchestrator-approved refactor.

---

## 5. Sequencing

### Top recommendation

**Run Phase 0 (module split), then the P0-0 safety gate, then land P0-1 + P0-14
in parallel, followed by P0-13, then the write path P0-3 → P0-2 → P0-4.** P0-1
gives every later view a persistent home; P0-14 gives every list real data;
P0-13 makes new handlers reachable; P0-0 removes the destructive misroutes and
the filter facade before any new workflow lands; the write path then has a
model, a submit surface and a diff view. P0-9 runs in A alongside P0-1 because
selection is needed by P0-8 and bulk actions.

### Phase plan

| Phase | A (Shell & state) | B (Views & data) | C (Workflows & dialogs) | Gate |
|---|---|---|---|---|
| 0 | Orchestrator: module split only | — | — | Build + smoke + ownership map confirmed |
| 0.5 | P0-0.1, P0-0.2, P0-0.3 | P0-0.5 | P0-0.4 | All five safety fixes Done; no destructive misroute; filter UI honest; store preserves keys |
| 1 | P0-1, P0-9, P0-12 | P0-14 | P0-7 | Persistence round-trip; live metadata; non-default mapping syncs |
| 2 | P0-13, P0-10 | P0-11, P1-16 | P0-3, then P0-2 | Filters actually filter; submit matches server; queue/progress works |
| 3 | P1-8, P1-17 | P1-13, P1-14, P1-15 | P0-4, P0-5, P0-6, P0-8 | Daily write/read loop complete |
| 4 | P2-7, P2-9, P2-10, P2-11, P2-12 | P1-1, P1-2, P1-3, P1-4, P1-12, P2-4 | P1-5, P1-6, P1-7, P1-10, P1-11 | Important parity surfaces |
| 5 | P1-9 | (remaining B) | P2-1, P2-2, P2-3, P2-5, P2-6, P2-8, P2-13 | Nice-to-have |

Parallelism rules:

- Phase 0.5 is parallel-safe by construction: A owns .1/.2/.3, B owns .5, C
  owns .4, and the five files are disjoint. The gate closes only when all five
  are integrated.
- A and B can always run in parallel in Phase 1.
- C's P0-3 depends on B's P0-14; do not start C's submit work before the
  pending model lands.
- P0-4 (C) blocks P0-6 and P1-3; schedule diff before resolve/preview.
- P1-5 (C) blocks P1-6 and P2-1.
- P0-1 (A) blocks P0-11/P0-12 persistence claims and P1-7/P1-9/P2-7/P2-9.
- A shared-surface batch runs at the start of each phase, not mid-phase.

---

## 6. Handoff format

Every subagent returns exactly one packet. No prose-only "done" messages.

```text
HANDOFF
Task:            P0-3 (and any split IDs)
Workstream:      C
Status:          ready-for-integration | blocked | needs-decision
Files touched:   Gui/src/workflows/changelist.rs, Gui/src/views/pending.rs
Files NOT touched: (confirm no out-of-stream edits)
Public surface:  new/changed functions, types, Action/Command IDs requested
Behaviour:       1-4 bullets, user-visible outcome
Acceptance:      exact steps to reproduce the task acceptance check
Build requested: yes/no  (orchestrator runs it; I did not run cargo)
Evidence:        EV ids or paths/screens expected; unresolved unknowns
Dependencies:    met/unmet; blockers
Risks:           data loss, migration, concurrency, perf
Diff summary:    `git diff --stat` output only (no build logs)
```

Handoff rules:

- A `blocked` packet must name the exact missing decision/file and the minimal
  unblock action.
- A `needs-decision` packet must offer 2 options with a recommendation.
- Do not attach generated binaries, screenshots with secrets, or vendor
  material. Reference paths instead.
- The orchestrator may reject a handoff that touches unowned files, even if it
  builds.

---

## 7. Integration checklist (orchestrator)

For each handoff, in order:

- [ ] Task ID and workstream match an approved board row.
- [ ] `git diff --name-only` is a subset of the workstream's owned files, plus
      explicitly approved shared-surface changes.
- [ ] No edits under `assets/`, `Gui/Cargo.toml`, `docs/gui-parity/` or other
      streams' files without a recorded approval.
- [ ] No vendor icons/styles/translations/HTML copied; no wholesale vendor text.
- [ ] No credentials, tickets, tokens or personal paths added to source/logs.
- [ ] Public-surface changes are documented in the handoff and reflected in
      `model.rs` by A.
- [ ] Orchestrator runs the build/check (see §8) and reviews warnings.
- [ ] Supervised acceptance check for the task passes; capture evidence.
- [ ] `EVIDENCE.md` gets a dated row; task file DoD boxes checked; board status
      and §2 counts updated.
- [ ] If the handoff changed behaviour beyond the task, split out a new row
      instead of hiding it in the same task.
- [ ] Only then is the next handoff integrated.

If integration fails: leave the task `In progress`, append the failure and the
build log path to `EVIDENCE.md`, and return a focused fix request to the same
workstream. Do not let a second stream "quickly fix" another stream's file.

---

## 8. Build, test and run policy

### Only the orchestrator may run

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cd /path/to/ForceCraft
cargo check -p forcecraft-gui
cargo build -p forcecraft-gui
cargo test -p forcecraft-gui        # when tests exist
cargo fmt --check                   # if the component is installed
```

The orchestrator may also launch the GUI for a **supervised acceptance run**,
against a disposable workspace and a test server, never against a production
server. It may run the existing parity scripts as a regression gate.

### Subagents must not run

- `cargo`, `rustc`, `rustfmt`, `clippy`, `cargo run`, or any build script;
- `./target/**/forcecraft-gui` or any GUI binary;
- `scripts/parity*.sh`, server binaries, or test servers;
- package installs or network fetches for the build;
- `git commit`, `git push`, `git checkout` of shared branches.

Subagents may use read-only inspection (`rg`, `sed -n`, `git diff`, `git log`,
`git show`) and may propose patches. If a change cannot be validated without a
build, say so in the handoff; the orchestrator validates it.

### Why

- A build touches `target/` and can race with another agent's build or run.
- GUI/server launches mutate real client state and can connect to the wrong
  server; only a supervised run has a disposable environment.
- Keeping compilation with one owner makes failures attributable and prevents
  "it compiles on my machine" handoffs.

### Failure ownership

- Compile error in a stream's file → that stream fixes it.
- Compile error caused by a shared-surface mismatch → A fixes the surface and
  the requesting stream adjusts the call, in one coordinated handoff.
- Acceptance failure with correct code → the task stays `In progress`; the
  orchestrator records the exact failing step and environment.

---

## 9. Integration order and conflict handling

1. Integrate A first when the phase changes persistence, tabs or dispatch;
   otherwise integrate the stream that unblocks the most dependents.
2. Rebase/refresh the working tree before applying a handoff; never merge two
   unverified handoffs at once.
3. On conflict: stop, return both packets to their owners, and let the
   orchestrator resolve only mechanical conflicts. Semantic conflicts are
   decided by the board owner.
4. After integration, re-run the current phase gate before starting the next
   handoff.
5. Record the integration order and commit (if any) in `EVIDENCE.md`.

---

## 10. Definition of "integrated"

A task is integrated only when all of the following are true:

- [ ] Code is merged into the working tree and touches only owned files.
- [ ] Orchestrator build/check is clean (or warnings are explicitly accepted).
- [ ] Acceptance check has a dated evidence row with the environment and
      command/step used.
- [ ] Task file: status, owner, DoD boxes and any follow-ups are updated.
- [ ] Master board: status, evidence and §2 counts are updated.
- [ ] No regression in previously accepted tasks in the same phase gate.
