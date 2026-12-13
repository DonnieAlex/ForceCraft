# Resource-optimisation analysis for long-running deployments (2026-12)

Issue #638. This document covers the static audit of growth paths, a measured
93-minute sustained server run with idle and churn phases, a 30-minute desktop
GUI idle-refresh soak, the attribution of the latency rise, and the ranked
findings. Six findings were fixed in their own PRs (#649, #648, #652, #654, #653 and
the bounded part of #650); the remaining one (#651) needs a storage-format
change and is documented rather than changed.

Base commit for the measurements in sections 2 and 3: `cb19e74` (origin/master). The
follow-up fixes were measured on their own branches against that root. Machine: one
host, CPU set 6,14,22,30 (four physical cores, pinned for every process), at
most four threads. The raw CSV and JSON artefacts are in
[`docs/resource-analysis-data/`](resource-analysis-data/).

## 1. Static audit of growth paths

Each row: the structure, its anchor, the bound or eviction rule, and whether
production can reach the growth. "Bounded" means a fixed cap or a lifetime
that ends with the connection or command.

### Server

| Structure | Anchor | Bound / eviction | Reachable in production |
|---|---|---|---|
| Login-failure backoff map | `Server/src/main.rs:3529-3600` | 10,000 keys; retain last hour, then clear | yes, bounded |
| Per-IP connection counter | `Server/src/limits.rs:18-60` | per-IP cap (256); entry released on guard drop | yes, bounded by live connections |
| Connection threads | `Server/src/main.rs` accept loop (`FORCECRAFT_MAX_CONNECTIONS`, default 4096) | global cap; thread per connection, ends with the connection | yes, bounded |
| Upload locks and spools | `Server/src/main.rs:3528-3680`, spool sweep thread `main.rs:6645` | per-connection, released on drop; stale `tmp/upload-*` pruned hourly (24 h age) | yes, bounded; observed residue ≤ 4 entries |
| Store read pool | `Server/src/main.rs:28632-28700` | 8 roots × 16 connections | yes, bounded |
| Case-name index cache | `Server/src/main.rs:1616-1672` | keyed by state id and generation; write guard release drops older generations | yes, bounded per generation |
| Content (revision body) cache | `Server/src/main.rs:248-250, 7041-7150` | 8 MiB, 1024 entries, 256 KiB per entry | yes, bounded |
| Metadata record cache | `Server/src/metadata.rs:676-830` | 10,000 entries / 64 MiB | yes, bounded |
| Audit log | `Server/src/main.rs:2126-2270` | rotate at 256 MiB, 4 backups | yes, bounded (up to 1.25 GiB) |
| Audit shipper queue | `Server/src/auditship.rs:9-14` | `sync_channel`, 8192 lines, drop on full | yes, bounded |
| Tickets | `Server/src/main.rs:3384, 4745-4752` | one per user; expiry checked on use | bounded by user count |
| Monitors | `Server/src/main.rs:2732-2738, 12823` | removed when the connection ends | bounded |
| Forwarding journal | `Server/src/main.rs:10925-10928` | 64 records / 1 MiB / 8 frames | bounded |
| Shelf specs per changelist | `Server/src/main.rs:1069-1070` | 8 specs / 64 KiB each | bounded |
| Changes, opened, have, labels, clients, files, revisions | `State` (`Server/src/main.rs`, DirtyMap at `:2832-3263`) | grow with data; no eviction (data is the product) | yes; the main driver of RSS (see §2) |
| Blob store (`blobs/`) | `Server/src/main.rs:6876, 7681` | immutable revisions; only `gcblobs` removes unreferenced blobs (grace 1 h); `obliterate` refused at `main.rs:22244` | yes, unbounded by design (finding #651) |
| Metadata WAL | `Server/src/metadata.rs:166-180` | SQLite autocheckpoint; no `journal_size_limit` | yes, observed high-water 5.2 MB (bounded in practice) |
| Proxy disk cache | `Server/src/proxy.rs:1227-1232`, `Server/src/cache.rs:188-208, 664-695` | evicts only when `proxy.maxcachesize` is set; default unset | yes, unbounded by default (finding #653, not measured) |

### Desktop client (GUI and client core)

| Structure | Anchor | Bound / eviction | Reachable in production |
|---|---|---|---|
| Log pane | `Gui/src/main.rs:28788-28790` | 5000 lines, drain 1000 | yes, bounded |
| Error list | `Gui/src/main.rs:29008-29018` | 100 entries | yes, bounded |
| Activity list | `Gui/src/main.rs:28801` | 100 entries | yes, bounded |
| Notification centre | `Gui/src/main.rs:29168, 4474` | 60 shown / 80 stored | yes, bounded |
| Job queue | `Gui/src/main.rs:28149` | 64 queued | yes, bounded |
| Thumbnail cache | `Gui/src/main.rs:1036-1059, 49983-50004` | 256 entries / 64 MiB / 48 M pixels; attribute cache 1024 entries / 32 MiB; 2048 stamps | yes, bounded |
| Preview cache | `Gui/src/main.rs:1160, 53098-53115` | 6 entries and a byte budget | yes, bounded |
| Find results | `Gui/src/main.rs:1593-1600` | 5000 results; 1 MiB of match text | yes, bounded |
| History (file and folder) cache | `Gui/src/main.rs:9030-9042, 56604, 56718` | none before the fix; 64 entries after | yes; finding #648, fixed in PR #656 |
| Live tree cache | `Gui/src/main.rs:21863` | one slot | bounded |
| Torn windows and UI state | `Gui/src/main.rs:21779-21785, 25931-25942` | one entry per tab; stale sizes removed | bounded |
| Client core per-command vectors | `Client/src/session.rs:430-446` | per command (lifetime of one run) | bounded |

## 2. Measured sustained server run

### Setup

- Server: `forcecraft` built from `cb19e74`, loopback port 19831,
  `FORCECRAFT_METADATA_STORE=1` (the metadata database is authoritative; the
  default leaves it off, so this run measures the SQLite path). Lazy revisions
  off.
- Seed: 200 files of 4 KiB, submitted once by one client; the other workers
  synced.
- Workload: three clean-room clients, each in its own workspace, one random
  operation at a time: add and submit (8%), edit and submit (20%), sync (12%),
  print (12%), fstat (12%), `changes -m 50 -s submitted` (10%), opened (6%),
  shelve cycle (4%), revert (4%), label (2%), client-spec save (2%).
- Plan: load 40 min, idle 21 min, churn 7 min, load 25 min (93 min total).
  The churn phase creates and deletes clients, labels and changelists in three
  rounds of twelve.
- Sampling: every 60 s: RSS, virtual size, threads, open descriptors, CPU
  seconds, the metadata database and its WAL and shared-memory files, the blob
  store (bytes and files), `tmp/` entries, and the latency percentiles of the
  operations in that minute.

Command (exact):

```sh
taskset -c 6,14,22,30 python3 scripts/resource-soak.py \
  --server-bin <forcecraft> --fcc-bin <fcc> --work <dir> \
  --plan load:2400,idle:1260,churn:420,load:1500 --sample-secs 60 \
  --churn-rounds 3 --churn-items 12 --store --seed-files 200 --file-bytes 4096
```

### Results

| Measure | First minute | First hour (load minutes 1–39) | Last hour (load minutes 33–39 and 68–93) | End |
|---|---|---|---|---|
| RSS (kB) | 18,784 | avg 184,506 | avg 406,619 | 486,860 (max 492,108) |
| Threads | 6 | avg 6.0 | avg 6.5 | 4 (max 8) |
| Open descriptors | 22 | avg 21.7 | avg 22.1 | 19 (max 25) |
| `metadata.db` | 2.8 MB | | | 97.0 MB |
| WAL / SHM | | | | 5.2 MB max / 32 KB |
| Blob store | 5.7 MB, 1,774 files | | | 592.3 MB, 69,153 files |
| `tmp/` entries | 4 | | | 0 (max 4) |
| p50 / p95 / p99 (ms, combined operations) | 20.3 / 29.3 / 37.7 | avg 23.8 / 63.7 / 91.4 | avg 28.8 / 127.3 / 188.0 | |

Idle (21 minutes, rows 41–60): no operations; RSS held at 317,232 kB (it
changed by 4 kB); `metadata.db` unchanged at 69,840,896 bytes.

Churn (7 minutes): one minute of 288 operations with no errors covered all
three rounds; metadata grew by 24.6 kB (69.84 → 69.87 MB) and RSS did not
move (317,236 kB). The churn residue is a few pages of SQLite free space, not
a leak.

Errors: the workload deliberately reverts files that are not opened, so the
error count is mostly harness noise (`revert: … file(s) not opened on this
client`); the top kinds are in `server-soak-top-error-kinds.txt`.

### Latency attribution

Same clients, 15 repetitions per command, one server on the seed root and one
on the 93-minute root (`scripts/resource-probe.py`):

| command | seed root p50 | 93-minute root p50 |
|---|---|---|
| fstat, print, opened | 20.1 | 20.1 |
| changes -m 1 -s submitted | 20.1 | 44.0 |
| changes -m 50 -s submitted | 20.1 | 43.4 |
| changes -s submitted (all) | 20.1 | 222.1 |
| sync (no-op) | 20.1 | 74.9 |

20.1 ms is the fixed cost of one client invocation. The three read commands
that do not walk history stay at that floor, so the rise is in `changes` and
`sync`, and it is tied to stored history. `changes` is fixed in PR #655 and
`sync` in PR #659 (79 to 39 ms on the same root).

## 3. Measured GUI soak

`scripts/gui-soak.sh`: debug build of `forcecraft-gui` from `cb19e74`, a seed
server, refresh interval 5 s (the `ui.refresh.interval` setting), 30 minutes,
one sample a minute.

| minute | RSS (kB) | VSZ (kB) | threads | fds |
|---|---|---|---|---|
| 1 | 265,488 | 1,006,744 | 6 | 41 |
| 3 | 275,000 | 1,012,756 | 6 | 41 |
| 7 | 282,004 | 1,019,608 | 6 | 41 |
| 18–30 | 282,128 (flat) | 1,019,608 | 6 | 41 (42 once) |

The steps in the first seven minutes look like a warm-up of unknown cause
(not attributed here); after minute 18 the GUI is flat. The soak does not open history views
or previews: the GUI exposes no history hook and no pointer input was sent, so
growth from browsing (finding #648) is measured by the unit-level harness, not
by this soak. An earlier 9-minute attempt was stopped by an environment
restart; its data is consistent with this run and is not used.

## 4. Trend classification

| Trend | Classification | Evidence |
|---|---|---|
| Server RSS rises with stored state during load | Intentional in-memory state (the `State` is resident), not a leak signal by itself. | RSS tracks `metadata.db` (about 5x at the end); finding #650 |
| Server RSS does not fall after work stops | Unknown: resident state plus allocator high-water. Not isolated. | idle flat at 317 MB for 21 min; finding #650 |
| `metadata.db` rises | Real data growth (revisions, changes). | 2.8 → 97 MB |
| WAL | Fixed-size warm-up, bounded by SQLite autocheckpoint. | max 5.2 MB; no trend |
| Blob store | Intentional, unbounded by design (immutable revisions). | 5.7 → 592 MB; finding #651 |
| Threads and descriptors | Flat. | threads 4–8, fds 19–25 for 93 min |
| `tmp/` residue | Bounded. | 0–4 entries |
| Latency rises with stored history | Real degradation: per-command cost grows with stored changes and files. | probe table; combined p95 63.7 → 127.3 ms; findings #649 (fixed), #654 |
| Latency after churn | Returns to baseline (no residue). | churn minute and idle |
| GUI RSS during refresh | Warm-up of unknown cause, then flat. | 282,128 kB from minute 18 |
| GUI history cache | Real unbounded cache (no eviction). | static audit; harness 301 entries; finding #648 (fixed) |

## 5. Prioritised findings

Ranked by production impact: days for the GUI, months for the server. Each
finding has a filed issue (one per finding). "Fixed" means a PR with a
before/after measurement and the parity results in its body. The PRs are not
merged; the orchestrator reviews them.

1. **GUI file-history cache has no bound** (P1, days). Evidence: static audit;
   harness 301 entries before, 64 after; the selected entry is kept. Anchors:
   `Gui/src/main.rs:9030-9042`, `56604`, `56718`. Fix: fixed cap of 64,
   store helper. Issue **#648**, PR **#656** (fixed). Reproduce:
   `cargo test -p forcecraft-gui history_cache_is_bounded`.
2. **`changes` copies every change record on each call** (P1, months).
   Evidence: `changes -m 1` p50 40.7 → 20.0 ms; `-m 50` 42.7 → 20.1 ms; full
   listing 173.5 → 149.3 ms; seven variants give identical output. Anchor:
   `Server/src/main.rs:29881`. Fix: filter and sort references, clone only
   the returned rows. Issue **#649**, PR **#655** (fixed). Reproduce:
   `scripts/resource-soak.py` then `scripts/resource-probe.py`.
3. **Per-command latency rises with stored history (sync)** (P3, months).
   Evidence: no-op `sync` p50 20.1 → 74.9 ms on the 93-minute root; the
   floor is unchanged for `fstat`, `print`, `opened`. Anchor candidate:
   `Server/src/main.rs:15019-15022` (a full file-key scan per pattern), not
   proven to be the cause. Issue **#654**, fixed in PR #659: the record copy
   and the have-map build are skipped for depots already at head, 79 to 39 ms;
   the per-file permission check and the sort stay on purpose.
4. **Server memory tracks stored state and does not return after idle** (P2,
   months). Evidence: RSS 18.8 → 487 MB; idle flat at 317 MB. Anchor: `State`
   residency, `Server/src/metadata.rs:703-830` (cache bounds do not cover
   `State`). Issue **#650**, bounded fix in PR #661: after 60 s without a
   connection the server purges its caches, closes idle read connections and
   trims the allocator, 109.7 to 73.8 MB at the 10-minute scale. Live state
   residency is unchanged and the lazy-revision flag is still not measured.
5. **Blob store grows with every submitted revision** (P2, months, disk).
   Evidence: 5.7 MB → 592 MB and 1,774 → 69,153 files in 93 minutes (about
   6 MB per minute at this workload). Anchor: `Server/src/main.rs:22244`
   (obliterate refused), `:7681` (`gc_unreferenced_blobs`, unreferenced only).
   Issue **#651**, documented in PR #662: `admin gcblobs` reclaimed 0 of 69,153
   blobs on the 93-minute root, so the growth is one full copy per revision; a
   reduction needs a storage-format change and retention would break history.
   A separate failure-path probe found one real residue: a submit that passes
   the pre-ACK quota check, publishes its spooled body, and is then rejected by
   the re-check under the write lock leaves that body unreferenced.
   `admin gcblobs` reclaimed it after the one-hour grace, but only when run
   manually. The same check now runs in an hourly background sweep with the
   grace and protected set unchanged (this PR, records 1617-1620). The default
   history retention is unchanged by design; old revisions remain readable
   history and a retention limit remains a product decision.
   The chunked-store PR for **#651** (records 1621-1626) now makes that
   storage-format change: new bodies of 1 MiB or more are stored as
   content-defined chunks under the same CAS, deduplicated by chunk digest, with
   a `c1.` manifest naming the ordered chunks and the whole-body length, MD5 and
   SHA-256. Existing whole-body blobs stay readable without a rewrite. Measured
   on a reused ~1.74 GiB text body and a ~2.09 GiB binary body, one initial
   submit and five small edits each: the base branch added one full body per
   edit (1,739,461,754 and 2,093,796,556 bytes, 100% each, one new file); the
   chunked branch added 0.04-0.24% per overwrite (one changed chunk) and
   0.84-1.14% for a mid-file insertion (about five chunks), with the whole
   12-revision workload at 87,517,454 bytes in 36 files instead of
   22,999,558,052 bytes in 12. Submit wall time rose from ~5.5 s to ~8.0 s for
   text and ~6.7 s to ~10 s for binary on the same loopback workload; sync and
   print times were unchanged within noise. The default changes the on-disk
   layout for new writes and is on unless `FORCECRAFT_CHUNK_STORE=0`.
6. **Shelve of an empty pending changelist waits for the client read timeout**
   (P2, latency). Evidence: 120.9 s wall clock on the smoke server (reproduced
   twice); the same command with one opened file returns in 0 s; the server
   stayed responsive. Anchor: `Server/src/main.rs:17329-17385`. Issue **#652**,
   fixed in PR #658: the server replies with the reference's `No files to
   shelve.` line and a release, 122 s to 0.019 s.
7. **Proxy disk cache has no default byte budget** (P2, months, disk). Evidence:
   static (`Server/src/proxy.rs:1227-1232`, `cache.rs:664-695`); not measured.
   Issue **#653**, fixed in PR #660 as a stated behaviour change: the default budget is 10 GiB,
   `proxy.maxcachesize=unlimited` keeps the old behaviour, and a 64 MiB budget bounds the cache.
8. **GUI warm-up at idle** (no action). About 17 MB of growth over the first
   18 minutes, then flat; the cause is not attributed. Bounded in the run; no
   issue.

Bounded, checked, no action: WAL high-water (5.2 MB); login backoff map (10,000
keys); per-IP limiter; store read pool; case-name index; content and metadata
caches; audit rotation and queue; tickets (one per user); monitors; GUI log,
error, activity, notification, job queue, thumbnail, preview and find caches.

Static suspicion only, not measured (not implemented): the proxy and broker
caches under a multi-digest workload (covered by #653); the ticket map's lazy
expiry (bounded by user count).

## 6. What was not measured, and why

- **Proxy and broker** under many distinct digests (#653): needs a dedicated
  multi-hour proxy run; not in this lane.
- **Connection storms and large streaming bodies**: the workload is three
  clients; `fccload` and `session-storm.sh` were not used in this pass.
- **Metadata at scale (10 M files)**: the run reached 97 MB of metadata, not
  the scale runs already in `docs/load-benchmarks.md`.
- **Audit rotation under load**: the 256 MiB threshold was not reached in the
  run.
- **GUI history and preview growth in a live run**: no history hook and no
  pointer input; measured by the unit-level harness (#648).
- **GUI soak build**: a debug build, as the brief allowed; release timings differ.
- **Lazy revisions** (`FORCECRAFT_METADATA_LAZY_REVISIONS`): not measured; it
  is the first thing to measure for #650.

## 7. Reproduction

| Measurement | Command |
|---|---|
| Sustained server run (93 min) | `taskset -c 6,14,22,30 python3 scripts/resource-soak.py --server-bin <forcecraft> --fcc-bin <fcc> --work <dir> --plan load:2400,idle:1260,churn:420,load:1500 --sample-secs 60 --churn-rounds 3 --churn-items 12 --store` |
| Seed-only root | `… --plan idle:20 --sample-secs 60 --store` into a second `--work` |
| Per-command probe | `taskset -c 6,14,22,30 python3 scripts/resource-probe.py --fcc-bin <fcc> --port <port> --work <dir>/ws/w0 --user load_w0 --client w0 --home <scratch> --reps 15` |
| GUI idle refresh soak | `taskset -c 6,14,22,30 scripts/gui-soak.sh --gui-bin <forcecraft-gui> --server HOST:PORT --client w0 --user load_w0 --cwd <dir>/ws/w0 --out <dir> --minutes 30 --refresh 5` |
| History cache bound | `cargo test -p forcecraft-gui history_cache_is_bounded` |

Harness scripts: `scripts/resource-soak.py` (stdlib only; writes `samples.csv`,
`run.json`, `plan.json`, `error-kinds.txt`, `server.log` into `--work/report`),
`scripts/resource-probe.py` (read-only), `scripts/gui-soak.sh` (bash; `bash -n`
clean). Data footprint: about 6.2 GB under the run directory (of which 4.8 GB is
the build cache), within the 20 GB cap; the disposable servers were stopped
and their roots kept for reproduction.

## 8. Follow-up issues and PRs

| Issue | Finding | Action | PR |
|---|---|---|---|
| #648 | GUI file-history cache unbounded | fixed | #656 |
| #649 | `changes` clones every record | fixed | #655 |
| #650 | Server memory tracks stored state | bounded fix (idle release) | #661 |
| #651 | Blob store grows; no retention | documented (no orphan on soak root; retention breaks history); failure-path reclaim in this PR | #662 |
| #652 | Empty shelve waits for timeout | fixed | #658 |
| #653 | Proxy disk cache no default budget | fixed (default change) | #660 |
| #654 | `sync` cost grows with stored state | fixed | #659 |

Evidence records for this lane: 1594–1598; the follow-up PRs carry 1599–1602 (#655, #656),
1603–1604 (#652), 1605–1608 (#654), 1609–1610 (#651 investigation), 1611–1613 (#653),
1614–1616 (#650) and 1617–1620 (#651 failure-path reclaim).
