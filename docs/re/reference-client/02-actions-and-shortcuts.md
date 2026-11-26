# Actions, menus, enablement, and shortcuts

The reference does not use one flat action table. It has three cooperating
layers: an action store per window, a focus/responder chain, and per-command
handlers. Understanding this is necessary to reproduce enablement and dynamic
labels faithfully.

## 1. Command identity model

* Commands are identified by `StringID` globals (`Cmd_*`). `StringID` supports
  copy, compare, order, null test, and string conversion.
* `ActionStore` owns `CmdAction` objects and `CmdActionGroup` objects and can
  create actions with a target descriptor (`CmdTargetDesc`) and lookup by id.
  `ActionStore::Global()` exists for application-wide actions.
* A `CmdAction` is a `QAction` subclass carrying: a validation cache
  (enabled/checkable/checked/text), a responder target, an optional "checked
  properties" map used to detect state changes, default menu text variants,
  special menu text, and shortcut override plumbing.
* `MainWindowCommands` defines the descriptor tables:
  * `DefineApplicationCommands` — connection management, custom/HTML tool
    managers, go-to, reload (12 command IDs observed).
  * `DefineMainWindowCommands` — bookmarks, admin, connection lifecycle,
    charset/password, tear-off, address bar/detail pane/tabs/tooltips toggles,
    system info/debug info/what's new/MOTD, dock/undock/remove tab, add-files
    wizard (22 IDs observed).
  * `DefineTabCommands` — the show-tab and show-tab-and-query action groups,
    one action per view (labels and page types below).
* Separate handler families exist for commands that depend on workspace state
  (`Gui::CommandHandler` subclasses: diff, revert, lock, print, open-with,
  DVCS, delete-spec, change-owner, back-out, bookmark editor, file properties,
  file reopen, goto, custom sync, add-to-workspace, etc.).

## 2. Enablement is pull-based, not push-based

`CmdActionManager` maintains the focus/responder chain
(`AddFocusFollower`, `RemoveFocusFollower`, `updateFirstResponder`,
`findTargetForTargetable`). When focus or selection changes it emits the
validate-actions signal. Each `CmdAction::validate()` then:

1. Reads the cached validated state and applies enabled/checkable/checked/text
   to the `QAction` (signals blocked).
2. If the action has a live responder target, calls the responder's
   `customizeAction` virtual for its id and action. The responder is the
   widget/controller that currently owns the selection.
3. If the responder is in "checked properties" mode, it snapshots the map before
   and after, compares by property name, and only continues the update when the
   relevant properties changed.
4. Applies check state/text from the responder.

Consequence: **enablement predicates live in the view/responder, not in the
command table.** The command table supplies identity, default text, icon,
shortcut and grouping.

Two responder styles coexist:

* Legacy per-widget: `customizeAction(StringID&, QAction*)`, e.g.
  `FolderView::customizeAction(StringID&, QAction*, SelState, uchar, uchar)`,
  `Gui::DirectoryTreeView::customizeAction`, `Gui::MappingView::customizeAction`,
  `FileViewerListView::customizeAction`, `FolderHistoryList::customizeAction`.
* Command-handler style: `Gui::CommandHandler::CustomizeAction(Command, workspace,
  action)` for workspace+selection-aware rules. View code can delegate a whole
  command set to it.

`FolderView` shows the idiomatic predicate shape:

* A `SelState` value carries selection count and a flag byte.
* Two capability masks are passed in; when the selection is empty or a required
  capability bit is absent, the action is disabled.
* Command-specific cases then refine: diff filter toggles, previous/next
  difference (requires a row), edit-then-open (delegates to the command handler
  over `Cmd_Edit`/`Cmd_OpenFile`), open-with, revision sync, refresh-item
  (requires a row property), diff-list printing, and radio-style checked state
  for view-mode/filter toggles.
* Some actions are disabled only after the responder reports not-enabled, so
  the handler sees a pre-enabled action.

## 3. Dynamic labels and menu text

* `CmdAction` keeps three default-text slots (`defaultMenuText1`,
  `defaultMenuTextN`, `defaultMenuText1Anon`) plus `specialMenuText`.
  `actionText()` selects the right variant; `setActionText` overrides it.
* `DefineTabCommands` sets each tab action's text from a translated literal and,
  for History, also sets the default menu text from the current text.
* When a tab command is created with a shortcut, the shortcut's portable string
  is appended to the tooltip automatically.
* On validation, text can be replaced from the responder, which is how
  `Refresh '<name>'`, `Edit <type>`, `Switch to <name>` and similar labels are
  produced without rewriting the action.
* Shortcut text uses `QKeySequence::toString`, and the tooltip is set from the
  descriptor.

## 4. Menus and menu ownership

* The window menu bar is built programmatically in `UIWorkspace2`
  (`initMenuBar`), with menu objects named `FileMenu`, `EditMenu`, `SearchMenu`,
  `ViewMenu`, `ActionsMenu`, `ConnectionMenu`, `ToolsMenu`, `WindowMenu`,
  `HelpMenu`, `ReloadMenu` (names as reported by the roadmap pass).
* Menus are **built from action groups**, not from a declarative resource:
  `WindowCommands()` returns the window's `ActionStore`; submenus are populated
  from it. This is why menu assignment of individual labels could not be read
  from the binary as a tree.
* `onAboutToShowViewMenu` / `onAboutToShowToolsMenu` repopulate dynamic parts
  (view toggles, tools, HTML entries) at show time.
* The Window menu is fed by `WindowManager::getVisibleWindows()` and window
  registration state.
* The tab strip also has an "available tabs" menu built from
  `UITabsMenu::viewTabActions`, `UITabsMenu::repoActions`,
  `HTMLTabActionManager::actions`, then pruned with
  `UITabsMenu::removeActionsForOpenTabs`. The "+" add-tab button is visible only
  when that menu is non-empty.

## 5. Context menus

* Tab strip: custom context menu with **Undock Tab** and **Close Tab** only
  (`Cmd_UndockTab`, `Cmd_RemoveTab`), cloned from the window action store with
  the tab index in the action data. Enabled only when a tab is under the cursor
  and the connection is usable.
* View context menus: actions come from the same store; context-menu
  *configuration* is user-editable (Preferences → Context Menus), which can
  insert items/separators, reorder and reset. That editor is data, not a fixed
  menu.
* Some menus are built per object type (`NamedFiltersMenu`,
  `Gui::SortMenuItems`, `Gui::DirectoryFilterMenu`, `ShowIn` submenu, `Open
  With` submenu).

## 6. Selection

`Gui::SelectionManager` is the single selection authority:

* `itemSelected` (single), `itemsSelected` (multi), `itemChangeRequested`
  (request a change of the current object), `pendingSelectionRequested`
  (switch tab to a pending object), `currentObjects()`,
  `mostRecentlySelectedObjects()`, `selectedObject(s)`, `reset`.
* `requestItemChange` / `requestPendingSelection` are the deferred paths used
  when a selection must first open/synchronise a page.
* Views connect their Qt selection model (`QItemSelectionModel`) to the
  manager; `UIWorkspaceWidget` wires both trees into it.
* Standard Qt extended selection is used (`QItemSelectionModel`), so Ctrl-toggle
  and Shift-range are available wherever the view enables them; exact per-view
  flags were not enumerated. `SelectionManager` also exposes command dispatch
  helpers (`handleFileSpecCommand`, `handleObjectCommand`,
  `handleSpecCommand`) that translate a selection into a command on the right
  object class.

## 7. Mouse, drag-drop and double-click hooks

`FolderView` implements the interaction surface directly:

* `doubleClicked(QMouseEvent*, int)` — double-click dispatch (object-type
  dependent behavior is configured in `DoubleClickBehavior.xml`).
* `contextMenuRequested`, `mouseMove`,
  `dragEnterEventPane`, `dragMoveEventPane`, `dropEventPane`,
  `createDragCommand(QDropEvent*, int)` — drag/drop with a command abstraction
  rather than hard-coded moves.
* `doAction(StringID, QVariant)` / `actionActivated` — single dispatch point for
  view commands, including actions that change the current directory or pane.
* `rowToMenuType`, `getScope`, `rootForViewType` select the menu/operation
  context from the row and current scope.

The behavior toggles behind these hooks are the known preferences
`MoveOnFileDragAndDrop`, `DiffOnFileDragAndDrop`, `IntegrateOnDirDragAndDrop`
and the `DoubleClickBehavior.xml` matrix. The hooks exist in code; the matrix
values are configuration, not compiled logic.

## 8. Default tab shortcuts (roadmap-changing)

`DefineTabCommands` stores each tab action's default shortcut as a Qt
key+modifier integer (`0x04000000` Ctrl, `0x02000000` Shift, `0x08000000` Alt,
low bits = Qt key). Decoded from the descriptor stores, in descriptor order:

| View | Default shortcut | Value |
|---|---|---|
| Pending Changelists | Ctrl+1 | `0x04000031` |
| Submitted Changelists | Ctrl+2 | `0x04000032` |
| Branch Mappings | Ctrl+3 | `0x04000033` |
| Labels | Ctrl+4 | `0x04000034` |
| Workspaces | Ctrl+5 | `0x04000035` |
| Jobs | Ctrl+6 | `0x04000036` |
| Streams | Ctrl+7 | `0x04000037` |
| Groups | Ctrl+8 | `0x04000038` |
| Remote Mappings | Ctrl+8 (same value; medium) | `0x04000038` |
| Depot Tree | Ctrl+9 | `0x04000039` |
| Workspace Tree | Ctrl+0 | `0x04000030` |
| Find File | Ctrl+Shift+F | `0x06000046` |
| Stream Graph | Alt+7 | `0x08000037` |
| Repos | Alt+8 | `0x08000038` |
| Git References | Alt+9 | `0x08000039` |
| Files in Folder, History, Log, Dashboard | none | `0` |

The encoding is corroborated independently: the submit window constructs its
Find action with `0x04000046`, which is Ctrl+F, matching the same key-int
scheme.

Caveats: the table could not be read as raw bytes (Ghidra block read returned
zero bytes), so values come from decompiled stores; one entry (`Ctrl+8`) appears
for both Groups and Remote Mappings. Treat the exact Ctrl+8 assignment as
medium confidence. The shortcut context is `Qt::WindowShortcut`.

**Implication:** the roadmap's statement that the reference reserves
`Ctrl+Shift+1…9` and `Ctrl+Alt+1…9` for tabs is wrong (see §9), and ForceCraft's
current `Ctrl+1…7` tab shortcuts are actually *closer* to the reference than
assumed — but the reference assigns them to Pending/Submitted/Branch/Labels/
Workspaces/Jobs/Streams, and uses Ctrl+9/Ctrl+0 for the two trees.

## 9. Reserved shortcut families (correction)

The global initializer of `ShortCutCmds.cpp` constructs two families:

| Family | Meaning |
|---|---|
| Ctrl+Shift+1 … Ctrl+Shift+9 | **Bookmarks 1–9** (`SHCT_BOOKMARK_n`) |
| Ctrl+Alt+1 … Ctrl+Alt+9 | **Favorite connections 1–9** (`SHCT_FAVCONNECTION_n`) |

`UIWorkspace2::setupBookmarkShortcuts` and `setupConnectionShortcuts` install
them. They are **not** tab select/tear-off shortcuts. Shortcut assignment that
collides with a reserved family is rejected by the shortcut editor with the
message "This key combination is reserved for %1 shortcuts".

## 10. Shortcut editing and storage

* `Gui::ShortcutManager` builds a table of `CmdAction`s
  (`buildShortcutTable`, `insertTableRow`, `populateStaticList`,
  `doShortcutConflictSetup`, `checkXMLExists`, `shortcutResolve`,
  `checkShortcutStatus`).
* Overrides live in `ApplicationShortcuts.xml` under
  `ApplicationShortcuts.xml:<command-or-tool>`.
* The custom-tool shortcut list is refreshed from `reference clientTools` and
  `ToolsShortcuts` (`getUnlinkedShortcutList`), so custom tools participate in
  the same conflict checking.
* The editor supports use-default, clear, undo/redo, conflict reassignment and
  reset-all (roadmap inventory, consistent with these APIs).

## 11. Action families observed

Grouped by the tables and handlers in the binary:

* **Application**: open/add/manage connections, connection wizard, environment
  settings, customize, HTML action/window/tab/alert managers, go-to, reload.
* **Window**: bookmarks manager, admin, close/logoff/reconnect (incl. code review service and
  reference search reconnect), charset, password, tear-off, toggles (address bar, detail
  pane, tabs, tooltips), info/debug/what's-new/MOTD, dock/undock/remove tab,
  add-files wizard.
* **Tab/View**: the 19 tab descriptors above, plus show-tab-and-query variants
  (same data, used when a view must open with a query).
* **Spec forms**: new/edit/delete for branch, client/workspace, job, label,
  pending change, stream, remote, repo, user, group.
* **File/folder**: get latest/revision, sync, remove from workspace, delete
  local, checkout/open, mark add/delete, revert, move to changelist, resolve,
  re-resolve, reconcile, shelve/unshelve/delete shelf, make shelf global,
  change filetype, lock/unlock, merge/integrate/copy/branch, rename/move, undo,
  clean, label.
* **Filters/search**: find, find file, find in streams, go to, filter
  depot/workspace, per-view filters, save/manage filters, clear/refresh filter,
  sort by, show files/streams/graph as.
* **Connection**: open connection, recent/favorites, set up, close, logoff,
  reconnect, charset, switch/edit/new workspace, edit user, change password.
* **Tools**: administration, diff files against, revision graph, time-lapse,
  bookmarks, manage tools (custom tools, HTML windows/tabs/actions), environment
  settings.
* **Help**: help, what's new, MOTD, system info, debug info, update check,
  about.

The full label inventory (791 candidates) remains in the roadmap; this chapter
adds the execution model behind them.
