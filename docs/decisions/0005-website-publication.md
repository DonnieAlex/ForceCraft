# Decision 0005 — The website stays local; publish from a separate site repository later

Status: accepted, 2026-12-08. Issue: #480. Supersedes no earlier record;
qualifies [decision 0004](0004-source-distribution.md).

## 1. Question

ForceCraft has two static site drafts but no published website. The working
repository is private, GitHub Pages is unavailable on the current plan, and the
release is v0.2.0. Which publication path should the project adopt, which
design is the future direction, and what must be true before anything is
published?

## 2. What exists today

- The working repository is private. Decision 0004 keeps it private and makes
  each release carry its own Corresponding Source archive beside the binary.
- The `site/mockup` branch holds the original **dark-forge** design: a static
  landing page, stylesheet, script, images and a status file under `website/`.
- The `site/variant-d` branch holds the **Dossier** alternative: the same
  content and assets with a different visual treatment.
- Draft pull requests #373 (dark-forge) and #390 (Dossier) are labelled
  `do-not-merge` and are intentionally not part of `master`.
- Both branches add a Pages workflow that is manual-dispatch only. No workflow
  on `master` deploys a site, and no site is currently reachable.
- GitHub Pages for a private repository needs a paid plan. Enabling it on the
  current plan is not an option.
- The site copy still contains links and status text that assume the
  repository is publicly readable and that releases are signed. Neither is
  true today; section 6 lists the corrections.

## 3. Decision

The website stays **local and unpublished** for now.

1. **No publication.** No site files, Pages workflow or deployment trigger is
   added to `master`. Pages stays disabled. The site may only be previewed from
   a checkout of its draft branch or from an exported copy of `website/` on a
   local HTTP server.
2. **Future design direction: dark-forge.** The design on `site/mockup` is the
   direction to carry forward. The Dossier variant on `site/variant-d` is not
   selected; it stays a parked alternative and must not be merged.
3. **Future publication channel: a separate public site repository.** When
   publication is approved, the reviewed static files move to a dedicated
   public repository that publishes its own GitHub Pages site. The working
   repository stays private under decision 0004, so the site repository must
   not imply that the ForceCraft source repository or its history is public.
   Publishing from the working repository's Pages would first require a new
   decision that makes that repository public and supersedes 0004.
4. **The drafts stay unpublished and `do-not-merge` until the publication
   gate in section 5 is met.** Neither draft is merged, rebased into
   `master`, deployed, or marked ready as part of this decision. Dossier #390
   is not the chosen design and should be closed rather than merged when the
   drafts are finally cleaned up.

## 4. Why this path

### A. Keep the site local for now (chosen for this cycle)

This matches the current facts: the repository is private, Pages cannot deploy
from it, and the drafts contain claims that are false while the repository is
private. Keeping the site local removes the risk of publishing stale roadmap
numbers, dead repository links, or an implied public source offer before the
content is reviewed. It costs nothing operationally because no site is
currently advertised.

### B. Separate public site repository (chosen future channel)

This is the only publication route that works without reversing decision 0004.
A small public repository can host static files and its own Pages workflow
while the working repository, internal notes and draft branches stay private.
It also keeps the site's deployment history and access separate from the
project's source history. The cost is a second repository to review, but the
site is a few static files and a status file.

### C. Pages from the working repository

Rejected for this cycle. It requires a public repository or a paid plan, and a
public repository contradicts 0004's clean-room and draft-readiness reasoning.
It becomes valid only after a separate decision changes repository visibility.

### D. Publish both designs

Rejected. Two live variants double the review, asset and content-maintenance
work and leave visitors unsure which site is authoritative. Dark-forge is the
original and more complete design; Dossier remains a parked visual alternative.

### E. Merge the drafts now and fix the copy later

Rejected. The drafts contain false public claims and internal status values.
Merging first would put them on `master`, invite an accidental deployment and
make the site look published before the publication decision exists.

## 5. Publication gate

Nothing is published until all of the following are recorded on a publication
issue:

1. A maintainer decision names the public site repository and its owner.
2. The dark-forge files are copied or ported to that repository. Dossier is not
   ported.
3. Every claim in section 6 is corrected, and the copy is re-audited against
   the state of the release that will be current at publication.
4. Public links resolve for an anonymous visitor. Private repository, issue and
   file links are removed or replaced with release assets or public pages.
5. Roadmap values are either refreshed from the then-current board or removed.
   Internal percentages, unpublished issue links and candid internal notes are
   not published by accident.
6. Image provenance rows are current in `ASSETS.md`, the clean-room review is
   complete, and no vendor material, screenshot or translation is included.
7. The licence and source text matches decision 0004: the release archive is
   the public source offer, and the site does not claim a public repository or
   public source browsing.
8. Platform support, benchmark figures and release-asset wording match the
   documents they cite.
9. A local preview passes a relative-link check, a prose check, and a review in
   a browser with no unexpected network requests.
10. The site repository's Pages workflow is manual-dispatch for its first run
    and only gains a push trigger after that run is verified.

## 6. Copy that must be corrected before publication

These statements appear in the draft `website/` files and would be false or
misleading while the repository is private and the release is checksum-only.
They are recorded here so the publication work starts from a known list; this
decision does not edit the draft branches.

| Draft location | Current claim | Why it is not publishable | Required correction |
|---|---|---|---|
| `index.html` header and footer | “GitHub” and “View source” links point at the private working repository | An anonymous visitor gets a 404 or a sign-in wall, not source | Remove the links, or point them at public release assets or the public site repository once it exists |
| `index.html` footer | “Documentation”, “Licence” and “Licence notes” link to files in the private repository | The linked pages are not publicly readable | Publish the relevant pages on the site, or link the release archive; do not link private blobs |
| `index.html` licence card | “The source stays available to the people who use it” | Sounds like a public source repository or mirror, which does not exist | Say that each release attaches its corresponding source archive, as in 0004 |
| `index.html` install note | “Prebuilt Linux tarballs, checksums, signatures and a CycloneDX SBOM are attached to releases” | v0.2.0 is checksum-only; no signature is published | Drop “signatures” until signing is configured, or state the checksum-only status |
| `index.html` project status | Fixed percentages and “All P2 rows are closed” detail | Values age quickly and are internal roadmap claims | Refresh from the then-current board immediately before publication, or remove the live numbers |
| `index.html` footer | “Static GitHub Pages mockup” | Accurate only for a preview; the future site is not a mockup | Replace with the real site footer when the site is published |
| `website/README.md` (both branches) | Describes the site as a mockup on `site/mockup` and repeats the Pages plan caveat | Describes internal branch mechanics, not a public site | Do not publish the branch README; write a site-repository README at port time |

Two further checks are content-independent and still required: the status
updater reads the private issue board and must not run in a public deployment
with maintainer credentials, and the screenshots must have current provenance
rows before they leave the private tree.

## 7. Relationship to decision 0004

Decision 0004 remains in force. The public source offer is the release archive
attached to each public release, not a public repository and not the website.
This decision does not add a source mirror, a public history, a hosted service
or a download endpoint. A future public site repository is a publication
channel for static pages only; it does not change where the Corresponding
Source lives and does not make the working repository readable.

## 8. What remains open

- [PENDING] No public website exists, and none is deployed from this
  repository.
- [PENDING] The dark-forge draft (#373) and the Dossier draft (#390) remain
  open and `do-not-merge` by instruction; Dossier is not the chosen direction.
- [PENDING] The copy corrections in section 6 have not been applied to the
  draft branches, because those branches are frozen for this decision.
- [PENDING] No separate public site repository or publication issue exists.
- [PENDING] The site's status values and screenshots are from December 2026 and
  must be refreshed if the site is ever published.
- [PENDING] Release signing is checksum-only by policy: the signing key is
  optional and none is configured, so no `.asc` asset is published. Site copy
  must not imply a signature.

## 9. Conditions for revisiting

Reopen this decision when a maintainer is ready to publish a site. The
reopening record must name the site repository, the design being published, the
state of the copy audit, and the current release and source-archive status. If
the working repository is to become public instead, record a new decision that
supersedes 0004 and then reconsider the Pages option in section 4C.
