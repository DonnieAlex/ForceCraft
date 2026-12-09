# Metadata scale architecture plan

Status: `[FIXED]` M0–M8 delivered; the 10M acceptance run passed and parity
was rerun green in both metadata modes. Last updated 2026-12-07.

## 1. Problem (historical baseline, 2026-11-29)

This section records the pre-store state. M2–M7 replaced the whole-map load
with the SQLite/WAL store, CAS bodies, indexed reads and streaming listings; it
is retained as the motivation and baseline, not as the current behaviour.

At the 2026-11-29 baseline, ForceCraft loaded every file and revision row into
memory at startup:

- `State.files` and each `FileRecord.revisions` are fully populated by
  `metadata::load`.
- 1,000,001 realistic rows (content ids, sizes, MD5 digests) cost **1.31 GiB**
  at startup; bodies are already lazy and are not the cause.
- Full `files //depot/...` listings clone/emit per-request working sets; a
  full listing of 1M rows is inherently large, and concurrent unconstrained
  listings multiply that cost.
- Targeted reads are fast at 1M (add+submit ~9 ms; targeted `fstat` storm
  ~179/s at 300 sessions; mixed 200-session ~54/s), so the bottleneck is the
  whole-map representation and unconstrained listings.

## 2. Goals

1. Startup memory proportional to specs/scalars and a bounded cache, not to
   file count. Target: **< 300 MiB at 1M files**, **< 1 GiB at 10M**.
2. Targeted reads stay O(matches) and do not scan or clone the whole map.
3. Full listings stream from an indexed query with bounded per-request memory;
   `-m` stops early, and an unconstrained full listing is explicit about its
   cost.
4. No parity regressions (69/69 client, 81/81 server), no data loss, backup and
   restore stay valid, and crash safety is unchanged.
5. Group commit, quotas, resolve, replication content and lazy bodies continue
   to work.

Non-goals: distributed metadata, multi-master conflict resolution, a search
service, or changing the p4 wire protocol. Those are separate epics.

## 3. Baseline (2026-11-29)

| Measurement | Value |
|---|---:|
| 1M realistic rows, startup RSS | 1,313 MiB |
| Targeted `fstat`, 300 sessions x5 | 179/s, peak 1,334 MiB |
| Mixed 200-session (half add) | 54.6/s, 100 opens, peak 1,334 MiB |
| add + submit at 1M | 9 ms |
| 64-client full profile submits (group commit) | ~600/s |
| Bodies at startup | none (lazy CAS) |

The earlier 186 GiB incident was 300 concurrent full `files //depot/...`
listings cloning full records (and the load harness accidentally matched all
files); compact listing rows fixed the record copy. Full-listing memory is
still a target, not a solved problem.

## 4. Design

### 4.1 Store layer

Introduce a `MetadataStore` boundary around `metadata.rs`:

- Indexed reads:
  - `file(depot)`, `files_in(prefix/pattern)`, `revisions(depot)`.
  - Prefix/`...` ranges use index-friendly bounds; wildcard and basename
    queries use an indexed `basename` column or a bounded candidate scan.
- Write-through mutations:
  - `put_file`, `remove_file`, `put_revision(s)`, `remove_revisions`.
  - Dirty-row tracking remains the commit unit; group commit is unchanged.
- A bounded read cache (entries + bytes) of hot `FileRecord`s and revision
  lists; invalidation on mutation and on whole-state replacement.
- `State` keeps specs/scalars/configuration; file/revision maps become caches
  or disappear from the loaded snapshot.

### 4.2 Interim step (lower risk)

Before the full store migration:

- Drop clean single-revision histories from memory when the head revision is
  reconstructible from `FileRecord` head fields; hydrate on demand for
  `filelog`, `print -a`, diff/annotate/merge/integrate/resolve.
- Intern repeated action/type strings (or use a compact shared type).
- Measure: expected ~20–30% RSS reduction, not the end state.

This step validates lazy-history access paths and gives early memory relief
without changing the schema.

### 4.3 Listings

- Collect compact rows (path, head rev/action/change/type) and stream frames.
- Apply `-m` during query iteration; do not materialize all matches first.
- Add bounded per-request memory and a documented response-size behaviour for
  unconstrained `files //depot/...`.
- Preserve sorting, access checks, `-e`, label and target behavior.

### 4.4 Migration and rollout

1. Add schema v2 indexes and a migration/backfill step; keep the current DB
   readable.
2. Feature flags:
   - `FORCECRAFT_METADATA_LAZY_REVISIONS`
   - `FORCECRAFT_METADATA_STORE`
3. Shadow verification: compare store queries against the legacy maps for a
   sample before switching read paths.
4. Switch read commands in groups; keep a JSON export/fallback until the store
   is proven.
5. Remove whole-map loading only after all read/write paths use the store.

## 5. Workstreams

Each workstream is one GitHub issue (or a small issue chain) with an owner,
branch/worktree and explicit file ownership. See the parallel methodology.

| ID | Workstream | Depends | Rough effort |
|---|---|---|---:|
| M0 | Instrumentation, baselines, feature flags, shadow-compare harness | — | 2–3 d |
| M1 | Interim lazy clean revisions + compact strings | M0 | 1–2 w |
| M2 | Schema indexes + `MetadataStore` read/write layer + migration | M0 | 2–3 w |
| M3 | Migrate read commands: files/fstat/filelog/print | M2 | 2 w |
| M4 | Migrate remaining reads: describe/annotate/diff/grep/sizes/dirs/where | M2 | 1–2 w |
| M5 | Listing streaming, early `-m`, response bounds | M2, M4 | 1–2 w |
| M6 | Write paths with lazy history: submit/shelve/resolve/integrate/revert/undo/archive | M2, M1 | 2–3 w |
| M7 | Remove whole-map load; cache/eviction; memory targets | M2–M6 | 1–2 w |
| M8 | 1M/10M acceptance: restart, backup/restore, quotas, parity, load | M3–M7 | 1–2 w |

Critical path: M0 → M2 → M3/M4/M6 → M7 → M8. M1 and M5 can run beside M2 once
their interfaces are stable. M3–M6 are the main parallel fan-out, but all share
the store interface; the hotspot queue (section 6) keeps that file single-writer.

### Status at 2026-12-07

| ID | Status | Evidence |
|---|---|---|
| M0 | Done | instrumentation, flags, shadow harness |
| M1 | Done (interim) | #4, PR #149; clean single-revision lazy histories |
| M2 | Done | store, indexes, migration, shadow compare |
| M3 | Done | #6, PR #150; store-backed files/fstat/filelog/print |
| M4 | Done | #7, PR #152; store-backed remaining reads |
| M5 | Done | #9, PR #153; streaming listings and early `-m` |
| M6 | Done | #10, PR #154; write paths with lazy histories |
| M7 | Done (measured) | #11, PR #155; bounded cache, store-mode load |
| M8 | Done | #219, #220, #221, #450; 1M/10M runs, mixed 300-session load and 64-client full profile recorded; parity rerun green 69/69 client and 81/81 server in default and store+lazy modes |

The 1M store+lazy acceptance run started in 7.4 MiB RSS, listed 1,000,001 rows
in 4.1 s, restarted in 384 ms and passed backup/restore. See
[`../gui-parity/evidence/EV-010/124-m7-1m.txt`](../gui-parity/evidence/EV-010/124-m7-1m.txt).
The 10M store+lazy run started in 7.7 MiB RSS, listed 10,000,001 rows in
38.1 s, restarted in 3.9 s and passed backup/restore; see
[`../gui-parity/evidence/EV-010/134-m8-10m.txt`](../gui-parity/evidence/EV-010/134-m8-10m.txt).
The mixed 300-session load is recorded in
[`../gui-parity/evidence/EV-010/133-mixed-300-load.txt`](../gui-parity/evidence/EV-010/133-mixed-300-load.txt).
The 64-client full profile was rerun on the default and store+lazy paths after
M1-M7; see
[`../gui-parity/evidence/EV-010/135-64-client-load.txt`](../gui-parity/evidence/EV-010/135-64-client-load.txt)
and the [current baseline](../load-benchmarks.md#current-baseline-2026-12-04).
The server also ships the strict per-command WAL option
(`FORCECRAFT_STRICT_WAL=1`), recorded in EV-010 608–609. The client/server
parity suite was rerun after the store/lazy changes on issue #450: client
69/69 and server 81/81 with the metadata flags off, and the same 69/69 and
81/81 with `FORCECRAFT_METADATA_STORE=1` and
`FORCECRAFT_METADATA_LAZY_REVISIONS=1`. See EV-010
[`760-m8-parity-default.txt`](../gui-parity/evidence/EV-010/760-m8-parity-default.txt)
and
[`761-m8-parity-store-lazy.txt`](../gui-parity/evidence/EV-010/761-m8-parity-store-lazy.txt).

Small-body memory was re-measured at 1M rows with a distinct 1 KiB body on
every file and revision (issue #451). The default whole-map startup was
1,330.2 MiB versus 1,330.4 MiB for a zero-body control, so body bytes were not
retained; the same store on the opt-in store+lazy path started at 7.7 MiB,
listed 1,000,001 rows at a 9.2 MiB HWM and returned the 1,024-byte body
exactly. See
[`../gui-parity/evidence/EV-010/778-lazy-small-bodies.txt`](../gui-parity/evidence/EV-010/778-lazy-small-bodies.txt)
and the [small-body benchmark](../load-benchmarks.md#small-body-startup--1000000-files-2026-12-07-issue-451).

Unbounded `print`, `grep` and `sizes` were re-measured at 1M rows (issue #453).
The store-backed result working set fell from 2,118.1 MiB to 10.4 MiB for
print, 2,118.0 MiB to 10.7 MiB for grep, 2,117.8 MiB to 9.3 MiB for sizes and
2,118.3 MiB to 8.9 MiB for the summary form, with byte-identical output. See
[`../gui-parity/evidence/EV-010/818-read-stream-summary.txt`](../gui-parity/evidence/EV-010/818-read-stream-summary.txt)
and the [streaming read benchmark](../load-benchmarks.md#streaming-print-grep-and-sizes--1000001-files-2026-12-07-issue-453).

The first mutating command was re-measured at 1M rows (issue #454). The
open/submit/shelve family now primes only the depots it touches: the first
1M-row `add` fell from 1,330.8 MiB HWM and 3,647 ms to 9.2 MiB HWM and 14 ms,
and the following submit stayed at 9.2 MiB HWM. The written file survived a
restart, a byte-exact print and backup/restore. Sync/update and repository
administration still materialize the whole map because their handlers iterate
it; the store fallback remains only for those commands and for a missing or
unreadable store. See
[`../gui-parity/evidence/EV-010/834-first-write-memory-summary.txt`](../gui-parity/evidence/EV-010/834-first-write-memory-summary.txt)
and the [first-write benchmark](../load-benchmarks.md#first-write--1000001-files-2026-12-07-issue-454).

Known follow-ups after M7:

- wildcard, bare-basename and `//...` listings are store-backed as of #452;
  unbounded `print`, `grep` and `sizes` stream as of #453, and wildcard and
  bare-basename `fstat` now uses the ordered store record cursor as of #558;
  the exact-path lookup, its access filter and the snapshot fallback are
  unchanged, and the remaining per-request working set is the client's opened,
  have, attribute and client-spec maps rather than the repository match set
  (see [`../gui-parity/evidence/EV-010/1256-fstat-memory-summary.txt`](../gui-parity/evidence/EV-010/1256-fstat-memory-summary.txt));
- `sync`/`update` and repository administration still materialize the map on
  their first use;
- string interning was left out of M1;
- unsupported-query fallback is the next memory target.

## 6. Concurrency and hotspot policy for this plan

- **Hotspot files**: `Server/src/metadata.rs` (store/schema), `Server/src/main.rs`
  (State wiring and handlers), `Server/src/lib.rs`, `Cargo.lock`.
- Only one issue owns a hotspot file at a time. The store interface (M2) lands
  first; later work consumes it without changing it.
- Read-command migration issues own one command family each; they add code in
  their handler region and never edit the store interface.
- Write-path issues (M6) may need `main.rs` submit/shelve/resolve handlers;
  sequence them or extract helpers into a module owned by one issue.
- The orchestrator integrates hotspot-touching PRs serially; parallel workers
  can use separate git worktrees, but integration is one at a time.

## 7. Acceptance

- 1M rows: startup < 300 MiB; targeted commands within 2x of the current
  numbers; a full listing's per-request memory bounded and documented.
- 10M rows: startup < 1 GiB, targeted reads functional, no OOM.
- 1M mixed load: 300 read sessions + 200 mixed sessions with 0 errors and
  bounded RSS; 64-client full profile retains or improves ~600 submits/s.
- Restart, SIGKILL durability, backup/restore, quota and resolve tests pass.
- Client parity 69/69 and server parity 81/81 unchanged.
- Evidence: before/after memory, latency, save counts, listing memory and
  migration/backfill checks.

## 8. Risks and mitigations

| Risk | Mitigation |
|---|---|
| Store query changes return different rows/order | Shadow-compare legacy vs store on the 1M set; parity cases; ordered queries |
| Lazy revisions break resolve/submit/merge | Hydrate on demand behind one helper; tests for each command family; feature flag |
| Dirty tracking and group commit diverge from DB rows | Keep `metadata::save` as the single commit unit; mutation tests and save-count assertions |
| Cache staleness after a whole-state replacement | Clear/replace cache atomically with the state swap; reload tests |
| Full listings still blow memory with hostile concurrency | Stream rows, early `-m`, per-request bounds; document and monitor |
| Migration corrupts/loses history | Versioned schema, backup before migration, count/hash verification, rollback to v1 |
| Hotspot contention stalls parallel work | Hotspot queue, interface-first sequencing, orchestrator-only integration |

## 9. Other weeks-long epics

### E2 — Download resume (fcc-only capability)

The reference push protocol has no byte ranges. A compatible extension can let
`fcc`/GUI resume an interrupted download without changing official `p4`
behavior:

- Capability negotiation and a resume request carrying offset/expected digest.
- Server seeks/skips the CAS blob and streams from the offset; digest/size
  verification on completion; no range support advertised to official clients.
- Client persists a resumable partial (private temp + metadata), retries, and
  verifies.
- Abuse limits: offset bounds, concurrent resume caps, no path escape.
- Tests: interrupted 1 GiB/100 GiB transfer, wrong digest, stale partial.
- Estimate: 1–2 weeks; independent of metadata but touches `main.rs` (hotspot).

### E3 — Certificate revocation (CRL/OCSP)

Decision: [`decisions/0001-crl-ocsp.md`](../decisions/0001-crl-ocsp.md)
accepted on 2026-12-04. Revocation stays on an operator-supplied local file;
no network fetch and no OCSP.

- Implemented: a configured local CRL for client certificates and for
  proxy/broker upstream peers. The loader validates structure, issuer and
  `thisUpdate`/`nextUpdate`, rejects a listed leaf serial, and fails closed by
  default. `FORCECRAFT_TLS_CLIENT_CRL_OPTIONAL` and the proxy/broker
  `--ssl-crl-optional` flag are the explicit offline overrides. A positive
  serial match is never overridden, and a deleted file keeps the last list
  until it expires.
- Not implemented by decision: OCSP. No responder request, cached response or
  stapling exists; do not claim OCSP.
- Not implemented by decision: fetching a CRL distribution point over the
  network. The `CRLDistributionPoints` extension is not read. The operator
  supplies and refreshes the file; no external service is used in CI.
- Not implemented: independent CRL signature verification. The local file is a
  trust input like the CA bundle. A future network fetch must add signature
  verification first, because a fetched list without it could be forged.
- Tests use a local CA/CRL generated at test time with `openssl`; the tests skip
  with a clear message when `openssl` is unavailable.
- Alternative short-lived client certificates with a reloadable trust map remain
  a future option.
- Reopening the decision requires: signature verification, an opt-in bounded
  client that never blocks a handshake, local fixtures for valid/forged/stale/
  unreachable responses, an explicit offline rule, and updated evidence. Do not
  add a fetch, an OCSP path or a documentation claim before those exist.

## 10. Issue breakdown for the board

Create one epic issue for this plan and child issues for M0–M8. Suggested labels:
`area:metadata`, `kind:epic|task`, `status:todo`, `priority:P0`, `needs:gate`,
plus `hotspot:main`/`hotspot:metadata` on the interface issues. The worked
example in `parallel-work-methodology.md` maps the dependencies and the
single-writer queue.
