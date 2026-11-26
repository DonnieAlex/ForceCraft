# Preferences and persistence

## 1. Settings engine (`Prefs`)

The client uses one settings engine (`Prefs::Manager`, `Prefs::Path`,
`Prefs::CheckedPath`) that loads several XML modules and exposes typed values
(bool, int, double, QString, QStringList, QByteArray, QColor, QDate, QTime,
QPoint, QSize, QRect, QFont, Query).

Observed path forms:

| Form | Meaning | Example |
|---|---|---|
| `ApplicationSettings.xml:<key>` | application-wide module | `ApplicationSettings.xml:PendingChangeDialog/FilesExpanded` |
| `%:…` | application-wide key addressed through the workspace-aware API | `%:Windows/<winKey>/HeaderState`, `%:SpecLists/<page>/Splitter` |
| `%/WorkspaceSettings.xml:<key>` | per-connection module, scoped by connection name | `%/WorkspaceSettings.xml:MainWindow/HSplitter` |
| `%1` | substitution argument supplied by the caller | `%:Windows/%1/Geometry` |

APIs: `Prefs::Value<T>`, `Prefs::SetVariant`, `Prefs::WS(scope, path)`,
`Prefs::RestoreTabState`, `Prefs::Manager::{loadXMLModule, unloadXMLModules,
saveXMLModules, reloadXMLModules, addListener, removeListener, setOverride,
clearOverrides, variant, variantAt, containsVariant, isOverride,
CascadeWSToAppPath}`.

Mechanics:

* Paths are listened to; UI widgets subscribe to a path and receive
  old/new values (used by `WorkspaceViewOptions` and `StreamGraphWidget::prefChanged`).
* "Cascadable" workspace paths can fall back to application values
  (`CascadeWSToAppPath`); this is how per-connection overrides inherit defaults.
* Overrides are in-memory and can be cleared.
* Modules can be saved wholesale (`saveXMLModules`); the tab writer calls it on
  every change, while other pages save on apply/OK/close.
* `RestoreTabState`/`SaveTabState` operate on a `TabState` value (order,
  current page, optional visibility), not on a bare index — that is why the
  directory pane remembers which tree was selected and in what order.

## 2. Preferences dialog (`reference clientPreferencesDialog`)

`addTabWidgets()` creates the pages in this order (class names observed):

1. `ConnectionsPage`
2. `StreamsPage`
3. `PerformancePage`
4. `BehaviorPage`
5. `IntegCommonPage` (merge/integrate)
6. `IntegOptionsPrefPage` (integration flags)
7. `DragAndDropPage`
8. `DoubleClickPage`
9. `ContextMenusPage`
10. `ShortcutsPage`
11. `LogPage`
12. `DisplayPage`
13. `FilesHistoryPage`
14. `FontPage`
15. `FeaturesPage`
16. `ToolsPage`
17. `ImageTLVPage`
18. `EditorPage`
19. `DiffPage`
20. `MergePage`
21. `HTMLToolsPage` (only when the `HTMLTools` feature is visible)

A Linux-specific terminal page (`TerminalPageLinux`) and copy/branch pages
(`CopyPrefPage`, `BranchPrefPage`) exist as separate classes and are inserted by
the same dialog family. Page widgets are hosted in a `QStackedWidget`, with a
list model on the left; `raisePrefPage`, `loadSettings`, `saveSettings`,
`applyClicked`, `okClicked`, `checkSettings`, `help`, `makeDefaultApply` are the
shared behaviors. `setPage(QString)` allows opening a specific page (used by
"Preferences…" entry points from views).

## 3. Persisted files

| File | Scope / content |
|---|---|
| `ApplicationSettings.xml` | app-wide preferences, features, fonts, theme, associations, per-window geometry/columns, dashboard, TLV defaults, submit/resolve/shelve/diff/merge state. 285 distinct `ApplicationSettings.xml:` keys observed. |
| `WorkspaceSettings.xml` | per-connection layout: splitters, directory pane tabs, right/bottom pane tabs, shelve default, per-connection charset, unloaded flags |
| `ConnectionSettings.xml` | connection list/favorites metadata |
| `applicationState.xml` (`ApplicationStateSettings`) | last connection/tab and session state |
| `ApplicationShortcuts.xml` | per-command and per-custom-tool shortcut overrides (`ApplicationShortcuts.xml:<id>`) |
| `DoubleClickBehavior.xml` | per-object-type double-click action (17 types) |
| `filters.xml` (per connection, `%/filters.xml`) | filter manager state |
| `reference clientfilters.xml` | named / last-used / checked filters (local engine) |
| `reference clientfilters_p4search.xml` | the same for reference search |
| `printformatting.xml` (`PrintFormattingSettings`) | print field exclusions / skip-empty |
| `reference clientcookies.xml` | web/HTML cookie jar |
| `MergeSettings`, `MergeWindowSettings` | merge dialog preferences and window state |
| `reference clientResources/skins/{Default,DarkTheme}.qss` | shipped skins (names only; not read or copied; roadmap inventory, not re-verified in this pass) |
| `translations/*.qm` | translations (not assessed) |

## 4. Key families (application-wide)

Observed top-level groups in `ApplicationSettings.xml` and their meaning:

| Group | Keys observed | Purpose |
|---|---|---|
| `Windows/` | 16 | per-window geometry/state, diff/merge/image-diff/compare dialogs, generic `Windows/%1/Splitter` |
| `Connection/` | 24 | connection behavior, reconnect timing, tickets, analytics |
| `Features/` | 20 | feature visibility/enablement |
| `HomePage/` | 15 | dashboard/home widgets |
| `TimelapseView/` | 15 | TLV modes, bounds, overlays, image TLV, splitters |
| `RevisionGraph/` | 10 | graph filters, splitters, rename/compression, file filter tree |
| `FolderDiff/` | 10 | folder diff filters/options |
| `Dashboard/` | 11 | dashboard widget settings |
| `DvcsFetch/`, `DvcsInit/` | 8 + 3 | DVCS dialog state |
| `Log/` | 7 | log view columns, verbosity, file logging |
| `Shelving/` | 7 | shelve/unshelve side effects |
| `Fonts/` | 6 | app/content/log fonts, fixed-width filter |
| `PendingChangeDialog/` | 4 | Description/Files/Jobs/Shelved expanded |
| `IntegratePreview/` | 4 | preview window state |
| `ResolveDialog/` | 3 | auto-resolve, binary-as-text, ignore flag |
| `WorkspaceDialog/` | 3 | workspace editor state |
| `StreamGraph/` | 2 | graph query/workflow state |
| `Streams/`, `FindFiles/`, `Data/`, `Icon/`, `CustomTools/`, `HTML*`, `CustomTab/` | 1–2 each | feature-specific state |
| singletons | 1 each | `SystemTheme`, `DarkTheme`, `ShowTooltips`, `ShowItemCounts`, `WarnOnRevert`, `WarnOnOutOfDateCheckout`, `WarnOnIgnored`, `ReconcileMoveDetection`, `ReconcileP4Ignore`, `MoveOnFileDragAndDrop`, `DiffOnFileDragAndDrop`, `IntegrateOnDirDragAndDrop`, `UseServerTimeZone`, `UseOSDateFormat`, `UnixTerminal`, `UnixFileBrowser`, `EditorMappings`, `DiffAssociations`, `MergeAssociations`, `AutoResolve`/`AutoSubmit` families, `MessageOfTheDayLastSeen`, `LastUsedGotoType`, etc. |

Per-dialog option groups use `%1/Option/...` (integration/copy/branch flags,
source/target, resolve option, auto-submit/auto-resolve, last-used tab,
options-collapsed). They are the persistence behind the merge/integrate dialog's
"remember last choice" and "starting options tab" behavior.

## 5. Layout, tab, and column keys

| Key | Written by | Content |
|---|---|---|
| `%/WorkspaceSettings.xml:MainWindow/HSplitter` | `UIWorkspaceWidget::initSizes` | nav/content horizontal splitter |
| `MainWindowVSplitter` (scope path) | `buildUI` | vertical splitter between content and bottom pane |
| `MainWindowState` | `buildUI` / save | `QMainWindow::saveState` (toolbar/dock layout) |
| `%/WorkspaceSettings.xml:MainWindow/DirectoryPane` | `UIWorkspaceWidget` | tab state for Depot/Workspace tree pages |
| `…/DirectoryPane/DepotTree`, `…/WorkspaceTrees/%1`, `…/NoWorkspaceTree` | tree views | per-tree expansion/selection, no-workspace case |
| `…/RightPane/{VisibleTabs,FloatingTabs,CurrentTab}` | `UITabWidget` | content tab set |
| `…/BottomPane/{VisibleTabs,FloatingTabs,CurrentTab}` | `UITabWidget` | bottom tab set |
| `%:Windows/<winKey>/Geometry` | `WindowManager::checkSavedGeometry` | `saveGeometry` |
| `%:Windows/<winKey>/Splitter` | detail splitters | `QSplitter::saveState` |
| `%:Windows/<winKey>/HeaderState` | `Gui::PreferenceHeaderView` | `QHeaderView::saveState` |
| `%:Windows/<winKey>/VisibleProperties` | same | ordered visible column property names |
| `%:Windows/<winKey>/ShownPropertiesHidden` | same | hidden-but-listed column names |
| `%:SpecLists/<page>/Splitter` | `DetailSplitter` | list/details/filter splitter |
| `%:SpecLists/<page>/FilterEditorValues/<field>` | filter widget | last editor values |
| `%:SubmitWindow/{ShowOptionsPane,ShowJobPane}` | submit window | section expansion |
| `ApplicationSettings.xml:PendingChangeDialog/{Description,Files,Jobs,Shelved}Expanded` | pending editor | section expansion |
| `ApplicationSettings.xml:ErrorWindow/Geometry` | error window | geometry |
| `ApplicationSettings.xml:PendingDescriptionDialog/Size` | describe dialog | size |
| `%:TimelapseView/{HSplitter,VSplitter}` | TLV | splitter state |
| `ApplicationSettings.xml:Windows/Diff/{WindowGeometry,WindowState,DiffCombined}` | diff | window + combined mode |
| `ApplicationSettings.xml:DiffSplitter` | diff | splitter |
| `ApplicationSettings.xml:Windows/Merge/*`, `MergeTopSplitter`, `MergeSplitter` | merge | window + splitters |
| `ApplicationSettings.xml:Windows/ImageDiff/*` | image diff | window + combined |
| `ApplicationSettings.xml:Windows/%1/Splitter` | generic window splitter | per-window |

## 6. Feature gating

`Gui::Features` / `FeaturesLoader` expose named features; 20 `Features/` keys
were observed. Confirmed gates in code:

* `Jobs` — job panes in details and the submit window's jobs section; job
  columns/actions.
* `HTMLTools` — HTML Tools preference page and HTML tab/window/action managers.
* Feature state gates tab restore (`Features::isPageEnabled(pageType)`), menu
  visibility, and view enablement (`UISpecList::enablePage`).
* `CustomTools` — custom-tool menus/shortcuts.

Feature changes emit `featuresUpdated`, which rebuilds the available-tabs menu
and visible actions without rebuilding the window.

## 7. Persistence timing

* Tab set changes flush immediately (`writeTabsToSettings` →
  `saveXMLModules`).
* Header state is saved on header interaction and re-saved after a schema
  migration; window geometry is saved when the window closes/registers.
* Preference pages save on Apply/OK; some values (theme/language) take effect
  after restart by design.
* `WorkspaceSettings.xml` is scoped per connection; when a connection is closed
  the window writes its scope, and when reopened the same scope restores.
* Floating windows are re-created from the persisted floating key list, not from
  saved window geometry alone.

## 8. Portable model for ForceCraft

1. Use one settings facade with explicit scopes (`app`, `connection`,
   `session`) and a path syntax that supports per-window substitution.
2. Persist layout by **stable names**, not indices: window/tab keys, column
   property names, page keys.
3. Keep three independent state buckets per pane: visible pages, floating pages,
   current page.
4. Store opaque Qt-style blobs (geometry/splitter/header state) plus a
   human-readable visible-names list, and migrate by name when the schema
   changes.
5. Give each dialog its own splitter/pane keys; do not fold them into the
   window geometry.
6. Write tab changes synchronously; write other state on apply/close.
