# Decision 0006 — Canonical licence-text fallback for crates without files

Status: accepted, 2026-12-08. Issue: #482. Supersedes no earlier record.

## 1. Question

The locked graph resolves 477 registry packages. Of those, 72 declare an SPDX
licence but publish no licence file in the crate package, so the combined
notice generator had no text to include for them. The release notice must give a
defensible entry for every declared licence without inventing a copyright
holder or attributing one crate's notice to another.

## 2. Decision

Keep a small, reviewed set of canonical licence texts in
`third-party/licence-texts/`. The notice generator uses them only for a package
that has no usable shipped text, and it records in the generated index that the
entry is a canonical fallback.

The set currently covers the identifiers that occur in the affected packages:

- `MIT`
- `Apache-2.0`
- `Zlib`
- `BSL-1.0`
- `CC0-1.0`

The texts come from the SPDX License List and keep their placeholder year and
holder fields where the canonical text has them. No copyright holder is filled
in and no crate-specific copyright line is copied.

The generator applies one selection policy:

- **Shipped text wins.** A package with a non-empty licence file keeps that
  text and gets no fallback.
- **Disjunction.** Every permissive option in an `OR` expression contributes a
  text, so `MIT OR Apache-2.0` carries both.
- **Unused copyleft alternative.** A copyleft option is skipped when the same
  expression also offers a permissive option that the project relies on. The
  `LGPL-2.1-or-later` alternative in `r-efi` is the current case; `docs/third-party.md`
  already records that the MIT or Apache-2.0 option applies.
- **Conjunction.** Every operand of an `AND` expression needs a text or a
  fallback.
- **Gap.** An identifier without a mapped canonical text makes generation fail
  with the crate name and expression. The release does not silently omit the
  notice.

## 3. Rejected options

- **Fail every release until the upstream crates add files.** Rejected: the
  project does not control upstream packaging, and the declared licence is
  already sufficient permission to distribute the text.
- **Copy a licence file from another crate.** Rejected: those files carry a
  different copyright holder, which would misattribute the notice.
- **Insert a ForceCraft copyright line.** Rejected: ForceCraft does not own the
  crate and must not fabricate an attribution.
- **List only the SPDX expression.** Rejected: the expression identifies the
  terms but does not carry the notice text a recipient needs.
- **Fetch the texts at release time.** Rejected: a network fetch makes the
  output non-reproducible and depends on an external service staying available.
- **Treat the LGPL alternative as an included text.** Rejected: including a
  copyleft text for an option the project does not use would confuse the
  distribution terms. The index still records the full declared expression.

## 4. Operational rules

- **Provenance.** `third-party/licence-texts/README.md` names the source, the
  files and the selection policy. Update it when a text or mapping changes.
- **Mapping.** The identifier-to-file mapping lives in `FALLBACK_LICENCES` in
  `scripts/generate-third-party-notices.py`; keep it aligned with the directory.
- **Coverage check.** `scripts/generate-third-party-notices.py` fails during
  collection, including under `--check`, when a declared licence has neither a
  shipped text nor a documented fallback.
- **Tests.** `scripts/tests/test-generate-third-party-notices.py` covers
  expression parsing, the fallback files, the shipped-text preference and the
  failure path. It contacts no registry and runs no Cargo build.
- **Determinism.** The fallback texts are ordinary tracked files. Reruns over
  an unchanged lockfile stay byte-identical and contain no host paths.
- **Counts.** The current generation reports 477 packages, 250 unique texts and
  838,050 bytes. Update the release record only when a rerun changes them.

## 5. Affected packages

The 72 packages below declared a licence but shipped no licence file when this
record was written. Names and versions come from the locked graph; the
generated index is the authoritative list for a later lockfile.

- **`Apache-2.0`** (5): `accesskit_winit` 0.22.4, `codespan-reporting` 0.11.1,
  `gl_generator` 0.14.0, `khronos_api` 3.1.0, `spirv` 0.3.0+sdk-1.3.268.0.
- **`Apache-2.0 OR MIT`** (1): `atspi-proxies` 0.6.0.
- **`BSL-1.0`** (1): `clipboard-win` 5.4.3.
- **`CC0-1.0`** (1): `hexf-parse` 0.2.1.
- **`MIT`** (25): `block` 0.1.6, `block2` 0.5.1, `com_macros` 0.6.0,
  `com_macros_support` 0.6.0, `dispatch` 0.2.0, `malloc_buf` 0.0.6,
  `objc-sys` 0.3.5, `objc2` 0.5.3, `objc2` 0.6.5, `objc2-app-kit` 0.2.2,
  `objc2-cloud-kit` 0.2.2, `objc2-contacts` 0.2.2, `objc2-core-data` 0.2.2,
  `objc2-core-image` 0.2.2, `objc2-core-location` 0.2.2, `objc2-encode` 4.1.0,
  `objc2-link-presentation` 0.2.2, `objc2-metal` 0.2.2,
  `objc2-quartz-core` 0.2.2, `objc2-symbols` 0.2.2, `objc2-ui-kit` 0.2.2,
  `objc2-uniform-type-identifiers` 0.2.2, `objc2-user-notifications` 0.2.2,
  `rsqlite-vfs` 0.2.0, `zbus_xml` 4.0.0.
- **`MIT OR Apache-2.0`** (30): `accesskit` 0.16.3,
  `accesskit_atspi_common` 0.9.3, `accesskit_consumer` 0.24.3,
  `accesskit_macos` 0.17.4, `accesskit_unix` 0.12.3,
  `accesskit_windows` 0.23.2, `ecolor` 0.29.1, `eframe` 0.29.1, `egui` 0.29.1,
  `egui-wgpu` 0.29.1, `egui-winit` 0.29.1, `egui_extras` 0.29.1,
  `egui_glow` 0.29.1, `emath` 0.29.1, `enum-map` 2.7.3,
  `enum-map-derive` 0.17.0, `epaint` 0.29.1, `gpu-alloc` 0.6.2,
  `gpu-alloc-types` 0.3.1, `gpu-descriptor` 0.3.2,
  `gpu-descriptor-types` 0.2.0, `jni` 0.22.4, `jni-macros` 0.22.4,
  `jni-sys-macros` 0.4.1, `naga` 22.1.0, `ndk` 0.9.0,
  `ndk-context` 0.1.1, `ndk-sys` 0.5.0+25.2.9519653,
  `ndk-sys` 0.6.0+11769913, `profiling` 1.0.18.
- **`MIT OR Apache-2.0 OR LGPL-2.1-or-later`** (2): `r-efi` 5.3.0,
  `r-efi` 6.0.0.
- **`MIT/Apache-2.0`** (2): `winapi-i686-pc-windows-gnu` 0.4.0,
  `winapi-x86_64-pc-windows-gnu` 0.4.0.
- **`Zlib OR Apache-2.0 OR MIT`** (5): `dispatch2` 0.3.1,
  `objc2-app-kit` 0.3.2, `objc2-core-foundation` 0.3.2,
  `objc2-core-graphics` 0.3.2, `objc2-io-surface` 0.3.2.

## 6. What remains open

- The fallback set covers the current graph. A future crate with a new
  identifier needs a reviewed canonical text and mapping before the release
  gate can pass.
- The texts are an engineering record, not legal advice. A distribution or
  commercial decision still needs counsel.
- No automated check compares a fallback text byte-for-byte with the SPDX
  source; the tracked file and its provenance note are the review record.
