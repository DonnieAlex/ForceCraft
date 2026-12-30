# ForceCraft website draft (Variant D — Dossier)

> **Published site (Variant D — Dossier).** This directory is served from
> `master` via GitHub Pages. `.github/workflows/pages.yml` is manual-dispatch
> only: no push deploys automatically; run the Deploy website workflow by hand
> after editing the static files.

A static, dependency-free site for the project, designed for GitHub Pages.
Content is deliberately understated: testing-stage builds only, no production
claims, no headline parity or completion percentages, and qualitative status
notes loaded from `status.json` (schema 2).

## Preview locally

```sh
cd website
python3 -m http.server 8080
# open http://127.0.0.1:8080/
```

Opening `website/index.html` directly also works: there are no modules, no
fetch calls and no build step.

## Contents

| Path | Purpose |
|---|---|
| `index.html` | Landing page |
| `styles.css` | Dossier theme (left rail, stacked panels), responsive layout |
| `app.js` | Mobile nav, screenshot lightbox, qualitative status loader |
| `assets/` | Project logo, favicon and real GUI evidence screenshots |
| `404.html` | Pages-friendly not-found page |
| `.nojekyll` | Serve the folder without Jekyll processing |
| `robots.txt` | Allow indexing |

No external fonts, trackers, cookies, CDNs or third-party scripts. The only
outbound links are to the project repository.

## Project status

The **Project status** section uses qualitative states and details from
`status.json` (schema 2), without progress bars or percentages. The HTML carries
the same notes as a fallback so the page still renders when opened as a local
`file://` document.

```json
{
  "schema": 2,
  "updated": "2026-12-29",
  "items": [
    {
      "key": "core",
      "label": "Core server and CLI paths",
      "state": "Partial",
      "detail": "Selected paths are exercised in narrow loopback tests."
    }
  ]
}
```

`website/tools/update-status.py` is a legacy percentage generator from the
earlier mockup and is not used by this draft. Keep the qualitative notes consistent with the project README; README's
testing-only, no-production warning is authoritative.
