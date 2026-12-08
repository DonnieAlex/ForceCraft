# Canonical licence texts used as fallbacks

This directory holds the canonical texts that the notice generator uses when a
resolved crate declares an SPDX licence but does not publish a licence file in
its crate package. The generated release artifact includes these texts so that
every declared licence has a defensible notice entry.

## Source and provenance

The texts are the canonical license texts published by the SPDX License List
(`spdx/license-list-data`, `text/` directory), retrieved on 2026-12-08. They are
reproduced without modification except for normalising line endings. The
following files are present:

| SPDX identifier | File |
|---|---|
| `MIT` | `MIT.txt` |
| `Apache-2.0` | `Apache-2.0.txt` |
| `Zlib` | `Zlib.txt` |
| `BSL-1.0` | `BSL-1.0.txt` |
| `CC0-1.0` | `CC0-1.0.txt` |

The MIT, Apache-2.0 and Zlib texts keep their placeholder fields for the
copyright year and holder. This directory does not invent a copyright holder
and does not copy a crate-specific copyright line. The BSL-1.0 and CC0-1.0
texts are not tied to a named holder.

## Selection policy

The generator maps a declared expression to these files as follows:

- A crate package that ships its own licence file keeps using the shipped text;
  no fallback is added for it.
- For a disjunction (`OR`) the generator includes every permissive option in
  the declared expression. `MIT OR Apache-2.0` therefore contributes both
  texts, which satisfies the notice obligation whichever option a recipient
  takes.
- A copyleft option that ForceCraft does not rely on is left out when the
  expression also offers a permissive option. This is the recorded treatment of
  the `LGPL-2.1-or-later` alternative in `r-efi`: the project relies on the MIT
  or Apache-2.0 option and does not distribute the work under the LGPL.
- For a conjunction (`AND`) every operand is required, so the generator
  expects a text or a fallback for each one.

The generator fails when a crate that ships no licence file declares an
identifier that is neither mapped here nor supported by a shipped text. Add the
canonical text and the mapping before regenerating the notices.

## Maintenance

1. Add the canonical SPDX text to this directory and record its provenance
   above.
2. Add the identifier and filename to `FALLBACK_LICENCES` in
   `scripts/generate-third-party-notices.py`.
3. Run `scripts/tests/test-generate-third-party-notices.py` and the notice
   generator in check mode.

This set is an engineering record, not legal advice. A distribution or
commercial decision still needs counsel.
