# Window, region, and tab mechanics

This chapter describes the reference client's shell. It corrects one important
assumption in the roadmap: the per-connection window is **`UIWorkspace2`**, not
`Gui::MainWindow`.

## 1. Window classes and ownership

| Class | Role | Evidence |
|---|---|---|
| `UIWorkspace2` | Per-connection top-level window; owns menu bar, toolbar, address bar, status bar, navigation pane, content tabs, bottom log/dashboard tabs | `UIWorkspace2::buildUI` `0x9c1400` |
| `Gui::MainWindow` | Thin `QMainWindow` base (constructor only chains `QMainWindow`, a `ResponderMainWindow`, and a desktop-fit resize); provides shared command/id handling | `0x7554c0` |
| `Gui::WindowManager` | Registry of all top-level windows keyed by `HashKey`; raises/hides/closes; supplies workspace parent | `registerWindow` `0x74ce20` |
| `UIFloatWindow` | `QDialog` that hosts a floating page (`UITabFloater`) with its own header button; registered in `WindowManager` | `0x7a84e0`, `0xb14120` |
| `UIWorkspaceWidget` | `QSplitter` sub-pane holding the Depot/Workspace tree tabs and their toolbars | `0x9c9c30` |
| `UILogTabWidget` | Bottom tab strip (Log / Dashboard and other pane pages) | `buildUI` |

`buildUI` is reached from `MainWindowHandler::handle` (XREF `0x9abdab`), i.e. the
window is constructed when a connection window is opened, not by
`MainWindow`'s constructor. This explains why `MainWindow`'s constructor is
almost empty and why window-level state lives in `UIWorkspace2`.

## 2. Region construction (order observed in `buildUI`)

1. `WindowManager::setWorkspaceParent(this)`.
2. `createToolbar()`; `addToolBarBreak(4)`; a second `QToolBar` named
   `AddressBar` with an embedded `UIAddressToolBar` widget, allowed on top and
   bottom areas.
3. Window title from `Gui::Workspace::getCaption()` (the `file - server (user)`
   family is produced there, not in the window class).
4. `QMainWindow::restoreState` from the per-scope `MainWindowState` byte array.
5. `WorkspaceStatusBar` as the status bar; its `updatePressed` signal is wired to
   the update check.
6. `centralWidget` → vertical layout → **`centralSplitter`** (horizontal
   `QSplitter`). The splitter holds:
   * `UIWorkspaceWidget` (navigation + content),
   * `UILogTabWidget` (bottom pane).
7. A horizontal rule is added to the outer layout between the splitter and the
   bottom edge.
8. `UITabWidget` for content is created as a child of `UIWorkspaceWidget`; its
   constructor argument selects the *RightPane* persistence family (false) or
   *BottomPane* (true).
9. `HTMLTabActionManager` is created for HTML tabs.
10. `Gui::SelectionManager::pendingSelectionRequested` is connected to
    `UITabWidget::pendingSelectionRequested`.
11. `UIWorkspaceWidget::initSizes()` restores `MainWindow/HSplitter`.
12. `ShowTabBars` preference (default true) controls all three tab bars
    (content, navigation, bottom) via `setTabBarVisible(false)` when off.
13. `MainWindowVSplitter` restores the vertical splitter.
14. Connection shortcuts, bookmark shortcuts, custom-tool shortcuts are
    installed; `updateAllToolsShortCuts()` runs.
15. An "available tabs" `QMenu` is built from three sections (view tabs, repo
    actions, HTML tab actions) and pruned of already-open tabs; the tab widget's
    add button is visible only when that menu is non-empty.
16. `UITabWidget::pagesChanged` and `Workspace::featuresUpdated` rebuild that
    menu.

Mechanics consequence: **per-tab toolbars, per-pane splitters, and the tab set
are all peer features of the same window object**; there is no separate
"perspective" abstraction (as the roadmap already notes).

## 3. Navigation pane (`UIWorkspaceWidget`)

`UIWorkspaceWidget` is itself a `QSplitter` (horizontal). Its left child is an
`ExtendedTabWidget` named `dirViewContainer` whose tab strip is drawn by
`UITabTitleWidget` (`workspaceTitle`). It has two pages:

| Page widget | Toolbar | Tree view | winKey |
|---|---|---|---|
| `depotDirWidget` | `UIWorkspaceToolbar` (`depotDirToolbar`) | `Gui::DirectoryTreeView` | `winKey::DepotTree` |
| `localDirWidget` | `UIWorkspaceToolbar` (`localDirToolbar`) | `Gui::DirectoryTreeView` | `winKey::WorkspaceTree` |

Details:

* Both toolbars are created with the same workspace and mounted above their
  tree in a `QVBoxLayout` with 5/5/2 margins. Trees sit in a sunken frame.
* Tree headers are hidden; sorting is driven by
  `Gui::WorkspaceViewOptions` signals (`sortOptionChanged`, `sortOrderChanged`,
  `showAllFilesChanged`, `showLocalFilesChanged`, `showHiddenFilesChanged`,
  `showDeletedFilesChanged`, `depotViewOptionChanged`, `streamDirOptionChanged`).
* The workspace tree additionally honors `setWorkspaceShowsDeletedFiles` and
  `setWorkspaceShowsUnmapped`.
* Both trees publish `statusBarMessage` / `statusBarClear` to the main status
  bar.
* `DirectoryTreeView` objects are exported to `Gui::Workspace` via
  `setDepotDirectoryModel` / `setLocalDirectoryModel`.
* A `QTimer` on the widget drives `garbageCollect` (interval set elsewhere).
* Tab order and current tab restore from
  `%/WorkspaceSettings.xml:MainWindow/DirectoryPane` using
  `Prefs::RestoreTabState` (a `TabState` structure, not just an index).
  Default order is Depot first, Workspace second; if the saved current tab is
  the workspace tree, the pages are inserted workspace-first and the current
  widget is set accordingly.
* Tab icons are the shipped `workspace_tree_tab_icon` / `depot_tree_tab_icon`
  resources (names only; no asset copied).
* `enablePage` works by mapping the requested `ShowPage` to a page widget and
  toggling `QTabWidget::setTabEnabled` from `indexOf`.
* The title widget also supplies the tab-context toolbar: the same
  `UITabTitleWidget::tabToolbar()` is registered for **both** nav pages through
  `ExtendedTabWidget::setToolbarForTab`, so switching nav tabs swaps the toolbar
  contents.

`initSizes` restores only `%/WorkspaceSettings.xml:MainWindow/HSplitter`; the
tree split between the pane and the content area is therefore a persisted
`QSplitter` state, not a fixed width.

## 4. Content tabs (`UITabWidget` / `ExtendedTabWidget`)

### 4.1 Widget composition

`ExtendedTabWidget` is a `QTabWidget` with:

* a **corner widget** (`ExtendedTabWidget-mCornerWidget`) containing a
  horizontal layout named `ExtendedTabWidget-mToolbarArea`;
* an `AddTabButton` in a vertical layout (`AddTabVLayoutWidget` /
  `AddTabVLayout`) at the tab strip's trailing edge;
* connections: `currentChanged` → internal `currentIndexChanged`,
  `tabCloseRequested` → internal close slot.

`UITabWidget` extends it and sets, from its constructor argument:

* document mode, scroll buttons, and movable tab bar (all three tied to the
  same boolean; the content tab widget is constructed with `false`, so the main
  content tabs are **not drag-reorderable** and use scroll-less elision);
* close button always visible (`setTabCloseButtonVisible(true)`);
* `ElideRight`;
* an icon size derived from the object icon cache;
* a custom context menu policy on the tab bar, wired to
  `handleContextMenu`.

The navigation `ExtendedTabWidget` is constructed directly and sets
`usesScrollButtons`, document mode, icon size, and movability from its own
argument; the tab strip is titled by `UITabTitleWidget` rather than by tab
labels.

### 4.2 Per-tab toolbar mechanics

`ExtendedTabWidget::setToolbarForTab(pageWidget, toolbar)` stores a mapping.
`updateToolbar()` looks up the toolbar for `currentWidget()`, removes and hides
the previously inserted toolbar, then inserts the new one at index 0 of
`mToolbarArea` and shows it. There is exactly **one visible per-tab toolbar at a
time**, owned by the tab widget's corner area.

`UITabWidget::addPage` immediately registers the page's `tabToolbar()` and
`handleDockWidget` re-registers it when a floating page is docked.

### 4.3 Page types and view factories

`UITabWidget::addPage(ShowPage, UIWorkspace2*)` dispatches by page type:

| Page type | Page class created |
|---|---|
| 2 | `UIFileViewer` ("Files in Folder" / folder details page) |
| 3 | `UIHistoryViewer` |
| 4 | `UIFileFinder` |
| 0x0d | `UILogWindow` |
| 0x0e | `UITaskPaneWidget` (Dashboard) |
| 0x0f | `UIStreamViewer` |
| 0x15 | `UIStreamGraphViewer` |
| 0x16 | `HTMLTabFloater` (key `htmlTab::<id>`) |
| 0x17 | `UIGraphRefWindow` |
| default | `UISpecList::Create` (generic spec list: pending, submitted, streams, workspaces, labels, jobs, branches, remotes, repos, groups) |

`ShowPage::toString` confirms the page-key vocabulary used for persistence:
`folderDetails`, `history`, `findInFiles`, `branch`, `client`, `job`, `label`,
`pendingChange`, `submittedChange`, `log`, `dashboard`, `stream`,
`remote`, `repo`, `streamGraph`, `htmlTab::<id>`, `graphRef`.
Types without a string (e.g. 1, 7, 0x10, 0x12, 0x13) are navigation-pane,
picker, or internal types; `toString` returns null for them, so the normal tab
writer does not record them (medium confidence for each individual id).

Pages are also stored in a `std::map<ShowPage, UITabFloater*>`; `addPage`
reuses an existing entry and, if the page's key is currently in the "floating
tabs" list, raises the floater instead of creating a second tab.

### 4.4 Restore, defaults, and save

Restore (`UITabWidget::init`):

1. Tab position north.
2. Read `VisibleTabs` (`QList<QString>`). If empty, the default set is
   **`folderDetails` + `pendingChange`**.
3. Read `FloatingTabs` into the floating-key list.
4. For each key: `ShowPage::createFromString`; HTML tabs (type 0x16) are always
   added; every other page is added only if
   `Gui::Features::isPageEnabled(pageType)`.
5. Read `CurrentTab` (int) and set it.
6. If no tab was added, hide the tab widget.
7. Connect `currentChanged` → `changeName` (window title update).

Save (`writeTabsToSettings`): collects `ShowPage::toString` for each tab in
order, writes `VisibleTabs`; writes the floating-key list as `FloatingTabs`;
writes `currentIndex` as `CurrentTab`; then calls
`Prefs::Manager::saveXMLModules()` — tab changes flush settings immediately, not
only at shutdown.

Paths (from `prefsPath*`):

| Widget role | Visible tabs | Floating tabs | Current tab |
|---|---|---|---|
| Content (right pane) | `%/WorkspaceSettings.xml:MainWindow/RightPane/VisibleTabs` | `…/RightPane/FloatingTabs` | `…/RightPane/CurrentTab` |
| Bottom pane | `%/WorkspaceSettings.xml:MainWindow/BottomPane/VisibleTabs` | `…/BottomPane/FloatingTabs` | `…/BottomPane/CurrentTab` |

The content pane is a `UITabWidget`; the bottom pane is a `UILogTabWidget`. The
`UITabWidget` accessors show the two path families, and the key strings for the
bottom pane confirm the same schema; they differ by the boolean passed at
construction (medium confidence that the bottom widget derives from the same
tab base).

### 4.5 Tab context menu

`UITabWidget::handleContextMenu` runs only when the right-click is on a tab and
the connection status is OK. It builds a transient `QMenu` from two **global**
window commands cloned from the window's `ActionStore`:

* `Cmd_UndockTab`
* `Cmd_RemoveTab`

The clicked tab index and a weak pointer to the tab widget are placed in the
action's data. The menu is `exec`'d at the tab bar position. There is no
separate "tear off" entry in the tab menu.

### 4.6 Close semantics

`onTabCloseRequested` forwards to a per-page virtual close. `willRemoveTab`:

* removes the page key from the floating list if present,
* calls `deleteLater` on the page,
* hides the whole tab widget when the removed tab was the last one.

So closing is page-owned; a page may veto or transform the close.

## 5. Undock vs. tear-off vs. dock

These are three distinct mechanics; the roadmap currently conflates them.

| Command | What happens | Evidence |
|---|---|---|
| **Undock Tab** (`Cmd_UndockTab`) | The *same* page instance leaves the tab strip. The tab is removed; the page is floated; its key is appended to `FloatingTabs`. If it was the last tab, the tab widget hides. | `UITabWidget::undockTab` `0xd5e0e0` |
| **Tear Off** (`Cmd_TearOff`) | Dispatches to the **viewer-specific** tear-off: `UIFileViewer`, `UIHistoryViewer`, or `UIStreamViewer` create a *new* standalone window for the current object (file viewer uses the `Cmd_FileDetails` command handler). No page is removed from the tab strip. | `UITabWidget::tearOff` `0xd5d1e0`; `UIFileViewer::tearOff` `0x825930` |
| **Dock Tab** (`Cmd_DockTab`) | A floating window is closed and its page is re-inserted as the last tab, toolbar restored, made current, tab widget shown. | `UITabWidget::handleDockWidget` `0xd5dfb0`; `UIFloatWindow::dockTab` `0xb13ed0` |

Floating page mechanics:

* `UITabFloater::init` stores `ShowPage`, workspace, and a boolean; gives the
  page a `QVBoxLayout` and sets its object name to the page key; calls a
  virtual header-creation hook.
* `floatWidget()` creates a `UIFloatWindow` through `openFloatWidget`, records it
  at `+0x70`, updates the floating titlebar, and hides the header.
* `openFloatWidget` builds a `QDialog`-based window, sets window flags,
  delete-on-close style attributes, object name = page key, size grip on,
  registers it with `WindowManager::registerAndShowWindow`, sizes it to the page
  and moves it to the page's position.
* `dockWidget()` reparents the page back, calls the dock overloads, resets
  margins, clears the floating window pointer, hides the header, and shows the
  page.
* `UIFloatWindow` itself is a `QDialog` with a vertical layout and a
  `QToolButton` header (used for docking/closing) plus a `Responder`.

## 6. Window registry and geometry

`Gui::WindowManager` stores `HashKey → WindowMapEntry` in a `QMap`.

* Registering a `QDialog` connects `finished()` to `onDialogFinished`, so dialogs
  unregister automatically.
* Every window connects `destroyed()` to `handleWindowDestroyed`.
* `checkSavedGeometry(widget, restore)` derives a key from the widget's
  `objectName`; if empty it falls back to the class name, then `simplified()`.
  It reads `%:Windows/<key>/Geometry` and optionally calls
  `QWidget::restoreGeometry`. Return value tells the caller whether a stored
  geometry existed.
* Related per-window keys (written by `Gui::PreferenceHeaderView` and others):
  `%:Windows/<key>/Splitter`, `%:Windows/<key>/HeaderState`,
  `%:Windows/<key>/VisibleProperties`,
  `%:Windows/<key>/ShownPropertiesHidden`.
* `%:` denotes application-scope settings; `%/WorkspaceSettings.xml:…` denotes
  per-connection settings (see `05-preferences-and-persistence.md`).

Window identity is therefore **object-name based**, which is why dialogs and
panes are given stable internal names (`PendingChangeDialog`, `diffDialog`,
`<page>Splitter`, `winKey::*`).

## 7. Layout and state mechanics that matter to ForceCraft

1. The real shell is a workspace window class, not a generic main window; a
   ForceCraft port that keeps one window class but adds the same child
   composition is architecturally compatible.
2. There is a persisted, per-pane tab model with explicit visible/floating/
   current state; tab identity is a *stable key string*, not an index.
3. Content tabs are not drag-reorderable; ordering comes from creation/restore
   order and the tab set is user-editable only through add/close/undock.
4. The navigation pane is itself a two-page tab widget with per-page toolbars;
   "Depot tree" and "Workspace tree" are tabs, not side-by-side panes.
5. Per-tab toolbars are a corner-widget swap, one toolbar visible at a time.
6. Undock preserves the page instance; tear-off creates a new window for the
   selected object. They should be modelled separately.
7. Floating state is persisted and restored, but the floating *window* is
   recreated at restore time (floating list → pages).
8. `ShowTabBars` and `WorkspaceViewOptions` are cross-cutting toggles applied at
   window construction.
