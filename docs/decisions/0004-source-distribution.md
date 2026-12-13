# Decision 0004 — Private repository, per-release corresponding source

Status: accepted, 2026-12-07. Issue: #462. Supersedes no earlier record.

## 1. Question

ForceCraft is licensed under AGPL-3.0-only. Releases attach a generated
corresponding-source archive, but the working repository is private and the
website is still a draft. The project needs one explicit policy for source
distribution, repository visibility and old-release cleanup so the licence
offer, the release notes and the website do not contradict each other.

## 2. Decision

The working repository stays **private**. Every public release attaches the
**corresponding source** for that exact build:

- the source archive is generated inside the release workflow with
  `git archive` from the released commit;
- it is attached beside the binary tarball, with its own `.sha256` file;
- the release notes name the archive and the full commit, and state that the
  archive is the Corresponding Source for that build;
- a binary archive is never published without its matching source archive.

Because the source archive is part of the same release download, a recipient
does not need to request access to the private repository: the AGPL offer is
satisfied by the attached archive. The release notes must not imply that the
repository is publicly readable.

## 3. Rejected options

- **Make the repository public now.** Rejected for this cycle: the vendor
  clean-room material, draft website variants and internal working notes are
  not ready for public review. The AGPL obligation is met by the release
  archive.
- **Separate public source or site repository.** Deferred, not rejected. A
  read-only mirror can be added later without changing this decision; it would
  become an additional source channel, not a replacement for the release
  archive.
- **Publish binaries only.** Rejected: it would not meet the corresponding-
  source obligation for conveyed builds.
- **Publish the source archive from a separate workflow.** Rejected earlier in
  the release work: the archive must be built from the same commit and in the
  same job as the binary so the pair cannot drift.

## 4. Operational rules

- **Pairing.** The `release` job hard-depends on the gate, parity, GUI and
  portable jobs; the portable job generates and checks the source archive
  before the release job runs. Both archives and both checksums are required
  assets.
- **Retention.** Keep the source archive attached for as long as its binary is
  offered. Do not delete the source asset when a release is merely superseded.
- **Withdrawal.** Removing a release for a security or legal reason removes
  both the binary and the source in the same action, so no binary remains
  without its source. Deleting an obsolete release and its tag is a maintainer
  decision; `v0.1.85` and its tag were deleted on 2026-12-07 after `v0.2.0`
  superseded it.
- **Verification.** Consumers verify both archives with `sha256sum -c` against
  the attached `.sha256` files. Signing is optional and currently not
  configured; `docs/release-signing.md` records the checksum-only status.
- **Website.** The dark-forge and Dossier drafts stay unpublished and
  `do-not-merge`. They must not claim a public repository, a public source
  mirror or hosted source browsing. Publication is a separate decision, now
  [decision 0005](0005-website-publication.md).
- **Network services.** An operator who modifies ForceCraft and offers it to
  network users still owes those users the Corresponding Source of the
  modified version; this decision does not shift that obligation.

## 5. What remains open

- No public read-only source mirror exists.
- The website publication path is [decision 0005](0005-website-publication.md):
  keep the site local for now, carry the dark-forge design forward, and publish
  from a separate public site repository when its copy gate is met. The draft
  variants remain parked.
- Release signing is checksum-only by policy: the signing key is optional and
  none is configured. A signature may be added later; it is not missing work.
