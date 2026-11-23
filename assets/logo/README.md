# ForceCraft brand assets

The mark fuses **force** (the stylised lightning bolt) and **craft** (hammer and
anvil) inside a forged hexagon plate.

| File | Contents | Use |
|---|---|---|
| `forcecraft-mark.svg` | Vector mark on a transparent background | Source of truth; app icon, favicon |
| `forcecraft-mark-1024.png` | 1024×1024 raster mark | Store listings, docs |
| `forcecraft-mark-256.png` | 256×256 raster mark | Small UI, README icon |
| `forcecraft-favicon-64.png` | 64×64 raster mark | Favicon / tray icon |
| `forcecraft-banner.svg` | Mark + wordmark banner (800×240 viewBox) | Docs header, slides |
| `forcecraft-banner.png` | 1600×480 raster banner | Docs header |
| `forcecraft-banner-400.png` | 400×120 raster banner | Narrow layouts |

## Palette

| Role | Value |
|---|---|
| Forge amber → ember | `#FFCF63` → `#F59E1B` → `#DE4B25` |
| Plate graphite | `#151922` |
| Steel | `#EDF2FA` → `#BFCBDE` → `#8496B0` |
| Handle | `#4A556B` → `#2C3441` |

Edit the SVGs directly; re-render with:

```sh
rsvg-convert -w 1024 -h 1024 forcecraft-mark.svg -o forcecraft-mark-1024.png
rsvg-convert -w 1600 -h 480 forcecraft-banner.svg -o forcecraft-banner.png
```
