# Clean-room and compatibility policy

Status: active. This document is an engineering policy, not legal advice. For a
real distribution or commercial decision, obtain US and EU counsel.

## 1. What is protected, and what is not

ForceCraft must interoperate with the p4 wire protocol. Compatibility and
interoperability are requirements and are legally protected in the US and the
EU in the contexts where reverse engineering for interoperability is permitted.
Do **not** remove protocol behavior, field names or accepted values in order to
avoid copying; that would break the product without improving the legal
position.

What must remain compatible:

- wire messages, command names and their arguments,
- specification field names, order, accepted values and syntax,
- file-type, option and authentication tokens,
- short functional command output that scripts already parse,
- environment variable names such as `P4PORT`/`P4CLIENT` and their `FCC*`
  aliases.

What must be original:

- help text, manuals, guides and long error explanations,
- form headers and field descriptions,
- UI prose, dialogs, tooltips and labels longer than a short functional phrase,
- documentation, comments and commit messages that describe the reference,
- icons, logos, screenshots, stylesheets, fonts and translations.

Ideas, protocols and functional behavior are not copyrightable. The expression
used to describe them is. A clean-room implementation copies the former and
writes the latter from scratch.

## 2. Rules

1. **Black-box only.** Observe traffic and public behavior. Do not decompile,
   disassemble or copy vendor source, object code or bundled assets.
2. **Never commit vendor text.** Do not paste help pages, manuals, release
   notes, dialogs, UI strings or documentation into source, tests, fixtures or
   docs. Short compatibility tokens are the only exception.
3. **Write the prose yourself.** Form headers, field descriptions and help
   output are original ForceCraft text. Keep the field names and syntax; change
   the sentences.
4. **Parity means fields, not comments.** A parity harness may normalize or
   strip comment/help blocks. Never restore copied prose to make a diff pass.
5. **Assets have provenance.** Every image needs a row in `ASSETS.md`. Remove
   anything that cannot be shown to be original or licensed.
6. **No vendor binaries.** Never bundle or download `p4`, `p4d`, P4V or their
   data. Parity scripts accept a locally supplied reference binary.
7. **Nominative naming only.** “ForceCraft” is the product. Refer to the other
   implementation as the “reference client/server”. Keep the trademark notice
   in `NOTICE`; do not use vendor logos, trade dress or product names in the
   project name, domain or package name.

## 3. Compatibility examples

| Keep | Rewrite |
|---|---|
| `Client:`, `View:`, `SubmitOptions:` field names | “A short description of the client…” prose |
| `submitunchanged+reopen`, `noaltsync`, `[un]locked` values | help paragraphs that explain them |
| `p4`, `P4PORT`, `fcc` | UI dialog sentences and tooltips |
| `//depot/...` syntax | manuals and tutorials |
| a short error such as `file(s) not opened on this client.` | a multi-sentence explanation of the error |

When in doubt, keep the smallest functional token and write a new sentence
around it.

## 4. Evidence and review

Keep a record that supports the clean-room claim:

- this policy and `docs/agents/original-prose.md`,
- `NOTICE` and `ASSETS.md`,
- [`docs/third-party.md`](third-party.md) and the dependency licence audit,
- black-box notes under `docs/re/reference-client/`,
- the CI prose check,
- review comments that identify any compatibility-only string and why it is
  functional,
- [`docs/release-clean-room.md`](release-clean-room.md) for the full
  release-readiness checklist, including the shipped-binary marker scan.

Pull-request checklist:

- [ ] No new vendor help/manual/dialog prose.
- [ ] New form headers and descriptions are original.
- [ ] Any long literal has been reviewed as functional or rewritten.
- [ ] New assets have an `ASSETS.md` row.
- [ ] No vendor binary, screenshot or translation is added.
- [ ] Third-party dependency licences still pass `scripts/audit-third-party.sh`.
- [ ] Compatibility fields/syntax were not changed.

## 5. Remediation history

Early revisions of this repository copied the standard specification form
headers from reference output to maximise byte-for-byte parity. A review pass
identified those headers as expressive text rather than a functional
compatibility requirement.

PR #49 replaced every such header with original ForceCraft prose while keeping
the field names, order, accepted values and syntax unchanged. The parity harness
now compares form fields with comment/help blocks stripped, so the change is
invisible to interoperability. The mainline was then collapsed to a single
clean-room import so the replaced text is not part of the reachable history.

`scripts/check-original-prose.sh` rejects the old headers in source. This
document, `NOTICE`, `ASSETS.md` and the review PRs are the durable record. The
pull requests deliberately show the review that found and removed the copied
prose; the current tree is authoritative.

## 6. If a notice arrives

Do not ignore a DMCA or platform notice. Preserve the notice and the repository
state, contact counsel, and use the platform's counter-notice process only with
legal advice. Removing the identified expressive material quickly is usually
cheaper than litigating; compatibility code can stay.
