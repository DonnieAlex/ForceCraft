# Reference server, proxy and broker binary audit

Status: REA/Ghidra static pass, 2026-12-03. Companion to
[`reference-client/00-method-and-evidence.md`](reference-client/00-method-and-evidence.md).
This is an interoperability and feature-gap audit, not a copy of vendor
implementation.

## 1. Scope and method

The reference suite shipped next to this repository was inspected with REA
6.10.1 and Ghidra 12.2. The targets were the four ELF executables in
`../helix-core-server_x86_64`: `p4d`, `p4`, `p4p` and `p4broker`.

Operations used:

- target-free `inspect_binary_hardening`, `inspect_elf_dependencies` and
  `inspect_elf_notes` on all four;
- `open_binary`, `binary_overview`, `search_strings`, `xrefs` and
  `analyze_function` on `p4broker` (the smaller server-side daemon);
- `strings` token counts for a bounded feature vocabulary on all four.

The full `p4d` Ghidra import exceeded the original 330 s startup deadline. The
budget was raised to 900 s, but the large import was not re-run within this
audit. `p4d` therefore contributes target-free ELF facts and string counts, not
decompiled handlers. This is a coverage limit, not a claim that handlers are
absent.

No reference binary was executed for this audit. No runtime behavior, protocol
ordering or error text was observed. A name in a string table does not prove a
feature is reachable or correct.

## 2. Inventory

| Target | SHA-256 | Size | Format | Notes |
|---|---|---:|---|---|
| `p4d` | `00910c3e0147da1bf606eaa8518c86ca7b1a4d51d10ceb03bce4a89b665e5d9f` | 38,728,496 | ELF64 x86-64, ET_EXEC | server |
| `p4` | `41b2d2f9fa41b2e2775471103270c59d0b098504d52abf3e3e0ce6171ecdc877` | 11,117,728 | ELF64 x86-64, ET_EXEC | client |
| `p4p` | `74d4da61045ac3fb7495a8e87e62c6dd49ee2f6abc312fb849154c3e6b941a60` | 8,925,792 | ELF64 x86-64, ET_EXEC | proxy |
| `p4broker` | `82438122d637e3d0bd562504d122eedda8b140742410a2932f5f2567435f1bcf` | 7,848,384 | ELF64 x86-64, ET_EXEC | broker |

Suite version from the shipped version note: **2025.2 / 2882317**
(2026-01-27). All four are stripped, non-PIE, NX-enabled and partially
RELRO-hardened according to `inspect_binary_hardening`. They link only the
usual runtime libraries (`librt`, `libdl`, `libm`, `libpthread`, `libc`,
`ld-linux`), and the observed GLIBC version ceiling is **2.17**. That is older
than the current ForceCraft release, which is built in Rocky Linux 9 and targets
GLIBC 2.34 or newer; the reference suite therefore has wider old-distribution
reach than the current tarball.

## 3. REA evidence

| Observation | Evidence |
|---|---|
| `p4broker` artifact identity `82438122…` | `ev_662cb7d01f9891225ee448927a61c2900c8d233c14811301636a96c6ed231392` (binary overview) |
| `trapProg` strings at `0x91bd30`, `0x91bd90` | `ev_23ff87d13f887b58695ed0aa5138d348cd94b4d60b744a3190cc63db881aafe4` |
| `service-user` string | `ev_458950aba196173ec78e19d1b2566dd335b62df59f13ea8ca6bfa13d5f77013b` |
| `checkauth` string | `ev_4bb6135361b4814c534db60ce9a4f5185d68deaa5fdcbf6ace37ca884a6bacc9` |
| `ticket-file` string | `ev_e9177462be8d5492d4796b2bfa25b12b9507bbe92356ef653ddb742ced8b64e1` |
| `altserver` strings, 10 rows | `ev_3231497c207311f54b3b3ab66f21e5788a24c48368f7676be7d37c77fe31480c` |
| Decompiled `p4broker` entry at `0x410d74` | `ev_78e1c60871e883e2562c6dfe4f8111b1c5a37c32ec2a74e64245113776512442` |

The decompiled entry is a normal `__libc_start_main` stub. It confirms the
program entry and Ghidra pipeline, not broker policy behavior. Direct xrefs to
the `trapProg` format string returned none in this session, so a specific
trigger handler was not decompiled. The feature comparison below therefore
uses observed names and existing ForceCraft tests, not inferred handler logic.

## 4. Feature-token matrix

Counts are case-insensitive `strings` matches in each binary, not proof of
implemented behavior. They identify where a feature name is worth deeper
runtime or decompiler work.

| Token | p4d | p4 | p4p | p4broker | ForceCraft status |
|---|---:|---:|---:|---:|---|
| `stream` | 2035 | 1292 | 481 | 396 | implemented; creation ladder #159–#166 |
| `populate` | 54 | 39 | 12 | 11 | implemented; M-stream ladder |
| `resolve` | 638 | 327 | 132 | 121 | implemented, including repeated heads |
| `archive` / `restore` | 453 / 51 | 315 / 34 | 126 / 7 | 99 / 7 | implemented |
| `pull` / `push` | 184 / 293 | 103 / 151 | 36 / 51 | 32 / 50 | implemented for ForceCraft peers |
| `monitor` | 172 | 133 | 61 | 39 | implemented server/proxy |
| `dbstat` / `verify` | 9 / 302 | 8 / 223 | 3 / 138 | 3 / 134 | implemented |
| `unsubmit` / `quota` | 80 / 33 | 65 / 3 | 22 / 2 | 22 / 2 | implemented |
| `typemap` / `protect` | 42 / 303 | 24 / 218 | 6 / 56 | 6 / 57 | implemented |
| `triggers` | 159 | 103 | 20 | 20 | server triggers and broker filters |
| `ldap` | 503 | 187 | 95 | 85 | simple bind implemented opt-in; **SASL not**; local TOTP gate is separate |
| `mfa` | 25 | 2 | 0 | 0 | local TOTP gate implemented; reference directory MFA parity not claimed |
| `crl` / `ocsp` | 129 / 79 | 90 / 68 | 84 / 68 | 84 / 68 | CRL implemented; **OCSP not** |
| `resume` | 53 | 43 | 16 | 16 | fcc-only download and upload resume; official clients restart |
| `compress1` | 1 | 1 | 1 | 1 | proxy/transport compression implemented |
| `lbr` | 282 | 119 | 155 | 74 | proxy `lbr.*` monitor/status implemented |
| `checkpoint` / `journal` | 119 / 506 | 90 / 295 | 38 / 148 | 37 / 137 | checkpoint/journal implemented |
| `gcblobs` | 0 | 0 | 0 | 0 | **ForceCraft extension** |
| `sysinfo` / `resource-monitor` | 6 / 16 | 4 / 11 | 1 / 3 | 1 / 1 | `admin sysinfo` implemented; resource monitor not |
| `download` / `print` | 36 / 165 | 29 / 119 | 13 / 56 | 7 / 48 | download resume fcc-only; print resume not |
| `filelog` / `annotate` | 36 / 15 | 22 / 14 | 3 / 4 | 3 / 4 | implemented |
| `sizes` / `dirs` / `where` / `grep` | 35 / 49 / 148 / 28 | 24 / 28 / 125 / 16 | 9 / 7 / 44 / 10 | 8 / 5 / 45 / 9 | implemented |
| `describe` / `diff` / `integrate` | 63 / 376 / 142 | 48 / 297 / 131 | 4 / 101 / 28 | 4 / 88 / 26 | implemented |
| `shelve` / `unshelve` / `revert` / `undo` | 393 / 68 / 141 / 79 | 310 / 52 / 119 / 51 | 123 / 22 / 50 / 21 | 98 / 19 / 50 / 20 | implemented |

## 5. Findings

1. **The reference suite is deliberately old-glibc compatible.** The shipped
   ELF files are non-PIE, stripped and target GLIBC 2.17. The current ForceCraft
   Rocky 9 tarball requires GLIBC 2.34. This is a distribution-reach difference,
   not a protocol difference. A second portable build on an older base would be
   needed to match the reference's old-host range.
2. **LDAP simple bind is covered; SASL and reference directory MFA are not.**
   The reference binaries contain extensive `ldap` material and `mfa` names.
   ForceCraft has an opt-in server-side simple-bind authenticator with group
   mapping (see `docs/server-ldap.md`) but no SASL stack. A separate local TOTP
   gate is implemented for password/ticket login (see `docs/server-mfa.md`);
   that is a ForceCraft extension and does not claim reference directory-MFA
   parity. The desktop client answers the same `dm-Mfa` challenge in-window.
3. **CRL is now covered; OCSP is not.** Reference strings contain both names.
   ForceCraft implements a local, fail-closed CRL check for client certificates
   and upstream proxy/broker TLS, and explicitly does not claim OCSP. CRL
   distribution-point fetching is still open.
4. **Broker policy names match the implemented surface.** `trapProg`,
   `service-user`, `checkauth`, `ticket-file` and `altserver` are present in
   `p4broker`; ForceCraft has corresponding policy/auth tests. The entry stub
   was decompiled, but per-feature handlers remain a static-analysis gap because
   direct string xrefs were not recovered.
5. **`gcblobs` is a ForceCraft extension.** It is absent from all four reference
   token tables. It must stay documented as an extension, not a parity feature.
6. **Download resume is an extension boundary.** The reference contains
   `resume` names, but the ForceCraft implementation is explicitly fcc-only
   for downloads; official clients keep the reference restart behavior. The
   proxy cache-hit resume completion path is covered by the topology test.
7. **The server and client feature vocabulary is broad and overlapping.** The
   token table is useful for prioritising decompilation/runtime checks, not for
   claiming parity. Each row needs a behavioral test before it is called
   compatible.

## 6. Unknowns and next probes

- `p4d` was not decompiled in this pass because the cold Ghidra import exceeded
  the original deadline. Re-run it with a larger budget and a checkpoint
  directory before drawing handler-level conclusions.
- Feature handler decompilation for `p4broker` needs a seed file or a recovered
  dispatch table; empty direct xrefs do not prove a handler is absent.
- No reference runtime was executed. Protocol ordering, error text and
  negotiation details remain unobserved.
- The token counts include help text, symbol names and linked-library strings;
  they do not establish reachability or defaults.

## 7. How this updates the existing documents

- The client method document now links this server/proxy/broker companion.
- The CRL/OCSP and SASL gaps are stated here and remain tracked by the relevant
  issues; LDAP simple bind itself is now implemented opt-in, and the local TOTP
  gate is covered by `docs/server-mfa.md` without claiming directory-MFA
  parity.
- The old-glibc note is relevant to the release-target discussion; ForceCraft's
  current tarball is Rocky 9 / GLIBC 2.34.
