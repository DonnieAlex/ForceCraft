# Decision 0009 — Character-set conversion accepted as scope

Status: accepted 2026-12-08, superseded in part 2026-12-13 and implemented
under decision 0014 on 2026-12-29. Issue: #473. Related: #513. Scope change:
#676. Supersedes no earlier record.

## 0. Scope change (2026-12-13, implemented 2026-12-29)

Per-connection character-set conversion is accepted scope and tracked as #676:
choose and document the supported set, convert text bodies on read and write
with an explicit failure for unmappable bytes, wire `-C`/`-Q` and the configured
charset to the negotiated marker, test each set, and keep binary content
untouched.

Decision 0014 records the delivered boundary: UTF-8 (wire marker `1`) and
ISO-8859-1 (wire marker `2`) are supported; the server converts text bodies
between stored UTF-8 and the connection encoding; binary file types are never
converted; unmappable characters fail explicitly without replacement; and
unsupported names are still refused before connecting with a message naming the
supported sets. The fixed-UTF-8 reasoning in sections 1-6 describes the
interval before #676 landed and stays as history.

## 1. Question

The session negotiates one encoding marker and the client always writes
`charset=1`, which means UTF-8. The parity surface still shows per-connection
encoding controls, and users may set `-C`, `-Q` or `P4CHARSET`. Should this
line add a bounded conversion path for other encodings, or keep a fixed UTF-8
boundary with explicit refusals?

## 2. What exists today

- The client core sends `charset=1` on every session and has no second decode
  or encode path. Command text, specification fields and workspace paths are
  strings.
- The GUI displays `UTF-8 (wire charset=1)` as a read-only fact. The Display
  preference and Connection menu entry for encoding are disabled with a reason.
- Text previews, text diffs, merged editing and TypeMap import already refuse
  invalid UTF-8 with a message instead of replacing bytes. Binary content is
  transferred and printed unchanged.
- The command line has no `-C`/`-Q` parser and does not read `P4CHARSET`, so a
  user request for another encoding was previously invisible rather than
  honored or refused.
- Server command arguments were converted with a lossy path, so a non-UTF-8
  byte sequence could reach a handler as a different string.

## 3. Options

### A. Fixed UTF-8 with explicit refusals (chosen)

Complexity: small. Add a single validation for command-line and configured
charset names, and reject non-UTF-8 command arguments before a handler runs.
No encoding tables, no new dependency and no storage change.

Failure modes: a user who needs another encoding must convert the file or run
in a UTF-8 locale. A path that carries raw non-UTF-8 bytes is refused, not
translated.

Offline operation: unchanged; no external converter or service is contacted.

Privacy: unchanged.

### B. Bounded conversion for a small encoding set

Complexity: a decoder/encoder dependency or hand-written tables, separate
file, path and command encodings, round-trip rules, replacement policy,
per-field storage, matching server metadata, and tests for lossy and lossless
cases. The wire marker is still one value, so two peers must agree on the
meaning outside the protocol.

Failure modes: a partially converted path can store one spelling and later look
up another; a fallback to replacement characters corrupts text silently; a
server and client that choose different tables disagree about the same bytes.

### C. Keep the controls, accept the value, and ignore it

Complexity: none.

Failure modes: the user believes a conversion happened. Commands send UTF-8
while the user's files are in another encoding, which produces confusing
"file not found" or corrupted content. This is the behavior this decision
forbids.

## 4. Decision (historical; superseded in part by decision 0014)

Charset conversion was **out of scope for the 0.2.x line** before #676. The
behavior recorded in this section was fixed UTF-8.

- `-C`/`--charset`, `-Q`/`--command-charset`, `P4CHARSET`/`FCCCHARSET` and
  `P4COMMANDCHARSET`/`FCCCOMMANDCHARSET` accept only `utf8` and `utf-8`,
  case-insensitively. Every other non-empty value is refused before a
  connection is opened, with a message that names the fixed encoding, the
  absence of conversion and #513.
- An empty charset value is refused as a missing name rather than treated as
  UTF-8.
- Non-UTF-8 command arguments are refused by the server with the argument
  position and no replacement character. Keyed binary payloads keep their own
  framing and are not part of this check.
- The GUI encoding controls stay disabled and name the same limit. They do not
  claim a working switch.
- Non-UTF-8 content in a text path stays an explicit error: preview, text diff,
  merged editing and form import report that no text view is available. The
  bytes are never silently replaced.
- The P1-7 and P2-9 rows stay partial on charset; a conversion record can only
  be added when a real, round-trip-tested encoding path exists.

The reasons are cumulative: one wire marker, no agreed multi-encoding model,
metadata that stores strings, and a high risk of silent corruption. A refusal
is honest and interoperable; a half conversion is neither.

## 5. Consequences

- #513 owns the wider client option surface and must keep the same refusal for
  `-C` and `-Q` rather than adding a second meaning.
- A future conversion feature needs its own issue, a named supported encoding
  set, round-trip tests for non-UTF-8 paths, and a visible statement of what is
  lossy. It must not reuse this refusal as an internal fallback.
- Documentation and GUI status text point here so the fixed boundary is not
  described as a missing implementation detail.
