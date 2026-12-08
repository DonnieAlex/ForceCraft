# Project licence

ForceCraft's own code is licensed under the **GNU Affero General Public
License, version 3 only** (`AGPL-3.0-only`). The full text is in `LICENSE`.
This page records what that choice means in practice for people who build,
distribute or host ForceCraft. It is a plain-language summary, not legal advice
and not a substitute for the licence text.

## Why AGPL-3.0-only

The project wants improvements to the server, client and GUI to remain
available to the people who use them, including when a modified version is
offered to users over a network. Version 3 only is deliberate: no "or any later
version" grant is made, so a future licence revision does not apply
automatically.

Commercial use is allowed. AGPL is not a non-commercial licence and does not
require a fee or a separate commercial agreement.

## Distributing builds

If you convey a ForceCraft binary or source snapshot, the AGPL requires you to:

- provide the Corresponding Source for the version you convey;
- keep the copyright, licence and warranty notices;
- license the whole covered work under AGPL-3.0-only; and
- include the third-party notices that the build needs, as listed in
  `docs/third-party.md` and `THIRD-PARTY-NOTICES.md`.

Publishing the matching source at the release tag, together with the tarball's
`LICENSE`, `NOTICE`, `ASSETS.md`, `THIRD-PARTY.md` and `THIRD-PARTY-NOTICES.md`,
is the intended way to meet those obligations for an official release.

## Source distribution and repository visibility

The working repository is private. Every release attaches the Corresponding
Source for that exact build as `forcecraft-<version>-source.tar.gz`, generated
from the released commit, with its own SHA-256 file and with the commit named
in the release notes. The binary and source archives are published together;
a binary is not offered without its matching source.

The attached archive is the source offer for that release, so a recipient does
not need repository access to obtain it. Keep the source archive available for
as long as the binary is offered. Withdrawing a release removes both archives
together. See
[decision 0004](decisions/0004-source-distribution.md) for the rejected
alternatives, retention rules and the website/draft constraints, and
[decision 0005](decisions/0005-website-publication.md) for the unpublished site
and its future separate public site repository.

## Modified network services

AGPL section 13 adds an obligation when you **modify** the program and let other
people interact with that modified version over a network: those users must be
offered the Corresponding Source of your version.

The offer is to the people using that service. It does not have to be a public
announcement, although a public source link is usually the simplest way to make
the offer. Running an **unmodified** ForceCraft server as a service does not by
itself trigger the section 13 offer, but the other AGPL terms still apply.

## What the licence does not require

- **No upstream contribution.** You do not have to send patches, assign
  copyright or notify the project. You must license your modifications under
  AGPL-3.0-only for the people who receive or use them.
- **No blanket publication of unrelated code.** The licence covers ForceCraft
  and derivative or combined works. Separate programs that communicate with it
  at arm's length are not automatically covered. Linking or incorporating the
  code into one work does create a combined work; that boundary is
  fact-specific.
- **No ban on commercial use.** A commercial product or hosted service is
  permitted, subject to the source and notice obligations above.
- **No obligation for purely internal use** that neither conveys the program nor
  lets third parties interact with a modified version over a network.

## Contributions

By submitting a change to this repository, you agree that it may be distributed
under AGPL-3.0-only. There is no separate contributor licence agreement and no
copyright assignment. Do not contribute code or assets that you cannot license
on those terms.

## Third-party components

The dependency set is permissive (MIT, Apache-2.0, ISC, BSD, Zlib, Unicode,
CC0, 0BSD, Unlicense) plus MPL-2.0 GUI crates and embedded fonts. The
compatibility reasoning, notices and release actions are in
`docs/third-party.md`. The audit script fails on a dependency that cannot be
distributed with an AGPL-3.0-only build.

## Release checklist

The release gate in `docs/release-clean-room.md` includes the licence and notice
checks. Before publishing a build, confirm that the matching source is
available at the same version and that the tarball carries the required notices.
Operators who modify ForceCraft and expose it to network users are responsible
for offering their Corresponding Source to those users.

If a distribution or hosting choice is contested, obtain legal advice for the
specific jurisdiction and deployment.
