# Third-party dependency licences

Status: release input. This page records the licences that the Rust dependency
graph declares for the crates ForceCraft builds. It is an inventory, not legal
advice; a distribution or commercial decision still needs counsel.

ForceCraft itself is licensed under AGPL-3.0-only (`LICENSE`). All registry
dependencies below are consumed unmodified from crates.io. Their source and
licence metadata remain available from the crate registry, so the repository
does not duplicate their licence texts. The generated release artifact
`THIRD-PARTY-LICENSES.txt` does carry the full texts, and this page records the
obligation that applies when a binary is redistributed.

## 1. How this inventory is produced

The audit uses the resolved dependency graph and the licences declared in each
crate's `Cargo.toml`, as reported by Cargo. Versions come from `Cargo.lock`; the
workspace manifests pin the direct requirements.

```sh
cargo metadata --format-version 1 --locked
scripts/audit-third-party.sh
```

`scripts/audit-third-party.sh` prints the direct dependencies and fails when a
resolved crate offers no licence that can be satisfied by an AGPL-3.0-only
distribution. It uses the local Cargo cache; if a target-specific crate has not
been downloaded yet, Cargo may fetch it. Run the audit again whenever
`Cargo.lock` changes.

`scripts/generate-sbom.sh` turns the same locked graph into a CycloneDX 1.5 JSON
SBOM. It lists every resolved crate and workspace package with its version and
declared licence, records the dependency edges, and sorts the components,
references and keys so a rerun over an unchanged lockfile is byte-identical. It
reads the local Cargo cache with `cargo metadata --locked --offline` and does
not contact a registry or a hosted service; run `cargo fetch --locked` once on a
cold checkout.

```sh
scripts/generate-sbom.sh
scripts/generate-sbom.sh --output forcecraft-sbom.cdx.json
scripts/generate-sbom.sh --check
```

The release publishes `forcecraft-sbom.cdx.json` beside the tarball and also
places it inside the tarball. Regenerate it whenever `Cargo.lock` changes.

`scripts/generate-third-party-notices.py` turns the same locked graph into a
deterministic combined `THIRD-PARTY-LICENSES.txt`. For each resolved registry
package it reads the licence, copying, notice, Unlicense, OFL and UFL files
shipped inside the crate package, including the `fonts/` notices of
`epaint_default_fonts`. The output has a component and licence index sorted by
package name and version, then the unique licence texts grouped by content hash
with the packages that use each text. It contains no timestamps or host paths,
so a rerun over an unchanged lockfile is byte-identical. The file is a release
artifact, not committed source:

```sh
python3 scripts/generate-third-party-notices.py --output THIRD-PARTY-LICENSES.txt
python3 scripts/generate-third-party-notices.py --check \
    --output THIRD-PARTY-LICENSES.txt
```

`--check` fails when the output is empty or lacks the Apache-2.0, MIT, MPL-2.0,
OFL-1.1 or UFL-1.0 texts. It needs the resolved packages in the local Cargo
cache; run `cargo fetch --locked` once on a cold checkout.

## 2. Direct dependencies

### Server (`forcecraft`)

| Crate | Version | Declared licence | Notes |
|---|---|---|---|
| `getrandom` | 0.2.17 | MIT OR Apache-2.0 | OS entropy for salts and tickets |
| `libc` | 0.2.191 | MIT OR Apache-2.0 | Platform calls |
| `md5` | 0.7.0 | Apache-2.0/MIT | Legacy slash form means either licence |
| `regex` | 1.13.2 | MIT OR Apache-2.0 | |
| `rusqlite` | 0.43.0 | MIT | `bundled` feature compiles SQLite, which is public domain |
| `rustls` | 0.23.46 | Apache-2.0 OR ISC OR MIT | TLS; Apache-2.0 selected |
| `rustls-pemfile` | 2.2.0 | Apache-2.0 OR ISC OR MIT | |
| `serde` | 1.0.229 | MIT OR Apache-2.0 | |
| `serde_json` | 1.0.154 | MIT OR Apache-2.0 | |
| `sha2` | 0.11.1 | MIT OR Apache-2.0 | |
| `webpki` (`rustls-webpki`) | 0.103.17 | ISC | CRL parsing for TLS revocation checks; already in the rustls graph, declared directly to use its CRL types |
| `windows-service` | 0.7.0 | MIT OR Apache-2.0 | Windows target only (`cfg(windows)`) |

### Client (`forcecraft-client`)

| Crate | Version | Declared licence | Notes |
|---|---|---|---|
| `keyring` | 3.6.3 | MIT OR Apache-2.0 | Optional OS-keyring ticket store; target-specific native store features |
| `libc` | 0.2.191 | MIT OR Apache-2.0 | Platform calls |
| `md5` | 0.7.0 | Apache-2.0/MIT | Legacy slash form means either licence |
| `rpassword` | 7.5.5 | Apache-2.0 | Password prompt |
| `rustls` | 0.23.46 | Apache-2.0 OR ISC OR MIT | TLS; Apache-2.0 selected |
| `rustls-pemfile` | 2.2.0 | Apache-2.0 OR ISC OR MIT | |
| `serde_json` | 1.0.154 | MIT OR Apache-2.0 | |
| `sha2` | 0.10.9 | MIT OR Apache-2.0 | Pinned to 0.10 in this crate |

### GUI (`forcecraft-gui`)

| Crate | Version | Declared licence | Notes |
|---|---|---|---|
| `eframe` | 0.29.1 | MIT OR Apache-2.0 | Windowing and renderer |
| `egui_extras` | 0.29.1 | MIT OR Apache-2.0 | `svg` and `image` features pull the transitive crates below |
| `forcecraft-client` | 0.1.0 | AGPL-3.0-only | Workspace path dependency, same project licence |

## 3. Transitive licences that need review

The direct dependencies above are all MIT/Apache-2.0/ISC-style. The resolved
graph adds the following families. None is copyleft over ForceCraft's own code;
the first two carry a redistribution notice.

| Crates | Licence | Where | Obligation |
|---|---|---|---|
| `resvg`, `usvg`, `usvg-parser`, `usvg-tree` 0.37.0 | MPL-2.0 | GUI, through `egui_extras`' `svg` feature | File-level copyleft. The crates are unmodified crates.io releases; if a release ships them, keep the MPL-2.0 notice and point recipients at the corresponding source. Do not relicense the crate files. |
| `epaint_default_fonts` 0.29.1 | (MIT OR Apache-2.0) AND OFL-1.1 AND LicenseRef-UFL-1.0 | GUI, embedded default fonts | The font licences apply to the embedded font data in the GUI binary. A binary distribution must carry the OFL/UFL notice and the font copyright statement. Reference this crate's licence files rather than copying them into this repository. |
| `clipboard-win`, `error-code` | BSL-1.0 | GUI on Windows | Permissive; no notice required for a binary distribution. |
| `ring`, `rustls-webpki`, `untrusted`, `libloading` | ISC (ring also Apache-2.0) | Server and client TLS, GUI | Permissive. ISC asks that the copyright and permission notice accompany copies; the `NOTICE` pointer to this page and the crate metadata cover the review record. |
| `subtle`, `tiny-skia`, `tiny-skia-path`, `moxcms`, `pxfm`, `num_enum` | BSD-3-Clause (some also MIT/Apache-2.0) | Client TLS, GUI | Permissive; retain the copyright notice where the licence requires it. |
| `foldhash`, `slotmap`, `zlib-rs`, `bytemuck` | Zlib (some also Apache/MIT) | GUI | Permissive. |
| `icu_*`, `tinystr`, `writeable`, `yoke`, `zerovec`, `zerofrom`, `zerotrie`, `potential_utf` | Unicode-3.0 | GUI, through URL/IDNA handling | Permissive. |
| `memchr`, `aho-corasick`, `walkdir`, `same-file`, `termcolor`, `byteorder-lite` | Unlicense OR MIT (some slash form) | Server regex, GUI | Permissive. |
| `r-efi` | MIT OR Apache-2.0 OR LGPL-2.1-or-later | GUI, through `getrandom` | Triple-licensed; ForceCraft uses the MIT/Apache option, so the LGPL alternative does not apply. |
| `hexf-parse` | CC0-1.0 | GUI, through `naga` | Public-domain dedication. |

The optional client keyring store adds `linux-keyutils` 0.2.6
(Apache-2.0 OR MIT) on Linux, together with `bitflags` and `log`, which the
workspace graph already contains elsewhere. The `keyring` crate also names
per-target backends through `security-framework` and `windows-sys`; both are
permissive and are only pulled in on the targets that select them. They are
dependency metadata, not a platform support claim: Linux x86_64 is the
supported target, Windows is build groundwork only, and macOS is unsupported
(see [decision 0006](decisions/0006-macos-support.md)).

Remaining transitive crates are MIT, Apache-2.0, dual MIT/Apache-2.0, BSD-2/3,
0BSD, Zlib or ISC. The audit script recomputes the set from the lockfile and
would fail on an incompatible addition.

## 4. Compatibility decision

- MIT, ISC, BSD-2/3-Clause, Zlib, BSL-1.0, Unicode-3.0, CC0-1.0, 0BSD and
  Unlicense are compatible with distributing ForceCraft under AGPL-3.0-only.
  Apache-2.0 is also inbound-compatible with this release; attribution is
  preserved through the crate metadata and upstream licence files.
- MPL-2.0 is compatible with an AGPL-3.0-only work when the MPL-covered files
  stay under MPL-2.0. ForceCraft does not modify them. A release that includes
  the GUI must include an MPL-2.0 notice with the source location.
- OFL-1.1/UFL-1.0 apply to embedded font data, not to the ForceCraft code. The
  release notice must identify the fonts and their licence.
- No GPL, AGPL, SSPL or other copyleft-only third-party dependency is present.
  The only LGPL mention is an unused alternative in `r-efi`'s triple licence.
  The project's own AGPL-3.0-only choice is separate from the dependency set.

## 5. Release actions

Before publishing a binary or source snapshot:

1. Run `scripts/audit-third-party.sh` and confirm it reports no incompatible
   licence.
2. Generate the SBOM from the locked graph and confirm a deterministic rerun:

   ```sh
   scripts/generate-sbom.sh --output forcecraft-sbom.cdx.json
   scripts/generate-sbom.sh --check
   ```

3. Generate the combined full licence texts from the locked graph and confirm
   the markers:

   ```sh
   python3 scripts/generate-third-party-notices.py \
       --output THIRD-PARTY-LICENSES.txt
   python3 scripts/generate-third-party-notices.py --check \
       --output THIRD-PARTY-LICENSES.txt
   ```

4. Include `NOTICE`, `LICENSE`, this page, `THIRD-PARTY-LICENSES.txt` and
   `forcecraft-sbom.cdx.json` in the release material. In the tarball this page
   is copied as `THIRD-PARTY.md`. Publish the matching source at the same
   version: ForceCraft is AGPL-3.0-only, and `docs/licensing.md` records the
   distribution and network-service obligations.
5. Add the MPL-2.0 and font notices to `THIRD-PARTY-NOTICES.md` when the GUI
   binary ships, with links to the corresponding crate sources, and include
   that file in the tarball. `THIRD-PARTY-NOTICES.md` is the reviewable project
   text; it does not copy the upstream licence bodies.
6. Run `scripts/check-release-tarball.sh forcecraft-linux-x86_64.tar.gz` and
   confirm it reports every required entry and notice as present, including
   the generated `THIRD-PARTY-LICENSES.txt` markers.
7. Re-run the audit, the SBOM generator and the notices generator after any
   `Cargo.lock` or manifest change.
