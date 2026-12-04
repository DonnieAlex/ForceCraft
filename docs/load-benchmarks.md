# Server load benchmarks

Status: repeatable harness + published numbers · 2026-12-04

The harness is [`scripts/load-server.py`](../scripts/load-server.py). It starts
a fresh server, creates real client workspaces, seeds content, and runs
concurrent read, submit and sync phases through a real client binary. It records
success/error counts, p50/p95/p99/max latencies, throughput, server peak RSS,
CPU time and SQLite row counts, and writes both Markdown and JSON reports.

This is an end-to-end CLI benchmark: every measured operation starts a client
process, connects, runs the command and exits. It therefore includes client
process startup and is **not** a pure protocol-throughput measurement. The
server CPU time in every run is small (about 2 s for tens of thousands of
operations), so the client process scheduler is usually the limiter.

## Method

- Linux x86_64, 32 logical CPUs, release build, tmpfs server root.
- One user per `--users`, one dedicated workspace per client.
- `read` rotates `files`, `fstat`, `print`, `changes -m 20` and `filelog`.
- `submit` runs `add` + `submit` for a distinct file per task.
- `sync -f` re-transfers a seeded file.
- `--client fcc` drives read, submit and sync with the clean-room client;
  workspace setup and seeding always use the reference client. Each load client
  runs inside its own workspace so downloads resolve under the client root.
- Percentiles are nearest-rank over successful command wall times.
- `--profile quick` is a smoke run; `--profile full` is the published profile.
- Metadata rows are read from `metadata.db` after the phases.

Reproduce:

```sh
cargo build --release -p forcecraft -p forcecraft-client
scripts/load-server.py --profile full --out /tmp/load-p4
scripts/load-server.py --profile full --client fcc --out /tmp/load-fcc
```

## Full profile — 64 clients / 8 users / 1 MiB seed files

### Official `p4` client

| Phase | Count | Errors | p50 ms | p95 ms | p99 ms | Max ms | Req/s |
|---|---:|---:|---:|---:|---:|---:|---:|
| read (128 concurrent) | 2,000 | 0 | 19.5 | 59.6 | 73.0 | 107.2 | 4,518 |
| submit (64 concurrent) | 64 | 0 | 106.7 | 141.3 | 146.1 | 149.2 | 399 |
| sync (64 concurrent) | 128 | 0 | 41.7 | 74.9 | 87.8 | 88.0 | 1,019 |

Peak RSS **64.6 MiB** · server CPU **2.23 s** · files 192, revisions 192,
changes 65, have 381.

### Clean-room `fcc` client

| Phase | Count | Errors | p50 ms | p95 ms | p99 ms | Max ms | Req/s |
|---|---:|---:|---:|---:|---:|---:|---:|
| read (128 concurrent) | 2,000 | 0 | 18.3 | 46.4 | 79.4 | 104.3 | 5,118 |
| submit (64 concurrent) | 64 | 0 | 93.1 | 123.0 | 126.7 | 126.9 | 452 |
| sync (64 concurrent) | 128 | 0 | 43.1 | 64.2 | 75.1 | 76.1 | 1,067 |

Peak RSS **53.7 MiB** · server CPU **2.28 s**.

### Durable submit

A submit is now acknowledged only after the committed state is written. On the
same full profile this costs about 6 ms p50 and ~14% submit throughput:

| Phase | Count | Errors | p50 ms | p95 ms | p99 ms | Req/s |
|---|---:|---:|---:|---:|---:|---:|
| read | 2,000 | 0 | 21.2 | 50.8 | 68.8 | 4,644 |
| submit | 64 | 0 | 112.7 | 158.4 | 171.5 | 342 |
| sync | 128 | 0 | 38.4 | 71.7 | 81.2 | 975 |

Peak RSS **55.3 MiB**. A SIGKILL immediately after a successful submit and a
restart still lists the change and prints its content.

### Final run after security hardening

The last full run (same 64 clients / 1 MiB seed, after ownership checks, read
gates, the 16 MiB frame cap and the spool/login limits) produced:

| Phase | Count | Errors | p50 ms | p95 ms | p99 ms | Req/s |
|---|---:|---:|---:|---:|---:|---:|
| read | 2,000 | 0 | 17.9 | 53.2 | 69.1 | 5,198 |
| submit | 64 | 0 | 130.6 | 175.5 | 178.7 | 328 |
| sync | 128 | 0 | 48.7 | 82.8 | 95.7 | 872 |

Peak RSS **63.6 MiB**, server CPU **1.82 s**. A final 1,000-session storm peaked
at **992 threads / 46 MiB**, zero errors, p99 **0.19 ms**.

## Small-file profile — 4 KiB seed files

| Client | Read concurrency | Read Req/s | Read p50 / p99 ms | Submit Req/s | Sync Req/s | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|
| `p4` | 256 | 5,308 | 39.6 / 107.8 | 187 | 319 | 38.2 MiB |
| `fcc` (quick, 8 clients) | 16 | 4,042 | 2.1 / 3.6 | 457 | 1,572 | 7.6 MiB |

## What the first run exposed, and what changed

The first full run peaked at **23 GiB** and 72 read req/s:

1. **Read commands cloned the entire file map, including inline bodies.**
   `files`, `fstat`, `print`, `filelog`, `annotate`, `opened`, `where`, labels
   and size listings now clone metadata-only records; bodies are read from the
   CAS blob for the one file that needs them. This cut the peak to **815 MiB**.
2. **Bodies up to 8 MiB stayed inline in the authoritative state.** The inline
   threshold is now **64 KiB**; larger bodies stay lazy in CAS, as the existing
   large-asset path already handled. This cut the peak to **64.5 MiB** and
   restored write throughput (saves no longer walk MiB-scale inline bodies).
3. **The server did not set `TCP_NODELAY` on accepted sockets.** Every `fcc`
   command paid a ~40 ms delayed-ACK penalty (42 ms vs 2 ms for `p4`). Setting
   it on accept brought `fcc` to ~1 ms per command.
4. **Routine client disconnects were logged as server errors.** Broken pipes,
   resets and EOF now stay silent unless `FORCECRAFT_DEBUG` is set.

## Durability and persistence

Long-lived connections used to persist only when the connection closed. A
coalescing persistence thread now saves within ~20 ms of each mutating command,
and the final connection-end save remains. Upload/shelve transfer frames are
classified as non-mutating so chunks do not trigger saves.

## Connection storm — 1,000 simultaneous sessions

The CLI profiles above start a process per command. `fccload` (in the client
crate) instead opens many protocol connections from one process, holds all of
them open until every peer has connected, then runs one command per connection.
`scripts/session-storm.sh` starts a fresh server, creates a workspace, seeds a
file, and reports the storm results.

| Command | Sessions | Count | Errors | p50 ms | p95 ms | p99 ms | Max ms | Peak threads | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `user-files` | 1,000 | 1,000 | 0 | 0.09 | 0.27 | 0.39 | 0.57 | 990 | 42 MiB |
| `user-fstat` | 1,000 | 1,000 | 0 | 0.09 | 0.18 | 0.28 | 0.39 | 987 | 44 MiB |
| `user-files`, 10 iterations | 500 | 5,000 | 0 | 0.05 | 0.10 | 0.18 | 0.55 | 504 | 27 MiB |

The `elapsed_s` in a storm report includes connection establishment and the
barrier wait (~2–3 s); the latency columns measure the command round-trip after
all connections are open.

Reproduce:

```sh
cargo build --release -p forcecraft -p forcecraft-client
scripts/session-storm.sh --sessions 1000
scripts/session-storm.sh --sessions 1000 --command user-fstat --arg //depot/seed.txt
scripts/session-storm.sh --sessions 500 --iterations 10
```

The reference protocol uses one command per connection; a "persistent session"
in the p4 sense is a long-lived **connection** only for the duration of a
command. `fccload` therefore validates the 1,000-simultaneous-connection target,
not 1,000 commands multiplexed on one socket.

## Mixed read/write storm — 300 sessions

`session-storm.sh --mixed` keeps the connection barrier and makes odd sessions
run `user-add` on a distinct local file while even sessions run `user-files`.
This exercises the write lock, SQLite save and persistence writer under the
same connection storm.

All sessions come from the loopback address, so the harness disables the
per-source-address admission cap for its disposable benchmark server
(`FORCECRAFT_MAX_CONNECTIONS_PER_IP=0`); a stock server keeps its 256 default.
Without the override the unchanged 300-session run rejected 44 connections
during the handshake and logged `per-IP connection limit 256 reached`.

| Path | Sessions | Count | Errors | p50 ms | p95 ms | p99 ms | Max ms | Req/s | Peak threads | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| default | 300 | 300 | 0 | 2.70 | 31.00 | 31.13 | 31.21 | 2,877 | 256 | 22 MiB |
| store+lazy | 300 | 300 | 0 | 33.30 | 69.03 | 70.20 | 70.59 | 2,041 | 304 | 57 MiB |

Values are the median of three runs on commit `93b2188`; individual run p50
ranged 1.71-3.51 ms on the default path and 28.62-38.86 ms on the store+lazy
path. `store+lazy` sets `FORCECRAFT_METADATA_STORE=1` and
`FORCECRAFT_METADATA_LAZY_REVISIONS=1`; both flags remain off by default. The
small-root store latency is recorded with the run in
[`133-mixed-300-load.txt`](gui-parity/evidence/EV-010/133-mixed-300-load.txt).

Reproduce:

```sh
cargo build --release -p forcecraft -p forcecraft-client
PARITY_TMPDIR=/tmp/opencode scripts/session-storm.sh --sessions 300 --mixed
FORCECRAFT_METADATA_STORE=1 FORCECRAFT_METADATA_LAZY_REVISIONS=1 \
  PARITY_TMPDIR=/tmp/opencode scripts/session-storm.sh --sessions 300 --mixed
```

### Historical 1,000-session mixed run (2026-11-28, before the per-IP cap)

| Mode | Sessions | Count | Errors | p50 ms | p95 ms | p99 ms | Max ms | Peak threads | Peak RSS |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| mixed read/add | 1,000 | 1,000 | 0 | 113.0 | 236.3 | 262.1 | 270.0 | 987 | 56 MiB |

That run predates the per-source-address admission cap; the same command with
default limits now stops at 256 connections from one address.

The script reverts the created opens after the report. This is a write-open
storm, not 300 concurrent submits; submit durability and throughput are covered
by the full CLI profile.

## Metadata scale — 1,000,000 files

A direct 1M-row metadata test (empty bodies) measured the per-command scaling
fixes:

| Operation | Before | After |
|---|---:|---:|
| `files` subdirectory (10k rows) | 698 ms | 119 ms |
| `add` | 196 ms | 6 ms |
| `submit` | 2,123 ms | 6 ms |
| Peak RSS | 1,381 MiB | 780 MiB |

The save path now processes dirty files/changes only and no longer rewrites the
full blob manifest per command. `blobs.manifest` is produced by
`admin checkpoint` and on-demand by `admin verifyblobs`; run a checkpoint
immediately before a backup. Targeted read commands clone only matching records.
Full 1M-line `files //depot/...` output remains inherently large (~3 s) because
it emits every row.

## Metadata scale — 10,000,000 files (store+lazy)

The store+lazy path was run at 10,000,000 synthetic rows with
`scripts/acceptance-1m.sh --files 10000000 --timeout 1800 --keep`:

| Measurement | 1M store+lazy | 10M store+lazy |
|---|---:|---:|
| Synthetic metadata | 1,000,001 rows, 8.2 s | 10,000,001 rows, 118.1 s |
| Startup | 389 ms, 7.4 MiB RSS | 3,919 ms, 7.7 MiB RSS |
| Startup HWM | 7.5 MiB | 7.7 MiB |
| Full listing | 1,000,001 rows, 4.1 s | 10,000,001 rows, 38.1 s |
| Full-listing HWM | 8.9 MiB | 9.1 MiB |
| `files -m 1000` | 7 ms | 12 ms |
| Targeted `fstat` | 20/20, 2.0 ms avg | 20/20, 2.0 ms avg |
| Restart | 384 ms, 7.5 MiB RSS | 3,890 ms, 7.7 MiB RSS |
| Backup/restore | passed | passed |

Startup RSS stayed effectively flat (7.4 to 7.7 MiB) while the row count grew
tenfold, under the plan's 1 GiB target at 10M. The database held
10,000,001 files and revisions in 9.0 GiB; the server logged
`metadata loaded rows=0 revisions=0 deferred=true`, so rows were not loaded into
a whole-file map. The listing time and output size grow with the emitted rows;
this is a synthetic-row run, not a production dataset.

Reproduce (set `SERVER_BIN`/`FCC` if the binaries are not in this checkout's
`target/release`):

```sh
FORCECRAFT_METADATA_STORE=1 FORCECRAFT_METADATA_LAZY_REVISIONS=1 \
  TMPDIR=/tmp/opencode \
  scripts/acceptance-1m.sh --files 10000000 --timeout 1800 --keep
```

The full record is
[`134-m8-10m.txt`](gui-parity/evidence/EV-010/134-m8-10m.txt).

## Group-commit write path

`FORCECRAFT_GROUP_COMMIT_MS` (default 2 ms, 0 disables the artificial window)
batches concurrent releases into one SQLite commit; the release waits for the
commit result.

| Profile | Reads/s | Submits/s | Syncs/s | Peak RSS |
|---|---:|---:|---:|---:|
| 64 clients, 1 MiB seed, 2 ms | 5,439 | 596 | 2,739 | 45 MiB |
| 64 clients, 1 MiB seed, 0 ms | 5,056 | 607 | 2,523 | 51 MiB |

The previous full-profile baseline was ~314-450 submits/s. A burst of eight
concurrent mutate/release connections produces one writer save; a connection
that ends without a release persists at connection end.

### Full profile rerun after M1-M7 (2026-12-04)

Rerun of the same 64-client / 8-user / 1 MiB-seed profile on commit `a3c90bd`,
with the default path and the M7 store+lazy path. Values are the median of
three fresh-root runs per row; every phase had zero errors and the server log
had no error lines.

| Path | Client | Reads/s | Submits/s | Syncs/s | Read p50/p99 ms | Submit p50/p99 ms | Sync p50/p99 ms | Peak RSS |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| default | `p4` | 5,629 | 574 | 2,217 | 12.83 / 40.91 | 66.65 / 100.58 | 20.15 / 31.23 | 52.05 MiB |
| default | `fcc` | 6,359 | 537 | 2,315 | 10.78 / 33.49 | 82.48 / 104.36 | 16.20 / 28.47 | 59.64 MiB |
| store+lazy | `p4` | 5,114 | 552 | 2,038 | 14.49 / 44.46 | 81.06 / 103.09 | 19.08 / 30.62 | 57.05 MiB |
| store+lazy | `fcc` | 5,353 | 519 | 2,127 | 13.77 / 40.36 | 80.53 / 110.27 | 16.02 / 30.68 | 57.20 MiB |

The earlier group-commit run recorded 596 submits/s at commit `93b2188`. The
only product change between that commit and this HEAD is stream-creation code
in `Server/src/main.rs`; no submit, persistence, group-commit or store path
changed. The default `p4` submit median of 574/s is 3.7% below the record and
inside this session's own run-to-run spread (545-582/s), so it is host variance
rather than a regression. All rows remain well above the pre-group-commit
~328 submits/s baseline. The `fcc` submit rows are slightly lower because the
harness now drives `add` and `submit` with the selected client; earlier `fcc`
tables used the reference client for the submit phase.

The harness now runs each submit and sync inside the owning workspace. This was
required for the clean-room client, whose download path confinement rejects a
server path outside the invocation directory. No server, client or GUI source
changed. Exact commands, seed bytes and the individual runs are in
[`135-64-client-load.txt`](gui-parity/evidence/EV-010/135-64-client-load.txt).

Reproduce:

```sh
cargo build --release -p forcecraft -p forcecraft-client
scripts/load-server.py --profile full
scripts/load-server.py --profile full --client fcc
FORCECRAFT_METADATA_STORE=1 FORCECRAFT_METADATA_LAZY_REVISIONS=1 \
  scripts/load-server.py --profile full
FORCECRAFT_METADATA_STORE=1 FORCECRAFT_METADATA_LAZY_REVISIONS=1 \
  scripts/load-server.py --profile full --client fcc
```

## Current large-asset re-test

After the frame caps, streaming client downloads and dirty-save changes, a
4,608 MiB binary was submitted, synced and printed with `fcc`:

| Operation | Time | Notes |
|---|---:|---|
| add + submit | 14 s | 4 MiB chunks, spooled CAS publish |
| sync -f | 1 s | tmpfs; 4,831,838,208 bytes, MD5 match |
| print -q | 2 s | 64 KiB output frames |
| server peak RSS | 15.2 MiB | across all three operations |

No temporary spool files remained; the MD5 matched before and after.

## Targeted sync at 200k files

With 200,001 file rows seeded (all bodies tiny and lazily stored), a targeted
`p4 sync //depot/dir0/f0.txt` and a 100-line `p4 files //depot/dir0/...` each
took ~23 ms once startup hydration finished; `p4 files` for one path was
~18 ms. Startup reads every body <=64 KiB, so the first command issued during
startup carries that cost. The sync path now filters metadata under the lock
and never overwrites a file the client has open: it records a resolve conflict
against the opened base revision and advances the have record to the new head.

## Limits of these numbers

- The CLI profiles cover 64 clients and 128–256 concurrent commands; the storm
  harness separately covers 1,000 simultaneous connections.
- The mixed storm is profiled at 300 sessions on loopback; TLS, multi-host
  networking and storms above the default 256-connection per-address cap are
  not part of the published mixed numbers.
- Every operation forks a client process; server CPU is ~2 s, so the client
  scheduler and process startup bound the published throughput.
- Metrics are single-host loopback; network RTT, TLS and real disk are not
  included.
- The harness covers read, submit and sync. Diff, resolve, integrate, shelve
  storms and administrative bursts are not yet profiled.
