# Third-party notices for ForceCraft binary releases

ForceCraft's own licence is recorded in `LICENSE`. This file carries the
notices that apply when a release tarball contains the desktop client, which
links the third-party components below. The dependency inventory, audit and
compatibility reasoning live in `THIRD-PARTY.md`, the release copy of
[`docs/third-party.md`](docs/third-party.md). The tarball also carries
`THIRD-PARTY-LICENSES.txt`, which contains the complete upstream licence texts
generated from the locked dependency graph.

## 1. Mozilla Public License 2.0 components

The desktop client links these unmodified crates.io releases through the `svg`
feature of `egui_extras`:

- `resvg` 0.37.0
- `usvg` 0.37.0
- `usvg-parser` 0.37.0
- `usvg-tree` 0.37.0

Each crate is distributed under the Mozilla Public License 2.0 (MPL-2.0).
ForceCraft does not modify them. The licence text is available at
<https://mozilla.org/MPL/2.0/>, and the corresponding source for these exact
versions is published on crates.io under
<https://crates.io/crates/resvg/0.37.0>,
<https://crates.io/crates/usvg/0.37.0>,
<https://crates.io/crates/usvg-parser/0.37.0> and
<https://crates.io/crates/usvg-tree/0.37.0>. Each crate page and its metadata
link to the upstream repository.

The MPL-2.0 file-level copyleft applies only to the MPL-covered crate files. It
does not relicense ForceCraft's own code, which stays under the project licence
recorded in `LICENSE`.

## 2. Embedded font notices

The desktop client embeds the default fonts of `epaint_default_fonts` 0.29.1.
The font data keeps the licences declared by that crate:

| Font | Licence | Notice |
|---|---|---|
| Ubuntu Light (`Ubuntu-Light.ttf`) | Ubuntu Font Licence 1.0 (UFL-1.0) | The copyright and licence statement ships with the crate as `fonts/UFL.txt`. |
| Noto Emoji Regular (`NotoEmoji-Regular.ttf`) | SIL Open Font License 1.1 (OFL-1.1) | The copyright and licence statement ships with the crate as `fonts/OFL.txt`. |
| Hack Regular (`Hack-Regular.ttf`) | MIT, with the DejaVu and Bitstream Vera notices for derived data | The notices ship with the crate as `fonts/Hack-Regular.txt`. |
| Emoji icon font (`emoji-icon-font.ttf`) | MIT, Copyright (c) 2014 John Slegers | The notice ships with the crate as `fonts/emoji-icon-font-mit-license.txt`. |

The font files are embedded unmodified in the GUI binary. Their licence texts
and copyright statements are part of the `epaint_default_fonts` 0.29.1 crate
distribution at <https://crates.io/crates/epaint_default_fonts/0.29.1>;
ForceCraft does not relicense them.

## 3. Other third-party components

`THIRD-PARTY.md` lists the direct dependencies and the transitive licence
families that need review, with the obligation attached to each. The CycloneDX
SBOM shipped beside this file (`forcecraft-sbom.cdx.json`) names every resolved
crate and version in the released build.

## 4. Full licence texts in the release tarball

The release tarball includes `THIRD-PARTY-LICENSES.txt`. The generator reads
`cargo metadata --format-version 1 --locked`, walks each resolved registry
package for its licence, copying, notice, Unlicense, OFL and UFL files, and
writes a deterministic combined document. A package that ships no licence file
gets the canonical text for its declared expression from
`third-party/licence-texts/`, and the index marks that entry as a fallback. The
document has a component and licence index sorted by package name and version,
then the unique licence texts grouped by content hash and the packages that use
each text. It contains no timestamps or host paths.

Regenerate and verify it from the repository root before packaging:

```sh
python3 scripts/generate-third-party-notices.py --output THIRD-PARTY-LICENSES.txt
python3 scripts/generate-third-party-notices.py --check \
    --output THIRD-PARTY-LICENSES.txt
```

The repository does not commit the generated file and does not copy
crate-specific licence files into version control. The canonical SPDX texts
under `third-party/licence-texts/` are the documented fallback for declared
licences whose crate package ships no file; they carry no crate copyright line.
Run `cargo fetch --locked` once on a cold checkout so every resolved crate is
present in the local Cargo cache. `scripts/check-release-tarball.sh` requires the
generated file and checks that it contains the Apache-2.0, MIT, MPL-2.0, OFL-1.1
and UFL-1.0 texts.
