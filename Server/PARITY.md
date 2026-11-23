# Server parity against the official `p4d`

This document records a black-box comparison of the ForceCraft server against
the official Perforce server (`p4d`), with both servers driven by the official
`p4` client. The harness is
[`scripts/parity-server.sh`](../scripts/parity-server.sh).

## Result at a glance

Run on **2026-11-23** on Linux x86_64 after the latest server fixes/rebuild:

| Item | Value |
|---|---|
| Reference server | official `p4d` `P4D/LINUX26X86_64/2025.2/2882317` |
| Reference client | official `p4` `P4/LINUX26X86_64/2025.2/2882317` (2026/01/27) |
| Subject | ForceCraft `ForceCraft/LINUX26X86_64/0.1.0` (2026/11/22) |
| Compared cases | **41** |
| Matched | **30** |
| Known divergences | **11** |
| Script exit status | **1** (as required on divergence) |

**This is not a claim of complete parity.** 30 of 41 compared read cases match
byte-for-byte after environment normalization. The remaining 11 are limited to
server-specific spec help/template and default-field differences, plus counters,
protections, typemap, and configure reporting:
`counters`, `protects`, `typemap -o`, `configure show`, and the `spec client`,
`spec label`, `spec branch`, `spec job`, `spec depot`, `spec user`, and
`spec group` prints. They are listed in
[Known differences](#known-differences) and are deliberately **not**
allowlisted: the script stays red until they are fixed or explicitly
reclassified.

The exact failing-case list from this run is:

```text
counters, protects, typemap -o, configure show, spec client, spec label,
spec branch, spec job, spec depot, spec user, spec group
```

Since the previously documented 22/19 run, the rebuilt server now matches for
`describe` history and `describe -s`, `annotate`, empty `opened`,
`spec stream //depot/main`, missing change, and missing file. Those are
confirmed by the run below, not assumed.

The recorded result was confirmed with `scripts/parity-server.sh --timeout 20`
using the current default lookup: `p4d` resolved to the sibling
`../perforce/p4d`, and `p4` resolved from `PATH` (the same
2025.2/2882317 release). A `--keep` run was used to inspect the remaining
diffs. The confirmation run produced the same 30/11/41 split.

## Scope and methodology

- **Reference implementation:** the official `p4d`. The harness looks for `p4d`
  on `PATH`, then falls back to `../perforce/p4d` next to the
  repository; `P4D_BIN` overrides either default. If `p4d` cannot be found, the
  harness exits `2` with an instruction to set `P4D_BIN`.
- **Driver:** the official `p4` client. The harness looks for `p4` on `PATH`,
  then falls back to `../perforce/p4` next to the repository;
  `P4BIN` overrides either default. The recorded run used the same
  2025.2/2882317 release as the server. ForceCraft is never driven by `fcc` in
  this harness, so client differences cannot hide or create server differences.
- **Subject:** the prebuilt release server
  `target/release/forcecraft`.
- **Clean-room, black-box only:** the harness starts the shipped binary,
  performs ordinary client operations, and compares client-visible output. It
  does not inspect server sources, internal storage, or protocol captures, and
  it does not use any ForceCraft test hooks.
- **Fresh state:** each run starts a new `p4d` and a new ForceCraft server on
  separate free loopback ports, with independent temporary roots, homes,
  `TMPDIR`s, ticket files, and client `enviro` files. `p4d`'s root directory is
  created before startup.
- **Identical setup:** both servers receive the same user spec, the same client
  name/owner/options/view (only the workspace root path differs), the same two
  source files, and the same write flow through the official client:
  `p4 client -i`, `p4 add`, `p4 submit -d "first parity change"`,
  `p4 edit`, modify, and `p4 submit -d "second parity change"`.
- **Same read matrix after the same history:** the matrix runs after the second
  revision exists. `opened` is additionally captured while the edit is open,
  before the second submit, so both the non-empty and empty forms are covered.
- **Strict comparison:** stdout, stderr, and exit status are compared
  separately. Wording, flags, counts, ordering, spacing, blank lines, and
  stream placement are kept. Only environment-dependent text is normalized
  (see below).
- **Isolation:** `env -i` with explicit `P4PORT`, `P4USER`, `P4CLIENT`,
  `P4TICKETS`, `P4ENVIRO`, `P4CONFIG`, `HOME`, and `TMPDIR`; a `trap` stops
  only the two servers this run started; no `pkill`/`killall`; free ports avoid
  P4V and long-lived lab daemons. On the supported Linux images, coreutils
  `timeout` bounds every client command, so a hang is a failure rather than a
  silent wait.

## How to run

```sh
scripts/parity-server.sh
scripts/parity-server.sh --keep
scripts/parity-server.sh --timeout 30
```

Options and environment:

| Option / variable | Meaning |
|---|---|
| `--keep` | Keep the sandbox, logs, and per-case captures for inspection. |
| `--timeout SECONDS` | Per-command timeout; default `20` (also `PARITY_TIMEOUT`). |
| `P4D_BIN` | Official `p4d` binary; overrides the default lookup. |
| `P4BIN` | Official `p4` client; overrides the default lookup. |
| `PERFORCE_DIR` | Optional directory containing `p4d`/`p4`; default is `../perforce/` next to the repo. |
| `SERVER_BIN` | ForceCraft server binary (default `target/release/forcecraft`). |
| `PARITY_TMPDIR` | Parent directory for the sandbox; default `/tmp`. |

By default the harness uses `p4d` and `p4` from `PATH`. If a tool is not found
there, it falls back to `../perforce/p4d` and
`../perforce/p4` next to the repository. Set `P4D_BIN`/`P4BIN`
(or `PERFORCE_DIR`) if the official tools live elsewhere. Missing tools are a
hard error: the script prints a clear message and exits `2`; it never silently
skips.

Exit status is `0` only when every compared case matches, `1` when at least one
case diverges, and `2` for usage errors, missing binaries, server startup
failure, or setup failure. If `p4d`, `p4`, or the ForceCraft server is missing,
the script prints a clear message and exits `2`.

### CI

The repository CI images do not ship `p4d` or the official `p4` client, so this
test is **local/manual** unless a CI image or job provides both binaries. The
existing CI parity job continues to use `scripts/parity.sh --fcc-only`, which
needs neither. To run this harness in CI, provide `p4d`/`p4` on `PATH` or set
`P4D_BIN`/`P4BIN` (and any required license) in the image or job environment; no
workflow change is made here.

## What is covered

The write flow is setup: it must succeed on both servers, but its output is not
part of the pass/fail matrix. The compared matrix is:

- `info`, `depots`, `clients`, `users`, `groups`
- `dirs '//depot/*'`, `files '//depot/...'`, `fstat '//depot/file.txt'`
- `changes`
- `describe -s 1`, `describe -du 1`, `describe -s 2`, `describe -du 2`
- `print '//depot/file.txt'`, `filelog '//depot/file.txt'`,
  `annotate '//depot/file.txt'`
- `opened` (empty) and `opened (edit)` (one open file)
- `have`, `where file.txt`, `sizes '//depot/...'`
- `counters`, `labels`, `branches`, `streams`, `servers`, `repos`
- `protects`, `typemap -o`, `configure show`
- spec prints: `client -o`, `label -o`, `branch -o`, `stream -o`,
  `job -o`, `depot -o`, `user -o`, `group -o`
- negative cases: missing change `987654`, missing stream
  `//depot/no-such-stream-<tag>`, missing file
  `//depot/no-such-file-<tag>.txt`

The spec prints use fresh/template objects; no label, branch, stream, job,
group, or extra depot is created. The protection table is left at each server's
default. This is intentional: the test compares the read behavior of a fresh
server, not a fully configured site.

### Not covered

Not exercised by this harness: `sync`, `diff`, `integrate`/`merge`/`resolve`,
`shelve`/`unshelve`, `labelsync`/`tag`, job creation/fixes, created
labels/branches/streams/graph repos, installed protection tables, login/tickets/
TLS/security levels, multiple users or clients, restart and durability,
checkpoints/journals/admin, proxy/broker topologies, multi-server replication,
Windows, and concurrency/performance. The write flow's own output is also not
compared. The existing [`scripts/parity.sh`](../scripts/parity.sh) and
[`scripts/parity-authz.sh`](../scripts/parity-authz.sh) cover different slices
(ForceCraft client/server and authorization).

## Normalization policy

Every rule is implemented and commented in
[`scripts/parity-server.sh`](../scripts/parity-server.sh). The harness has no
allowlist and does not drop fields, merge stdout and stderr, or ignore exit
status.

| Pattern | Replacement | Why |
|---|---|---|
| p4d / ForceCraft workspace path | `<WORKSPACE>` | Independent temporary workspaces. |
| p4d / ForceCraft server root | `<SERVERROOT>` | Independent temporary roots. |
| p4d / ForceCraft `HOME` | `<HOME>` | Independent client homes. |
| p4d / ForceCraft `TMPDIR` | `<TMPDIR>` | Independent temporary directories. |
| ticket / enviro files | `<TICKETS>` / `<ENVIRO>` | Independent client state files. |
| p4d log / journal | `<LOGFILE>` / `<JOURNAL>` | Run-specific p4d invocation paths. |
| remaining sandbox path | `<SANDBOX>` | Any other absolute run path. |
| `Peer address:`, `Client address:`, `Server address:` values | `<ADDRESS>` | Ephemeral ports and server bind names. |
| either server port number | `<PORT>` | Free ports differ per run. |
| `Server version:` value; `P4D/...` and `ForceCraft/...` tokens | `<SERVERVERSION>` | Reference vs subject version identity. |
| `Server license:` value | `<LICENSE>` | License/environment state. |
| `ServerID:` value | `<SERVERID>` | Mutable server identity, when present. |
| `YYYY/MM/DD`, `YYYY-MM-DD` | `<DATE>` | Run timestamps. |
| `HH:MM:SS(.fraction)`, including uptime | `<TIME>` | Run timestamps and uptime. |
| trailing `+HHMM GMT` / `+HHMM UTC` | `<TZ>` | Local time-zone rendering. |

The server/peer/client address lines are normalized as whole values because
one server reports `localhost`, another reports a loopback address, and the
peer port is ephemeral. The version and license lines are normalized as whole
values as required for a reference-vs-subject comparison.

**Not normalized:** spec help/comment text (`Perforce` vs `ForceCraft` headers),
default protection tables, internal p4d counters, the `configure` key set and
any non-environment values in it, error wording, exit status, counts, flags,
ordering, spacing, blank lines, and stdout/stderr placement. In particular,
`P4PORT=127.0.0.1:<PORT>` versus `P4PORT=<PORT>` is a real `configure show`
difference and is not smoothed over.

## Actual per-command results

All 41 cases ran against both servers. **No case is "not applicable"** in this
run: every command executed with the same arguments and state on both sides.
The status below is from the run recorded at the top of this file.

| # | Case | Status | Difference |
|---:|---|---|---|
| 1 | `opened (edit)` | match | — |
| 2 | `info` | match | — |
| 3 | `depots` | match | — |
| 4 | `clients` | match | — |
| 5 | `users` | match | — |
| 6 | `groups` | match | — |
| 7 | `dirs //depot/*` | match | — |
| 8 | `files //depot/...` | match | — |
| 9 | `fstat //depot/file.txt` | match | — |
| 10 | `changes` | match | — |
| 11 | `describe -s 1` | match | — |
| 12 | `describe -du 1` | match | — |
| 13 | `describe -s 2` | match | — |
| 14 | `describe -du 2` | match | — |
| 15 | `print //depot/file.txt` | match | — |
| 16 | `filelog //depot/file.txt` | match | — |
| 17 | `annotate //depot/file.txt` | match | — |
| 18 | `opened` | match | — |
| 19 | `have` | match | — |
| 20 | `where file.txt` | match | — |
| 21 | `sizes //depot/...` | match | — |
| 22 | `counters` | known divergence | D1 |
| 23 | `labels` | match | — |
| 24 | `branches` | match | — |
| 25 | `streams` | match | — |
| 26 | `servers` | match | — |
| 27 | `repos` | match | — |
| 28 | `protects` | known divergence | D2 |
| 29 | `typemap -o` | known divergence | D3 |
| 30 | `configure show` | known divergence | D4 |
| 31 | `spec client` | known divergence | D5 |
| 32 | `spec label` | known divergence | D6 |
| 33 | `spec branch` | known divergence | D6 |
| 34 | `spec stream` | match | — |
| 35 | `spec job` | known divergence | D6 |
| 36 | `spec depot` | known divergence | D6 |
| 37 | `spec user` | known divergence | D6 |
| 38 | `spec group` | known divergence | D7 |
| 39 | `negative change` | match | — |
| 40 | `negative stream` | match | — |
| 41 | `negative file` | match | — |

## Known differences

These are the only divergences in the current run. The previously reported
`describe` history/`-s`, `annotate`, empty `opened`, `spec stream`, missing
change, and missing file differences now match and are no longer listed.

### D1 — `counters` exposes different server-internal counters

The reference includes `graphDepotRefcountState = 0` and `upgrade = 58`; ForceCraft
reports only `change = 2` and `maxCommitChange = 2`. These are p4d internals,
not user counters, and they are intentionally not normalized because counters
and counts are part of the compared behavior. Known divergence in the reported
counter surface.

### D2 — Default protection table differs

On a fresh server the reference has an empty protection table:
`p4 protects` exits `1` and prints `Protections table is empty.` ForceCraft
bootstraps a table naming the configured super user:

```text
super user <user> * //...
write user * * //...
```

and exits `0`. This is a deliberate-looking default/security-policy difference,
not a formatting bug. This harness does not install a common protection table;
it compares fresh defaults. See [`scripts/parity-authz.sh`](../scripts/parity-authz.sh)
for installed-table and denial coverage.

### D3 — `typemap -o` help text and trailing blank line differ

The reference emits the Perforce typemap help block and a final blank line;
ForceCraft emits a shorter ForceCraft-specific help block and an extra trailing
blank line. The actual `TypeMap:` body is empty on both. Known spec/help-text
divergence.

### D4 — `configure show` reports a different configuration surface

Reference (normalized values shown):

```text
P4ROOT=<SERVERROOT> (-r)
P4PORT=127.0.0.1:<PORT> (-p)
P4JOURNAL=<JOURNAL> (-J)
P4LOG=<LOGFILE> (-L)
server: 1 (P4DEBUG)
```

ForceCraft:

```text
P4ROOT=<SERVERROOT> (-r)
P4PORT=<PORT> (-p)
threadingmode=true (-d)
server: 1 (debug)
```

ForceCraft omits the bind host from `P4PORT`, does not report `P4JOURNAL`/
`P4LOG`, and reports different keys/values. The log/journal keys partly reflect
how the harness launches p4d, but the reported surface is still genuinely
different. Known divergence.

### D5 — `spec client` omits fields and a default option

Beyond the shorter help text, the reference output includes `Update:` and
`Access:` fields and saves `Options:` with `noaltsync`:
`... normdir noaltsync`. ForceCraft omits `Update:`/`Access:` and the
`noaltsync` default, and uses tighter blank-line formatting. These are real
spec-field/default differences, not only comment text.

### D6 — Spec templates use server-specific help text (and one extra blank line)

`spec label`, `spec branch`, `spec job`, `spec depot`, and `spec user` differ
primarily because the embedded help/comment block is ForceCraft-specific
(`# A ForceCraft ... Specification.` and shorter field descriptions) instead of
the Perforce block. `spec job` also has one extra trailing blank line. The
actual field values below the header otherwise correspond. This is the
"server-specific text" category; it is not normalized because the reference and
subject are supposed to be interchangeable for the official client.

### D7 — `spec group` default `Timeout` and formatting differ

In addition to the shorter help block, the reference prints
`Timeout: 43200` (the default login lifetime) while ForceCraft prints
`Timeout: unset`. The `Description:` and empty `Owners:`/`Users:` sections also
differ by a tab line and extra blank lines. Known default/formatting divergence.

## Mapping to the parity plan

| Plan phase | Exercised here | Notes |
|---|---|---|
| [Phase 0 — Foundation](PLAN.md#phase-0--foundation-done) | `info`, `depots`, client spec, `clients`, two-revision history | Mostly matches; `spec client` is D5. |
| [Phase 1 — Read commands](PLAN.md#phase-1--read-commands-done) | inventory, history, content, workspace, specs, config, negatives | 30 matches; D1–D7 (D2 is also a Phase 3 concern). |
| [Phase 2 — Workspace lifecycle](PLAN.md#phase-2--workspace-lifecycle-done) | `add`, `edit`, two `submit`s as setup | Flow succeeds on both; write output not compared. |
| [Phase 3 — Authentication & security](PLAN.md#phase-3--authentication--security-done) | default `protects` read | D2; no login/tickets/TLS/installed protection table. |
| [Phase 4 — Branching, labels, jobs](PLAN.md#phase-4--branching-labels-jobs-done) | empty lists, label/branch/job templates | Labels/branches match; job template D6; no creation/integration. |
| [Phase 5 — Streams & graph](PLAN.md#phase-5--streams--graph-done) | `streams`, `servers`, `repos`, stream template | Lists and `spec stream` match; no stream depot/switch/graph. |
| [Phase 6 — Durability, admin, scale](PLAN.md#phase-6--durability-admin-scale-done) | not exercised | No restart, checkpoint, journal, verify, or scale test. |
| [Packaging & CI](PLAN.md#packaging--ci-done) | local/manual only | CI images do not ship `p4d`/`p4`; see the CI note above. |

## Related documentation

- [Server README](README.md) — server feature overview and status.
- [Parity plan](PLAN.md) — phases and remaining work.
- [`scripts/parity.sh`](../scripts/parity.sh) — ForceCraft server vs official
  `p4`/`fcc` client matrix (single server, no `p4d` reference).
- [`scripts/parity-authz.sh`](../scripts/parity-authz.sh) — protection and
  ownership behavior.
- [`scripts/parity-server.sh`](../scripts/parity-server.sh) — this harness.
- [`scripts/README.md`](../scripts/README.md) — harness usage and safety notes.

## Interpreting and maintaining this result

- **Do not normalize away a divergence to make the suite green.** Only add a
  normalization rule when the text is genuinely environment-dependent, keep it
  as narrow as possible, and document it in both the script and this file.
- **The remaining 11 failures are not correctness bugs in the tested flow.**
  They are spec help/template and default-field differences (D5, D6, D7), plus
  server-internal counters, default protections, typemap help, and configure
  reporting (D1, D2, D3, D4). Decide explicitly whether each should be aligned
  with the reference or documented as an intentional product difference.
- **Keep the fixed cases covered.** `describe` history/`-s`, `annotate`, empty
  `opened`, `spec stream`, missing change, and missing file now match; do not
  drop those cases from the matrix when editing the harness.
- **Do not treat 30/41 as overall parity.** This matrix is deliberately narrow:
  one user, one workspace, fresh defaults, two revisions, and no mutations
  beyond the setup flow.
- **Keep the reference version pinned** in the run record above. A different
  `p4d`/`p4` release can change help text, defaults, or error wording and must
  be recorded as a new run.
