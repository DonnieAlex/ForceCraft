# Dialogs, editors, and workflows

This chapter describes structure, state and data flow. It deliberately omits
code, exact widget metrics and vendor text.

## 1. Common dialog substrate

* `UISpecWindow` / `UIFormWindow` provide the base for form/spec editing
  (title, save/cancel, validation, "open save message" result codes).
  `UISubmitWindow` is a `UISpecWindow`.
* `UITabFloater` is the base for tab pages; several dialogs are also hosted as
  floating pages.
* `Gui::WindowManager` registers dialogs and restores geometry by object name.
* A generic "save message" flow returns three outcomes used by submit:
  * save-only (`0x400000`) — persist the form and keep the window open;
  * abort/no-op (`0x800000`) — nothing to save;
  * otherwise the caller proceeds with the primary action (submit).

## 2. Submit window (`UISubmitWindow`)

### 2.1 Composition

`init(workspace, form, mode)` builds the window from the pending change:

* A top row with a **stream checkout checkbox** (`StreamCheckBox`) and, when a
  stream is checked out, an icon+text stream field (`StreamField`).
* Four collapsible sections, each with a container and a details/edit area:
  * `files` / `fileContainer`
  * `shelved` / `shelvedContainer`
  * `options` / `optionsContainer`
  * `jobs` / `jobContainer` (only when the `Jobs` feature is enabled)
* Section expansion is persisted at
  `%:SubmitWindow/ShowOptionsPane` and `%:SubmitWindow/ShowJobPane`
  (files/shelved/jobs/options section state is also part of the generic
  pending-change dialog keys; see §3).
* A **code review service review block**: a blocker label (`reviewBlockersLabel`), a message
  browser (`reviewMessagesTextBrowser`) and an "open review" button
  (`opencode review serviceReviewButton`), populated from the code review service review relation. This is
  separate from the submit validation block.
* Validation/status labels:
  * `filesNeedSync` — files not at head
  * `needsResolve` — unresolved files
  * `filesAreLocked` — locked by others
  * `filesAreMoved` — moved/renamed conflicts
  * `filesAreDeleted` — deleted files in the set
  * `filesTextEdit` / `shelvesTextEdit` — counts/summaries
  * `shelvedFilesPresent` — shelved items exist
* File/job/shelved lists are added through `addFileListWidget`,
  `addJobListWidget`, `addOptionsListWidget`, `addShelvedListWidget`; files and
  jobs can be added/removed with `addFiles`, `addJobs`,
  `addSelectedJobs`, `deleteSelectedShelves`.

### 2.2 Validation (checkSaveChange)

The window decides whether a "save description" prompt is needed before
submitting:

1. If the pending change still has its default name and no file is checked, the
   result is "nothing to save" (proceed/close path depends on flags).
2. Otherwise: compare the trimmed description with the stored description and
   check whether the file list has any checked item.
3. If description is empty and no file is checked, call the base
   `openSaveMessage`:
   * `0x800000` → return "no action";
   * `0x400000` → save the form only and return "saved";
   * otherwise → invoke the window's primary action virtual (submit).
4. A "last submitted" change pointer and an in-flight flag guard re-entry.

### 2.3 Submit result (changeSubmitted)

`changeSubmitted(change, message, ok)`:

* clears the in-flight flag;
* ignores the callback if the change is no longer the window's current change;
* on failure: re-enable the window and re-save the change (leaving the dialog
  usable);
* on success:
  * marks the stream dirty (`Stash::dirtyStream`);
  * sets a "submitted" flag;
  * follows the post-submit path: resolves the submitted-change action/window
    (the "Submitted Change" identifier appears here) and optionally evaluates
    the user's HTML post-submit action. If a `posturl` action exists, its URL is
    validated against the HTML tool allow-list, the `change` variable is
    substituted with the submitted change, and the action is launched.
  * The exact ordering of "open submitted change" vs "run posturl" is inferred;
    both are present in this handler. (medium confidence)

### 2.4 State machine

```
open(form)
  ├─ edit description/files/jobs/shelved/options
  ├─ cancel → dialogCancelled (prompt if dirty)
  └─ submit
       ├─ validation fails → focus/notify, stay open
       ├─ save-message asks → save-only → stay open
       └─ submit request
            ├─ failure → re-enable, re-save change, stay open
            └─ success → mark dirty, open submitted change, optional posturl
```

The dialog owns a working copy of the `PendingChange` and only persists through
the agent; it does not mutate server state directly.

## 3. Pending-change editing

* `Gui::PendingChangeDialog` is the compact "describe a pending changelist"
  dialog: prompt label, pending-change combo (`pendingCombo`), description area,
  "don't show again" checkbox, button box. Size persists at
  `ApplicationSettings.xml:PendingDescriptionDialog/Size`.
* The larger pending editor uses four collapsible sections whose expanded state
  is persisted in **`ApplicationSettings.xml`**:
  `PendingChangeDialog/DescriptionExpanded`, `FilesExpanded`,
  `JobsExpanded`, `ShelvedExpanded`.
* `UISpecList` for pending creates the per-tab sort button, and the pending
  details use `ChangelistDetailsPane`, `CommitFilesPane`, `JobsRevPane` and a
  shelved list.
* Editing path: change the working copy → save through the pending-change agent
  → refresh the list model; moving files between changelists uses the
  `MoveToChangelist`-style command on the selection.
* The default-changelist name is produced by `PendingChange::DefaultName`;
  submitting or saving an unnamed changelist is what triggers the description
  prompt.

## 4. Shelving and unshelving (`ShelvingDialog`)

`ShelvingDialog(workspace, description, objects, mode, flag, parent)` supports
several modes (shelve, unshelve, delete shelved, and stream-spec variants).

Composition (from layout construction):

* A mode-dependent title/description area.
* A file/stream selection list with check states (`filesClicked`,
  `checkChecked`, `checkSelection`, `handleCheckStateUpdate`).
* A changelist chooser (`createNewChange`, `UnshelveCombo`) and a "use mapping"
  checkbox (`UseMapCheck`).
* Optional **branch/stream picker** frames (`BrowseBranchButton`,
  `BrowseStreamButton`, `createStreamFrame`) for shelving/unshelving against a
  branch or stream.
* Optional **users/groups frames** (`createUsersFrame`, `createUsersView`,
  `addUserListWidget`, `addSelectedUsers`, group browse) used by stream shelves
  and review assignment.
* A review block (`ReviewDescription`, `reviewersWidget`,
  `addChangeToReview`) for code review service.
* Checked-out-file warning (`displayCheckedOutDialog`) and an
  unshelve-sideways affordance (`UnshelveSideways`).
* Source detection (`findPotentialSource`, `doInitialSelection`,
  `initialSelection`) picks a plausible source changelist for unshelve.

Behavior flags (stored app-wide under `Shelving/`):

| Key | Effect |
|---|---|
| `RevertAfterShelving` | revert files after a successful shelve |
| `RevertAndDeleteAfterShelving` | revert + delete after shelve |
| `RevertCheckedOutBeforeUnshelving` | revert checked-out files before unshelve |
| `DeleteShelvedFilesAfterUnshelving` | remove the shelf after unshelve |
| `OverwriteWorkspaceFilesWithUnshelvedFiles` | overwrite local files |
| `DontShelfUnchangedFiles` | skip unchanged files |
| `PromoteShelf` | make shelf global/promoted |

Per-connection default: `%/WorkspaceSettings.xml:ShelveDialog/ChangeDefault`.

State machine:

```
shelve:   select files → optional target change/stream → validate
          → shelve op → on success optionally revert/delete → close/refresh
unshelve: select shelf → choose target change/stream → check conflicts
          → unshelve op → optional delete shelf / overwrite → close/refresh
delete:   select shelf → confirm → delete op → refresh
```

## 5. Resolve (`ResolveDialog`)

`ResolveDialog::init(workspace, automatic, paths, records)` builds a two-page
wizard using an `ActionStack`:

1. **Auto page** (`AutoPage`):
   * method radios (`autoMethodRadioButton`, `interactiveMethodRadioButton`);
   * accept strategies: safe, merged, source, target, merged-with-markers
     (`autoAcceptSafeButton`, `autoAcceptMergedButton`,
     `autoAcceptSourceButton`, `autoAcceptTargetButton`,
     `autoAcceptMergedWithMarkersButton`);
   * "save as default" (`saveAutoOptionButton`) and "do auto resolve"
     (`doAutoResolveButton`);
   * an over-limit message list (`overFilesLimitTextList`) when the file count
     exceeds the auto-resolve threshold.
2. **Interactive page** (`InteractivePage` / `InteractiveStack`):
   * resolve-record list (`resolveRecordListView`) with a selection menu
     (`listSelectionMenuButton`);
   * embedded content diff (`contentDiffContainer`, `ContentBaseLabel`) with
     left/right/merged accept buttons
     (`interactiveAcceptSourceButton`, `interactiveAcceptTargetButton`,
     `interactiveAcceptMergedButton`);
   * "run merge tool" (`interactiveRunMergeToolButton`), an additional-actions
     menu (`additionalActionsMenuButton`), and recommended-merge icon;
   * binary-as-text checkbox (`binaryAsTextCheckbox`);
   * filetype examples for source/target/merged.
3. A small `DummyPage` is used before the stack is populated.

Actions: `acceptYours`/`acceptTheirs`/`acceptMerged`, `autoResolve`,
`editYours`/`editTheirs`/`editMerged`, `diffBaseSource`, `diffBaseTarget`,
`diffMergeBase/Source/Target`, `diffSourceTarget`, `containsConflictMarkers`,
`handleReAddWarning`, `handleResolveReady`, `handleResolvesDone`,
`enableResolveButtons`, `externalMergeFinished/Error`.

Persisted prefs:

* `ApplicationSettings.xml:ResolveDialog/AutoResolvePref`
* `ApplicationSettings.xml:ResolveDialog/MergeBinaryAsTextPref`
* `ApplicationSettings.xml:ResolveDialog/IngoreFlag` (spelling as shipped)
* `ApplicationSettings.xml:IntegResolveDialog/LineEndingFlag`

State machine:

```
open(records)
  ├─ automatic == true  → auto page
  │     ├─ choose strategy → do auto resolve
  │     └─ over limit → block/notify
  └─ interactive → per record
        ├─ accept source/target/merged → mark resolved
        ├─ run external merge → process exit → refresh record
        └─ re-resolve / skip → update list
  → all records resolved → enable accept/submit path → close → refresh
```

## 6. Merge and diff

### 6.1 Merge

`MergeDialog` is a workspace-owned merge window (three-pane merge with base,
source, target, merged). Persisted keys:

* `ApplicationSettings.xml:Windows/Merge/WindowGeometry`, `WindowState`,
  `ShowBase`
* `ApplicationSettings.xml:MergeTopSplitter`, `MergeSplitter`
* `MergeSettings`, `MergeWindowSettings`
* `ApplicationSettings.xml:DiffAssociations`, `MergeAssociations` (per-extension
  tool association)
* `ApplicationSettings.xml:Windows/MergeDiff/ShowSyntaxHighlighting`,
  `ShowLineNumbers`

Argument semantics (base/source/target/merged) are validated by the merge
preferences page (`MergePage`, `MergePrefPage`); `DontLeaveEncodingToMerge` and
`CachedInternalMergePath` affect invocation.

### 6.2 Diff

`UIDiffDialog` is a thin window (object name `diffDialog`) hosting
`P4Diff::ListView`. That list view is a **virtualized chunk container**, not a
plain text widget:

* a tree of `TreeNode`s keyed by path segments;
* chunk widgets are created/laid out lazily (`layoutAllWidgets`,
  `invalidateLayout`, `saveAllWidgetPositions`, `pinTheHeaderWidgets`);
* `scrollContentsBy` repositions only visible chunk widgets;
* delegate callbacks iterate paths in order (`forEachPath`).

Persisted keys:

* `ApplicationSettings.xml:Windows/Diff/WindowGeometry`, `WindowState`,
  `DiffCombined`
* `ApplicationSettings.xml:DiffSplitter`
* image diff: `Windows/ImageDiff/{WindowGeometry,WindowState,DiffCombined}`
* folder diff: `FolderDiff/*` (filters unique/move/identical/content, case
  sensitivity, option history) and `DiffOnFileDragAndDrop`

Diff features evidenced by classes/keys: combined vs split (`DiffCombined`),
file summary list with status/context, chunk navigation
(`prev/next difference`), line numbers/syntax highlighting (merge-diff keys),
image diff with bounds (`ImageBoundsDialog`, `DontAsk::ImageDiffDialog`).

### 6.3 Merge/diff data flow

Both operate on `Obj::DiffQuery` / `Obj::FileRevision` objects. The query
resolves revisions (head/have/selected/shelved), fetches contents through the
stash, and the UI builds a chunk model. Saving a merge writes the merged file
and then marks the resolve record resolved; the resolve dialog refreshes its
list from the agent result.

## 7. Revision graph and time-lapse

### 7.1 Revision graph

The graph window is `UIGraphRefWindow` for graph-ref pages (type 0x17) with a
dedicated `StreamGraphWidget`-style graphics surface; the file revision graph is
a separate window class exposed through the `RevGraph` winKey. Persisted state:

`ApplicationSettings.xml:RevisionGraph/` —
`HighlightExcludesIgnoreActions`, `FileRenamesCollapsed`,
`CompressedIntegrationHistory`, `ShowFileFilterTree`, `FilterWindowGeometry`,
`MainWindowState`, `DetailSplitter`, `FilterSplitter`, `MainSplitter`,
`GraphLimitBranchHistory`.

Mechanics: a filter pane (branch/date/change/client/delete), a details pane,
a main graph splitter, file-filter tree toggle, compressed integration history,
rename collapsing, and a branch-history limit. Zoom/export are toolbar
commands over the graphics scene.

### 7.2 Time-lapse (TLV)

`TLVWindow` is a tool window (`createToolbar`, `createPopupMenu`) with:

* a range/selection model with three slider modes: single, left edge, right
  edge (`SELECTION_LEFT/RIGHT`, `SLIDER_LEFT/RIGHT/SINGLE`), plus
  `setSelectedLineNumber` and `rangeChanged`;
* mode switching (`modeChanged(int)`), view-by selector, bounds controls;
* annotate runs (`runAnnotate`, `handleAgentDone`) to compute per-line
  revision/author/age;
* `saveSplitterState` / `restoreSplitterState` for the text/diff splitters;
* a "deep" action (`deepActionTriggered`) for the deep/originating-changelist
  mode;
* an image TLV variant with interval, snap-to-revision and per-extension
  enablement.

Persisted keys:

`ApplicationSettings.xml:TimelapseView/` — `ViewBy`, `Mode`, `BoundsType`,
`BoundsCount`, `BoundsPrompt`, `ShowAging`, `ShowLifetimes`, `ShowUsers`,
`ShowLineNumbers`, `WhitespaceOption`, `Deep`, `EnableImageTLV`,
`ImageTimeInterval`, `SnapToRev`, `ImageTLVExtension/%1`;
splitters `%:TimelapseView/VSplitter`, `%:TimelapseView/HSplitter`.

## 8. File viewer, history, find file, preview

* `UIFileViewer` (page type 2) is the folder/file content viewer with list and
  thumbnail modes; it has its own tear-off button and `tearOff` command.
  Thumbnail/preview sizes and preview behavior are preference-driven
  (`Thumbnails`, `maxPreviewSizeLineedit` in the roadmap inventory).
* `UIHistoryViewer` (type 3) hosts file/folder history, with
  `FolderHistoryView`/`FolderHistoryList` and `FileHistoryTreeView`; mode
  persists at `ApplicationSettings.xml:FolderHistoryViewer/Mode`.
* `UIFileFinder` (type 4) hosts the find-file query and results.
* `FilePreviewPane` / `StreamRevPreviewPane` are details panes, not tabs;
  `MarkdownPreviewing` appears as a distinct preview mode.
* `StreamGraphWidget` (page type 0x15) has node selection, navigator window,
  istat refresh, copy/merge hints, depot/stream filters, scale-down factor,
  and persisted `StreamGraph/GraphQueryState` + `GraphWorkflowState`.

## 9. Workspace and spec editors

* Workspace editor: `WorkspaceDialog`, `UIConfigurationWizard`,
  `UIWorkspacePage`, `UIChooseStreamPage`, `UIChooseDepotTypePage`,
  `ClientCreateUpdateDialog`, `NewWorkspaceNameDialog`, `UIMoveDialog`.
  Keys: `ApplicationSettings.xml:WorkspaceDialog/*`,
  `WorkspaceToolBar`, `CreateUpdateLastSetting`, `PromptWorkspaceName`,
  `%/WorkspaceSettings.xml:MainWindow/DirectoryPane/WorkspaceTrees/%1`.
* Generic spec editors: `UISpecWindow`, `UIFormWindow`, `UISpecList`,
  `UISpecPicker`; concrete wrappers for label/job/branch/remote/stream/depot/
  user/group/repo. They all share validation → save → refresh and persist
  geometry by object name.
* Stream editor surface: `NewStreamDialog`, `NewStreamSetupDialog`,
  `StreamPopulateDlg`, `StreamSpecCopyMergeWindow`, `ObliterateStreamDialog`,
  `DeleteStreamFilesDialog`, `StreamResolveWindow`, sparse copy/merge dialogs.

## 10. Preview and compare of images

* Image diff keys under `Windows/ImageDiff/*`; `ImageBoundsDialog` and the
  image-diff "don't ask" dialog exist; slider/tween modes are UI-level.
* `DontAsk::ImageDiffDialog` is a remember-choice prompt; presets are persisted
  through the generic "don't ask again" mechanism (`DontAskAgain` key group).

## 11. Workflow invariants worth preserving

1. Dialogs never own server state; they edit working copies of `Obj` forms and
   commit through agents.
2. Every dialog is re-entrant-guarded by an in-flight flag and a change pointer
   identity check.
3. Terminal states always refresh the originating list and may open another
   page (submit → submitted change).
4. Validation is separated from execution; blocking conditions are presented as
   a compact status block, not modal errors.
5. Per-dialog splitter/pane state is persisted independently of window geometry.
6. Post-success side effects (posturl HTML action, dirty stream, revert/delete
   after shelve) are explicit, individually configured, and run after the
   primary operation succeeds.
