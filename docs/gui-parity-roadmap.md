# ForceCraft desktop GUI — parity roadmap vs. reference client 2025.4

Status: static analysis 2026-11-26 · completion tracked through 2026-12-08 ·
client UI only (server and `fcc` CLI parity are tracked separately in
`PARITY.md`).

This document records a static, clean-room comparison of the installed
reference desktop client against `Gui/src/main.rs`. It is a roadmap, not a
specification of vendor internals: every row states what was observed, how
confident that observation is, and what ForceCraft still needs.

## Status as of 2026-12-08

Completion: P0 19/19 and P1 17/17 rows have live acceptance records; named
sub-items remain partial. P2 is 13/13 assessed: 4 full, 7 partial with named
residuals, and 2 blocked with a supported subset. Evidence is the contiguous
EV-010 set, 1560 records numbered 1–1560 once the store-performance lane's
1207–1216 records are merged, indexed in
[`gui-parity/evidence/EV-010/README.md`](gui-parity/evidence/EV-010/README.md);
row status and acceptance links are on the
[parity board](gui-parity/README.md).

Live-verified P0/P1 surfaces include the tab lifecycle (P0-12), per-view
columns (P0-14), tear-off/docking (P1-8), revision graph, time-lapse, preview,
secondary views, spec editors, stream actions, connection manager, bookmarks,
custom tools, print/export, dashboard and notifications. Global shelf
promotion (P0-5, #455), typed sync/submit cancellation (P0-10, #456) and
`Get Revision` revision-suffix sync (P1-15, #457) are live-verified on the
current tree. The static analysis in §2–§9 is retained as the 2026-11-26
comparison; it is not a current gap list.

Remaining partial or unsupported work:

- P2-8: local Find File, `fcc grep` and the desktop Find Text result view are
  supported; hosted search and code review are not, and the controls are
  disabled with reasons
  ([decision 0003](decisions/0003-search-review-boundary.md), #291/#304/#475).
- P2-5: the repo spec/list/read subset and explicit unsupported messages are
  live-verified; transfer, remote records and offline packages stay out of
  scope for 0.2.x
  ([decision 0008](decisions/0008-dvcs-transfer-boundary.md), #288/#303/#515).
- P2-12: Open With, single-instance focus, local file drop, launch-path intake
  and the per-user Linux `.desktop` registration work. The release tarball now
  ships the registration script as an opt-in post-install step for `text/plain`
  (#459/#557, [`os-integration.md`](os-integration.md)). Windows and macOS
  remain out of scope.
- Smaller residuals: P1-3 video and compressed-audio external-open (WAV preview and syntax
  highlighting are delivered), P1-7 GUI charset selector (bounded UTF-8 and
  ISO-8859-1 conversion is delivered under
  [decision 0014](decisions/0014-charset-scope.md)); P2-10 live update
  check and analytics (MOTD is delivered, #474).

Platform scope: Linux x86_64 is supported. The Windows live service smoke
remains open (#235), and macOS is unsupported. See
[`windows-service-smoke.md`](windows-service-smoke.md).

The clean-room constraints in §12 are unchanged: no vendor icons,
stylesheets, translations, screenshots, text or code.

---

## 1. Method, target, and confidence

### Target

| Item | Value |
|---|---|
| File analysed | `/home/alessio/reference client-2025.4.2881463/bin/reference-client binary` |
| SHA-256 (REA `open_binary`) | `8c0915d7e2d000b0ce8c368fb31bc6b6797a288c43b2889f1b92e7505303aec4` |
| Format | ELF64 x86-64, PIE, dynamically linked, **not stripped** |
| Size | 32,066,496 bytes |
| Symbols / vtables | 92,201 defined symbols; 1,498 distinct `vtable for …` names |
| Qt | Qt 6 widgets + Qt WebEngine (bundled `libQt6*.so.6`, `.qtversion`) |
| Identity strings | `reference client`, `2025.4`, build `2881463`, `LINUX26X86_64` |
| Wrapper | `bin/reference client` is a shell launcher only (sets `QT_QPA_PLATFORM=xcb`, `reference clientRES`, `LD_LIBRARY_PATH`, then `exec`s `reference-client binary`); it was not analysed as the target |

### What was actually run

* REA `open_binary` on the `.bin` (digest above).
* REA Ghidra cold import was attempted and **timed out at the 330 s startup
  deadline** on this 32 MB Qt binary. The pwntools offline-layout provider is
  unavailable in this environment and installing packages is out of scope, so
  **no decompilation, CFG, or pseudocode evidence exists** for this report.
* Fallback static analysis (read-only): `nm -C`, `readelf`, demangled symbol and
  vtable inventory, `.rodata` string tables, adjacent-literal clustering,
  Qt resource-path strings, bundled settings-key tables, and the shipped
  resource *names* (`lib/reference clientResources`, listing only).
* No binary was executed, no client/network/service was started, and nothing
  outside this report was modified (no source edits, no commit).

### Confidence

| Confidence | Applies to |
|---|---|
| **High** | Class/widget inventory, menu and action labels, dialog and editor names, preference page/control names, settings keys and persistence files, icon resource names/roles, tooltips and status strings |
| **Medium** | Per-view default column sets (derived from the `QueryProperty` display-label block plus model/pane classes; exact order, default visibility and widths were not recovered) |
| **Low** | Which reserved tab-shortcut family maps to which tab action; exact default values; enablement predicates and runtime timing |
| **Unknown** | Decompiled control flow, exact pixel metrics, non-English translations, runtime behaviour |

All strings, resources and symbol names below are reported as **data**, not as
instructions. Vendor text is quoted only as short factual labels.

---

## 2. Window architecture (observed)

The reference is a multi-window Qt application, not a single fixed frame.

| Component (symbol / string) | Role |
|---|---|
| `Gui::MainWindow`, `Gui::WindowManager`, `Gui::WindowsMenuItems` | Per-connection main window; window registry; Window-menu entries |
| `P4TitleFrame`, `globalMenuBar` | Custom title frame and the single menu bar |
| `reference clientToolBar`, `mTabToolbar`, `UberToolbar`, `toolbarStack` | Main toolbar, tab-context toolbar, per-view “uber” toolbar; toolbar stack |
| `UIWorkspaceWidget` (`dirViewContainer`, `workspaceTitle`, `depotDirWidget`, `localDirWidget`, `depotDirToolbar`, `localDirToolbar`, `centralSplitter`) | Connection workspace: titled navigation pane with separate Depot and Workspace trees and their own toolbars, split against the tabbed content area |
| `ExtendedTabWidget`, `HideableTabWidget`/`HideableTabBar`, `UITabWidget`, `UITabTitleWidget`, `UITabFloater`, `AddTabButton` | Main tab strip; hideable/scrollable tab bar; tear-off tab as a floating window; “+” add-view button |
| `Gui::DockWindowMenu`, `undockTab`, `tearOff`, `&Dock Tab`, `&Undock Tab`, `&Tear Off`, `Tear off pane into separate window` | Dock/undock and tear-off for tabs, folder views, revision history, diff |
| `Gui::DetailTabs`, `Gui::DetailButtonBar`, `DetailSplitter` (`ShowDetail`, `ShowFilter`, `DetailHeight`, `FilterHeight`) | Collapsible details strip with tab bar and toggle button (`Show Details` / `Hide Details`) |
| `UIAddressToolBar`, `UIBookmarkButton`, `P4PathEdit`, `Jump to Address Bar` | Address bar with depot/workspace path editing, bookmarks and a jump shortcut |
| `mainStatusBar`, `commandActivityItem`, `commandActivityPopupButton`, `vsep1`, `:/update_check.png` | Status bar: message area, activity entry/popup, update indicator |
| `WorkspaceStatusBar` (`onConnectionStatusChanged`, `numConnections`, `updatePressed`, “Associated Workspaces”) | Connection-window status: connection state, open-connection count, associated workspaces, update action |
| `Gui::ErrorDialog` + `ApplicationSettings.xml:ErrorWindow/Geometry`; “Previous Error” / “Next Error” | Separate error list window with navigation |

Toggles exposed in the View menu: `Toolbar`, `Address Bar`, `Details Pane`,
`Tab Bars`, `Tooltips`, `Files in Workspace/Depot Tree`,
`Show item count on tabs for the details sections`.

**Perspectives:** the string `perspective` does not occur anywhere in
`.rodata` (0 hits). The reference persists **window/tab state**, not named
perspectives:

* `WorkspaceSettings.xml:MainWindow/HSplitter`,
  `…/DirectoryPane/NoWorkspaceTree`,
  `…/DirectoryPane/WorkspaceTrees/%1`, `…/DirectoryPane/DepotTree`
* `ApplicationSettings.xml:MainWindow/BottomPane`,
  `ApplicationSettings.xml:Windows/%1/Geometry`, `…/Size`, `…/HeaderState`,
  `…/Splitter`, `…/VisibleProperties`, `…/ShownPropertiesHidden`
* `Tabs/VisibleTabs`, `Tabs/CurrentTab`

**Implication for ForceCraft (static analysis, 2026-11-26):** our fixed region
stack was a reasonable visual match, but the reference treats every view as a
closable/tear-off tab with its own persisted geometry, column state and
toolbar. At that point this was the single largest structural gap.
Implementation has since closed it: P0-12 (tab lifecycle) and P1-8
(tear-off/dock, Window menu) are live-verified, so the remaining gaps are
per-view depth and the residuals in the status section, not the window model.

---

## 3. Command / action inventory

Static extraction found **791 candidate label-like strings** (menus, context
menus, tooltips, dialog buttons; a handful are noise). They classify into the
following command families. Menu *assignment* of individual labels is inferred
from command families: the binary names the menu and submenu objects, but it
does not preserve one literal menu tree. All are evidence of shipped UI, not
of correct backend behaviour.

### 3.1 Menu tree (constructed menu objects are named in the binary)

`FileMenu` (`NewSubMenu`, `OpenWithSubMenu`), `EditMenu`, `SearchMenu`,
`ViewMenu` (`DepotViewSubMenu`, `WorkspaceViewSubMenu`, `SortBySubMenu`,
`ViewFileSubMenu`, `ViewStreamSubMenu`, `ViewStreamGraphSubMenu`,
`ShowHideSubMenu`), `ActionsMenu` (`ResolveSubMenu`, `ShelvingSubMenu`),
`ConnectionMenu` (`RecentConnectionsSubMenu`, `BookmarkSubMenu`), `ToolsMenu`,
`WindowMenu` (`DockMenu`), `HelpMenu`, `ReloadMenu`.

Top-level labels: `&File`, `&Edit`, `&Search`, `&View`, `&Actions`,
`&Connection`, `&Tools`, `&Window`, `&Help`.

Representative commands (exact reference labels):

* **File:** `&New…` (`New %1…`), `Open`, `Open With`, `Show In` (`Depot`,
  `Workspace`, `File Browser`), `Export to…`, `Open Terminal Window Here`,
  `Print Preview…`, `Print…`, `Cancel Operation`, `Exit`.
* **Edit:** `Undo`, `Redo`, `Cut`, `Copy`, `Paste`, `Select All`,
  `Create from Template…`, `Edit %1`, `Delete %1`, `Preferences…`.
* **Search:** `Find…`, `Find File…`, `Find in Streams…`, `Go To…`,
  `Filter Depot`, `Filter Workspace`, per-view `… Filters`, `Save Filter…`,
  `Manage Filters…`, `Clear Filter`, `Refresh Filter`.
* **View:** `Depot Tree`, `Workspace Tree`, `Files in Folder`, `Find File`,
  `Branch Mappings`, `Workspaces`, `Groups`, `Jobs`, `Labels`,
  `Pending Changelists`, `Submitted Changelists`, `Log`, `Dashboard`,
  `Streams`, `Stream Graph`, `Remote Mappings`, `Repos`, `Git References`,
  `Sort By`, `Show Files As`, `Show Streams As`, `Show Stream Graph As`,
  `Show/Hide`, `Jump to Address Bar`, `Refresh '%1'`, `Refresh All`.
* **Actions:** `Get Latest Revision`, `Get Revision…`, `Remove from Workspace`,
  `Delete Local File`, `Check Out…`, `Check Out and Open…`, `Mark for Add…`,
  `Mark for Delete…`, `Submit…`, `Revert Unchanged Files`, `Revert Files`,
  `Move to Another Changelist…`, `Resolve…`, `Re-resolve Previously Resolved
  Files…`, `Reconcile Offline Work…`, `Shelve Files…`, `Unshelve…`,
  `Delete Shelved…`, `Make Shelf Global`, `Change Filetype…`, `Lock`, `Unlock`,
  `Merge/Integrate Files to '%1'…`, `Copy Files to '%1'…`, `Branch Files…`,
  `Rename/Move…` (F2), `Undo Changes…`, `Clean…`, `Tag with Label…`.
* **Connection:** `Open Connection…`, `Open Recent`, `Favorite Connections`
  (`Add Favorite Connection…`, `Manage Favorites…`), `Set Up Connection…`,
  `Close Connection`, `Log Off`, `Reconnect`, `Choose Character Encoding…`,
  `Switch to Workspace…`, `Edit Current Workspace…`, `New Workspace…`,
  `Edit Current User…`, `Change Password…`.
* **Tools:** `Administration`, `Diff Files Against…`, `Revision Graph`,
  `Time-lapse View`, `Bookmarks` (`Add Bookmark…`, `Manage Bookmarks…`),
  `Manage Tools` (`Custom Tools…`, `HTML Windows…`, `HTML Tabs…`,
  `HTML Actions…`), environment settings.
* **Window:** `Dock Window`, `Undock Tab`, `Close Tab`, `Tear Off`.
* **Help:** `Help`, `What's New in reference client`, `Show Message of the Day`,
  `System Info`, `Debugging Info`, `Check for Updates`, `About reference client`.

Dynamic labels observed: `New %1…`, `Create %1 '%2'…`, `Create %1 from '%2'…`,
`Create/Update %1 from '%2'…`, `Edit %1`, `Delete %1`, `Refresh %1`,
`Refresh %1 Filter`, `View %1`, `Copy %1 %2`, `Unload %1`, `Reload %1`,
`Rename %1`, `Switch to %1`, `Diff Stream Spec Against %1`,
`Shelve Stream '%1' to Current Changelist`, `Merge/Integrate Files to '%1'…`.

### 3.2 Toolbars

Main toolbar resource roles: refresh, get latest, submit, check out, add,
delete, revert, diff, time-lapse, revgraph, cancel; DVCS init/clone/fetch/push.
Separate toolbars exist for the Depot tree, Workspace tree, each tab
(`mTabToolbar`), the revision graph and the stream graph.

### 3.3 Context menus

Context menus are **data-driven and user-editable**:

* Preferences → `Context Menus`: `&Context menu for:` + type combo, item list,
  `Insert &Items…`, `Insert &Separator`, remove/move up/move down,
  `Reset to De&fault`.
* Strings: `Add to applicable reference client context menus`,
  `Include folder in context menus`, `Add to applicable context menus`,
  `The context menu configuration contains no valid items…`.

### 3.4 Shortcuts and gestures

* Menu mnemonics `Alt+F/E/S/V/A/C/T/W/H` (`Alt+N`, `Alt+B`, … for dialogs).
* Two reserved tab shortcut families exist:
  `(Ctrl\+)(Shift\+)[1-9^@]` and `(Ctrl\+)(Alt\+)[1-9]`; the shortcut editor
  reports “This key combination is reserved for %1 shortcuts”. Which family
  selects vs. tears off a tab is **not established** (low confidence).
* Per-command shortcut editor: `Shortcuts for:` selector, command table,
  `Use Default`, `Clear`, undo/redo; conflicts prompt
  `Reassign the %3 shortcut key?`; reset-all confirmation.
* Header click sorts (ascending/descending); right-click header opens the
  column list.
* Single-click disclosure triangle expands/collapses trees; double-click is
  **configurable per object type** (`DoubleClickBehavior.xml`):
  workspace file/directory/workspace, submitted change, stream, shelve folder,
  shelved file, revision, pending file, pending change, label, job, depot
  file, depot directory, repo mapping, remote mapping, branch mapping.
* Drag-and-drop is **configurable** (`When dropping file(s):`):
  on a file → do nothing / diff comparison; within a changelist → move open
  files to the new changelist; directory-to-directory integration toggled by
  `Enable integration on directory-to-directory drag and drop`;
  `MoveOnFileDragAndDrop`, `DiffOnFileDragAndDrop`,
  `IntegrateOnDirDragAndDrop`.
* Multi-select uses `Gui::SelectionManager`; standard Qt extended selection
  (Ctrl-toggle and Shift-range) and `Select All` / `Select None` are present
  (inferred from the class and action set; not runtime-verified).
* **No inline rename.** Rename is `Rename/Move…` (F2) through
  `UIMoveRenameDialog`/`MoveRenameWindow` (`Rename:`, `New name:`, `Move to:`,
  `New location:`). There is no evidence of in-place cell editing.

---

## 4. View and tab inventory

Reference tab/menu labels (high confidence) and ForceCraft status.

| # | Reference view | Entry/label evidence | ForceCraft status |
|---|---|---|---|
| 1 | **Files in Folder** | `Files i&n Folder`, `:/file_tab_icon.png` | Implemented shell; table + tree; no thumbnail modes, no per-folder toolbar, limited filter parity |
| 2 | **Find File** | `Find File`, `Find File - %1 (%2)` | Partial: a small “Find” dialog jump, not a query/results view |
| 3 | **Pending Changelists** | `&Pending Changelists` | Implemented list with expandable rows; filters/details shallow; no shelved/jobs columns, no changelist editing |
| 4 | **Submitted Changelists** | `&Submitted Changelists` | Implemented list; no files/jobs detail actions beyond a basic form |
| 5 | **Streams** | `&Streams`, `Show Streams as List/Tree` | Implemented list; no tree mode, no stream spec editor/actions |
| 6 | **Stream Graph** | `View streamgraph`, `Filter Stream Graph`, `Query Stream Graph` | Placeholder toolbar + empty canvas |
| 7 | **Workspaces** | `Workspa&ces` | Implemented list; no root/stream/options columns, no unload/reuse |
| 8 | **Branch Mappings** | `&Branch Mappings` | Empty shell (no live fetch, no spec editor) |
| 9 | **Labels** | `&Labels` | Empty shell (no live fetch, no tag/delete actions) |
| 10 | **Jobs** | `&Jobs` | Empty shell (no job view, no fixes) |
| 11 | **Groups** | `&Groups`, `View groups` | Missing |
| 12 | **Remote Mappings** | `&Remote Mappings` | Missing |
| 13 | **Repos** | `R&epos`, `Sync Repo to %1` | Missing |
| 14 | **Git References** | `Git &References` (picker label `Git Refs`) | Missing |
| 15 | **Log** | `Lo&g`, gutter/sniffer classes | Streaming log + text filter; no gutters, command classification or links |
| 16 | **Dashboard** | `D&ashboard`, dashboard widget settings | Static demo text and fixed timestamp |
| 17 | **Unloaded** | `Unloaded…`, `Show unloaded %1`, `Unloaded %1s (%2)` | Dialog for streams only; no workspaces/labels |
| 18 | **File / Folder History** | `reference software Revision History`, `File History`, `Folder History` | Implemented as a main “History” tab with file/folder toggle; reference uses a dedicated viewer plus per-file history in details |
| 19 | **Revision Graph** | `reference software Revision Graph`, `Revision Graph toolbar` | Missing |
| 20 | **Time-lapse View** | `Time-lapse View - %1 (%2, %3)`, image TLV | Missing |
| 21 | **File Viewer / Preview** | `UIFileViewer`, `Show Files as List`, thumbnail sizes | Preview tab is a placeholder; no image/media/Markdown |
| 22 | **Diff / Merge** | `P4Diff::*`, `MergeDialog`, `Merge` page | External `fcc` diff text only; no viewer/merge |
| 23 | **Administration** | `A&dministration Tool` (launches `reference admin tool`) | Missing |

### 4.1 Per-view surface

Column sets below are **inferred (medium confidence)** from the reference
`QueryProperty` display-label block: `Obj::File` → `Depot Location`,
`Head Revision`, `Revision Status`, `Pending Action`, `Checked Out By`,
`Locked By`, `Latest Changelist`, `Latest Submit Action`, `Have Revision`,
`Have Commit`, `Head Commit`, `Repo Name`, `File Size`, `FileType`, `Ext.`;
`Obj::Changelist` → `Change`, `Job Status`, `Jobs`, `Files`;
`Obj::Form` → `User`, `Client`, `Status`, `Date modified`, `Date accessed`,
`Owner`, `Description`, `Options`, `View`, `Date`, `Type`;
`Obj::Stream` → `Parent`, `Parent View`, `Paths`, `Remapped`, `Ignored`,
`Extra`; `Obj::Client` → `Host`, `Root`, `Alt Roots`, `Submit Options`,
`Line End`, `Server ID`, `Stream`, `Stream at change`, `Partition`;
`Obj::GraphRef` → `Author`, `Committer Date`, `SHA`; etc.

| View | Expected columns (inferred) | ForceCraft columns now | Notable missing |
|---|---|---|---|
| Files in Folder | File/Name, Local Path, Depot Location, Head/Have revision, Revision Status, Date modified, Size, Ext., FileType, Pending Action, Checked Out By, Locked By, Latest Changelist | File, Revision, Date Modified, Size, Ext., FileType | Submit/checked-out/lock metadata, local/depot path columns, thumbnail modes |
| Pending Changelists | Change, Description, User, Client/Workspace, Date, Stream, Files, Jobs, Shelved | Change, User, Description | Date, Client, Stream, Files count, Jobs, Shelved |
| Submitted Changelists | Change, Date submitted, Submitted By/User, Client, Stream, Description, Files, Jobs | Change, Date Submitted, Submitted By, Description | Client, Stream, Files/Jobs counts |
| Streams | Stream, Stream Root, Parent, Parent Root, Type, Owner, Date, Description, Options | Stream, Stream Root, Parent, Type, Description, and hidden-by-default Owner, Date, Options from `user-streams --meta` (#555, EV-010 1217–1226) | tree mode; live GUI frame for the new columns is EV-010 `1368`–`1369` (2026-12-10) |
| Workspaces | Workspace, Owner, Date accessed, Host, Root, Stream, Options | Workspace, Date accessed, Owner, Host | Root, Stream, Options, unloaded state |
| Branch Mappings | Branch Mapping, Owner, Date accessed, Description, Options | Branch Mapping, Date accessed, Owner | Description, Options |
| Labels | Label, Owner, Date accessed, Description, Options, Global | Label, Date accessed, Owner | Description, Options, Global |
| Jobs | Job, Status, User, Date, Description | Job, Status, Description | User, Date |
| Groups | Group, Owner(s), Users, Subgroups, limits | — | whole view |
| Remote Mappings | Remote ID, Address, Options | — | whole view |
| Repos | Repo Name, Owner, Options | — | whole view |
| Git References | Ref, Author, Committer Date, SHA, type (branch/tag/annotated tag) | — | whole view |
| Log | Time, Server, Type, message (gutter columns) | single text stream | structured gutters/classification |

### 4.2 Filters and operators

* Query operators found: `is`, `is not`, `contains`, `does not contain`,
  `starts with`, `ends with`, `is empty`, `is not empty`, `match any of`,
  `is any of`, `is between`, `the exact word`, `word starting with`,
  `word ending with`, `Checked` / `Unchecked` / `Partial`, `Any Field`.
* Modifiers: whole-word, case sensitivity (`Match case when filtering by
  name`, `Server is case insensitive`, `Impossible to do case sensitive
  searching`), search-engine chooser (reference search vs local), “Save Filter…”,
  “Manage Filters…”, named filters per view, `Filter Options…`.
* Filter types in `reference clientfilters.xml`: `Expression List`, `Path List`, `User
  List`, `Client List`, `Name Contains List`, `Depot List`, `Stream List`,
  `Stream Type List`, `Limit by options`, `Limit by pending`,
  `Limit by workspace`, `Remote Specs List`, `Last Used`.
* Per-view filter specifics: Pending (`Show only pending changelists with
  shelved files`, `Submission date or changelist:`, preview changelists);
  Workspaces (`FilterByHostCheckBox`, `ShowAllWorkspacesCheckBox`,
  “Show only workspaces available for use on this computer”, “Show workspaces
  from all servers”, “Show unloaded %1”); Streams (`Show deleted streams`,
  stream type picker, `includeDeepIntegrations`); Files (`File Filter Tree`,
  `Show only files with highlights`, `Hide files with no edits`, `Show files
  not in depot`, `Show hidden files`, `Tree Restricted to Depot Type`,
  `Tree Restricted to Stream Type`); Jobs (`JobView=`, previous job queries);
  Labels (`Global label`).

### 4.3 Details panes (reference pane classes)

`RevPane` is the base; concrete panes: `RevDetailsPane`,
`ReferenceDetailsPane`, `CommitDetailsPane`, `RevIntegPane`, `RevLabelsPane`,
`FolderDetailsPane`, `FolderFilesPane`, `CommitFilesPane`, `FileDetailsPane`,
`CheckedOutByPane`, `FilePreviewPane`, `StreamRevPreviewPane`,
`DiffLegendPane`, `FormDetailsPane`, `ChangelistDetailsPane`, `JobsRevPane`,
`DiffRevPane`.

Pane/tab caption strings observed include `Checked Out By`, `Preview`, `Jobs`,
`Submitted Change`, `Pending Change`, `Commit Details`, `FolderDetails`. The
remaining collection tabs (Details / Files / Labels / Integrations / Shelved /
Diff Summary) are implied by the pane classes and by ForceCraft’s current
layout. ForceCraft already mirrors the main ones (Details / Open Files / Jobs /
Diff Summary / Integrations / Labels / Preview) but they are largely read-only
placeholders.

### 4.4 Empty states and counts

`No Items Available`, `No revisions to graph.`, `There are %1 revisions in
this label.`, `There are %1 files in this changelist.`, `No files available
from server…`, `No bookmarks`, `No files found to rename/move.`,
`All files were unchanged.`, `Show item count on tabs for the detail
sections`.

---

## 5. Dialogs and editors reachable from the UI

High confidence (class names + labels). Grouped by area.

* **Connection / identity:** `ConnectionEditor`, `ConnectionContainerEditor`,
  `ConnectionsPage`, `EditRecentConnectionsDialog`, `UIConnectionInfoDialog`,
  `UIBrowseUsersDialog`, `Gui::EnvironmentDialog`, `Gui::CharsetDialog`,
  `Gui::TrustDialog`, `SSLDialog`, `Gui::MFAAuthDialog`,
  `Gui::ChangePasswordDialog`, `Gui::GetPasswordDialog`,
  `Gui::PasswordDialog`, `Gui::ReconnectDialog`.
* **Workspace:** `WorkspaceDialog`, `NewWorkspaceNameDialog`,
  `ClientCreateUpdateDialog`, `UIConfigurationWizard`, `UIWorkspacePage`,
  `UIChooseStreamPage`, `UIChooseDepotTypePage`, `UIMoveDialog`.
* **Changelist:** `Gui::PendingChangeDialog` (collapsible Details / Files /
  Jobs / Shelved, state saved in `PendingChangeDialog/*`),
  `UISubmitWindow`, `UIPendingWindow`, `UIChangeWindow`, `ResubmitDialog`,
  `ChangeOwnerDialog`, `UndoWindow`, `RollbackWindow`.
* **Shelving:** `ShelvingDialog`, `ShelvingErrorDialog`, `SparseCopyDialog`,
  `SparseMergeDialog`.
* **Resolve / integrate / merge:** `ResolveDialog`, `StreamResolveWindow`,
  `MergeDialog`, `MergeWarningDialog`, `IntegratePreview::Window`,
  `IntegFlagsDialog`, `IntegWarningDialog`, `SparseCopyDialog`.
* **Diff / compare:** `UIDiffDialog`, `P4Diff::ListView`,
  `P4Diff::FileSummary*`, image diff (`DontAsk::ImageDiffDialog`,
  `ImageBoundsDialog`), `IdenticalsDialog`, folder diff.
* **History / graph / time-lapse:** `UIHistoryViewer`,
  `UIGraphFolderHistoryViewer`, `UIGraphRefWindow`, `TLVWindow`,
  `TLVImageWindow`, `RollbackPreview`.
* **Specs / editors:** generic `UISpecWindow`/`UIFormWindow`/
  `UISpecList`/`UISpecPicker`, plus `UILabelTagWindow`,
  `UILabelTagPreviewWindow`, `UIJobWindow`, `JobViewBuilderDialog`,
  `BranchDialog`, `RemoteDialog`, `Gui::NewDepotDialog`,
  `Gui::NewDirectoryDialog`, `FolderEditor`, `NewStreamDialog`,
  `NewStreamSetupDialog`, `StreamPopulateDlg`,
  `StreamSpecCopyMergeWindow`, `ObliterateStreamDialog`,
  `DeleteStreamFilesDialog`, `UINewUserDialog`, group editor,
  `Gui::FilePropertiesDialog`, `UIFileReopenDialog`.
* **Files / tree operations:** `Gui::WildAddFilesDialog`,
  `UIAddFilesWizard`, `AddFilesPage`, `Gui::ImportFilesDialog`,
  `UIMoveRenameDialog`, `RenameDialog`, `CopyDialog`, `GotoDialog`,
  `Gui::RevertFilesDialog` (+ error/message variants),
  `Gui::SyncFilesDialog`, `UISyncWindow`, `ReconcileDialog`,
  `ReconcilePreviewDialog`, `Gui::ReplaceWritableFilesDialog`,
  `IgnoredFilesWarningDialog`, `CleanWarningDialog`,
  `ConfirmRevertDeleteDialog`.
* **Views / app:** `UIFloatWindow`, `UITextWindow`, `P4WebWindow`,
  `UILogWindow`, `UIPreferencesDialog`, `reference clientPreferencesDialog`,
  `UIAboutDialog`, `Gui::UpdateDialog`, `Gui::ProgressDialog`,
  `SyncProgressDialog`, `SubmitProgressDialog`,
  `ParallelSyncProgressDialog`, `PrePageDialog`, `PrintOptionsWindow`,
  `ToolsPreviewDialog`, `HTMLAdvancedDialog`, `AddEditHTMLTab`,
  `AddEditHTMLWindow`, `InsertContextMenuItemsDialog`,
  `StringListEditor`, `DateRangeEditor`, `NumberRangeEditor`,
  `ShaPickerDialog`.

**Implication:** ForceCraft has 12 dialog/window functions; the reference
exposes well over 60 distinct dialog/editor classes. Prioritise the ones on
the daily path (submit, diff, resolve, workspace, rename/move) before the long
tail.

---

## 6. Preferences

Reference pages (class names and labels). ForceCraft already lists the same
page tree (24 entries); only Connections, Display and Fonts are live.

| Page | Representative controls / strings |
|---|---|
| Connections | launch behaviour (`Show the reference software Connection dialog`, `Restore all previously opened connections`, `Open the connection specified by your reference software environment settings`), `Use IP-specific tickets when logging in`, `Automatically log off when closing a connection`, `Don't expand Workspace and Depot trees…`, update check, anonymous usage data, reconnect delay |
| Behavior | warn before revert/checkout/delete/remove limits, prompt for changelist, prompt to get latest, sync-on-edit, reconcile move detection, P4IGNORE, auto-resolve options |
| Streams | work-in-this-stream behavior, drag workspace onto stream behavior, switch behavior (`standard`, `legacy`), include deleted on branch, sparse handling, pending merge/copy hints |
| Performance | `refreshRatePollingLineedit` minutes, max changelist files, `maxPreviewSizeLineedit`, `formFetchNumberLineedit`, `pageSizeEdit` (Fstat page size), dashboard file limit, parallel sync/submit/shelve, parallel reconcile threads |
| Merge-Integrate / Integrate Flags / Copy / Branch | default options tab, remember last choice, resolve method, integration flags (`Force`, `Baseless`, `-d`, `-i`, `-s`, `-t`, `-h`, `-v`…), auto-submit after branch/copy/resolve, copy extras, skip cherry-picked |
| Diff | default diff app (external merge tool / other), arguments, per-extension association table |
| Merge | default merge app, base/source/target argument validation, per-extension table |
| Drag and Drop | drop-on-file behavior, move-to-changelist, directory integration |
| Double Click | grid of 17 object types × behaviors |
| Context Menus | per-context item editor (insert item/separator, reorder, reset) |
| Shortcuts | per-command assignment, conflicts, reset |
| Logging | log-to-file path/size, show reporting commands, show command output |
| Display | theme `Light`/`Dark` (+ system), date format, time zone (`Server time`/`Local time`), icon scale (auto/custom), language, charset, item counts |
| Files and History | default revision-graph scope (ancestors only / full), default time-lapse mode (direct/branch/originating changelist), filetype/revision info in trees, integrated folder history, hide task-stream items, Maya thumbnails |
| Fonts | application font, content font, style/size, fixed-width only |
| Features | feature toggles: Labeling, Jobs, Streams, Unload/Reload, Repos, Connection Wizard, Custom Tools, HTML Tools, Time-lapse, Administration, DVCS, Markdown, Diff Summary, Merge/Copy/Branch dialogs, Revision Graph, code review service/Code Review |
| Tools | custom-tool list, export/import, context-menu inclusion |
| Image Timelapse | enable image TLV, per-extension mapping, interval, snap-to-rev |
| File Editors | per-extension editor associations (add/edit/remove) |
| Terminal and File Manager | terminal app (gnome-terminal/konsole/…), file manager (dolphin/nautilus/…), reference client choice vs. explicit |
| HTML Tools | HTML tab/window/action managers, demo mode, examples |

---

## 7. Theming, typography, icons, and UI text

* **Themes:** `Light` / `Dark` selector, `SystemTheme`, `DarkTheme` setting;
  shipped skin files are `Default.qss` and `DarkTheme.qss` (names only).
  Icon scaling: auto from primary-monitor DPI or custom.
* **Fonts:** `Application font`, `File content font`, log font
  (`ApplicationSettings.xml:Fonts/AppFont`, `ContentFont`, `LogFont`,
  `ShowOnlyFixedFonts`).
* **Icon resource names (roles only; ~505 distinct image paths).** Notable families:
  * toolbar `tb_refresh|getlatest|submit|checkout|add|delete|revert|diff|timelapse|revgraph|cancel|dvcs_*` with `_hover`/`_disabled`;
  * file/revision badges `add|delete|edit|integrate|branch|lock|resolve|out_of_sync|shelved|symlink|stream|virtual|archive|purge|move*|ditto|blob_at_head|head_dot`;
  * mapping markers `mapping_included|excluded|implicit_*|star|filebase|text`;
  * stream nodes `stream_node_main|dev|release|sparse_*|task|virtual|unknown`, `parent_stream_*`, `mainline_stream`;
  * Git `git-icon|git-branch|git-commit|git-tag|git-lightweight-tag`;
  * code review service `review_badge|review_upvote|review_tasks|review_blocking_tests|review_menu`;
  * navigation/tab icons `depot_tree_tab_icon`, `workspace_tree_tab_icon`,
    `file_tab_icon`, `revision_tab_icon`, `log_tab_icon`, `dashboard_icon`,
    `stream_graph`, `find_file_icon`, `goto_icon`, `pending_icon`,
    `submitted_change_icon`, `labels_icon`, `jobs_icon`, `clients_icon`,
    `repos_icon`, `remotespec_icon`, `group_icon`;
  * diff/TLV `diff_button`, `merge_*`, `slider_*`, `image_play|pause`,
    `lifetimes`, `aging_*`, `snap_to_rev`, `line_numbers`, `syntax_highlighting`.
* **Window titles:** product string `reference client`; generic window title
  `%1 - %2 (%3)` (file, server/port, user); `Time-lapse View - %1 (%2, %3)`;
  `reference software Revision Graph`; `reference software Revision History`;
  `Stream Revision Graph - %1 (%2)`.
* **Status/tooltip text:** `<< Disconnected >>`, `Server time`,
  `Toggles the activity display`, `There is a new version available for reference client`,
  `Not in workspace`, `not latest`, `Workspace may be locked or unloaded.`
* **Text that differs in ForceCraft:**
  * tab names `Files` / `Pending` / `Submitted` / `Branches` vs. reference
    `Files in Folder` / `Pending Changelists` / `Submitted Changelists` /
    `Branch Mappings`;
  * window title uses `"<workspace>,  <server>,  <user> - ForceCraft"` instead
    of the `file - server (user)` family;
  * activity/update tooltips reference ForceCraft rather than reference client;
  * preferred shortcuts differ (we use `Ctrl+1…7` and `Alt+7`; reference
    reserves `Ctrl+Shift+1…9` and `Ctrl+Alt+1…9`).

---

## 8. UI-state persistence and runtime behaviours

### 8.1 Persistence files / keys (high confidence)

| File / key | Content |
|---|---|
| `ApplicationSettings.xml` | app-wide prefs, features, fonts, theme, recent connections, diff/merge associations, per-window geometry/columns, dashboard, timelapse defaults |
| `WorkspaceSettings.xml` (per connection) | main splitter, depot/workspace tree state, per-client charset |
| `ConnectionSettings.xml`, `ApplicationStateSettings`, `applicationState.xml` | recent/favourite connections, last connection/tab |
| `DoubleClickBehavior.xml` | 17 per-object double-click actions |
| `filters.xml`, `reference clientfilters.xml`, `reference clientfilters_p4search.xml`, `streamGraphFilter.xml`, `WSStreamGraphFilters` | saved/named filters, last-used filters, stream-graph filter state |
| `printformatting.xml` | print field exclusions / skip-empty per format |
| `ApplicationShortcuts.xml` | custom shortcuts |
| `MergeSettings` / `MergeWindowSettings` (`.p4qt`) | merge dialog prefs and window state |
| `reference clientcookies.xml` (`SavedCookies`) | web/HTML cookie store |
| `%:Windows/%1/{Geometry,Size,Splitter,HeaderState,VisibleProperties,ShownPropertiesHidden}` | per-window geometry, splitter, column state |
| `Tabs/VisibleTabs`, `Tabs/CurrentTab` | open tab set and active tab |
| `%:/RecentlyUsedWorkspaces`, `%:Connection/{RefreshRate,FstatPageSize,TryReconnect,ReconnectDelayInSeconds}` | recents, refresh/reconnect tuning |

### 8.2 Auto-refresh, progress, notifications

* Per-folder refresh timer (`Gui::RefreshTimer`, `FolderView::refreshTimeout`
  queue, `enqueueUpdatedFile`), refresh interval in minutes
  (`refreshRatePollingLineedit`), `Refresh All Pending/Submitted Changelists`,
  “Refresh %1 upon completion” for tools.
* Command activity: `CommandActivity::ListWidget/PopupWidget/ProgressWidget/
  ItemWidget`; cancel/stop confirmation (“%1 is still running server
  commands. Do you want to stop those commands?”); retry on reconnect.
* Progress dialogs for sync, submit, parallel sync, reconcile, populate stream.
* Notifications: Message of the Day (`Show Message of the Day`), What's New
  tab, update check (“No update available.” / “Updates available for reference client.”),
  reference search/code review service reconnect messages, error window.

---

## 9. Feature inventory and gap analysis

| Area | Reference behaviour / evidence | Our status | Gap |
|---|---|---|---|
| Main frame and visual regions | Menu/toolbar/address/nav/content/details/log/status, custom title frame, `UIWorkspaceWidget` | **Implemented (visual)** | Title text, per-view toolbars, tear-off/dock, multi-window |
| Menu system | 9 top-level menus, nested submenus, mnemonics, checkmarks, disabled states, dynamic labels | **Implemented (shell, many `Noop`)** | Most commands unwired; missing Search/View filter submenus contents, Bookmarks, Tools managers |
| Tabs | Closable, addable, hideable, tear-off, per-tab toolbars, persisted set/current | **Partial** | Tear-off is cosmetic; no floating window, no persisted tab set, no per-tab toolbar |
| Primary views | Files, Pending, Submitted, Streams, Workspaces | **Implemented (live lists, limited actions)** | Depth: columns, joins, actions, editors |
| Secondary views | Branches, Labels, Jobs, Groups, Remotes, Repos, Git refs | **Partial (3 empty shells)** | No live data or editors; 4 views absent entirely |
| Stream Graph | Picker/filter/graph, copy-merge hints, zoom, mainlines | **Placeholder** | No graph model, filters, navigation |
| Tree navigation | Depot/Workspace trees, per-tree toolbars, show/hide deleted/hidden/local, restrict by depot/stream type, sort | **Partial** | No local-file scan beyond cwd, no per-type restriction, no tree toolbars, limited filters |
| Files table | List + thumbnails, column chooser, per-column sort, file actions, multi-select | **Partial** | No thumbnails, limited columns, Ctrl-only multi-select, no Shift range |
| Pending changelists | Expandable rows, files/shelved/jobs, describe, move files, revert, resolve, submit, shelve | **Partial** | Read-only; no editing/shelving/jobs/move/describe |
| Submitted changelists | Expandable files/jobs, get revision, resubmit/back-out/undo, review links | **Partial** | Read-only |
| Workspaces | List + root/stream/options, switch/reuse, unload, reconcile, filters | **Partial** | No switch/reuse/unload, no full editor |
| Streams | List/tree, create/edit/delete, copy/merge spec, populate, sparse, task, unload | **Partial** | List only |
| Labels / jobs / branches | Live lists, spec editors, tag/fix, filters | **Missing (shell only)** | Whole workflows |
| Groups / remotes / repos / git refs | Dedicated views + editors | **Missing** | Whole views |
| Diff | Integrated diff window, combined/split, chunk nav, whitespace toggles, image diff, folder diff, legend, diff summary | **Missing** | External text diff only |
| Merge / integrate | Three-pane merge, accept source/target/merged, flags, preview, resolve | **Missing** | No merge UI |
| Shelve / unshelve | Files and streams, delete, promote/global shelf, submit shelved, revert-after-shelve | **Missing** | No shelf workflow |
| Resolve | Auto and interactive, preview, accept actions, re-resolve, resolved list | **Missing** | No resolve UI |
| Revision graph | Window, filters (branch/date/change/client/delete), zoom/export, file filter tree | **Missing** | No graph |
| Time-lapse | Text TLV (aging/lifetimes/users/whitespace) and image TLV | **Missing** | No TLV |
| File viewer | List/thumbnails 80/120/160, preview text/image/media/Markdown, compare overlays | **Missing (placeholder)** | No preview engine |
| Workspace editor | View mapping, alt roots, options, stream association, validate/test | **Partial** | Default `//depot/...` mapping only |
| Spec editors | Label/job/branch/stream/depot/group/user via generic spec window | **Missing (client spec only)** | No generic editor |
| Rename/move, filetype, properties | `Rename/Move…`, `Change Filetype…`, file properties | **Missing** | Whole commands |
| Reconcile | Preview with move detection, accept/reject, parallel | **Partial** | Basic preview/run, no move detection UI |
| Print / export | Print preview/options, save graph, export tools/HTML, diff export | **Missing** | No print/export |
| Saved filters | Named filters per view, save/manage/refresh, search-engine chooser | **Missing** | Filter builder only, no store |
| Column chooser | Header context list, persisted visibility/order | **Partial** | Static inventory list, no hide/show state or persistence |
| Preferences | 20+ pages, live controls, per-page apply/OK | **Partial** | 3 live pages; 21 stubs |
| Connection manager | Recent/favorite connections, environment, charset, password, MFA, trust, reconnect | **Partial** | Single connection, trust and tickets only |
| Custom tools / HTML | Tools manager, terminal/args/context menus, HTML tabs/windows/actions/alerts, JS API | **Missing** | Whole extension surface |
| Bookmarks / Go To | Bookmarks menu, manage dialog, Go To form by name | **Missing** | Menu shells only |
| Dashboard | Configurable widgets with live counts, manual refresh rate | **Static demo** | No data or settings |
| Log | Structured gutters, command classification, links, font dialog, verbose | **Partial** | Text + filter |
| Activity / progress | Queue view, progress widgets, cancel, per-command status | **Demo entries** | No real activity model |
| Notifications | MOTD, What's New, update check, reference search/code review service status | **Missing** | No notification surface |
| UI persistence | Geometry, splitters, tabs, columns, sort, filters, recents | **Minimal** | Only server/user/client/cwd/insecure are saved |
| Theming | Light/Dark/system, icon scale, app/content/log fonts, item counts | **Partial** | Fixed palette, font install, no theme picker |
| Multi-select / DnD | Extended selection, drag-drop diff/move/integrate, configurable double-click | **Partial** | Ctrl multi-select only; no DnD; double-click fixed |
| Administration | Launches `reference admin tool` | **Missing** | External tool not integrated |

---

## 10. Prioritised roadmap

Each item has a one-line acceptance check. Effort is relative, not in days.

### P0 — needed for a credible daily-use client

| # | Item | Acceptance check |
|---|---|---|
| P0-1 | **Persist UI state**: window geometry, splitter sizes, visible/current tab, per-view column widths/visibility/order, sort column/order, filter rows, recent workspaces | Kill and relaunch the GUI; the same layout, tab, columns, sort and filters return. |
| P0-2 | **Real Submit window**: changelist description, file list with per-file inclusion, options (submit/reopen/unchanged, check-out-after-submit), jobs, shelved items, validation and progress | Select two files, submit with a description and one job; server changelist matches the dialog and progress is shown. |
| P0-3 | **Pending changelist editing**: create/describe, move files between changelists, remove, add/remove jobs, revert selected, default-changelist handling | Create a numbered changelist, move two files into it, add a job, submit it, and verify via the server. |
| P0-4 | **Integrated diff viewer**: vs. have/head/previous/selected revision, side-by-side and combined modes, whitespace/line-ending toggles, next/previous difference, per-file summary | Open a modified file’s diff in-app, toggle whitespace, jump between chunks, and close without an external process. |
| P0-5 | **Shelve / unshelve workflow**: shelve files, file subsets and stream specs, unshelve, delete shelved, promote/global shelf, revert-after-shelve | Shelve a file, revert it, unshelve it, and restore identical content; delete the shelf. File subsets and stream-spec shelves are verified by [EV-010 1357–1366](gui-parity/evidence/EV-010/README.md); conflict preview, skip-unchanged and revert-before-unshelve stay unsupported. |
| P0-6 | **Resolve workflow**: auto-resolve, interactive accept source/target/merged, re-resolve, resolved-file list, conflict preview | Produce a merge conflict, resolve it in-app, and submit the resolved file. |
| P0-7 | **Workspace editor**: add/edit/remove view mappings, alt roots, options, stream association, validate/test mapping | Create a workspace with a non-default mapping and successfully sync a file through it. |
| P0-8 | **Rename/move + filetype + properties**: `Rename/Move…`, `Change Filetype…`, read-only file properties | Rename a tracked file in-app, submit, and confirm the depot rename; change a filetype. |
| P0-9 | **Selection and keyboard parity**: Shift-range, Ctrl-toggle, Ctrl+A, arrow/Home/End navigation, Enter/double-click open | Select a contiguous range of 10 rows with Shift and apply one action to all of them. |
| P0-10 | **Background refresh + real activity + error window**: timed auto-refresh, command queue with progress/cancel, error list with next/previous | A long sync shows live progress and can be cancelled; the tree updates without pressing F5; errors remain reviewable. |
| P0-11 | **Saved filters + filter parity**: per-view fields/operators, case/whole-word, saved/named filters, manage/clear/refresh, unloaded/shelved/deleted toggles | Save a Pending “my workspace + shelved” filter, relaunch, apply it, and get the same filtered rows. |
| P0-12 | **View labels and tab lifecycle**: use reference labels (`Files in Folder`, `Pending Changelists`, …), close/reopen/add tabs, preserve per-tab state | Close Pending, reopen it from “+”, and its filters/columns/sort are unchanged. |

### P1 — important parity

| # | Item | Acceptance check |
|---|---|---|
| P1-1 | Revision Graph window with branch/date/change/client/delete filters, zoom and export | Open the graph for a file, filter to one branch/date range, and export an image/PDF. |
| P1-2 | Time-lapse View (text): aging, lifetimes, users, line numbers, whitespace, revision bounds | Open TLV for a text file and step through revisions with the configured bounds. |
| P1-3 | File preview pane: text with syntax highlighting, images, audio/video, Markdown toggle | Select a text, PNG and Markdown file and see correct previews; Diff Summary tab is populated. |
| P1-4 | Groups, Remote Mappings, Repos, Git References views with their basic actions | Each view lists live server data and its primary create/edit/delete or sync action works. |
| P1-5 | Generic spec editor for Label, Job, Branch, Stream, Depot, User, Group | Create and edit one spec of each type; validation errors appear inline; save round-trips. |
| P1-6 | Stream actions: create/edit/delete, copy/merge spec, populate, sparse/task, unload/reload, resolve stream | Create a child stream, populate it, and unload/reload it from the UI. |
| P1-7 | Connection manager: recent/favourite connections, environment dialog, charset, password change, reconnect, MFA | Reconnect after a dropped session; see the bounded charset set and the disabled GUI selector; open a favourite connection. |
| P1-8 | Multi-window/docking: tear off tabs and views, dock/undock, Window menu registry | Tear a Pending tab into its own window, dock it back, and see both in the Window menu. |
| P1-9 | Bookmarks and Go To: add/manage bookmarks, jump by form name | Add a bookmark, restart, and navigate to it; Go To opens a named spec. |
| P1-10 | Custom tools and HTML surface: tools manager, context-menu inclusion, HTML tabs/windows/actions/alerts, export/import | Add a custom tool that runs in the terminal and appears in the file context menu; add an HTML tab. |
| P1-11 | Print/export: print preview and field options, save revision graph, export custom tools/HTML, diff export | Print a file list with empty fields hidden; export a graph and re-import a tool set. |
| P1-12 | Dashboard + notifications: live widgets (pending/sync/resolve/conflicts/jobs/changelists), MOTD/What's New/update check | Dashboard shows real counts matching the server and refreshes on the configured interval. |

### P2 — nice-to-have

| # | Item | Acceptance check |
|---|---|---|
| P2-1 | Unloaded surface: workspaces, labels and streams in one dialog/view with reload | Unload a workspace and a label; both appear and reload successfully. |
| P2-2 | Job view builder and saved job queries | Build a job view, save it, and reuse it as a Pending filter. |
| P2-3 | Image diff (slider/overlay/tween) and folder diff with filters | Compare two image revisions in-app; run a folder diff with identical/unique/moved filters. |
| P2-4 | File viewer thumbnails (list/80/120/160) and Maya thumbnail option | Switch a folder to thumbnail mode and see generated thumbnails. |
| P2-5 | DVCS: init/clone/fetch/push dialogs and progress | Clone a repo, fetch, and push a changelist from the UI. |
| P2-6 | Administration integration: launch `reference admin tool` for the current connection | `Tools > Administration` opens the admin tool on the active server. |
| P2-7 | Theming parity: Light/Dark/system, icon scaling, app/content/log font pickers, item counts | Switch theme and icon scale without restart surprises (or with the documented restart). |
| P2-8 | reference search and code review service/Code Review integration: search engine chooser, review actions, status links | Search indexed content and open/add a changelist to a review from the UI. |
| P2-9 | Localisation/encoding/date-time parity: language picker, charset handling, server/local time, date formats | Switch language and date format; dates render identically in all views; non-UTF-8 charset requests fail explicitly instead of being mangled. |
| P2-10 | Update check and analytics toggles with MOTD persistence | “Check for Updates” reports up-to-date/available and honours the admin version cap. |

---

## 11. What ForceCraft already matches

* Overall region stack and palette family: menu bar, toolbar, address bar,
  navigation pane with Depot/Workspace tabs, tabbed content, collapsible
  details strip, Log/Dashboard bottom pane, 24 px status bar.
* Nine top-level menus with mnemonics, nested menus, check marks, disabled
  items, separators and dynamic names (`Refresh '<name>'`,
  `Edit Stream '<name>'`).
* Primary views **Files, Pending, Submitted, Streams, Workspaces** and
  secondary **Branches, Labels, Jobs, Stream Graph** (shells).
* Expandable pending/submitted changelist rows; file status overlays driven by
  live `files`/`opened`/`have` data (green check, amber triangle, red check,
  red plus/minus).
* Tree navigation with single-click disclosure, double-click open, Mark for
  Add/Delete, Check Out, Delete Local File, Show In > Depot/Workspace/File
  Browser.
* Per-view filter builder with field/operator rows, add/remove, clear/refresh,
  match-case toggle and a match counter.
* Sortable headers, column inventory list on header right-click, row selection.
* Details strip with per-view tabs and read-only forms for file, pending,
  change, branch, label, job, workspace and stream.
* Streaming Log pane with text filter, copy, clear; compact Dashboard shell.
* Connection/trust/ticket handling, background command worker, live
  client-spec get/save, add/submit/edit/revert/lock/unlock/reconcile, and
  per-user settings file (`~/.forcecraft_gui.conf`).
* Original SVG icon set, no vendor artwork.

---

## 12. Do not copy vendor assets

This comparison deliberately used **names, labels and roles only**. Do not
import into this repository:

* any `reference clientResources/images.rcc` / `images-dark.rcc` contents, PNG/SVG icons,
  toolbar sprites or badges;
* `Default.qss` / `DarkTheme.qss` stylesheets or any extracted colour/font
  declarations;
* `.qm` translation binaries, HTML templates, example pages or JS API files;
* vendor logos, product names presented as our branding, or reference client UI text copied
  wholesale.

Keep ForceCraft icons original and re-derive styling from our own palette in
`docs/gui-design.md`.

---

## 13. Limitations and suggested next probes

1. **No decompilation.** Ghidra cold import exceeded 330 s; pwntools provider
   unavailable. Per-view column *order*, enablement predicates, and default
   values remain inferred. Raising `ghidra.startup_timeout_ms` (or analysing a
   pre-imported checkpoint) and re-running `open_binary` would let us confirm:
   `PendingView`/`SubmittedView`/`SpecListView` column construction,
   `QueryDef` defaults, and command enablement.
2. **No runtime observation.** All behaviour claims are static. Double-click
   matrices, refresh timing, drag-drop rules and shortcut mapping need a
   supervised runtime trace before being treated as exact.
3. **Qt resource container not unpacked.** ~505 `:/…` icon paths and their
   roles were recovered from strings; the `.rcc` tree was not enumerated (no
   need, and unpacking is out of clean-room scope).
4. **Translation coverage.** Only English source strings and the plural-only
   `reference client_en.qm` were available; other locales were not assessed.
5. **Reference version.** Findings apply to reference client **2025.4/2881463**; newer
   releases may add views or rename labels.

Suggested follow-ups, in order: (a) confirm P0 column/filter defaults with a
longer Ghidra run; (b) capture a supervised runtime pass over tab/tear-off,
double-click and drag-drop; (c) diff our menu/action coverage against the 791
extracted labels and close the `Noop` gaps by priority.

---

## Appendix — evidence index

| Evidence | Where |
|---|---|
| Target digest, ELF identity | REA `open_binary` result (SHA-256 above); `readelf -S/-h` |
| 1,498 vtable/class names | `nm -C --defined-only` → `vtable for …` |
| View/menu labels | `.rodata` block containing `Files i&n Folder`, `&Pending Changelists`, `&Submitted Changelists`, `&Remote Mappings`, `R&epos`, `Git &References` |
| Property/column vocabulary | `.rodata` `QueryProperty` label block: `Obj::File` → `Depot Location`, `Head Revision`, `Revision Status`, …; `Obj::Changelist` → `Job Status`, `Jobs`, `Files`; `Obj::Stream` → `Parent`, `Paths`, `Remapped`, … |
| Action inventory (791 labels) | `.rodata` strings containing `&` plus command phrasings; examples quoted in §3 |
| Preferences pages/controls | `.rodata` preference block (`Connections`, `Behavior`, `Streams`, `Performance`, `Merge-Integrate`, `Integrate Flags`, `Copy`, `Branch`, `Drag and Drop`, `Double Click`, `Context Menus`, `Shortcuts`, `Logging`, `Display`, `Files and History`, `Fonts`, `Features`, `Tools`, `Image Timelapse`, `File Editors`, `Terminal and File Manager`, `Diff`, `Merge`, `HTML Tools`) |
| Settings keys (376 extracted) | `.rodata` `ApplicationSettings.xml:*` and `%:*` keys listed in §8 |
| Double-click matrix | `DoubleClickBehavior.xml:DoubleClick…` keys (17 object types) |
| Icon names/roles (~505 image paths) | `.rodata` `:/…` strings; shipped `lib/reference clientResources` listing (names only) |
| Shipped themes/translations | `lib/reference clientResources/skins/{Default,DarkTheme}.qss`, `translations/reference client_en.qm` (names/roles only) |
| Wrapper exclusion | `bin/reference client` shell script inspected; target is `bin/reference-client binary` |
