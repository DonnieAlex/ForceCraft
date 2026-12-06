# ForceCraft website mockup

> **DO NOT MERGE.** This is a preview-only mockup on the `site/mockup` branch,
> tracked by a draft pull request. The Pages workflow is manual-dispatch only;
> no deployment happens from a push. Do not merge or enable Pages until the
> repository is ready to publish the site.

A static, dependency-free site for the project, designed for GitHub Pages.
It is a mockup: it lives on the `site/mockup` branch and is **not** part of
`master` yet.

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
| `styles.css` | Dark forge theme, responsive layout |
| `app.js` | Mobile nav, screenshot lightbox, footer year |
| `assets/` | Project logo, favicon and real GUI evidence screenshots |
| `404.html` | Pages-friendly not-found page |
| `.nojekyll` | Serve the folder without Jekyll processing |
| `robots.txt` | Allow indexing |

No external fonts, trackers, cookies, CDNs or third-party scripts. The only
outbound links are to the project repository.

## Live roadmap status

The four progress bars in the **Project status** section read
`website/status.json`. The HTML carries the same values as a fallback, so the
page still renders if the file is unavailable (for example when opened as a
local `file://` document).

```json
{
  "schema": 1,
  "updated": "2026-12-06T10:30:00Z",
  "areas": {
    "p0":       { "percent": 100, "detail": "…" },
    "p1":       { "percent": 94,  "detail": "…" },
    "metadata": { "percent": 83,  "detail": "…" },
    "p2":       { "percent": 0,   "detail": "…" }
  }
}
```

Update flow:

1. Recalculate the round and edit `website/status.json`.
2. Set `updated` to the calculation time in ISO 8601.
3. Commit and push the site branch or the published branch.

The page loads the file immediately, polls it every 60 seconds and refreshes
again when the tab becomes visible. `percent` is clamped to `0..100` and
rounded. `detail` replaces the paragraph under the bar. `updated` is shown in
the visitor's locale and kept in the element's `title` as the raw value.

The fetch uses `cache: "no-store"` and a cache-busting query. GitHub Pages may
still serve a cached copy at its edge for a short time; a refresh after the
next upload picks up the new values.

### Recalculate from the issue board

`website/tools/update-status.py` rebuilds the file from live GitHub issue state
and the metadata plan. It needs `GH_TOKEN`/`GITHUB_TOKEN`, or the repository's
git credential for `github.com`.

```sh
python3 website/tools/update-status.py --dry-run
python3 website/tools/update-status.py
python3 website/tools/update-status.py --closed-only
python3 website/tools/update-status.py --self-test
```

Rules:

- P0/P1/P2 are the issues whose titles start with `[GUI P0-`, `[GUI P1-` and
  `[GUI P2-`; completion is closed issues over total issues.
- By default `status:claimed`, `status:review` and `status:in-progress` also
  count as complete, matching the round report. `--closed-only` uses only
  closed issues.
- Metadata M0–M8 are read from `docs/plans/metadata-scale-plan.md`. Only a row
  whose status starts with `Done` scores; `Partial` does not. That is why M8
  currently leaves the bar at 8/9 = 89%.
- Curated `detail` sentences are preserved from the existing JSON.

The default output is `website/status.json`. `--dry-run` prints the JSON
without writing; `--output PATH` writes somewhere else.

## GitHub Pages

The branch also adds `.github/workflows/pages.yml`. It is deliberately
**`workflow_dispatch` only**: a push cannot deploy, even after the branch is
merged. Publishing is a manual decision.

When the project is ready:

1. Repository **Settings → Pages → Build and deployment**.
2. Set **Source** to **GitHub Actions**.
3. Run the `Deploy website` workflow manually.
4. Only then consider adding a `push` trigger.

The expected URL is `https://donniealex.github.io/ForceCraft/`.

### Plan caveat

GitHub Pages for a **private** repository requires a paid plan; on the current
free private repository the workflow cannot be enabled. Options when the site
is ready to publish:

- make the repository public, which also fits the AGPL-3.0-only direction;
- publish the same `website/` folder from a separate public repository; or
- keep previewing locally until either choice is made.

No deployment credentials, analytics IDs or external service secrets are
stored in this folder.

## Content notes

- Screenshots come from `docs/gui-parity/evidence/EV-010/` and show ForceCraft's
  own GUI against a disposable server.
- Benchmark figures are copied from `docs/load-benchmarks.md`; they are
  engineering measurements, not service guarantees.
- Roadmap percentages reflect the issue board in December 2026. Recheck them
  before publishing a real site.
- Platform copy must stay accurate: Linux is the supported and tested target;
  Windows has build groundwork but no supported artifact; macOS is not
  supported. Do not put macOS in the hero badges.
- ForceCraft is not affiliated with Perforce Software, Inc. The footer carries
  the trademark disclaimer.
