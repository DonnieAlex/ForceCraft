# ForceCraft icons

Original clean-room SVG pictograms (128×128, no PNG masters) used by
`forcecraft-gui`. They follow the flat, high-contrast style of version-control
desktop tools, but no vendor assets are copied.

## Palette

| Role | Color |
|---|---|
| General strokes | `#D7DEE8` |
| Dim / secondary | `#9AA6B8` |
| Depot & workspace | `#E5C07B` |
| History / info | `#5AA9E6` |
| Pending / cancel | `#E06C75` |
| Submitted / streams | `#56C2C7` |
| Success / checkout / trust | `#7FCF8A` |

Designed for the GUI’s dark theme; strokes are 8–12 px at 128×128 with round
caps and joins. Keep new icons on the same 128 grid and stroke language.

## Inventory

- **Actions:** `add`, `cancel`, `checkout`, `clear`, `copy`, `delete`,
  `describe`, `diff`, `edit`, `get_latest`, `print`, `refresh`, `revert`,
  `save`, `settings`, `submit`, `sync`, `trust`
- **Navigation:** `change`, `changeset`, `depot`, `depot_db`, `depot_tab`,
  `files`, `file`, `file_json`, `file_python`, `file_text`, `folder`,
  `folder_open`, `history`, `log`, `pending`, `stream`, `streams`, `submitted`,
  `workspace`, `workspace_tab`, `workspace_root`, `workspaces`
- **Account/connection:** `connection`, `login`, `logout`, `help`, `search`,
  `filter`, `filter_funnel`, `filter_clear`, `filter_apply`, `filter_refresh`,
  `revgraph`, `timelapse`, `streamgraph`, `dashboard`, `revmark`
- **Chrome:** `sort`, `view_list`, `view_tree`, `tearoff`, `chevron_up`,
  `chevron_down`, `markdown`, `activity`, `update`, `label`, `job`, `branch`,
  `bookmark`
- **File status overlays:** `status_current` (green check, bottom-right),
  `status_not_latest` (amber triangle, bottom-right), `status_checked_out`
  (red check, top-right), `status_add` (red plus, top-right), `status_delete`
  (red minus, bottom-right). These are transparent 128×128 glyphs kept inside
  one corner quadrant for compositing over a file icon.

## Usage (GUI)

```rust
icon_image("submit");                                  // egui::Image
icon_button(ui, "submit", "Submit", enabled);          // icon + label button
```

The GUI embeds every SVG into the executable at build time and registers it as
a `bytes://` image through `egui_extras` with the `svg` feature enabled. Add a
new `<name>.svg` here and call `icon_image`/`icon_button`; rebuild the GUI to
include it. No runtime asset directory is required.
