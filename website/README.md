# ForceCraft website mockup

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

## GitHub Pages

The branch also adds `.github/workflows/pages.yml`. Once the site is merged to
the default branch, the workflow publishes `website/` through the GitHub Pages
Actions flow:

1. Repository **Settings → Pages → Build and deployment**.
2. Set **Source** to **GitHub Actions**.
3. Run the `Deploy website` workflow, or push a change under `website/`.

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
- ForceCraft is not affiliated with Perforce Software, Inc. The footer carries
  the trademark disclaimer.
