# ForceCraft GUI design notes

Vendor-neutral summary of the desktop client's layout and visual language. The
implementation lives in `Gui/src/main.rs`; icons in `assets/icons/`.

## Regions

| Region | Size |
|---|---|
| Menu bar | 24 px |
| Toolbar | 66 px |
| Address bar | 39 px |
| Repository pane | 789 px wide + 8 px splitter |
| Details strip | 38 px (35 px tabs) |
| Log / Dashboard pane | 273 px |
| Status bar | 24 px |
| Main tab strip | 39 px |

Splitters are permanent 6–8 px bands (`#444444`) with a small dotted grip.
Row heights: 23 px for most tables, 21 px for stream/workspace lists; tree rows
23 px with 20 px indentation.

## Palette

| Role | Value |
|---|---|
| Window / panels / menus | `#333334` |
| Popup border | `#222222` |
| Tooltip | `#4C4C4C` |
| Activity popup | `#404040` |
| Table header | gradient `#87888B → #717275 → #6D6E70` |
| Accent underline / links | `#0088CC` |
| Selection (focused / unfocused) | `#206883` / `#646566` |
| Primary / soft / dim text | `#D1D3D6` / `#CECCCC` / `#AAAAAA` |
| Disabled text | `#646566` |
| Success / warning glyphs | `#4EAD1F` / `#D43935` |

Typography: host system UI font at ~13 px; monospace log at 12 px.

## Interaction rules

- Menus open on click/hover after another menu is open; Esc closes; disabled
  items stay visible and greyed.
- Tree rows expand/collapse from the disclosure triangle on a single click;
  double-clicking a file opens it in the system-defined editor.
- Tree context menus offer Mark for Add (untracked files only), Mark for Delete
  (tracked files only), Check Out (tracked files only), Delete Local File
  (untracked files only), and Show In > Depot / Workspace / File Browser.
- Tree file icons and file rows in Files/pending changelists carry status
  overlays from live `files`, `opened`, and `have` records: green check
  (current), amber triangle (not latest), red check (checked out), red plus
  (marked add), and red minus (marked delete). A checked-out stale file shows
  the red check and amber triangle together.
- Tables sort by clicking a header; right-clicking a header opens the column
  chooser; right-clicking a revision cell opens the revision actions.
- Changelist rows expand to file rows and a shelved-items node.
- The active tab shows a close button; a `+` button lists views that are not
  currently open.
- Details forms are read-only except descriptions; editable objects expose an
  Edit button. The details strip collapses to its tab bar.
- The status bar shows the selected path; the activity control opens a list of
  recent commands.

## Authority model

ForceCraft is server-authoritative (centralized VCS). The server owns repositories, revisions, changelists, workspace mapping, users, protections, and all metadata. The GUI is a projection: it issues commands and renders responses. Local files are workspace materializations, and client-side state (filters, columns, previews, saved filters, dialog geometry) is presentation only. Never persist authoritative metadata client-side; never treat cached/demo rows as truth.
