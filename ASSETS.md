# Asset provenance

Every asset in this repository is original to ForceCraft or was generated from
ForceCraft's own SVG sources. No Perforce, P4, P4V or Helix icons, logos,
screenshots, stylesheets, fonts or translations are included.

| Family | Files | Origin |
|---|---|---|
| Application icons | `assets/icons/*.svg` | Original SVG artwork drawn for ForceCraft |
| Product marks | `assets/logo/*.svg`, `assets/logo/*.png`, release `forcecraft.svg` | Original ForceCraft mark/banner; PNG sizes generated from the SVG; `forcecraft.svg` in the Linux tarball is a copy of `assets/logo/forcecraft-mark.svg` |
| GUI evidence | `docs/gui-parity/evidence/**/*.png` | Screenshots of ForceCraft's own GUI run against a disposable server |
| Reference notes | `docs/re/reference-client/*` | Black-box observations and field notes, no vendor screenshots |

## Adding an asset

1. Do not copy, trace, recolour or approximate a vendor icon, logo, screenshot,
   cursor, theme or translation.
2. Add a row to the table above naming the family and its origin/licence.
3. Keep editable SVG sources next to generated PNGs where practical.
4. If an asset was produced by an outside contributor, record the licence that
   permits redistribution as part of this AGPL-3.0-only project.
5. Remove any asset whose provenance cannot be stated.

The CI prose check covers source text; asset review is part of the PR checklist.
