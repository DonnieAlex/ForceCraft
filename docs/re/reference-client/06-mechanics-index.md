# Mechanics index

One line per mechanic: statement → function/address → evidence ID → roadmap
link. Addresses are Ghidra virtual addresses; evidence IDs are REA
`procedure_pseudo_code` parents in this session (full list in
`00-method-and-evidence.md`).

## Shell and layout

| Mechanics | Function / address | Evidence | Roadmap |
|---|---|---|---|
| The real connection window is `UIWorkspace2`; `Gui::MainWindow` is a thin base | `UIWorkspace2::buildUI` `0x9c1400`; `Gui::MainWindow::MainWindow` `0x7554c0` | `ev_744ebcc3…`, `ev_e631a910…` | P0-12, §2 |
| Window composition: toolbar → address bar → status bar → horizontal `centralSplitter` (nav+content / bottom tabs) → rule | `0x9c1400` | `ev_744ebcc3…` | §2 |
| Main window state restored from `MainWindowState`; vertical splitter from `MainWindowVSplitter`; horizontal from `MainWindow/HSplitter` | `0x9c1400`, `0x9c7140` | `ev_744ebcc3…`, `ev_ca78cb26…` | P0-1 |
| `ShowTabBars` toggles all three tab bars at construction | `0x9c1400` | `ev_744ebcc3…` | P0-12 |
| Nav pane is a horizontal splitter whose left child is a two-page tab widget (Depot/Workspace) with a title-widget tab strip | `UIWorkspaceWidget::UIWorkspaceWidget` `0x9c9c30` | `ev_a760264b…` | P0-12 |
| Each nav tree has its own `UIWorkspaceToolbar`; tree headers hidden; view options drive sorting/filtering | `0x9c9c30` | `ev_a760264b…` | P0-12 |
| Nav tab order/current persisted as a `TabState` at `MainWindow/DirectoryPane`; default Depot then Workspace | `0x9c9c30`; `Prefs::RestoreTabState` | `ev_a760264b…` | P0-1 |
| Garbage-collect timer on the nav widget; status-bar messages forwarded from both trees | `0x9c9c30` | `ev_a760264b…` | P0-10 |
| Window registry keyed by `HashKey`; dialogs auto-unregister; geometry keyed by object name/class | `Gui::WindowManager::registerWindow` `0x74ce20`; `checkSavedGeometry` `0x74b3d0` | `ev_2318a02f…`, `ev_d43eecba…` | P1-8 |
| Geometry path is `%:Windows/<key>/Geometry`; restore only if a stored value exists | `0x74b3d0` | `ev_d43eecba…` | P0-1 |

## Tabs, tear-off, docking

| Mechanics | Function / address | Evidence | Roadmap |
|---|---|---|---|
| Tab widget has a corner widget with `mToolbarArea` and an add-tab button stack | `ExtendedTabWidget::ExtendedTabWidget` `0xe350d0` | `ev_e1639470…` | P0-12 |
| Exactly one per-tab toolbar visible at a time; swapped by current page | `ExtendedTabWidget::updateToolbar` `0xe348e0` | `ev_91798b16…` | P0-12 |
| Content tab widget: close buttons on, elide right, not movable, scroll buttons off (constructed with false) | `UITabWidget::UITabWidget` `0xd5e8a0` | `ev_8cf1d290…` | P0-12 |
| Page factory: 2 FileViewer, 3 History, 4 FindFile, 0x0d Log, 0x0e Dashboard, 0x0f Streams, 0x15 StreamGraph, 0x16 HTML, 0x17 GraphRef, default UISpecList | `UITabWidget::addPage` `0xd5eaf0` | `ev_e8f0c7a8…` | P0-12, P1-4 |
| Pages keyed by `ShowPage`; re-adding an already-floating page raises it instead of duplicating | `0xd5eaf0` | `ev_e8f0c7a8…` | P1-8 |
| Restore defaults to `folderDetails` + `pendingChange` when no saved set | `UITabWidget::init` `0xd5f1a0` | `ev_a8d42a9c…` | P0-12 |
| Restore filters by feature enablement per page type; HTML tabs always restored | `0xd5f1a0` | `ev_a8d42a9c…` | P0-12 |
| Save writes visible keys, floating keys, current index, then flushes settings | `UITabWidget::writeTabsToSettings` `0xd5dbd0` | `ev_c17b4f36…` | P0-1 |
| Right pane vs bottom pane use the same class, differing only in the prefs path | `prefsPathVisibleTabs/Current/Floating` `0xd5d2c0/0xd5d2e0/0xd5d300` | `ev_5639b1d8…`, `ev_0a50db00…`, `ev_3088e584…` | P0-12 |
| Tab context menu exposes only Undock and Close, cloned from window actions with tab index data | `UITabWidget::handleContextMenu` `0xd5d910` | `ev_edcbe0e0…` | P0-12 |
| Close is page-owned; last close hides the tab widget; floating entry removed | `UITabWidget::willRemoveTab` `0xd60690` | `ev_5c4f5f85…` | P0-12 |
| **Undock** removes the tab and floats the same page instance | `UITabWidget::undockTab` `0xd5e0e0` | `ev_c0cbdbae…` | P1-8 |
| **Tear off** opens a new viewer window for the current object; does not remove the tab | `UITabWidget::tearOff` `0xd5d1e0`; `UIFileViewer::tearOff` `0x825930` | `ev_86b918a4…` | P1-8 |
| Floating page lives in a `QDialog` window with header button, object name = page key, registered in WindowManager | `UITabFloater::openFloatWidget` `0x7a84e0`; `UIFloatWindow` `0xb14120` | `ev_520f6fbc…` | P1-8 |
| Dock re-inserts the page as the last tab, restores its toolbar, makes it current | `UITabWidget::handleDockWidget` `0xd5dfb0`; `UIFloatWindow::dockTab` `0xb13ed0` | `ev_e55d57c8…`, `ev_6c54de69…` | P1-8 |
| Tab command switch only handles switch/new workspace, then delegates | `UITabWidget::handleCommand` `0xd60570` | `ev_54b182a9…` | P0-12 |
| Tab key handling is a plain pass-through; shortcuts come from actions, not the tab widget | `ExtendedTabWidget::keyPressEvent` `0xe35a20` | `ev_12b3e6e1…` | P0-9 |

## Actions and shortcuts

| Mechanics | Function / address | Evidence | Roadmap |
|---|---|---|---|
| Commands are `StringID` ids in per-window `ActionStore`s; `CmdAction` caches validated state | `CmdAction::validate` `0xe89670` | `ev_9ed20b38…` | P0-9 |
| Enablement is pull-based: focus/selection → validate signal → responder `customizeAction` | `0xe89670`; `CmdActionManager::validateActions` `0xe939c0` | `ev_9ed20b38…` | P0-9 |
| File/folder view predicates use selection count + capability bitmask + per-command cases | `FolderView::customizeAction` `0xbe7cf0` | `ev_29928955…` | P0-9 |
| Legacy per-widget and command-handler customization coexist (`StringID` responders vs `Gui::CommandHandler`) | `0xbe7cf0`; `Gui::CommandHandler::CustomizeAction` | `ev_29928955…` | P0-9 |
| Dynamic labels via default/anon/special menu text and responder overrides | `CmdAction::actionText/defaultMenuText` `0xe88220/0xe88290` | `ev_9ed20b38…` | P0-9 |
| Default tab shortcuts: Ctrl+1 Pending, Ctrl+2 Submitted, Ctrl+3 Branch, Ctrl+4 Labels, Ctrl+5 Workspaces, Ctrl+6 Jobs, Ctrl+7 Streams, Ctrl+8 Groups/Remote, Ctrl+9 Depot tree, Ctrl+0 Workspace tree, Alt+7/8/9 graph/repos/gitrefs, Ctrl+Shift+F Find File | `MainWindowCommands::DefineTabCommands` `0x756e20` | `ev_5668741a…` | P0-9, P0-12 |
| Ctrl+Shift+1…9 are **bookmarks**, Ctrl+Alt+1…9 are **favorite connections**, not tabs | `_GLOBAL__sub_I_ShortCutCmds.cpp` `0x645b50` | `ev_c023c2ef…` | P0-9 |
| Shortcut overrides stored per command in `ApplicationShortcuts.xml`; conflicts/reserved combos rejected | `Gui::ShortcutManager` methods; `0x645b50` | `ev_fdc17e40…`, `ev_c023c2ef…` | P0-9 |
| Window command family includes dock/undock/remove tab, toggles, reconnect, info, MOTD, add-files wizard | `DefineMainWindowCommands` `0x757b30` | `ev_d66d5902…` | P0-12 |
| Application command family covers connection management and HTML/custom-tool managers | `DefineApplicationCommands` `0x7567d0` | `ev_4b2f076c…` | P1-10 |
| Undock/remove/tear-off are forwarded from the window to the tab widget | `UIWorkspace2::handleCommand` `0x9c1250` | `ev_62d882ae…` | P1-8 |

## Views, columns, filters

| Mechanics | Function / address | Evidence | Roadmap |
|---|---|---|---|
| Generic spec-list view builds splitter, filter toggle, details, button bar, list widget | `UISpecList::init` `0x79df70` | `ev_fe5ed6af…` | P0-3, P0-11 |
| Page-specific headers: Workspaces select-workspace block, Streams select-stream block | `0x79df70` | `ev_fe5ed6af…` | P1-6 |
| Pending view owns a sort button in the tab toolbar; picker mode hides shelved option and commit filters | `0x79df70` | `ev_fe5ed6af…` | P0-3, P0-11 |
| Details pane mask varies by object type, `Jobs` feature and workspace diff state | `0x79df70` | `ev_fe5ed6af…` | P0-3, P1-4 |
| Default columns are the object's Qt meta-property order filtered by `ObjectTypeRegistry` per server | `Obj::ColumnList::setFromPropertyList` `0xfc1b20`; `propertyKeysForLists` `0x1074780` | `ev_f3a66592…`, `ev_e8421050…` | P0-1 |
| Column schema changes rebuild columns and preserve state by property key | `0xfc1b20` | `ev_f3a66592…` | P0-1 |
| Header persistence: `HeaderState` blob + ordered `VisibleProperties` + `ShownPropertiesHidden`, keyed by object name | `PreferenceHeaderView::saveHeaderState` `0xaada00` | `ev_45b537ee…` | P0-1 |
| Restore hides columns not in the saved name list, re-saves when the column count changed, no saved list → capture defaults | `restoreHeaderState` `0xaae6e0` | `ev_e91f1efe…` | P0-1 |
| Per-view splitter state at `%:SpecLists/<page>/Splitter`; filter editor values at `%:SpecLists/<page>/FilterEditorValues/<field>` | `0x79df70`; string table | `ev_fe5ed6af…` | P0-11 |
| Saved filters keyed by object type × kind (named/last/checkbox) in `reference clientfilters*.xml`; named menu built from `QueryDef`/`QueryFolder` | `reference clientFilters`, `NamedFiltersMenu` | string table + symbols | P0-11 |
| Query model supports comparison/compound expressions, aggregates, variable substitution, per-view editor delegates | `QueryExpression`, delegates | symbols | P0-11 |
| Sorting via `SortMenuItems` and `WorkspaceViewOptions` sort signals | `Gui::SortMenuItems::addFileDetailItems` `0xad54a0` | string table | P0-11 |
| Details strip = `RevDetails` with pane subclasses, `DetailTabs`, `DetailButtonBar`, details-scoped quick filter | `UISpecList::init` `0x79df70` | `ev_fe5ed6af…` | P0-3 |
| Selection authority: `SelectionManager` item(s)Selected/itemChangeRequested/pendingSelectionRequested | `Gui::SelectionManager` methods | symbols | P0-9 |

## Dialogs and workflows

| Mechanics | Function / address | Evidence | Roadmap |
|---|---|---|---|
| Submit window sections: files, shelved, options, jobs (feature-gated), persisted pane state, Stream checkout row | `UISubmitWindow::init` `0x8dc4f0` | `ev_c08a3a74…` | P0-2 |
| Submit validation checks default name/empty description/checked files, then save-message codes: save-only vs proceed | `checkSaveChange` `0x8d0f70` | `ev_f26cc6a2…` | P0-2 |
| Submit success marks stream dirty, opens submitted change, runs allow-listed `posturl` HTML action with `change` substitution; failure re-enables and re-saves | `changeSubmitted` `0x8d5890` | `ev_de510ed2…` | P0-2 |
| Pending describe dialog: prompt, changelist combo, description, don't-show-again; size persisted | `Gui::PendingChangeDialog` `0x77e300` | `ev_7a7b28a9…` | P0-3 |
| Pending editor section expansion persisted in `ApplicationSettings.xml:PendingChangeDialog/*` | key strings | string table | P0-3 |
| Shelving dialog modes with file selection, changelist/branch/stream pickers, users/groups, review block, checked-out warning | `ShelvingDialog::ShelvingDialog` `0x88fb70`; `layoutDialog` `0x88d470` | `ev_204fce72…`, `ev_1b55ae36…` | P0-5 |
| Shelve side effects are explicit preferences (revert, revert+delete, delete shelf, overwrite, promote, skip unchanged) | `Shelving/*` keys | string table | P0-5 |
| Resolve wizard: auto page with five accept strategies + save-default; interactive page with embedded diff, accept source/target/merged, merge tool, re-add warning | `ResolveDialog::init` `0x859c00` | `ev_0109f9e6…` | P0-6 |
| Resolve prefs: AutoResolvePref, MergeBinaryAsTextPref, IngoreFlag, LineEndingFlag | key strings | string table | P0-6 |
| Merge window: base/source/target/merged, persisted geometry/splitters, ShowBase, associations, merge-diff syntax/line numbers | `MergeDialog`; `Windows/Merge*` keys | string table + symbols | P0-4 |
| Diff hosts a virtualized chunk list (lazy layout, pinned headers, path-tree); combined/split and splitter persisted | `UIDiffDialog` `0xc0c500`; `P4Diff::ListView` | `ev_a79d63a8…` | P0-4 |
| Image diff has its own window state/combined/bounds and remember-choice prompt | `Windows/ImageDiff/*`; `ImageBoundsDialog` | string table | P2-3 |
| Revision graph: filter pane, details pane, main splitter, filter tree, rename compression, branch-history limit | `RevisionGraph/*` keys | string table | P1-1 |
| Time-lapse: view-by/mode/bounds, aging/lifetimes/users/line-numbers/whitespace overlays, deep mode, image TLV, selection slider | `TLVWindow::init` `0x961b80`; `TimelapseView/*` keys | `ev_137dff81…` | P1-2 |
| File viewer/history/find-file are tab pages with their own tear-off and persisted splitter/mode | `UIFileViewer`, `UIHistoryViewer`, `UIFileFinder`; `FolderHistoryViewer/Mode` | symbols + string table | P1-3 |
| Stream graph: node selection, navigator, istat refresh, copy/merge hints, filters, scale; query/workflow state persisted | `StreamGraphWidget`; `StreamGraph/*` keys | symbols + string table | P1-6 |

## Preferences and persistence

| Mechanics | Function / address | Evidence | Roadmap |
|---|---|---|---|
| Settings engine with app/connection scopes, listeners, cascading, overrides, XML modules | `Prefs::Manager` methods | symbols | P0-1 |
| Preferences page creation order (21 pages, HTMLTools feature-gated) | `reference clientPreferencesDialog::addTabWidgets` `0xc60420` | `ev_9e4cc566…` | P0-11, §6 |
| 285 application-wide keys observed across 40+ groups | string table | `search_strings` | P0-1 |
| Window/column/tab/splitter path families and defaults | see `05-preferences-and-persistence.md` | mixed | P0-1, P0-12 |
| Feature names gate pages, panes and restore (`Jobs`, `HTMLTools`, `CustomTools`, …) | `Gui::Features*` | symbols | P1-4, P1-10 |

## New or corrected roadmap findings

1. **Window class identity** — `UIWorkspace2` is the per-connection window; a
   port that models only `Gui::MainWindow` misses menu/toolbar/status/region
   ownership. (§1, §2)
2. **Tab shortcut family corrected** — reference tabs use Ctrl+0…9 and
   Alt+7/8/9; Ctrl+Shift+1…9 = bookmarks, Ctrl+Alt+1…9 = favorite connections.
   ForceCraft's Ctrl+1…7 is closer than the roadmap assumed but should be
   re-mapped to Pending/Submitted/Branch/Labels/Workspaces/Jobs/Streams. (P0-9)
3. **Undock ≠ Tear off** — undock floats the same page and persists it in
   `FloatingTabs`; tear-off opens a new viewer window for the selected object.
   (P1-8)
4. **Nav pane is a two-page tab widget** with per-page toolbars, not two fixed
   trees. (P0-12)
5. **Per-view toolbars are mandatory** — pending list's sort button and each
   nav tree's toolbar live in the tab widget's corner area. (P0-12)
6. **Column persistence is name-based with automatic schema migration**, not an
   index blob. (P0-1)
7. **Details pane is a mask-driven splitter** with feature- and diff-aware pane
   sets, plus a details-scoped quick filter. (P0-3)
8. **Submit has a real validation state block** (sync/resolve/lock/move/delete)
   and a separate code review service review blocker block; failure is recoverable in place.
   (P0-2)
9. **Resolve is a two-page wizard** with five auto strategies and an embedded
   diff interactive page, not a single dialog. (P0-6)
10. **Saved filters are keyed by object type × kind** with a separate store for
    the reference search engine, and the filter editor remembers per-field values.
    (P0-11)
