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
- **Navigation:** `depot`, `files`, `file`, `folder`, `folder_open`, `history`,
  `log`, `pending`, `streams`, `submitted`, `workspace`, `workspaces`
- **Account/connection:** `connection`, `login`, `logout`, `help`, `search`,
  `filter`, `revgraph`, `timelapse`

## Usage (GUI)

```rust
icon_image("submit");                                  // egui::Image
icon_button(ui, "submit", "Submit", enabled);          // icon + label button
```

The GUI resolves icons as `file://<manifest>/../assets/icons/<name>.svg`
through `egui_extras` with the `file` and `svg` features enabled. Add a new
`<name>.svg` here and call `icon_image`/`icon_button`; no build step is needed.
