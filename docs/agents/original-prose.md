# Agent rule: original prose, protected compatibility

Read this before writing any command output, help text, form header, dialog,
error text, documentation or test fixture.

## The rule

**Compatibility and interoperability are mandatory and legally protected.**
Keep every wire message, command name, field name, field order, accepted value,
option token and short functional output that existing clients and scripts
depend on.

**Everything expressive is original ForceCraft prose.** Do not copy vendor help
pages, manuals, form headers, dialogs, UI text, documentation, comments, icons,
styles or translations — not even to make a parity test byte-identical.

If a parity test needs the reference text, fix the test: compare fields, strip
comment/help blocks, or assert the parsed specification. Never restore vendor
prose to make a diff green.

## Practical test

For every string you add, ask:

1. Is it a **field name, syntax token, accepted value or short functional
   message** required by the wire or a script? Keep it.
2. Is it **prose that explains, describes, teaches or decorates**? Write it
   yourself in your own words.
3. Is it longer than one short line, or part of a help/manual/dialog? Treat it
   as prose and rewrite it.

Examples:

- Keep: `Client:\t`, `View:\t`, `submitunchanged+reopen`, `p4`, `P4PORT`,
  `[un]locked`, `//depot/...`.
- Rewrite: “A short description of the client (optional).”
- Rewrite: multi-line help for a specification form.
- Rewrite: dialog sentences and tooltips copied from the reference client.
- Remove: a vendor icon, screenshot, stylesheet or translation.

## Clean-room

Work from black-box observation and public behavior only. Do not decompile or
copy vendor source, binaries or assets. Every new image needs an entry in
`ASSETS.md`.

## Enforcement

`scripts/check-original-prose.sh` runs in CI and rejects known vendor help
headers in `Server/src` and `Client/src`. A failure means: rewrite the prose,
keep the fields, and update the parity normalization if needed.

See `docs/clean-room.md`, `NOTICE` and `ASSETS.md`.
