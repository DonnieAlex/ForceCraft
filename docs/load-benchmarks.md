# Server load benchmarks

Status: repeatable harness + current baseline · 2026-12-10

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
- `--profile full` creates 128 seed files of exactly 1,048,576 bytes. Each file
  is `forcecraft load seed\n` repeated to the target size, then padded with `x`;
  the seed change description is `load seed`. Each submit writes
  `load submit <index>\n` with description `load-<index>`. `sync -f`
  re-transfers `//depot/seed/f<N>.bin`.
- `read` rotates `files`, `fstat`, `print`, `changes -m 20` and `filelog`.
- `submit` runs `add` + `submit` for a distinct file per task.
- `sync -f` re-transfers a seeded file.
- `--client fcc` drives read, submit and sync with the clean-room client;
  workspace setup and seeding always use the reference client. Each load client
  runs inside its own workspace so downloads resolve under the client root.
- `default` means `FORCECRAFT_METADATA_STORE` and
  `FORCECRAFT_METADATA_LAZY_REVISIONS` are unset, so both paths are off.
  `store+lazy` sets both to `1`. `FORCECRAFT_GROUP_COMMIT_MS` stays at its
  default 2 ms unless a row says otherwise.
- Percentiles are nearest-rank over successful command wall times.
- `--profile quick` is a smoke run; `--profile full` is the published profile.
- Metadata rows are read from `metadata.db` after the phases.

Reproduce:

```sh
cargo build --release -p forcecraft -p forcecraft-client
scripts/load-server.py --profile full --out /tmp/load-p4
scripts/load-server.py --profile full --client fcc --out /tmp/load-fcc
```

<a id="current-baseline-2026-12-11"></a>
## Current baseline (2026-12-11, issue #612)

No product source changed in this lane. These rows re-profile the mixed
300-session shape and the 64-client read profile on the current tree with both
metadata modes. The host exposed 3 logical CPUs, so absolute latencies are not
comparable to the 32-CPU tables below; both modes on this host use the same
clean binaries and flags. Every value is the median of three fresh-root runs,
all phases had zero errors, and the exact commands and binary identities are in
EV-010 [`1447`](gui-parity/evidence/EV-010/1447-mixed-profile-method.txt).

| Measurement | Client | default | store+lazy | Evidence |
|---|---|---:|---:|---|
| Mixed 300-session p50 | load driver | 15.60 ms | 24.07 ms | [`1451`](gui-parity/evidence/EV-010/1451-mixed-300-medians.txt) |
| Mixed 300-session p95 | load driver | 49.01 ms | 64.53 ms | [`1451`](gui-parity/evidence/EV-010/1451-mixed-300-medians.txt) |
| Mixed 300-session p99 | load driver | 66.30 ms | 68.85 ms | [`1451`](gui-parity/evidence/EV-010/1451-mixed-300-medians.txt) |
| 64-client read p50 | reference CLI | 48.88 ms | 51.39 ms | [`1452`](gui-parity/evidence/EV-010/1452-64-client-medians.txt) |
| 64-client read p95 | reference CLI | 173.23 ms | 137.77 ms | [`1452`](gui-parity/evidence/EV-010/1452-64-client-medians.txt) |
| 64-client read p99 | reference CLI | 324.94 ms | 292.83 ms | [`1452`](gui-parity/evidence/EV-010/1452-64-client-medians.txt) |
| 64-client read throughput | reference CLI | 1,483 reads/s | 1,695 reads/s | [`1452`](gui-parity/evidence/EV-010/1452-64-client-medians.txt) |
| 64-client submit throughput | reference CLI | 346.97 submits/s | 439.51 submits/s | [`1452`](gui-parity/evidence/EV-010/1452-64-client-medians.txt) |
| 64-client sync throughput | reference CLI | 597.04 syncs/s | 677.01 syncs/s | [`1452`](gui-parity/evidence/EV-010/1452-64-client-medians.txt) |
| 64-client server CPU | reference CLI | 1.25 s | 1.24 s | [`1452`](gui-parity/evidence/EV-010/1452-64-client-medians.txt) |
| 64-client peak RSS | reference CLI | 51.84 MiB | 59.99 MiB | [`1452`](gui-parity/evidence/EV-010/1452-64-client-medians.txt) |

The 64-client rows use the full profile: 64 clients, 8 users, 128 files of
1,048,576 bytes, 2,000 reads at 128-way concurrency, 64 submits and 128 syncs.
`default` leaves both metadata flags unset; `store+lazy` sets
`FORCECRAFT_METADATA_STORE=1` and `FORCECRAFT_METADATA_LAZY_REVISIONS=1`.
`FORCECRAFT_GROUP_COMMIT_MS` stays at its 2 ms default.

The mixed store+lazy p50 is an accepted residual: 24.07 ms against 15.60 ms on
default (8.47 ms higher), while the p99 medians differ by 2.55 ms and overlap
the run-to-run spread. Per-command controls and phase counters show that the
mixed gap comes from listing read-lock waits overlapping commit acknowledgement
waits, with cold connection checkout and statement preparation as a secondary
variance term ([`1448`](gui-parity/evidence/EV-010/1448-mixed-by-command.txt),
[`1449`](gui-parity/evidence/EV-010/1449-residual-attribution.txt)). Disabling
the artificial commit window gave no stable improvement
([`1450`](gui-parity/evidence/EV-010/1450-bounded-fix-evaluation.txt)); every
other bounded candidate would weaken access checks, materialize a match set,
exceed a bound or break durability. No parity is claimed. The 2026-12-09/10
table below remains the earlier baseline on a different host and binaries.

<a id="current-baseline-2026-12-09"></a>
## Current baseline (2026-12-09, issue #554)

These rows replace the 2026-12-08 store+lazy regression measurements. They were
taken with the same harness, profile and flags described under Method. The
base binary was commit `e4bf208` (server SHA-256 `82c0b1e3...`); the fixed
binary is this issue branch (server SHA-256 `c20d0982...`). Both clients use
SHA-256 `20586f33...`. Every value is the median of three fresh-root runs; all
phases had zero errors. The host was shared at 10-15 one-minute load, so server
CPU time and peak RSS are the stronger comparisons.

| Measurement | Client | Path | Before | After | Evidence |
|---|---|---|---:|---:|---|
| 64-client full profile, server CPU | `p4` | default | 2.22 s | 2.15 s | [`1211`](gui-parity/evidence/EV-010/1211-store-perf-64-client-before.txt), [`1212`](gui-parity/evidence/EV-010/1212-store-perf-64-client-after.txt) |
| 64-client full profile, server CPU | `p4` | store+lazy | 11.98 s | 2.50 s | [`1211`](gui-parity/evidence/EV-010/1211-store-perf-64-client-before.txt), [`1212`](gui-parity/evidence/EV-010/1212-store-perf-64-client-after.txt) |
| 64-client full profile, server CPU | `fcc` | store+lazy | 12.80 s | 2.36 s | [`1211`](gui-parity/evidence/EV-010/1211-store-perf-64-client-before.txt), [`1212`](gui-parity/evidence/EV-010/1212-store-perf-64-client-after.txt) |
| 64-client read throughput | `p4` | default | 5,111 reads/s | 5,062 reads/s | [`1211`](gui-parity/evidence/EV-010/1211-store-perf-64-client-before.txt), [`1212`](gui-parity/evidence/EV-010/1212-store-perf-64-client-after.txt) |
| 64-client read throughput | `p4` | store+lazy | 3,532 reads/s | 4,741 reads/s | [`1211`](gui-parity/evidence/EV-010/1211-store-perf-64-client-before.txt), [`1212`](gui-parity/evidence/EV-010/1212-store-perf-64-client-after.txt) |
| 64-client read p50 | `p4` | default | 22.16 ms | 22.07 ms | [`1211`](gui-parity/evidence/EV-010/1211-store-perf-64-client-before.txt), [`1212`](gui-parity/evidence/EV-010/1212-store-perf-64-client-after.txt) |
| 64-client read p50 | `p4` | store+lazy | 32.88 ms | 24.15 ms | [`1211`](gui-parity/evidence/EV-010/1211-store-perf-64-client-before.txt), [`1212`](gui-parity/evidence/EV-010/1212-store-perf-64-client-after.txt) |
| 64-client peak RSS | `p4` | default | 180.72 MiB | 46.84 MiB | [`1211`](gui-parity/evidence/EV-010/1211-store-perf-64-client-before.txt), [`1212`](gui-parity/evidence/EV-010/1212-store-perf-64-client-after.txt) |
| 64-client peak RSS | `p4` | store+lazy | 172.32 MiB | 35.94 MiB | [`1211`](gui-parity/evidence/EV-010/1211-store-perf-64-client-before.txt), [`1212`](gui-parity/evidence/EV-010/1212-store-perf-64-client-after.txt) |
| Mixed 300-session p50 / p99 | `fccload` | default | 3.56 / 41.93 ms | 3.63 / 21.71 ms | [`1213`](gui-parity/evidence/EV-010/1213-store-perf-mixed-before.txt), [`1214`](gui-parity/evidence/EV-010/1214-store-perf-mixed-after.txt) |
| Mixed 300-session p50 / p99 | `fccload` | store+lazy | 34.98 / 77.41 ms | 30.43 / 62.47 ms | [`1213`](gui-parity/evidence/EV-010/1213-store-perf-mixed-before.txt), [`1214`](gui-parity/evidence/EV-010/1214-store-perf-mixed-after.txt) |

The other 64-client rows after the fix are 5,175 reads/s, 506 submits/s and
1,800 syncs/s at 1.92 s CPU / 47.21 MiB for `fcc` on the default path, and
4,879 reads/s, 499 submits/s and 2,017 syncs/s at 2.36 s CPU / 38.81 MiB for
`fcc` on store+lazy. Store+lazy read CPU is now within 1.2x of the default
path, read p50 is 1-2 ms above it and peak RSS is below it. The 1M and 10M
startup/listing rows, first-write rows and persistent-session rows below were
not re-measured by this issue; the earlier values remain in the sections that
follow.

### What changed in the store read fix

An exact-path store read no longer runs the write-side journal-mode pragma and
schema batch: `MetadataStore::open_read` opens an existing database read-only
and keeps the snapshot fallback when the store is missing. Streaming listings
and prints check out a bounded pool of read-only connections instead of opening
one per command. Text `print -q` streams the lazy body from its blob in bounded
frames instead of materializing a 1 MiB string, and the default lazy-body cache
no longer admits a 1 MiB entry. Digest metadata, ordered output, access checks
and exact output bytes are unchanged; the profile, root cause and test record
are in EV-010 [`1207`](gui-parity/evidence/EV-010/1207-store-perf-profile-design.txt)-[`1210`](gui-parity/evidence/EV-010/1210-store-perf-tests.txt).

The mixed 300-session p50 is an accepted residual: 30.43 ms on store+lazy
against 3.63 ms on the default path after the fix (before: 34.98 ms). Half of
those sessions run `add`, whose write-side store open, group commit and
persistence writer are unchanged. See
[`1214`](gui-parity/evidence/EV-010/1214-store-perf-mixed-after.txt). Issue
#574 re-profiled and re-measured this row on new binaries; see the next section.

<a id="current-baseline-2026-12-09-574"></a>
## Current baseline (2026-12-09/10, issue #574)

The persistence writer now reuses one metadata write connection instead of
opening the store, applying the WAL pragma and applying the schema batch on
every commit. Durability, dirty-row handling, strict WAL and the #554 read-only
pool are unchanged. The table replaces the mixed and 64-client comparisons
above as the current before/after measurement; older rows remain as historical
records. Both binaries and every exact flag are named in
[`1297`](gui-parity/evidence/EV-010/1297-mixed-profile-design.txt). Every value
is the median of three fresh-root runs with zero errors, taken in an A/B/A/B/
A/B sequence on the same shared host.

| Measurement | Client | Path | Before | After | Evidence |
|---|---|---|---:|---:|---|
| Mixed 300-session p50 | `fccload` | default | 2.96 ms | 3.10 ms | [`1301`](gui-parity/evidence/EV-010/1301-mixed-before-after.txt) |
| Mixed 300-session p99 | `fccload` | default | 20.16 ms | 31.15 ms | [`1301`](gui-parity/evidence/EV-010/1301-mixed-before-after.txt) |
| Mixed 300-session p50 | `fccload` | store+lazy | 42.34 ms | 46.07 ms | [`1301`](gui-parity/evidence/EV-010/1301-mixed-before-after.txt) |
| Mixed 300-session p99 | `fccload` | store+lazy | 83.70 ms | 68.77 ms | [`1301`](gui-parity/evidence/EV-010/1301-mixed-before-after.txt) |
| 64-client read p50 | `p4` | default | 21.70 ms | 22.38 ms | [`1302`](gui-parity/evidence/EV-010/1302-64-client-before-after.txt) |
| 64-client read throughput | `p4` | default | 5,195 reads/s | 5,054 reads/s | [`1302`](gui-parity/evidence/EV-010/1302-64-client-before-after.txt) |
| 64-client read p50 | `p4` | store+lazy | 23.06 ms | 23.49 ms | [`1302`](gui-parity/evidence/EV-010/1302-64-client-before-after.txt) |
| 64-client read throughput | `p4` | store+lazy | 4,988 reads/s | 4,749 reads/s | [`1302`](gui-parity/evidence/EV-010/1302-64-client-before-after.txt) |
| 64-client server CPU | `p4` | default | 2.14 s | 2.09 s | [`1302`](gui-parity/evidence/EV-010/1302-64-client-before-after.txt) |
| 64-client server CPU | `p4` | store+lazy | 2.58 s | 2.50 s | [`1302`](gui-parity/evidence/EV-010/1302-64-client-before-after.txt) |

The other 64-client medians after the change are default 543 submits/s, 1,793
syncs/s and 47.84 MiB, and store+lazy 481 submits/s, 1,722 syncs/s and 38.27 MiB
([`1302`](gui-parity/evidence/EV-010/1302-64-client-before-after.txt)).

### What the profile found, and the accepted residual

The mixed storm does not take the targeted write prime: every `prepare_write_files`
call sees a loaded map. Both modes open the store about once per commit, and the
whole write-side open, WAL pragma and schema batch cost about 0.5 ms per command.
The 150 store listings in the same run cost about 35 ms each in cumulative wall
time (pooled-connection checkout, statement prepare and row work), and commit
ack waits overlap those reads. Removing the repeated write setup therefore does
not move the mixed p50 outside this host's spread, and no parity is claimed:
store+lazy is 46.07 ms against 3.10 ms on default after the change. The exact
counters, the all-files control, the reverted statement-reuse experiment and the
measurement limits are in
[`1298`](gui-parity/evidence/EV-010/1298-mixed-profile-by-command.txt) and
[`1303`](gui-parity/evidence/EV-010/1303-residual-attribution.txt).

## Baseline before the store read fix (2026-12-08, commit `c42937a`)

These rows were re-measured after batches 1-3 with the harnesses, profiles and
flags below. The 64-client and mixed rows are medians of three fresh-root runs;
the 1M/10M acceptance rows are single runs. Unless a row says otherwise, the
CLI rows use the 64-client / 8-user / 1 MiB seed; `store+lazy` means both
metadata flags are `1`, and `default` means both are off. The host was shared
during the session (10-15 one-minute load), so absolute throughput is a
conservative figure; server CPU time is the stronger comparison. Binary hashes,
exact commands and every individual run are in EV-010
[`1119`](gui-parity/evidence/EV-010/1119-perf-baseline-method.txt)-[`1128`](gui-parity/evidence/EV-010/1128-perf-baseline-summary.txt).

| Baseline | Client | Path | Headline result | Peak RSS / HWM | Evidence |
|---|---|---|---:|---|
| 64-client full profile | `p4` | default | 4,906 reads/s · 513 submits/s · 1,847 syncs/s | 174.35 MiB | [`1122`](gui-parity/evidence/EV-010/1122-64-client-default.txt) |
| 64-client full profile | `fcc` | default | 5,162 reads/s · 533 submits/s · 1,850 syncs/s | 175.27 MiB | [`1122`](gui-parity/evidence/EV-010/1122-64-client-default.txt) |
| 64-client full profile | `p4` | store+lazy | 3,538 reads/s · 507 submits/s · 1,830 syncs/s | 174.36 MiB | [`1123`](gui-parity/evidence/EV-010/1123-64-client-store-lazy.txt) |
| 64-client full profile | `fcc` | store+lazy | 3,641 reads/s · 519 submits/s · 1,957 syncs/s | 175.12 MiB | [`1123`](gui-parity/evidence/EV-010/1123-64-client-store-lazy.txt) |
| Mixed 300-session storm | `fccload` | default | p50 2.77 ms · p99 47.86 ms | 26 MiB | [`1124`](gui-parity/evidence/EV-010/1124-mixed-300-default.txt) |
| Mixed 300-session storm | `fccload` | store+lazy | p50 43.39 ms · p99 70.78 ms | 57 MiB | [`1125`](gui-parity/evidence/EV-010/1125-mixed-300-store-lazy.txt) |
| 1,000,000 metadata rows | `fcc` | store+lazy | 429 ms startup · 8.0 MiB RSS · 4.0 s full listing | 9.8 MiB listing HWM | [`1120`](gui-parity/evidence/EV-010/1120-1m-acceptance.txt) |
| 10,000,000 metadata rows | `fcc` | store+lazy | 4,188 ms startup · 8.1 MiB RSS · 40.7 s full listing | 9.6 MiB listing HWM | [`1121`](gui-parity/evidence/EV-010/1121-10m-acceptance.txt) |
| 1,000,000 rows, first write | `fcc` | store+lazy | add 14 ms · submit 13 ms | 9.6 MiB HWM | [`1120`](gui-parity/evidence/EV-010/1120-1m-acceptance.txt) |
| Persistent read, 64 sessions | `fccload` | default | p50 0.038 ms · p99 0.219 ms · 233,151 cmds/s | 10-12 MiB | [`1126`](gui-parity/evidence/EV-010/1126-persistent-read.txt) |
| Persistent all-write, 64 sessions | `fccload` | default | p50 3.938 ms · p99 10.054 ms · 11,613 cmds/s | 25 MiB | [`1127`](gui-parity/evidence/EV-010/1127-persistent-write.txt) |

All rows had zero errors. The 1M and 10M runs pass backup/restore, and the 1M
first-write run survives a restart with a byte-exact print. Startup memory
stays flat between 1M and 10M rows.

### What changed after batches 1-3

Batches 1-3 changed three measured paths:

- **Streaming reads** (#452, #453) moved wildcard, bare-basename and unbounded
  `print`/`grep`/`sizes` work to an ordered store scan that decodes one head
  record at a time.
- **First-write priming** (#454) stopped materializing the deferred file map
  for open/submit/shelve; a write primes only the touched depots, the client's
  opens, unresolved records and path arguments.
- **Filetype semantics** (#507) change type keywords, mode bits, aliases and
  auto-detection in the client and preview surfaces.

The measured effects on this baseline:

- First-write priming holds: the first 1M-row add is 14 ms and the submit
  13 ms at a 9.6 MiB HWM, matching the 2026-12-07 record.
- The store+lazy fork-per-command read path is the regression. The same
  64-client profile that used 2.35-2.51 s of server CPU on 2026-12-04 now uses
  12.1-13.4 s, and read p50 rises from about 14 ms to 32-33 ms. The default
  path still uses about 2 s, and the persistent in-process read shape is
  unchanged at 0.038/0.122 ms p50, so the cost is in the store-backed command
  handlers rather than the shared lock or the client.
- The 64-client peak RSS rises from 52-60 MiB to 174-188 MiB. Bounding the
  lazy-body and metadata caches to one entry drops it to 66.4 MiB (default)
  and 70.4 MiB (store+lazy) with throughput unchanged; the delta is retained
  1 MiB seed bodies, not a metadata map. The 2026-12-09 section above records
  the fix that removed this cost from both paths.
- Filetype work has no signal in these profiles because the harnesses do not
  invoke preview, type detection or the GUI.

The 1M and 10M rows are close to the earlier M7/M8 runs: startup is 40-70 ms
slower and the 10M listing 2.6 s slower under host load, while memory stays
within 0.6 MiB. Persistent read and write shapes are within a few percent of
the #477 three-run medians.

<a id="current-baseline-2026-12-04"></a>
## Historical baseline (2026-12-04, commit `a3c90bd`)

These rows were the current baseline before batches 1-3 and are kept for
comparison. They replace the pre-M1-M7 full-profile numbers. Historical tables
are kept below and labelled with their date and flags. Unless a row says
otherwise,
the CLI rows use the 64-client / 8-user / 1 MiB seed described under Method;
`store+lazy` means both metadata flags are `1`, and `default` means both are
off.

| Baseline | Client | Path | Headline result | Peak RSS / HWM | Evidence |
|---|---|---|---|---:|---|
| 64-client full profile | `p4` | default | 5,629 reads/s · 574 submits/s · 2,217 syncs/s | 52.05 MiB | [`135`](gui-parity/evidence/EV-010/135-64-client-load.txt) |
| 64-client full profile | `fcc` | default | 6,359 reads/s · 537 submits/s · 2,315 syncs/s | 59.64 MiB | [`135`](gui-parity/evidence/EV-010/135-64-client-load.txt) |
| 64-client full profile | `p4` | store+lazy | 5,114 reads/s · 552 submits/s · 2,038 syncs/s | 57.05 MiB | [`135`](gui-parity/evidence/EV-010/135-64-client-load.txt) |
| 64-client full profile | `fcc` | store+lazy | 5,353 reads/s · 519 submits/s · 2,127 syncs/s | 57.20 MiB | [`135`](gui-parity/evidence/EV-010/135-64-client-load.txt) |
| Mixed 300-session storm | `fccload` | default | p50 2.70 ms · p99 31.13 ms · 2,877 req/s | 22 MiB | [`133`](gui-parity/evidence/EV-010/133-mixed-300-load.txt) |
| Mixed 300-session storm | `fccload` | store+lazy | p50 33.30 ms · p99 70.20 ms · 2,041 req/s | 57 MiB | [`133`](gui-parity/evidence/EV-010/133-mixed-300-load.txt) |
| 1,000,000 metadata rows | `fcc` | store+lazy | 389 ms startup · 7.4 MiB RSS · 4.1 s full listing | 8.9 MiB listing HWM | [`124`](gui-parity/evidence/EV-010/124-m7-1m.txt) |
| 10,000,000 metadata rows | `fcc` | store+lazy | 3,919 ms startup · 7.7 MiB RSS · 38.1 s full listing | 9.1 MiB listing HWM | [`134`](gui-parity/evidence/EV-010/134-m8-10m.txt) |
| 1,000-session `user-files` storm | `fccload` | default | p99 0.39 ms · 0 errors | 42 MiB · 990 threads | [`78`](gui-parity/evidence/EV-010/78-session-storm.txt) |
| 4.6 GiB large asset | `fcc` | default | submit 14 s · sync 1 s · print 2 s | 15.2 MiB | [`95`](gui-parity/evidence/EV-010/95-current-large-asset.txt) |

The 64-client rows are medians of three fresh-root runs on commit `a3c90bd` and
have zero errors. The 1M row is the 2026-12-03 M7 run; the 10M row is the
2026-12-04 M8 run. Store+lazy is an opt-in metadata path; it remains off by
default. The parity suite was rerun after M1-M7 with both flags off and with
both set: client 69/69 and server 81/81 in each mode; see EV-010
[`760`](gui-parity/evidence/EV-010/760-m8-parity-default.txt) and
[`761`](gui-parity/evidence/EV-010/761-m8-parity-store-lazy.txt). The 4.6 GiB
row predates M1-M7 and has no resume-specific throughput rerun; see
[Transfer and resume](#transfer-and-resume).

## Historical full profile — 64 clients / 8 users / 1 MiB seed (2026-11-28, default)

These are the pre-M1-M7 published rows, kept for comparison. Both metadata paths
are off. The `fcc` table drove read and sync with `fcc` but used the reference
client for the submit phase, unlike the 2026-12-04 rerun.

### Reference `p4` client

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

### Durable submit (2026-11-28, default)

A submit is acknowledged only after the committed state is written. On the same
full profile this cost about 6 ms p50 and ~14% submit throughput:

| Phase | Count | Errors | p50 ms | p95 ms | p99 ms | Req/s |
|---|---:|---:|---:|---:|---:|---:|
| read | 2,000 | 0 | 21.2 | 50.8 | 68.8 | 4,644 |
| submit | 64 | 0 | 112.7 | 158.4 | 171.5 | 342 |
| sync | 128 | 0 | 38.4 | 71.7 | 81.2 | 975 |

Peak RSS **55.3 MiB**. A SIGKILL immediately after a successful submit and a
restart still lists the change and prints its content.

### Final pre-M1-M7 run after security hardening (2026-11-28, default)

This was the last full run before the M1-M7 store/lazy rerun. The same 64
clients / 1 MiB seed, after ownership checks, read gates, the 16 MiB frame cap
and the spool/login limits, produced:

| Phase | Count | Errors | p50 ms | p95 ms | p99 ms | Req/s |
|---|---:|---:|---:|---:|---:|---:|
| read | 2,000 | 0 | 17.9 | 53.2 | 69.1 | 5,198 |
| submit | 64 | 0 | 130.6 | 175.5 | 178.7 | 328 |
| sync | 128 | 0 | 48.7 | 82.8 | 95.7 | 872 |

Peak RSS **63.6 MiB**, server CPU **1.82 s**. A final 1,000-session storm peaked
at **992 threads / 46 MiB**, zero errors, p99 **0.19 ms**.

## Small-file profile — 4 KiB seed files (2026-11-28, default)

The `p4` row is the full profile; the `fcc` row is the quick 8-client profile.
Both metadata paths are off.

| Client | Read concurrency | Read Req/s | Read p50 / p99 ms | Submit Req/s | Sync Req/s | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|
| `p4` | 256 | 5,308 | 39.6 / 107.8 | 187 | 319 | 38.2 MiB |
| `fcc` (quick, 8 clients) | 16 | 4,042 | 2.1 / 3.6 | 457 | 1,572 | 7.6 MiB |

## What the first run exposed, and what changed (2026-11-28)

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

## Connection storm — 1,000 simultaneous sessions (2026-11-28, default)

Both metadata paths are off. The CLI profiles above start a process per command.
`fccload` (in the client crate) instead opens many protocol connections from one
process, holds all of them open until every peer has connected, then runs one
command per connection. `scripts/session-storm.sh` starts a fresh server, creates
a workspace, seeds one file, and reports the storm results.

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

## Mixed read/write storm — 300 sessions (2026-12-04, commit `93b2188`)

The run seeds one file containing `session storm seed\n`. `session-storm.sh
--mixed` keeps the connection barrier and makes odd sessions run `user-add` on
a distinct local file while even sessions run `user-files`. This exercises the
write lock, SQLite save and persistence writer under the same connection storm.
The `default` row leaves both metadata flags off; `store+lazy` sets both to `1`.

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

### Persistent-session lock evaluation (2026-12-08, issue #477)

`scripts/lock-contention.sh` starts a fresh server with state-lock counters,
creates a workspace and runs `fccload --persistent`: one process opens many
connections, holds them behind a barrier and runs many commands on each
connection. Command latency is request to release and excludes connection
setup. The server prints blocked acquisitions, wait totals, queue depth and
guard hold time when `FORCECRAFT_LOCK_STATS_SECS` is set.

Three-run medians on 32 logical CPUs, release build, loopback and tmpfs:

| Shape | Sessions | Commands/s | p50 ms | p99 ms | Read blocked | Write blocked | Write queue | Write hold / one core |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| read-only | 64 | 242,551 | 0.041 | 0.206 | 0% | — | — | — |
| read-only | 256 | 23,053 | 0.101 | 0.581 | 0% | — | — | — |
| 25% writes | 64 | 52,798 | 0.159 | 3.372 | 18.8% | 56.6% | 62 | 0.33 |
| 25% writes | 256 | 16,018 | 1.123 | 27.424 | 24.3% | 57.2% | 252 | 0.22 |
| all writes | 64 | 11,404 | 3.903 | 10.134 | 25.5% | 58.4% | 62 | 0.51 |
| all writes | 128 | 8,497 | 13.212 | 32.176 | 26.1% | 58.2% | 125 | 0.70 |
| all writes | 256 | 4,800 | 47.666 | 137.951 | 27.3% | 58.9% | 252 | 0.85 |

The 256-session read row's throughput varied 22k-221k/s between runs while its
p50 and p99 stayed near 0.1 ms and 0.6 ms; treat the latency as the stable
figure for that row. The read path never blocks on the shared lock. The all-write storm is the only
saturated shape: throughput falls as sessions grow even though the server uses
about 2.5 of 32 cores. The write guard averages 0.035 ms at 256 sessions, so the
tail is queueing behind many short writers rather than one long critical
section. The measured decision is to keep the current `Arc<RwLock<State>>`; a
striped design would need a cross-map ownership and persistence-snapshot
redesign, which is not a bounded change. Records 939-948 in EV-010 hold the
method, runs and decision.

Rerun on 2026-12-08 at commit `c42937a` after batches 1-3. Three-run medians
(p50/p99 ms) are read-only 0.038/0.219 at 64 sessions and 0.122/0.557 at 256;
25% writes 0.153/3.431 at 64 and 1.224/26.939 at 256; all writes 3.938/10.054
at 64, 13.411/30.920 at 128 and 47.684/126.556 at 256. Read blocked stayed at
0% for the read-only shapes, the write-blocked share stayed near 58-60% for
the write shapes, and the queue depths match the table above. The shared lock
decision is unchanged; records [`1126`](gui-parity/evidence/EV-010/1126-persistent-read.txt)
and [`1127`](gui-parity/evidence/EV-010/1127-persistent-write.txt) hold the
runs.

Reproduce:

```sh
cargo build --release -p forcecraft -p forcecraft-client
PARITY_TMPDIR=/tmp/opencode \
  scripts/lock-contention.sh --sessions 64 --iterations 100 --persistent
PARITY_TMPDIR=/tmp/opencode \
  scripts/lock-contention.sh --sessions 256 --iterations 100 \
    --write-every 1 --persistent
```

### Historical 1,000-session mixed run (2026-11-28, default, before the per-IP cap)

| Mode | Sessions | Count | Errors | p50 ms | p95 ms | p99 ms | Max ms | Peak threads | Peak RSS |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| mixed read/add | 1,000 | 1,000 | 0 | 113.0 | 236.3 | 262.1 | 270.0 | 987 | 56 MiB |

That run predates the per-source-address admission cap; the same command with
default limits now stops at 256 connections from one address.

The script reverts the created opens after the report. This is a write-open
storm, not 300 concurrent submits; submit durability and throughput are covered
by the full CLI profile.

## Metadata scale — 1,000,000 files (2026-11-28, default)

A direct 1M-row metadata-only test (empty bodies) measured the per-command
scaling fixes. The rows are synthetic clones of one seeded revision: every row
shares the blob and digest and only the depot path changes; both metadata flags
are off.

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
On this default path a full 1M-line `files //depot/...` output still takes about
3 s because it emits every row. A later realistic-body seed at the same row
count started at 1,313 MiB RSS; that linear in-memory map is what the store+lazy
path replaced
([`102`](gui-parity/evidence/EV-010/102-1m-realistic-metadata.txt),
[`94`](gui-parity/evidence/EV-010/94-metadata-scale.txt)).

## Metadata scale — 10,000,000 files (2026-12-04, store+lazy, commit `a3c90bd`)

The store+lazy path was run at 10,000,000 synthetic rows with both metadata
flags set and `scripts/acceptance-1m.sh --files 10000000 --timeout 1800
--keep`. The rows are clones of one real seeded file: all share its blob and
revision body, and only the depot path changes. The 1M column is the 2026-12-03
M7 run with the same flags; the 10M column is the 2026-12-04 M8 run.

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

## Small-body startup — 1,000,000 files (2026-12-07, issue #451)

`scripts/acceptance-1m.sh --body-bytes 1024` gives every synthetic file and
revision its own 1 KiB content-addressed body before the restart, so body
retention is measurable instead of hidden behind one shared blob. The default
whole-map row was compared with a control that reuses the single seed body; the
store+lazy row used the same distinct-body store with both metadata flags set.
Each run also prints one body with `print -q` and compares it byte-for-byte.

| Measurement | Default, 0-byte control | Default, 1 KiB bodies | Store+lazy, 1 KiB bodies |
|---|---:|---:|---:|
| Distinct blob files | 1 | 1,000,001 | 1,000,001 |
| Startup | 4,829 ms · 1,330.4 MiB RSS | 5,713 ms · 1,330.2 MiB RSS | 394 ms · 7.7 MiB RSS |
| Full listing (1,000,001 lines) | 3,132 ms · 1,342.0 MiB HWM | 2,345 ms · 1,341.9 MiB HWM | 3,779 ms · 9.2 MiB HWM |
| `files -m 1000` | 188 ms | 216 ms | 20 ms |
| Targeted `fstat` | 20/20, 137.0 ms avg | 20/20, 136.8 ms avg | 20/20, 18.4 ms avg |
| Byte-exact `print -q` | not applicable | 1,024 bytes, 149 ms | 1,024 bytes, 21 ms |
| Restart | 4,835 ms · 1,330.1 MiB RSS | 5,685 ms · 1,330.1 MiB RSS | 398 ms · 8.1 MiB RSS |

The 1,024,000,000 synthetic body bytes did not add to startup RSS: the
default run is 0.2 MiB below its zero-body control, and the store+lazy run
stays at 7.7 MiB. The 1,330 MiB on the default path is the 1M-row whole-map
metadata cost; bodies stay in CAS and are read through the bounded LRU. The
cache limits are `FORCECRAFT_CONTENT_CACHE_BYTES` (64 MiB),
`FORCECRAFT_CONTENT_CACHE_ENTRIES` (100,000) and
`FORCECRAFT_CONTENT_CACHE_ENTRY_BYTES` (1 MiB); see
[`observability.md`](observability.md#5-content-cache-and-transfer-limits).
Bodies above the 64 KiB inline threshold keep the existing stream-from-blob
path. Reproduce with a disk-backed parent because one million blob files exceed
the host `/tmp` tmpfs inode count:

```sh
TMPDIR=/home/alessio/OpenCodeProjects/p4d/bench-tmp \
  scripts/acceptance-1m.sh --files 1000000 --body-bytes 1024 --timeout 1200
FORCECRAFT_METADATA_STORE=1 FORCECRAFT_METADATA_LAZY_REVISIONS=1 \
  TMPDIR=/home/alessio/OpenCodeProjects/p4d/bench-tmp \
  scripts/acceptance-1m.sh --files 1000000 --body-bytes 1024 --timeout 1200
```

The full record is
[`778-lazy-small-bodies.txt`](gui-parity/evidence/EV-010/778-lazy-small-bodies.txt).

## Wildcard and bare-basename listings — 1,000,001 files (2026-12-07, issue #452)

The `files` listing already streamed exact paths, `...` prefixes and `//...` on
the store path. Wildcards and bare basenames still loaded the deferred whole
file map. One ordered store scan now answers them: a wildcard is bounded by the
literal text before its first `*`, a bare basename walks the `files(depot)`
index from the depot root, and the same matcher the snapshot uses filters rows
before decoding a body. `-m` stops the cursor early.

The 1,000,001-row seed came from `scripts/acceptance-1m.sh --files 1000000`
with `FORCECRAFT_METADATA_STORE=1` and
`FORCECRAFT_METADATA_LAZY_REVISIONS=1` and no per-row body bytes. The kept root
was copied for each binary; every case started a fresh server, waited for
`fcc info`, ran one `fcc files` command and recorded `VmHWM` from
`/proc/<pid>/status`. The before binary was the branch base b4f189e; the after
binary was the issue branch.

| Shape | Before HWM | After HWM | Before ms | After ms | Lines |
|---|---:|---:|---:|---:|---:|
| `files //depot/dir42/*.bin` | 1,330.3 MiB | 8.2 MiB | 2,992 | 59 | 10,000 |
| `files file500000.bin` | 1,330.3 MiB | 9.1 MiB | 3,000 | 917 | 1 |
| `files //...` | 8.8 MiB | 9.1 MiB | 4,005 | 3,986 | 1,000,001 |
| `files -m 1000 //depot/dir42/*.bin` | 1,330.3 MiB | 8.8 MiB | 2,767 | 21 | 1,000 |

Before and after output was byte-identical for all four shapes, and the store
output matched the loaded snapshot for the wildcard and bare commands at 1M
rows. The bare-basename scan still walks the whole index because the name has
no path anchor; only its single matching body is decoded. Records:
[`799`](gui-parity/evidence/EV-010/799-wildcard-listing-design.txt),
[`804`](gui-parity/evidence/EV-010/804-wildcard-listing-1m-before.txt),
[`805`](gui-parity/evidence/EV-010/805-wildcard-listing-1m-after.txt),
[`806`](gui-parity/evidence/EV-010/806-wildcard-listing-1m-parity.txt) and
[`808`](gui-parity/evidence/EV-010/808-wildcard-listing-summary.txt).

Reproduce the read side against a kept seed root:

```sh
FORCECRAFT_ROOT=<root> FORCECRAFT_PORT=<port> FORCECRAFT_SUPERUSER=admin \
  FORCECRAFT_METADATA_STORE=1 FORCECRAFT_METADATA_LAZY_REVISIONS=1 \
  target/release/forcecraft &
target/release/fcc files '//depot/dir42/*.bin'
target/release/fcc files file500000.bin
target/release/fcc files -m 1000 '//depot/dir42/*.bin'
```

Residual: `fstat` still collects its match set for wildcard and bare-basename
inputs; store+lazy remains opt-in; this is a synthetic single-host store. The
print/grep/sizes follow-up is measured below.

## Streaming print, grep and sizes — 1,000,001 files (2026-12-07, issue #453)

The store-backed `print`, `grep` and `sizes` handlers now decode one head
record at a time. A head print rebuilds its single revision from the head
fields, `-a` and an explicit `#rev` fetch one depot's history at a time, and
wildcard and bare-basename filespecs use the ordered store scan from #452.
`grep` loads one candidate body at a time; `sizes -s` accumulates only a count
and byte total. The snapshot path remains for a missing or unreadable store.

The kept 1,000,001-row root from the #452 run was used with
`FORCECRAFT_METADATA_STORE=1` and `FORCECRAFT_METADATA_LAZY_REVISIONS=1`. Each
command started a fresh server, waited for `fcc info`, ran one client command
and recorded `VmHWM` from `/proc/<pid>/status`. Output was redirected to a
file. The before binary was the branch base 54b3578 (hash
`cbf2aa28...`); the after binary was the issue branch at code
`8dffa252...` (hash `5719221f...`).

| Command | Before HWM | After HWM | Before ms | After ms | Lines |
|---|---:|---:|---:|---:|---:|
| `print //depot/...` | 2,118.1 MiB | 10.4 MiB | 12,302 | 9,914 | 2,000,002 |
| `grep -e forcecraft //depot/...` | 2,118.0 MiB | 10.7 MiB | 7,003 | 4,513 | 1,000,001 |
| `sizes //depot/...` | 2,117.8 MiB | 9.3 MiB | 6,018 | 4,037 | 1,000,001 |
| `sizes -s //depot/...` | 2,118.3 MiB | 8.9 MiB | 4,500 | 1,352 | 1 |

Wildcard and bare-basename shapes also dropped from 1,330.6-1,348.2 MiB to
9.1-10.5 MiB:

| Shape | Before HWM | After HWM | Before ms | After ms | Lines |
|---|---:|---:|---:|---:|---:|
| `print //depot/dir42/*.bin` | 1,348.2 MiB | 10.5 MiB | 2,837 | 128 | 20,000 |
| `grep -e forcecraft //depot/dir42/*.bin` | 1,340.5 MiB | 10.3 MiB | 2,779 | 69 | 10,000 |
| `sizes //depot/dir42/*.bin` | 1,340.4 MiB | 9.1 MiB | 2,797 | 70 | 10,000 |
| `sizes file500000.bin` | 1,330.6 MiB | 9.8 MiB | 2,876 | 1,056 | 1 |
| `print file500000.bin` | 1,330.6 MiB | 10.0 MiB | 2,821 | 2,103 | 2 |

Before and after output was byte-identical for all nine commands; the output
SHA-256 values and line counts are in EV-010
[`812`](gui-parity/evidence/EV-010/812-read-stream-1m-parity.txt) and
[`813`](gui-parity/evidence/EV-010/813-read-stream-wildcard-bare.txt). The full
record is
[`818`](gui-parity/evidence/EV-010/818-read-stream-summary.txt).

Residual: `fstat` still collects its match set for wildcard and bare-basename
inputs; print pays a second ordered scan when it must report denied paths
before content; labels keep their bounded resolver; store+lazy remains opt-in;
the measurement is a synthetic single-host store without per-row bodies.

## First write — 1,000,001 files (2026-12-07, issue #454)

The store-backed open/submit/shelve family no longer materializes the deferred
file map. A write primes only the current client's open files, its unresolved
records, the shelved rows named by unshelve, and the command's path arguments.
The rows are inserted untracked, so the save remains proportional to the dirty
set. Sync/update and repository administration keep the full-map fallback
because their handlers enumerate every file.

The run used the kept 1,000,001-row seed path from the #452/#453 work with
`FORCECRAFT_METADATA_STORE=1` and `FORCECRAFT_METADATA_LAZY_REVISIONS=1`. The
extended `scripts/acceptance-1m.sh --first-write` seeds the rows, runs the
existing read checks, creates one local file, runs `fcc add` and `fcc submit`,
records `VmRSS` and `VmHWM` from `/proc/<pid>/status`, then restarts, lists the
new path and compares `print -q` with the source bytes. The before binary was
the branch base efd7e66 (`6ce4fe31...`); the after binary was this issue branch
(`7951bd28...`).

| Measurement | Before | After |
|---|---:|---:|
| Pre-write RSS / HWM | 8.3 / 8.6 MiB | 8.4 / 9.2 MiB |
| First `add` time | 3,647 ms | 14 ms |
| First `add` RSS / HWM | 1,330.8 / 1,330.8 MiB | 8.6 / 9.2 MiB |
| First `submit` time | 20 ms | 13 ms |
| First `submit` RSS / HWM | 1,331.0 / 1,331.0 MiB | 8.7 / 9.2 MiB |
| Restart | 429 ms · 7.7 MiB | 404 ms · 8.1 MiB |
| Restart byte-exact print | 18 ms | 18 ms |

The after HWM is the 9.2 MiB already reached by the full listing earlier in the
same run, so the write adds no measurable map retention. Both runs listed
1,000,001 rows and passed backup/restore. The first-write failure path is
covered separately: sync/update and repository administration still take the
full snapshot, and a missing or unreadable store still falls back to the loaded
snapshot. Records:
[`832`](gui-parity/evidence/EV-010/832-first-write-1m-before.txt),
[`833`](gui-parity/evidence/EV-010/833-first-write-1m-after.txt),
[`834`](gui-parity/evidence/EV-010/834-first-write-memory-summary.txt) and
[`835`](gui-parity/evidence/EV-010/835-first-write-restart-durability.txt).

Reproduce (set `SERVER_BIN`/`FCC` to the before and after binaries):

```sh
FORCECRAFT_METADATA_STORE=1 FORCECRAFT_METADATA_LAZY_REVISIONS=1 \
  TMPDIR=/tmp/opencode \
  SERVER_BIN=<after>/forcecraft FCC=<after>/fcc \
  scripts/acceptance-1m.sh --files 1000000 --timeout 1800 --first-write
```

Residual: the measurement is a synthetic single-host store with no per-row
bodies, and store+lazy remains opt-in.

## Group-commit write path (2026-11-29, metadata flags off, commit `93b2188`)

`FORCECRAFT_GROUP_COMMIT_MS` (default 2 ms, 0 disables the artificial window)
batches concurrent releases into one SQLite commit; the release waits for the
commit result. These rows predate M1-M7 and leave both metadata flags off.

| Profile | Reads/s | Submits/s | Syncs/s | Peak RSS |
|---|---:|---:|---:|---:|
| 64 clients, 1 MiB seed, 2 ms | 5,439 | 596 | 2,739 | 45 MiB |
| 64 clients, 1 MiB seed, 0 ms | 5,056 | 607 | 2,523 | 51 MiB |

The previous full-profile baseline was ~314-450 submits/s. A burst of eight
concurrent mutate/release connections produces one writer save; a connection
that ends without a release persists at connection end.

### Full profile rerun after M1-M7 (2026-12-04)

Rerun of the same 64-client / 8-user / 128 × 1,048,576-byte seed profile on
commit `a3c90bd`, with the default path and the M7 store+lazy path. The default
rows leave both metadata flags off; the store+lazy rows set
`FORCECRAFT_METADATA_STORE=1` and `FORCECRAFT_METADATA_LAZY_REVISIONS=1`.
`FORCECRAFT_GROUP_COMMIT_MS` stayed at the 2 ms default. Values are the median of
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

## Large-asset transfer (2026-11-28, default)

Both metadata paths are off. After the frame caps, streaming client downloads
and dirty-save changes, a 4,608 MiB sparse binary was set up with the reference
client and submitted, synced and printed with `fcc`:

| Operation | Time | Notes |
|---|---:|---|
| add + submit | 14 s | 4 MiB chunks, spooled CAS publish |
| sync -f | 1 s | tmpfs; 4,831,838,208 bytes, MD5 match |
| print -q | 2 s | 64 KiB output frames |
| server peak RSS | 15.2 MiB | across all three operations |

No temporary spool files remained; the MD5 matched before and after.

### Transfer and resume

Resumable `sync` downloads (2026-12-03) and single-revision `fcc print -o`
(2026-12-04) are fcc-only protocol extensions; reference clients send none of
the new fields and keep the original full stream. Both stream the CAS blob in
64 KiB frames and never buffer a whole asset on the server. Their committed
evidence is functional and loopback-scale, not a new throughput run: the
download check used a 1 MiB asset and the print resume check a 36-byte revision
([`131`](gui-parity/evidence/EV-010/131-download-resume.txt),
[`147`](gui-parity/evidence/EV-010/147-print-resume.txt)). No interrupted
large-transfer throughput measurement is committed; treat the 4.6 GiB table
above as the transfer baseline.

## Large-body submit with the chunk store (2026-12-13, issue #667)

The default chunk store splits a new body of 1 MiB or more into content-defined
chunks at submit time. Two reused bodies were measured on a release build with
the client and server pinned to the same four CPUs, loopback transport, one
fresh root per variant, and one initial submit plus five 4 KiB edits per body
(head, middle and tail overwrite, insertion at one third, deletion at two
thirds). Only the named file is submitted, so each figure is one body.

| Submit wall time | text 1,739,461,754 B | binary 2,093,796,556 B |
|---|---:|---:|
| Whole-body store (`FORCECRAFT_CHUNK_STORE=0`), median of six | 5.54 s | 6.75 s |
| Chunked before the change, median of six | 8.05 s | 9.69 s |
| Chunked after the change, median of six | 6.60 s | 8.11 s |
| After vs whole-body | +19% | +20% |

The first chunked binary submit is 8.42 s because it writes the unique chunks
for the body (56 MB in 22 files); the five edits stay at 7.90-8.18 s. Text edits
stay at 6.59-6.67 s.

Attribution from an instrumented build (profiling code not shipped):

| Phase | text | binary |
|---|---:|---:|
| Content-defined scan, old per-byte loop | 1.55 s | 1.89 s |
| Content-defined scan, hoisted loop | 0.76 s | 0.92 s |
| Chunk SHA-256 and publication | overlapped with the scan | overlapped with the scan |
| `chunk_body_file` total after (scan, spool read, manifest) | 0.94 s | 1.13 s |
| Archive mirror, old (reassemble every chunk) | ~0.65 s | ~0.65 s |
| Archive mirror, new (move the submit spool) | <0.05 s | <0.05 s |

The scan is the dominant phase. Per-chunk SHA-256 and publication run on up to
four bounded workers while the scan continues; with one worker the digest also
overlap the scan on this host, so the worker count shortened the digest phase
but the scan still bounded the total. Boundary decisions stay on the single
scan, and the stored chunk ids were byte-identical to the pre-change ids for
the same workload. The archive mirror now moves the spool file the submit
already streamed instead of rebuilding the body from its chunks.

## Targeted sync at 200k files (2026-11-28, default)

Both metadata paths are off; the 200,001 file rows are synthetic clones of one
seed and all bodies are tiny and lazily stored. A targeted
`p4 sync //depot/dir0/f0.txt` and a 100-line `p4 files //depot/dir0/...` each
took ~23 ms after the server was ready; `p4 files` for one path was ~18 ms.
Startup no longer reads small bodies, so the first command does not pay a
body-hydration cost; a body is opened from CAS only when that command needs its
bytes. The sync path now filters metadata under the lock
and never overwrites a file the client has open: it records a resolve conflict
against the opened base revision and advances the have record to the new head
([`96`](gui-parity/evidence/EV-010/96-sync-open-protection.txt)).

## Resident state, cache and allocator — 20,001 files / 68,001 revisions (2026-12-13, issue #670)

The 93-minute soak root from issue #638 was no longer present. A rebuilt root
of the same row scale was used: 20,001 files, 68,001 revisions, 20,002 have
rows, 46.6 MB `metadata.db`, 79 MB of 4 KiB blobs. The root lives under
`parity-work/670-root`. Server flags: `FORCECRAFT_METADATA_STORE=1`, loopback,
release build; 4 KiB bodies. RSS was sampled from `/proc/<pid>/status`
(`VmRSS`, `VmHWM`), 8 s after the listener opened, after the workload and every
10 s through a 90 s idle window. The server releases caches 60 s after the last
connection.

| Measurement | default | lazy revisions |
|---|---:|---:|
| Process before the file map is materialized | 16.0 MiB | 16.0 MiB |
| After a whole-repository command loads the file map | 62.9 MiB | 62.9 MiB |
| After a 20,001-file sync workload | 105.7 MiB | 105.7 MiB |
| Idle 60-90 s after the workload (release ran) | 92.3 MiB | 92.2 MiB |
| Peak RSS during the workload (`VmHWM`) | 105.7 MiB | 105.7 MiB |

Decomposition at this scale:

- **Resident state**: 46.9 MiB above the process baseline, 62.9 MiB total.
  This is the materialized file, revision and have map that a
  whole-repository `files`/`sync`/`archive` command must walk. It cannot be
  dropped without changing the ordering or access answers of those commands.
- **Droppable cache**: the idle release returned 13.4 MiB (105.7 -> 92.3 MiB),
  which is the content cache (8 MiB cap), pooled read connections and the
  trimmed allocator pages.
- **Allocator high-water**: 29.4 MiB remains above the resident floor after
  the release (92.3 - 62.9 MiB). It is retained heap from the sync buffers and
  spool allocations, not stored state; `malloc_trim` cannot return it while the
  arena is fragmented.

Lazy-revision mode makes no measurable difference here. The idletime flag is
applied to a full eager startup, but a store-backed load defers the file map;
the later whole-map fallback does not re-run the lazy pass. Forcing the pass
after the fallback dropped 12,001 single-revision histories and left resident
RSS at 62.7 MiB (default 62.7 MiB) and post-sync idle RSS at 102.4 MiB
(default 92.3 MiB), so the experiment was not kept. A single-revision history
is small next to the rest of the record, and dropping it does not remove the
record from the map.

Since issue #685 the flag is explicitly inert in store mode rather than
silently ignored: `apply_lazy_revisions` returns zero when both flags are set,
and startup prints one notice that `FORCECRAFT_METADATA_LAZY_REVISIONS` has no
effect with `FORCECRAFT_METADATA_STORE=1`. A test pins that the store-backed
load keeps its full histories while the eager path still drops them. Keep the
two flags separate: the eager path still uses the lazy pass.

Exact commands (from the worktree; the same root is reused):

```sh
export ROOT=parity-work/670-root
FORCECRAFT_ROOT=$ROOT FORCECRAFT_PORT=26205 FORCECRAFT_BIND=127.0.0.1 \
FORCECRAFT_METADATA_STORE=1 FORCECRAFT_SUPERUSER=admin \
  parity-work/target/release/forcecraft > parity-work/670-server.log 2>&1 &
# create a client spec rooted at a fresh workspace, then force the full map:
fcc files -m 1 //depot/...
# sample VmRSS/VmHWM from /proc/<pid>/status after 8 s
fcc sync -f //depot/...
# sample again, then every 10 s for 90 s (the release runs after 60 s quiet)
```

Reproduction evidence: EV-010 [`1644`](gui-parity/evidence/EV-010/1644-670-root.txt),
[`1645`](gui-parity/evidence/EV-010/1645-670-resident-table.txt),
[`1646`](gui-parity/evidence/EV-010/1646-670-lazy.txt).

## Measurement confidence pass — proxy, storm, 10M and audit (2026-12-13, issue #671)

Four gaps left after the 2026-12-12 analysis were re-measured on the current
release build. All runs were pinned to one CPU set; every harness wrote under
`parity-work`; no product source changed.

### M1 — proxy and broker under 3,000 distinct digests

Topology: clean-room client -> broker -> proxy -> server, loopback. Seed:
3,000 distinct random 4 KiB bodies. The proxy ran with
`proxy.monitor.level=1`, `proxy.monitor.interval=1` and
`proxy.maxcachesize=4M`; the broker was a transparent pass-through. Each run
used a fresh workspace and `fcc sync -f //depot/...`.

| Run | Wall | Files/s | Hits/misses | On disk | Evicted (cumulative) |
|---|---:|---:|---:|---:|---:|
| 1 cold | 101.1 s | 29.7 | 0 / 3,000 | 1,024 files / 4,194,304 B | 1,976 files / 8,093,696 B |
| 2 full scan | 116.9 s | 25.7 | 0 / 6,000 | 1,024 / 4,194,304 B | 4,976 / 20,381,696 B |
| 3 full scan | 119.0 s | 25.2 | 0 / 9,000 | 1,024 / 4,194,304 B | 7,976 / 32,669,696 B |
| Warm 1,024-object subset | 37.0 s | 27.7 | 1,024 / 0 | 1,024 / 4,194,304 B | 0 |

A full scan smaller than the cache does not thrash; a 3,000-object scan over a
1,024-object budget does: the head is evicted before the scan returns to it, so
the repeated scans show 0% hits. Re-reading the retained 1,024 objects shows
100% hits. Proxy HWM 4.2 MiB, broker HWM 3.7 MiB, 0 errors.

### M2 — 1,000-session connection storm

`scripts/session-storm.sh --sessions 1000 --keep` opens 1,000 simultaneous
protocol connections, holds them at a barrier and runs one `user-files` command
per session.

| Measure | Value |
|---|---:|
| Sessions / commands / errors | 1,000 / 1,000 / 0 |
| p50 / p95 / p99 / max | 0.125 / 2.082 / 4.606 / 6.077 ms |
| Throughput | 354.4 commands/s |
| Server peak RSS / threads | 51 MiB / 1,006 |

### M3 — 10,000,000-file metadata re-run

`FORCECRAFT_METADATA_STORE=1 FORCECRAFT_METADATA_LAZY_REVISIONS=1
scripts/acceptance-1m.sh --files 10000000 --timeout 1800 --first-write --root
parity-work/671-m3-root --keep`.

| Measure | Value |
|---|---:|
| Seeded files / revisions | 10,000,001 / 10,000,001 |
| Seed metadata | 128,175 ms |
| Root size | 9.1 GiB |
| Startup | 3,976 ms, RSS 9.0 MiB |
| Full `files //depot/...` | 35,423 ms, 10,000,001 lines, HWM 11.2 MiB |
| `files -m 1000` | 9 ms |
| `fstat` 20 spread rows | 18.8 ms average, 20/20 |
| First add / submit | 30 ms / 27 ms, RSS 11.7 MiB |
| Restart | 5,550 ms, RSS 8.7 MiB |
| Backup copy / restore read | 123 ms / 18 ms |

The first write stays durable across the restart and the restore read is
exact.

### M4 — audit rotation past 256 MiB under load

Server: `FORCECRAFT_AUDIT_LOG=parity-work/671-m4/audit.log`,
`FORCECRAFT_AUDIT_CHAIN=1`, default 256 MiB cap and 4 backups. Load: four
persistent sessions, 16,000 iterations each, `user-property -a -n k -v
<4,000-byte value>` so each audited request is about 4.3 KiB.

| Measure | Value |
|---|---:|
| Audited requests / errors | 64,000 / 0 |
| Wall / throughput | 322 s / 198.9 per s |
| p50 / p95 / p99 / max | 3.11 / 3.31 / 5.26 / 16.27 ms |
| Server peak RSS / threads | 10.8 MiB / 11 |
| Rotated `audit.log.1` | 268,437,295 B, 62,306 lines |
| Active `audit.log` | 7,326,801 B, 1,701 lines |
| Lines expected / observed | 64,007 / 64,007 |

Both segments verify: `audit chain ok: 62,306 record(s)` and `audit chain ok:
1,701 record(s)`. Only one backup exists after one rotation, as configured.
That run predates the rotation-anchor fix in #683: the rotated segment had no
`.1.head` anchor, so its tail shortening was only detectable structurally. The
writer now moves the anchor with the rotated file (`<log>.1.head` beside
`<log>.1`) and the verifier compares it.

### Summary

| Milestone | Result | Evidence |
|---|---|---|
| M1 | 3,000 digests, 100% hits on the retained 1,024-object set, 0 errors | [`1648`](gui-parity/evidence/EV-010/1648-671-m1-proxy-broker.txt) |
| M2 | 1,000 sessions, p99 4.606 ms, 0 errors, 51 MiB | [`1649`](gui-parity/evidence/EV-010/1649-671-m2-storm.txt) |
| M3 | 10M rows, listing 35.4 s, write 27-30 ms, 9-12 MiB | [`1650`](gui-parity/evidence/EV-010/1650-671-m3-10m.txt) |
| M4 | 64,000 audited writes, rotation at 256.0 MiB, no drops | [`1651`](gui-parity/evidence/EV-010/1651-671-m4-audit-rotation.txt) |
| M5 | One table above; defect #683 filed | [`1652`](gui-parity/evidence/EV-010/1652-671-summary.txt) |

## Limits of these numbers

- The CLI profiles cover 64 clients and 128–256 concurrent commands; the storm
  harness separately covers 1,000 simultaneous connections.
- The mixed storm is profiled at 300 sessions on loopback; TLS, multi-host
  networking and storms above the default 256-connection per-address cap are
  not part of the published mixed numbers.
- The current baseline includes the default and opt-in store+lazy paths at 64
  clients and at 300 mixed sessions. Store+lazy remains off by default and the
  small-root mixed run is not a claim about 1M-row latency.
- Every operation forks a client process; server CPU is ~2 s on both paths
  after the store read fix, so the client scheduler and process startup bound
  the published throughput. The 2026-12-08 store+lazy rows used 12-13 s of
  server CPU for the same work; that regression is measured and fixed in the
  2026-12-09 section above.
- Rows taken on a shared host at 10-15 one-minute load have conservative
  wall-clock throughput; server CPU and RSS are the stronger comparisons.
- Peak RSS on the 2026-12-08 rows was governed by whole-body text printing and
  a 1 MiB lazy-body cache entry. Text print now streams in bounded frames and
  the default cache entry cap is 256 KiB; the budgets are documented in
  [`observability.md`](observability.md#5-content-cache-and-transfer-limits).
- Metrics are single-host loopback; network RTT, TLS and real disk are not
  included.
- Transfer resume is checked for correctness; interrupted large-transfer
  throughput and soak behaviour are not measured.
- The harness covers read, submit and sync. Diff, resolve, integrate, shelve
  storms and administrative bursts are not yet profiled.
