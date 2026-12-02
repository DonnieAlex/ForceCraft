# Views, columns, sorting, and filters

## 1. The generic spec-list view

Most non-file views are the same class with a different object type:
`UISpecList`. `UISpecList::Create(ShowPage, workspace, query, parent)`,
`UISpecList::init`, and `createListWidget(workspace, objectType, parent)`
produce the per-type list widget.

Construction sequence (`UISpecList::init`):

1. `UITabFloater::init` (the view is itself a tab page).
2. Icon and window title from `ViewToObjectType(page)` plus
   `Gui::ObjectIconManager::FormIconFileName`.
3. `DetailSplitter` named `<pageStringName>Splitter` (the splitter state key).
4. Page-specific header blocks:
   * Workspaces page (type 6): a `select_workspace_widget` containing a
     read-only workspace line edit, labels, and a stream-selection link; hidden
     unless needed.
   * Streams page (type 0x0f): a "select stream" block with labels and a link.
5. List widget created and added to the splitter; the page's default query is
   applied through a virtual (`defaultQuery()`).
6. `DetailSplitter::init(..., "%:SpecLists/%1/Splitter", icon, 2)` — per-view
   splitter persistence, mode 2.
7. List selection signals wired to `handleSelectionChanged` and
   `handleSelectedItemsChanged`; the filter widget's visibility toggle wired to
   `DetailSplitter::setFilterVisible`; list clear wired to `handleClearSelection`.
8. Pending list (type 10) creates a **sort button** in the tab's per-tab toolbar
   (a small horizontal frame registered via `UITabFloater::setTabToolbar`).
   In picker mode (type 0x10), the sort button is made visible, commit filters
   are disallowed, and the `ShelvedCheckBox` option is hidden.
9. `RevDetails` is created as the bottom splitter pane.
10. Pane visibility flags passed to `RevDetails::init(workspace, flags, type)`:
    * submitted/pending-related object types: a base mask plus the `Jobs`
      feature bit, and a diff pane included only if
      `Gui::Workspace::showDiff()` is true;
    * other types: a smaller base mask (differing for workspace objects).
11. `FormDetailsPane` edit buttons are made auto-default and wired to
    `handleEditClicked`; when the list is embedded (picker), those buttons are
    hidden instead.
12. `Gui::DetailButtonBar` is added (details/filter toggles and counts).

`enablePage`/`isPageEnabled` plus `Gui::Features::isPageEnabled` gate which
views can exist at all.

### 1.1 Page type → object type

| Page | Object type used for list/columns | Confidence |
|---|---|---|
| Submitted changelists | submitted-change type | high (addPage/`ViewToObjectType`) |
| Pending changelists | pending-change type | high |
| Workspaces | client type | high |
| Branch mappings | branch type | high |
| Labels | label type | high |
| Jobs | job type | high |
| Streams | stream type | high |
| Remote mappings | remote type | high |
| Repos | repo type | high |
| Git references / graph-ref | graph-ref type | high |
| Files in Folder / History / file finder | file or folder types through their own viewers | high |

Numeric object-type ids recovered from `ViewToObjectType` and `UISpecList::init`
(7 and 1 for the change families, 6 for clients) are implementation detail; the
mapping above is what matters for a port.

## 2. Column model

### 2.1 Default columns

`Obj::ColumnList::setFromPropertyList()` is the authority:

1. It snapshots the current `ColumnData` list (order and per-column state).
2. It asks `Obj::ObjectTypeRegistry::propertyKeysForLists(stash, objectType)`
   for the ordered list of property keys.
3. If the key list differs from the current column property list, it removes all
   columns and re-inserts `ColumnData` entries in the registry order.
4. Each column's display name is the property's translated label
   (`headerData` / property metadata); user columns can be prepended/inserted.

`ObjectTypeRegistry::propertyKeysForLists` resolves an object type to a
per-type property source and filters it through two callbacks (an include/key
provider and an exclusion list), then `PropertyKeysFromMetaObject` normalizes
the result. In practice:

* default column order = the object's Qt meta-property declaration order,
  filtered per server capability and by a hard exclusion list;
* form-like objects use `PropertyKeysFromForm` instead;
* the special object-type value `0x22` yields an empty list.

Consequence: default columns are not a fixed hand-written table in the UI code;
they follow the model class and the server's supported property set. A port can
choose an explicit ordered schema, but must then implement its own
migration/visibility rules (below) to match behavior.

### 2.2 Per-column data

`Obj::ColumnData` carries the property key, label, and presentation state
(visibility, width and similar). `Obj::UserColumn` supports user-defined extra
columns (prepend/insert by key or column). `ColumnList` exposes
`indexFromProperty`, `propertyFromIndex`, `columnData(index, role)`,
`setColumnData`, `appendColumn`, `appendUserColumn`, `insertUserColumn`,
`prependUserColumn`, and `setPropertyType`.

Property values are read through a property-reader abstraction
(`QueryPropertyReader`, `QObjectQueryPropertyReader`), so filters, sorting and
column display share one value source.

## 3. Column persistence (header state)

`Gui::PreferenceHeaderView` is the `QHeaderView` subclass used by list views.

Save (`saveHeaderState`), only if a per-view "persist" flag is set and the model
has more than one column:

| Key | Content |
|---|---|
| `%:Windows/<winKey>/HeaderState` | `QHeaderView::saveState()` byte array (order, widths, hidden sections) |
| `%:Windows/<winKey>/VisibleProperties` | ordered list of property names of all **non-hidden** columns |
| `%:Windows/<winKey>/ShownPropertiesHidden` | the view's hidden-but-listed property names (its internal list) |

Restore (`restoreHeaderState`):

1. Read and apply `HeaderState`. If absent/invalid, stop.
2. Read `ShownPropertiesHidden`, de-duplicate, store.
3. Read `VisibleProperties`, de-duplicate.
4. If the visible list is empty → immediately re-save (capture defaults).
5. If the saved visible count differs from the current column count, iterate all
   columns, get each column's property name, hide it when the name is not in
   `VisibleProperties`, then re-save.

Mechanics worth copying:

* persistence is **by property name**, not index, so new/removed columns and
  reordered schemas survive;
* unknown saved names are simply ignored (column hidden if it is not in the
  list), and a schema change triggers an automatic re-save;
* widths/order come from the opaque header state, so the model must be built
  before restore;
* the header's `objectName` is the window/tab key used in the path.

## 4. Sorting

`Gui::SortMenuItems::addFileDetailItems` builds the "Sort By" menu from the same
property vocabulary, and tree sorting is driven by `WorkspaceViewOptions`
(`sortOptionChanged`, `sortOrderChanged` → `DirectoryTreeView::sortTree`,
`sortOrderChanged`). List-view sorting uses the model's sort role over the
property reader; the header click toggles ascending/descending (Qt default) and
the header context menu lists columns. Sort state is **not** among the
header-state keys; it appears to live with the per-view query/filter state
(`FilterEditorValues` and named filters). That last point is inferred, not
proven by a decompiled writer.

## 5. Filters

### 5.1 Widgets

`UIFilterWidget` hosts the filter editor. `DetailSplitter` owns filter
visibility (`setFilterVisible`), and the filter widget's toggle signal is wired
to it. `UISpecList` exposes `filterWidget()`, `hasFilter()`, `setHasFilter()`,
`resetFilters()`, plus `saveFilter`, `manageFilters`, `refreshFilter`,
`clearFilter` command handlers in the workspace window.

Per-view persistence:

| Key | Content |
|---|---|
| `%:SpecLists/<page>/Splitter` | list/details/filter splitter state |
| `%:SpecLists/<page>/FilterEditorValues/<field>` | last editor values per field |
| `%/filters.xml` | per-connection filter file (used by the filter manager) |
| `reference clientfilters.xml` | named/last-used/checkbox filters |
| `reference clientfilters_p4search.xml` | the same for the reference search engine |

`reference clientFilters` API shape (observed):

* `getFilterList(objectType, kind)` / `setFilterList(...)`
* `getLastFilter(objectType, kind)` / `setLastFilter(...)`
* `getFilterChecked(...)` / `setFilterCheckBox(objectType, kind, bool)`
* `xmlKindTag(kind)`, `listTagFromType(objectType)`

So saved filters are keyed by **object type × filter kind** (named, last-used,
checkbox), with separate files for local query vs reference search.

`NamedFiltersMenu::CreateNamedFiltersMenu(parent, workspace, objectType)` and
`CreateFileSearchesMenu(parent, workspace)` build menus from `QueryDef` /
`QueryFolder` structures; `buildDefinition` and `buildFolder` turn a stored
definition into menu entries. `querydefClicked` applies the saved query.

### 5.2 Query model

* `Query` holds a list of `QueryExpression` plus compound/comparison types.
* `QueryExpression` supports `type`, `value`, `allowEmpty`, `isEmpty`, `isNull`,
  evaluation against a `QueryPropertyReader`, variable substitution,
  aggregation over values, and cached aggregate lists (string/date/long long).
* Per-view "query editor delegates" own the allowed field/operator vocabulary
  and the display/parse mapping for sentence keys:
  `FD_QueryEditorDelegate`, `ChangeQueryEditorDelegate`,
  `ClientQueryEditorDelegate`, `JobQueryEditorDelegate`,
  `LabelQueryEditorDelegate`, `BranchQueryEditorDelegate`,
  `GroupQueryEditorDelegate`, `FormDescQueryEditorDelegate`,
  `FindFileQueryEditorDelegate`, `PendingChangeQueryEditorDelegate`,
  `P4QueryEditorDelegate`, `reference searchQueryEditorDelegate`.
  Each implements `allowedSentenceKeys`, `displayableValue`, and
  `queryForSentenceKeysAndDisplayValues`.
* This is why filter fields/operators differ per view while the editor UI is
  shared, and why saved filters can be stored as human-readable sentences.

### 5.3 Operators and modifiers (confirmed vocabulary from strings)

`is`, `is not`, `contains`, `does not contain`, `starts with`, `ends with`,
`is empty`, `is not empty`, `match any of`, `is any of`, `is between`,
`the exact word`, `word starting with`, `word ending with`, `Checked`,
`Unchecked`, `Partial`, `Any Field`. Plus whole-word/case handling, the
search-engine chooser (local vs reference search), and the named-filter commands.

Per-view special controls observed in code or strings: pending "shelved only"
checkbox and preview changelists; workspace "available on this computer" /
"from all servers" / unloaded; streams "show deleted", stream-type picker,
deep-integration inclusion; file views "highlights only", "hide unchanged",
"show files not in depot", "show hidden", tree restriction by depot/stream
type; jobs job-view queries; labels global-label toggle.

## 6. Details panes

`RevDetails` composes `RevPane` subclasses into a details area:

`RevDetailsPane`, `ReferenceDetailsPane`, `CommitDetailsPane`, `RevIntegPane`,
`RevLabelsPane`, `FolderDetailsPane`, `FolderFilesPane`, `CommitFilesPane`,
`FileDetailsPane`, `CheckedOutByPane`, `FilePreviewPane`,
`StreamRevPreviewPane`, `DiffLegendPane`, `FormDetailsPane`,
`ChangelistDetailsPane`, `JobsRevPane`, `DiffRevPane`.

Mechanics:

* Pane visibility is a bitmask passed to `RevDetails::init`; the mask varies by
  object type and by features (`Jobs`) and workspace diff state.
* `RevDetails::pane(mask)` returns a pane (e.g. `0x100`, `0x400` form-details
  panes) so callers can wire edit buttons or hide them.
* `RevDetails::filterChanged` forwards a text to
  `UIListWidget::updateDetailsFilter` (details-level quick filter).
* `Gui::DetailButtonBar` adds the Show/Hide Details and filter toggles and the
  optional item counts on tabs (`Show item counts on tabs for the details
  sections`).
* The details tab strip is `Gui::DetailTabs` (a `QTabWidget` with custom
  `initStyleOption`/`tabSizeHint`), plus `DetailButtonBar`.
* `DetailSplitter` persists its own state and its filter visibility; mode 2 is
  used for spec lists.

## 7. Empty states and counts

Static strings confirm the empty/count vocabulary used by the views:
`No Items Available`, `There are %1 revisions in this label.`,
`There are %1 files in this changelist.`, `No revisions to graph.`,
`No bookmarks`, `No files found to rename/move.`, `All files were unchanged.`,
`No files available from server…`, and the setting
`Show item count on tabs for the details sections`. The counts are produced by
the list/details models, not by hard-coded labels.

## 8. Practical port checklist

1. Use a stable page key per view, not a numeric enum, for all persistence.
2. Build columns from a declarative ordered schema and persist
   `{headerState, visible names}`; migrate by name.
3. Share one filter widget across views, with per-view field/operator
   delegates.
4. Persist filter editor values per view/field and saved filters per
   object type × kind, with a separate store for server-side search.
5. Treat the details strip as a splitter with a pane mask, a details tab bar, a
   button bar, and a details-scoped quick filter.
6. Give the pending list its own sort button in the tab toolbar; do not put it
   in the global toolbar.
