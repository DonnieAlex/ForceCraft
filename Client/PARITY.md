# Client parity: official `p4` vs `fcc`

This document records a black-box, client-side comparison of the official
Helix Core `p4` client with the clean-room `fcc` client. Both clients are
driven against **one fresh ForceCraft server**, with the same user, client, and
workspace. The harness is
[`scripts/parity-client.sh`](../scripts/parity-client.sh).

The goal is client parity, not server parity: the server is held constant, and
the comparison asks whether `p4` and `fcc` show the same formatting, bytes,
permissions, streams, exit statuses, environment behaviour, and authentication
interoperability for the same operations.

## Result at a glance

Final confirmation run on **2026-11-23 17:29 UTC** on Linux x86_64:

| Item | Value |
|---|---|
| Reference client | official `p4` `P4/LINUX26X86_64/2025.2/2882317` (2026/01/27) |
| Subject client | `fcc 0.1.0` |
| Server | ForceCraft `ForceCraft/LINUX26X86_64/0.1.0` (2026/11/22) |
| Compared cases | **53** |
| Passed | **53** |
| Failed | **0** |
| Script exit status | **0** |

**This is not a claim of complete client parity.** All 53 client-focused cases
pass: the output-comparison cases match after environment normalization, and
the password/ticket cases pass their interop assertions. The suite covers a
deliberately narrow slice of client behaviour and is not a universal parity
proof. The previously observed bare `dbstat` usage-text divergence (`%'...'%`
literal blocks) is fixed in the current client and now passes.

The recorded command was:

```sh
PARITY_TMPDIR=/tmp scripts/parity-client.sh
```

The exact summary was:

```text
parity-client: 53 passed, 0 failed, 53 total
```

With the updated PATH-first default, this run selected `/usr/bin/p4` (the same
`P4/LINUX26X86_64/2025.2/2882317` revision as the sibling Helix Core copy).

The confirmation run covers the same 53 cases and the same binary-print output
hash as the pre-fix run; the previously failing `dbstat` case now passes.

## Scope and methodology

- **Same server, two clients.** The harness starts one ForceCraft server on a
  dynamically chosen free loopback port, with a fresh temporary root. It then
  registers one user spec and one client spec rooted at one workspace.
- **One identity, one workspace.** Both clients use the same `P4USER`,
  `P4CLIENT`, workspace root, ticket file, and server. This is what makes
  client-visible differences meaningful.
- **Setup is shared, not compared.** Setup creates a text file, a nested text
  file, an executable-script text file, and a binary file (NUL, high bytes, no
  final newline), then adds and submits them through `fcc` as change 1. Setup
  failure exits `2`.
- **Read-only cases** run `p4` and then `fcc` against the same live state.
- **Stateful cases** reset to the same starting state between clients.
  `revert` re-opens and re-modifies the file for the `fcc` side; the
  `sync -f -n` preview and `sync -f` transfer start from all files missing for
  each client.
- **Strict comparison.** `stdout`, `stderr`, and the exit status are captured
  separately and compared separately. Wording, punctuation, counts, ordering,
  spacing, blank lines, stream placement, and exit status are not relaxed.
- **Bytes and metadata.** Binary `print` output is compared with `cmp` and by
  hash. Sync and revert cases compare file hashes and Unix mode bits
  (`444` read-only) in addition to command output.
- **Clean-room subject.** `fcc` links no vendor client library; framing,
  prompts, tickets, trust, and transfer are implemented from observed wire
  behaviour. See [`README.md`](README.md) and [`MANGLE.md`](MANGLE.md).
- **No security changes.** The server stays at the default `security=0`.
  Password/ticket interop is tested only there; no security level is raised or
  left changed.

### What is not covered

This harness does not compare authorization/protection behaviour, TLS/trust,
proxy/broker/replication topologies, server restart/durability, GUI behaviour,
or the full command inventory. Those belong to
[`scripts/parity-authz.sh`](../scripts/parity-authz.sh),
[`scripts/parity.sh`](../scripts/parity.sh), the daemon/topology smokes, and the
server-side parity work respectively. It also does not compare against a real
Perforce server; the server is always ForceCraft.

## How to run

```sh
scripts/parity-client.sh
scripts/parity-client.sh --keep
scripts/parity-client.sh --timeout 30

PARITY_TMPDIR=/tmp \
P4BIN=/opt/perforce/bin/p4 \
FCC=/path/to/fcc \
SERVER_BIN=/path/to/forcecraft \
    scripts/parity-client.sh
```

Options and environment:

| Option / variable | Meaning |
|---|---|
| `--keep` | Keep the temporary sandbox, server log, and captures. |
| `--timeout SECONDS` | Per-command timeout; default `20` (also `PARITY_TIMEOUT`). |
| `-h`, `--help` | Print usage and exit `0`. |
| `P4BIN` | Official `p4` client. Defaults to `p4` on `PATH`, then `../perforce/p4` next to the repository; `P4BIN` overrides. |
| `FCC` | `fcc` binary. Defaults to `target/release/fcc`. |
| `SERVER_BIN` | ForceCraft server. Defaults to `target/release/forcecraft`. |
| `PARITY_TMPDIR` | Parent directory for the sandbox; default `/tmp`. |

Exit status is `0` only when every case matches, `1` when at least one case
diverges, and `2` for usage errors, missing binaries, server startup failure,
or setup failure. If the official client is missing, the script prints guidance
and exits `2`; it never silently skips the comparison.

The script does **not** build binaries. Build the release binaries first if
they are missing (for example with `cargo build --release`), then run the
harness so an accidental cargo build cannot surprise a memory-constrained
machine.

### CI

The repository CI images do not ship the official `p4` client, so this harness
is local/manual unless an image or job provides `P4BIN`. Existing CI continues
to run the fcc-only smoke suites (`scripts/parity.sh --fcc-only` and
`scripts/parity-authz.sh --fcc-only`), which need neither `p4` nor the official
server. No workflow change is made here.

## Coverage

The 53 cases break down as follows.

| Area | Cases | Result | What is checked |
|---|---:|---|---|
| Specification `-o` output | 8 | 8/8 | `client`, `label`, `branch`, `stream`, `job`, `depot`, `user`, `group`; exact lines, fields, blank lines, and trailing newline |
| Local `diff` | 2 | 2/2 | `diff` and `diff -du` on a modified, opened text file; depot/workspace headers, hunk, and context |
| Binary `print` | 2 | 2/2 | Raw bytes via `cmp`, then complete-output hash |
| `sync` | 7 | 7/7 | `sync -n` up-to-date, `sync` up-to-date, forced preview, preview writes nothing, forced transfer output, transferred hashes/modes, up-to-date after transfer |
| Workspace scan and revert | 8 | 8/8 | `status`, `reconcile -n`, `clean -n` when clean and when dirty (edit + missing + untracked); `revert //...`; restored content and `444` bits |
| Aliases | 4 | 4/4 | `changelist -o`, `rec -n`, `update -f -n`, `workspaces` |
| `verify` / `dbstat` | 5 | 5/5 | `verify` text/binary/missing pattern, `dbstat -a`, bare `dbstat` usage |
| Errors and stream routing | 7 | 7/7 | Missing file (`print`, `filelog`, `sync`), missing change (`change -o`, `describe`), missing stream, submit with nothing open |
| `FCC*` environment aliases | 2 | 2/2 | `FCCPORT`/`FCCUSER`/`FCCCLIENT` accepted without `P4*`; correct `FCC*` wins over wrong `P4*` |
| Password/ticket interop | 8 | 8/8 | fcc-set password accepted by `p4 login`; p4 ticket read by `fcc`; p4-set password accepted by `fcc login`; fcc ticket read by `p4`; both ticket file formats |

Highlights:

- **Spec trailing newlines.** Every spec form ends with a blank line in both
  clients; the comparison is byte-oriented after normalization, so a missing
  final newline or an extra blank line fails the case.
- **Diff formatting.** `diff` emits the `==== //depot/file.txt#1 - <path> ====`
  header and classic hunks; `diff -du` emits unified `---`/`+++` headers with
  depot and workspace paths. Both clients match, including the order of
  `-beta`/`+BETA` and the added `delta`.
- **Sync state.** The `sync -f -n` preview writes nothing; plain `sync -n` is
  also exercised when up-to-date. `sync -f` writes the source bytes: text,
  executable-script text, and binary hashes match, and all synced files are
  mode `444`. `revert` restores the depot content and mode `444`.
- **Binary `print`.** The official client and `fcc` produce identical complete
  output bytes (shared hash `fae8b9329f669861df0997a2f0e87b0c` in the recorded
  run). ForceCraft currently sends every revision through its text output path
  (`client-OutputText` plus lossy UTF-8 conversion in `send_print`), so this
  binary revision is not delivered as its original source bytes by either
  client. That is a server-side observation, not a client divergence; the
  `sync` case separately proves byte-perfect binary transfer.
- **Errors.** Missing files exit `1` with the message on stderr. Missing
  changes and streams exit `0` with the message on stderr, exactly as the
  official client does. Submitting with nothing open exits `1` with
  `No files to submit.` on stderr.
- **`dbstat` usage.** `dbstat -a` and bare `dbstat` both match, including the
  literal usage block with brackets and `%` quoting. The fixed client emits
  `%'...'%` blocks verbatim while `'%key%'` substitutions still render.
- **Environment aliases.** `fcc` accepts FCC spellings for port, user, and
  client with no `P4*` variables present, and a correct `FCC*` value wins over
  a deliberately wrong `P4*` value. The reference output is produced by the
  official `p4` client with the ordinary `P4*` spelling against the same server.
- **Passwords and tickets.** At `security=0`, `fcc passwd` sets a password that
  official `p4 login` accepts, and official `p4 passwd` sets a password that
  `fcc login` accepts. A ticket written by `p4 login` is read by `fcc login -s`,
  and a ticket written by `fcc login` is read by `p4 login -s`. Both ticket
  files use the familiar `host:port=user:hex` line format.

## Normalization rules

Every rule is implemented and commented in
[`scripts/parity-client.sh`](../scripts/parity-client.sh). Only genuinely
environment-dependent text is rewritten.

| Pattern | Replacement | Why |
|---|---|---|
| Word `p4` or `fcc` in messages | `CLIENT` | The program name differs by definition. |
| Hostname (short, FQDN, `uname -n`) | `<HOST>` | Machine-dependent. |
| Workspace, server root, home, temp, ticket, enviro, sandbox paths | `<WORKSPACE>`, `<SERVERROOT>`, `<HOME>`, `<TMPDIR>`, `<TICKETS>`, `<ENVIRO>`, `<SANDBOX>` | Each run uses a unique temporary tree. |
| Remaining files under `TMPDIR` | `<TMPPATH>` | Client temporary file names are run-dependent. |
| `Peer address:`, `Client address:`, `Server address:` values | `<ADDRESS>` | Ephemeral client ports and bind addresses. |
| `127.0.0.1:<port>`, `:<port>`, `P4PORT=<port>` | `<ADDRESS>` / `<PORT>` | The server port is chosen per run. |
| `YYYY/MM/DD` and `YYYY-MM-DD` | `<DATE>` | Spec timestamps, depot/user dates, and diff headers. |
| `HH:MM:SS` and fractional seconds | `<TIME>` | Spec timestamps, diff headers, and server uptime. |
| Time-zone suffix (`+0000 GMT`, `+0000 UTC`) | `<TZ>` | Host time-zone rendering. |

Deliberately **not** normalized:

- wording, punctuation, capitalization, and field labels
- counts, change numbers, revision numbers, file counts, and sizes
- ordering and grouping of lines
- spacing, tabs, blank lines, and trailing newlines
- stdout versus stderr placement
- exit status
- file bytes, hashes, and permission bits
- stream names, user/client names, and depot paths used by the test
- ticket contents (tickets are random per login; their format is asserted)

A divergence is never fixed by widening normalization. If text changes only
because of the environment, add the narrowest rule that covers it; otherwise
fix the client and keep the case red until then.

## Known client limitations

These are documented in more detail in [`README.md`](README.md) and
[`MANGLE.md`](MANGLE.md).

- **Password prompt variants.** `fcc` implements the `mangle` prompt used by
  ForceCraft (and documented for the official server flows in
  [`MANGLE.md`](MANGLE.md)). If a server asks for a `digest`-style prompt
  instead, `fcc` falls back to sending the password as typed.
- **Non-text diff.** `fcc diff` compares bytes as text, so invalid UTF-8 can
  surface as replacement characters; the official client normally skips
  non-text files unless `-t` is requested. Large files use a linear fallback
  rather than an unbounded LCS table. See [`README.md`](README.md).
- **Reconcile scan scope.** `fcc` skips hidden entries and symbolic links and
  does not yet implement `.p4ignore` patterns, so build artifacts under visible
  directories can be reported as untracked. This harness checks simple
  clean/dirty states, not a full ignore-pattern matrix.
- **Replication commands.** `pull`, `push`, and `fetch` assume the server has
  `FORCECRAFT_REPL_SECRET` and peer addresses configured; replication is not
  exercised here.
- **Binary `print` and the ForceCraft server.** The server's `send_print`
  currently uses the text output path for all revisions. Both clients therefore
  receive the same lossy bytes for a binary file; client parity holds, but the
  bytes are not the original source bytes. See the binary-print note under
  [Coverage](#coverage).

## Relationship to the other parity harnesses

- [`scripts/parity.sh`](../scripts/parity.sh) is the broad command/output
  parity suite. It covers inventory, history, specs, negatives, `print`,
  `filelog`, `describe`, `annotate`, a basic edit/diff/revert flow, and has an
  `--fcc-only` CI smoke mode. This client harness goes deeper on client-local
  formatting, transfer bytes and permissions, workspace scans, aliases,
  `FCC*` environment precedence, and password/ticket interop.
- [`scripts/parity-authz.sh`](../scripts/parity-authz.sh) is the authorization
  suite. It creates a super user plus an unprivileged user and exercises
  protection-table allow/deny behaviour, ownership, groups, counters, keys, and
  admin-only commands. This harness intentionally stays at `security=0` with
  one superuser-like identity, so it does not overlap that authorization matrix.
- The three suites are complementary: `parity.sh` answers "does the server
  behave the same through both clients?", `parity-authz.sh` answers "do both
  clients see the same authorization decisions?", and `parity-client.sh`
  answers "do both clients format, transfer, scan, and authenticate the same
  way?".
- CI images without the official `p4` client run the fcc-only smokes. Run this
  harness on a workstation or in a job that supplies `P4BIN` when changing
  client formatting, transfer, environment, or ticket code.
