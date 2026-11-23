# ForceCraft parity status

ForceCraft is tested against official Helix Core in two independent directions:

| Axis | Reference | Subject | Harness |
|---|---|---|---|
| Server | official `p4d`, driven by official `p4` | ForceCraft `forcecraft` | [`scripts/parity-server.sh`](scripts/parity-server.sh) |
| Client | official `p4` | clean-room `fcc` | [`scripts/parity-client.sh`](scripts/parity-client.sh) |

Both are black-box suites. They start fresh servers on free loopback ports with
temporary roots, register the same user/client/workspace, and compare stdout,
stderr, and exit status. Binary transfers are compared as bytes. The only
normalization is for genuinely environment-dependent text: server banners,
roots, addresses, ports, dates, times, uptime, license lines, mutable IDs, and
temporary paths. Wording, flags, counts, ordering, blank lines, stream routing,
and exit codes are not relaxed.

Results on **2026-11-23**, Linux x86_64:

| Suite | Reference version | Subject version | Cases | Match | Divergence |
|---|---|---|---:|---:|---:|
| Server | `p4d` `2025.2/2882317` | `forcecraft` `0.1.0` | 73 | **62** | **11** |
| Client | `p4` `2025.2/2882317` | `fcc` `0.1.0` | 69 | **69** | **0** |

The client suite exits `0`. The server suite exits `1` while the divergences
below remain, by design: known differences are reported, never allowlisted.

These numbers are a measured status, not a claim of complete parity. The
server suite covers a 73-case read/write-command matrix after an identical
two-revision write flow; the client suite covers 69 client-focused cases. Other
harnesses cover commands, authorization, daemons, and topology (see
[Coverage](#coverage)).

## Server divergences

The remaining 11 server cases are template, help-text, and server-default
differences rather than protocol failures:

| Case | Difference |
|---|---|
| `counters` | `p4d` exposes its internal `graphDepotRefcountState` and `upgrade` counters; ForceCraft does not (server internals are not part of the data model). |
| `protects` | With no explicit protections table, `p4d` exits `1` with `Protections table is empty.`; ForceCraft reports a default table (`super user ...`, `write user * * //...`) and exits `0`. |
| `typemap -o` | The specification comment/help block and blank lines differ; the `TypeMap:` form itself is present. |
| `configure show` | Reported tunables differ (`P4PORT` rendering, log/journal keys, debug/threading names). |
| `spec client` | ForceCraft uses its own short help block; `Update`/`Access` and the `noaltsync` default now match. |
| `spec label` | ForceCraft uses its own short header instead of the reference help block. |
| `spec branch` | Same: short ForceCraft header, no reference help block. |
| `spec job` | Same, plus a trailing blank-line difference. |
| `spec depot` | Same: short ForceCraft header, no reference help block. |
| `spec user` | Same: short ForceCraft header, no reference help block. |
| `spec group` | Short ForceCraft header and small blank-line/description layout differences; `Timeout: 43200` now matches. |

`spec stream` is not in this list: the server now rejects a non-stream depot
with the reference error and exit status.

These differences are deliberate where they expose ForceCraft-specific spec
wording or unsupported tunables; the server-side document records them
individually with the exact observed text.

## Coverage

| Harness | Cases | What it checks |
|---|---:|---|
| [`scripts/parity-server.sh`](scripts/parity-server.sh) | 73 | Same write flow on `p4d` and ForceCraft, then read-command output/exit parity through official `p4`. |
| [`scripts/parity-client.sh`](scripts/parity-client.sh) | 69 | Official `p4` vs `fcc` on one ForceCraft server: specs, diffs, binary print, sync bytes/permissions, status/reconcile/clean/revert, aliases, error streams, `FCC*` aliases, ticket interop. |
| [`scripts/parity.sh`](scripts/parity.sh) | 42 | Broad command/output parity between `p4` and `fcc`. |
| [`scripts/parity-authz.sh`](scripts/parity-authz.sh) | 70 | Protections, security levels, ownership, and restricted commands. |
| [`scripts/daemons.sh`](scripts/daemons.sh) | — | Proxy and broker pass-through smoke tests. |
| [`scripts/topology.sh`](scripts/topology.sh) | — | Broker → proxy → server integrated smoke test. |
| `cargo test --workspace` | 104 | 56 library + 26 server-bin + 22 client tests. |

All of the above pass as of the date above, except the 11 documented server
parity divergences.

## Running the parity suites

Requirements: a release build of ForceCraft and the official Helix Core
`p4`/`p4d` binaries. The scripts resolve `p4`/`p4d` from `PATH` and accept
`P4BIN`/`P4D_BIN` overrides.

```sh
cargo build --release

scripts/parity-server.sh            # exits 1 while 11 documented diffs remain
scripts/parity-client.sh            # expected to exit 0
scripts/parity.sh                   # p4 vs fcc command parity
scripts/parity-authz.sh             # authorization parity
scripts/daemons.sh                  # proxy/broker smoke
scripts/topology.sh                 # integrated topology smoke
```

Both focused suites support `--keep` to retain the sandbox and captures,
`--timeout SECONDS` for a per-command deadline, and `--help`. Environment
overrides include `PARITY_TMPDIR`, `PARITY_TIMEOUT`, `P4BIN`, `P4D_BIN`,
`FCC`, and `SERVER_BIN`. Missing official binaries are a hard error (exit
`2`), not a silent skip.

CI runs the fcc-only parity smokes, authorization smoke, daemons, and topology
jobs, plus `cargo test --workspace --exclude forcecraft-gui` and a separate GUI
build. CI images do not ship `p4`/`p4d`, so the two focused reference suites
are local/manual unless those binaries are provided.

## What parity work fixed

The focused suites found and drove fixes for real behaviour, including:

- `describe` history attribution (the revision created by a change, not always
  the head revision), `describe -s` header suppression, and affected-file order;
- `annotate` last-change revision attribution instead of line numbers;
- empty `opened` output (`File(s) not opened on this client.`);
- `spec stream` rejection for non-stream depots;
- missing-change and missing-file wording and exit status;
- client rendering of quoted `%'...'%` literals such as the `dbstat` usage text;
- binary `print` through `client-OutputBinary`, `print -a` head-first ordering,
  `filelog -m` argument parsing, `fstat -T` field filtering, `describe -ds`
  summaries, and `opened -a` empty wording;
- client-spec `Update`/`Access`/`noaltsync` defaults and the group `Timeout`
  default.

## Known limits outside these suites

The parity documents record the remaining gaps rather than hiding them:

- the proxy's cache-on-submit is opt-in for gzip upstreams;
- the broker parses a service user but does not authenticate client sessions;
- the fixed ticket challenge is mitigated by random challenges/TLS, not removed
  from older configurations;
- inbound proxy TLS is 1.2 only;
- per-connection frame memory can reach 256 MiB;
- binary diff is text-converted;
- the broker trigger timeout (10 s) is stricter than the reference;
- the GUI is covered by its own build and manual checks, not these CLI suites.

## Documents

- [Server parity](Server/PARITY.md) — scope, 73-case table, and all 11
  differences with exact observed text.
- [Client parity](Client/PARITY.md) — scope, 69-case table, normalization, and
  caveats.
- [Server README](Server/README.md) and [Client README](Client/README.md) —
  implemented feature surface.
- [Server PLAN](Server/PLAN.md) — parity roadmap.
- [GUI README](Gui/README.md) — desktop client scope and limitations.
