# Server usability, storage and typemap roadmap

Status: M0/M1 delivered; bounded-memory CAS transfers delivered; SQLite transport metadata remains
Scope: ForceCraft server, client-facing behaviour, administration UI
Non-goal: reproducing or linking vendor code or its on-disk database format.
Compatibility target: `p4` wire protocol and command semantics only.

---

## 1. Non-negotiable workload characteristics

1. **High concurrency**
   - Hundreds to thousands of concurrent users.
   - Queries, syncs, submits, resolves, locks and spec reads can overlap.
   - The server must remain responsive under mixed read/write load and must not
     serialise every command behind one global lock.

2. **Very large binary assets**
   - Game/art projects routinely store assets in the hundreds of MiB to tens of
     GiB range.
   - Per-asset size support is a server requirement; disk capacity is an
     infrastructure concern, not a protocol excuse.
   - Transfers must stream; the server must not require a complete asset in RAM
     or in a single wire frame.

3. **Server-authoritative file types and locking**
   - File type (base type + modifiers) must be a server decision, with the
     typemap applied at add/open time.
   - `+l` exclusive checkout must be enforced across all clients, not merely
     recorded.
   - Locks must be durable, consistent after restart, and recoverable when a
     client disappears.

4. **Typemap usability**
   - The typemap is a server-wide policy. Editing it only through
     `p4 typemap -o/-i` is not acceptable for daily administration.
   - A dedicated in-app server typemap editor is required, while keeping the
     CLI form fully compatible.

---

## 2. Current implementation snapshot

### Storage
- One in-memory `State` guarded by `Arc<Mutex<State>>`.
- Full-state snapshot to `state.json`; previous generation in
  `state.json.prev`; MD5 sidecars; `fsync` + atomic rename; root `0700`,
  files `0600`.
- Revision bytes are embedded in the state snapshot (`Vec<u8>` inside JSON).
- A current-content mirror is written under `root/archive/<depot path>`.
- Graph repos use bare Git storage separately.
- No WAL, no transactions beyond whole-snapshot replacement, no per-record
  recovery, no functional indexes beyond in-memory `HashMap`s.

### Concurrency
- Every command takes the global state lock.
- One connection is handled at a time per protocol command; long transfers and
  submit validation can block unrelated administrative reads.
- Saves happen at connection end; a kill between release and save can lose the
  last command (observed during resolve testing).

### Large assets
- Wire frame limit: `MAX_FRAME_SIZE = 256 MiB` (`Server/src/protocol.rs`).
- Revision bodies live in the CAS blob store; metadata is in SQLite.
- Uploads use 4 MiB client chunks and server-owned resumable spools; downloads
  stream in 64 KiB frames but cannot resume because the reference push protocol
  has no range request. See [`transfer-resume.md`](transfer-resume.md).
- Revision bodies live in the CAS blob store; the remaining tens-of-GiB concern
  is metadata/concurrency scale rather than transfer framing.

### File types / locking
- Base type + modifiers are stored per revision/open and reported by
  `files`, `fstat`, `opened` and `filelog`.
- Typemap is stored server-side and applied on add through
  `typemap_lookup`; comments are preserved and ignored during matching.
- `+l` is now enforced on **add**, **edit/open/delete**, and **reopen -t**:
  opening sets an exclusive lock, a second client is refused with the
  reference-style message, and removing `+l` releases the automatic lock.
- `opened` marks `+l` files as `*exclusive*`; `fstat` exposes
  `ourLock`/`otherLock`.
- Remaining gaps: `+l` on move/integrate paths, lock takeover/recovery,
  replica semantics, and full type/modifier validation.
- Per-file Change Filetype already exists in the GUI and feeds `reopen -t`.

### Typemap
- `user-typemap -o/-i` and `dm-UpdateTypeMapSpec` are implemented.
- Matching supports `....ext`, `//depot/...`, `*`, comments and first-match
  order.
- Known divergence to verify: the reference may materialise a bare `text`
  typemap entry as `text+C` (storage-compressed) on add; ForceCraft currently
  stores `text` as-is.
- There is no admin UI, validation feedback, effective-type preview, or
  typemap audit history.

---

## 3. Storage v2 design

### 3.1 Metadata: embedded transactional database

Use SQLite in WAL mode (or an equivalent embedded transactional KV store)
behind a `StateStore` trait. Keep the current JSON backend as a migration and
diagnostic fallback.

Minimum tables:
- `clients`, `client_views`
- `files`, `revisions` (`depot`, `rev`, `action`, `change`, `time`, `type`,
  `content_id`)
- `changes`, `change_files`, `opened`, `have`
- `labels`, `label_revs`, `jobs`, `fixes`, `branches`, `streams`, `depots`
- `groups`, `users`, `protections`, `triggers`, `config`, `counters`,
  `properties`
- `resolves` (`client`, `depot`, `source`, `revs`, `resolved`, `accepted`)
- `locks` (`client`, `user`, `depot`, `open_action`, `acquired`, `type`)

Indexes: `(client, depot)`, `(depot, rev)`, `(change)`, `(client, change)`,
`(depot)` for path search, `(job, change)`, `(resolved, client)`.

### 3.2 Content: content-addressed blob store

- `blobs/<aa>/<bb>/<sha256>`; atomic temp-file write + rename.
- `revisions.content_id` references the blob; `digest` remains the
  p4-visible MD5.
- Deduplicate identical content automatically; optional zstd/gzip per blob
  with a stored-compression flag.
- Stream upload from `client-WriteFile` chunks directly to a temp file while
  hashing; never accumulate a full asset in memory.
- 64-bit sizes and quotas; disk-full and interrupted-transfer recovery.

### 3.3 Transactions and durability

- One transaction per command; commit before releasing the client.
- Submit: resolve/lock/change validation + revision creation + `have` update in
  one transaction.
- Revert/unload/delete/cleanup in one transaction.
- `checkpoint` = SQLite backup/VACUUM INTO + blob manifest; journaling is the
  database's WAL, not a custom whole-state snapshot.
- Root lock file prevents two server processes on one root.

### 3.4 Migration path

1. Add `StateStore` abstraction and keep the JSON backend.
2. Implement SQLite schema + blob store.
3. Import `state.json`: write blobs by digest, populate rows, verify checksums.
4. Run both backends in a shadow verification mode for one release.
5. Switch default; retain JSON export/backup.

---

## 4. Concurrency design

- Thread-per-connection (or bounded worker pool) rather than one global state
  mutex.
- Read snapshots for queries; short write transactions for mutations.
- Per-client and per-depot queues where ordering matters (submit, resolve,
  lock, move).
- Lock acquisition is a database operation with a unique constraint on active
  exclusive locks.
- Background jobs for checkpoints, blob garbage collection, archive verify.
- Metrics: active sessions, command latency, queue depth, transfer throughput,
  lock contention, WAL size, blob GC backlog.

Targets:
- [x] 1,000 simultaneous connections validated with `fccload` +
      `scripts/session-storm.sh` (990 peak server threads, 42–44 MiB RSS, zero
      errors, p99 < 0.4 ms). Mixed read/write at that scale is still open.
- p95 metadata command latency under 250 ms at target load.
- Submit throughput scaling with CPU cores and disk, not with repository size.
- 10 GiB asset transfer with bounded per-transfer memory (e.g. ≤64 MiB).
- Snapshot/checkpoint time independent of total depot bytes.

---

## 5. Locking model

### 5.1 Required semantics
- `+l` on a file means exclusive checkout:
  - one client may open it for edit/delete;
  - other clients are refused, with owner/client attribution;
  - the lock belongs to the server, not the workspace or client cache.
- Explicit `p4 lock`/`unlock` remains available for non-`+l` files.
- Submit, revert, client deletion, and unload release locks.
- Server restart preserves active locks.
- Stale/orphan locks from a deleted/recreated client must be recoverable by an
  administrator with an auditable action.

### 5.2 Implementation
- `locks` table with unique active lock per depot.
- Lock row: depot, client, user, open action, acquired, last seen, type.
- Open/edit/delete/reopen/move/integrate consult the lock table inside the same
  transaction that creates the open record.
- Replica/multi-server: locks are owned by the commit server; replicas must
  route lock/open decisions upstream rather than deciding locally.
- No time-based lease expiry by default (reference locks persist); leases only
  for orphan detection and admin recovery.

---

## 6. Typemap administration UI

### 6.1 Placement
- `Tools → Administration → File Types (Typemap)…`
- Super/admin only; read-only view for other users.
- Separate from the per-file `Change Filetype…` dialog, with a link from that
  dialog to “Edit server typemap…”.

### 6.2 Layout
- Ordered table: **File type**, **Path pattern**, **Effective example**,
  **Enabled**.
- Move Up/Down, Add row, Remove, Duplicate detection.
- Comment rows preserved; “Add comment” inserts a `#` row.
- Validation:
  - known base types (`text`, `binary`, `symlink`, `apple`, `resource`,
    `unicode`, …);
  - valid modifiers (`+l`, `+S`, `+C`, `+w`, `+x`, `+k`, `+ko`, `+m`, `+D`,
    `+E`, …);
  - pattern syntax (`//depot/...`, `....ext`, `*`, `%%` rules as supported);
  - duplicate/conflicting patterns and empty filetype/pattern;
  - unsupported combinations explained inline.
- **Test a path**: enter a depot path and show the effective type and which
  row matched, using the same first-match engine as the server.
- Import/Export the `TypeMap:` form; save via the existing server command;
  reload without restarting the server.
- Show a diff/preview of pending changes and require confirmation.
- Optional audit: who changed which row, when, previous value; rollback.

### 6.3 Server API
- Keep `p4 typemap -o/-i` byte-compatible.
- Add a validation/check endpoint (or client-side mirror plus authoritative
  server validation on save) so the UI can report exact row errors.
- Return the stored table plus parse diagnostics; never silently drop bad rows.
- Enforce admin/super on write; read permission policy documented.

### 6.4 Interaction with per-file types
- Typemap applies at add/open for unmapped files.
- Existing files keep their recorded type unless reopened or changed.
- `Change Filetype…` updates the open record via `reopen -t`, with lock
  consequences for `+l`.
- Both surfaces should display the same effective type and lock state.

---

## 7. Milestones

### M0 — Immediate (partly done)
- [x] `+l` enforced on add/edit/delete/reopen; `*exclusive*` reporting.
- [x] Typemap comments preserved; lookup ignores comments.
- [x] `+l` on move/integrate/merge.
- [x] Client delete/unload refuses open workspaces; forced delete clears opens/have/resolves and releases locks. Administrative lock takeover is deliberately not implemented (reference `unlock -f` does not transfer exclusive locks across clients).
- [x] Typemap validation tests against reference field semantics.
- [x] Read-only typemap viewer + “test path” (GUI editor, validation, preview and round-trip save).

### M1 — Typemap UI
- [x] Full editor, validation, preview, import/export.
- [x] Bounded audit history of accepted typemap changes (`admin typemaphistory`, `-n N`), persisted across restarts.
- [x] Server validation on `user-typemap -i` with line-number diagnostics; previous table preserved on failure.
- [x] Acceptance: edit rows, test paths, save, reload; GUI save round-trip and
      effective types verified.

### M2 — Storage v2
- [x] Read-only commands no longer rewrite the full state snapshot.
- [x] Normalized SQLite schema + offline export/import/verify/benchmark tool (`scripts/metadata-sqlite.py`).
- [x] SQLite WAL cutover for file/revision metadata with dirty-row writes.
- [x] Normalize `changes` and `opened` into dirty-tracked SQLite tables.
- [x] Normalize `have`/`have_rev` into dirty-tracked SQLite rows.
- [x] Normalize spec/admin maps/sets into a generic dirty-tracked `specs` table.
- [x] `admin verifymeta` round-trip check and strict fail-closed startup mode.
- [x] CAS blob store for revisions/shelves/archives; streaming transfers remain.
- [x] Blob garbage collection (reference-aware, grace period) and checkpoint `blobs.manifest`.
- [x] Migration from legacy `state.json`, `admin verifymeta` round-trip check and strict fail-closed startup.
- [x] Submit and shelve persist synchronously before the success message; SIGKILL/restart verification passes.
- [x] `send_release` flushes dirty state synchronously before releasing a mutating command; handlers still holding the lock defer to the coalescing writer.
- [x] Coalescing persistence writer saves within ~20 ms of each mutating command; final connection-end save remains.
- [x] Checkpoint/backup bundles include `metadata.db`, CAS blobs and manifests.

### M3 — Concurrency and large assets
- [x] `Arc<RwLock<State>>` with shared read guards for query paths and exclusive write guards for mutations.
- [x] Bounded 1 MiB connection stacks; 4 concurrent 50 MiB uploads/downloads at ~10 MiB RSS.
- [x] SQLite WAL validation: 4 concurrent submits + 60 parallel reads + 4 syncs, no busy errors, ~12 MiB RSS.
- [x] Archive mirror hardlinks immutable blobs instead of copying multi-GiB bodies under the state lock.
- [x] Spooled blobs are finalized/published before the state write lock, keeping bulk I/O out of the critical section.
- [ ] Further concurrency work: benchmarks are currently client-process-bound, so striped/row locks are deferred until a persistent-session harness shows server saturation.
- [x] Inbound transfer chunks append correctly; 300 MiB sync/print verified.
- [x] Chunked outbound sync/print (64 KiB frames) with `fileSize`; 300 MiB verified after restart.
- [x] Spooled uploads and lazy blob hydration/streaming; 300 MiB transfers at ~9 MiB RSS.
- [x] Practical >4 GiB test: 4.5 GiB submit/sync/print at ~9 MiB RSS.
- [x] Per-file maximum size plus per-user and per-depot 64-bit byte quotas,
      enforced before submit/commit mutation and on shelve (file size only).
      See [`server-quotas.md`](server-quotas.md).
- [x] Resumable transfers for uploads (submit/shelve), with whole-file digest
      and size guards, 4 MiB chunks, and 24-hour stale-part pruning. Downloads
      still restart from zero because the reference push protocol has no range
      request. See [`transfer-resume.md`](transfer-resume.md).
- [x] Repeatable load harness (`scripts/load-server.py`) and published benchmarks (read/submit/sync, RSS, CPU).
- [x] Read paths clone metadata only and bodies over 64 KiB stay lazy in CAS; full profile peak RSS 64.5 MiB.
- [x] Metadata-scale fixes: dirty-only save scans, on-demand blob manifest, targeted read clones and a zero-quota fast path; 1M-file submit 2.1 s -> 6 ms.
- [x] Server `TCP_NODELAY` removes a ~40 ms per-command delayed-ACK penalty for `fcc`.
- [x] Read-only replica mode (`FORCECRAFT_REPLICA=1`): reads only, writes/locks rejected, no local open/lock records; broker routes write commands to the commit server. See [`server-replication.md`](server-replication.md).
- [ ] Transparent in-server replication/lock forwarding (blocked on a replication transport; not implemented).

---

### Security hardening

- [x] Remote connections cannot read or write client workspace paths.
      Server-side workspace I/O requires loopback **and**
      `FORCECRAFT_ALLOW_LOCAL_WORKSPACE_IO=1`; a broker/reverse proxy on
      localhost does not count as local. Initial-password bootstrap is likewise
      opt-in. See [`server-security.md`](server-security.md).
- [x] Remote integrate/merge force an explicit resolve; remote `revert -a`
      keeps files open.
- [x] Remote accept-source resolve callback (fcc/GUI downloads the source revision and writes it client-side).
- [x] Remote safe resolve callback: the client proves its workspace matches the
      base, or the record stays unresolved with the documented refusal.
- [x] Optional mutual TLS with a client-certificate fingerprint→user map (fcc/GUI client certs supported).
- [x] Local per-command JSON audit log (`FORCECRAFT_AUDIT_LOG`); external shipping is a collector concern.

### Remaining after the hardening passes

- [x] Proxy/broker connection caps (4,096 default) and a 64 MiB cache-object
      ceiling; TLS key permission warnings.
- [x] Mixed read/write 1,000-session storm (half reads, half `user-add`):
      0 errors, p99 254 ms, 56 MiB.
- [x] Mutual TLS with certificate→user mapping and a local JSON audit log.
- [x] Remote accept-source resolve callback for fcc/GUI.
- [x] Synchronous save-before-release for mutating commands (non-blocking
      fallback only when a handler still holds the lock).
- [x] Backup DB-reference verification with a Python fallback when `sqlite3` is
      absent; legacy unattributed opens normalized on load.
- [ ] Language/charset localisation, OS file-association packaging, internal
      file-on-file drag, full light/system theming, DVCS and external
      search/review/admin/update services. These are parked product scope, not
      correctness gaps.
- [ ] Transparent in-server replication/lock forwarding (blocked on a journal
      transport).
- [ ] Further striped/row locking only if a persistent-session harness shows
      server saturation; current benchmarks are client-process-bound.
- [ ] Lazy-only body store / LRU: bodies up to 64 KiB are still hydrated at
      startup, so a repository with millions of small files can consume
      gigabytes; the 1M empty-body test used 565 MiB of metadata alone.
- [ ] Per-IP connection caps (the core/proxy/broker limits are global) and
      audit-log rotation/shipping.

## 8. Acceptance and performance evidence

- Concurrency: repeatable harness with N readers/writers/submitters; publish
  p50/p95/p99, error rate, queue depth.
- Large asset: 1 GiB, 10 GiB, and interrupted/resumed transfers; memory ceiling
  and checksum verification.
- Typemap: fixture table with comments, duplicate/conflicting rows, `....ext`,
  `...`, modifiers; compare effective types against the reference client/server.
- Locking: two-client exclusive tests for add/edit/delete/reopen/move/integrate,
  restart persistence, orphan recovery, admin takeover audit.
- Durability: kill -9 during submit/checkpoint; verify last committed command
  survives and no partial revision/lock remains.

---

## 9. Open questions

- Exact reference typemap canonicalisation (`text` becoming `text+C` in one
  observation) and when storage modifiers are added.
- Case-insensitive typemap matching rules on case-insensitive servers.
- Lock semantics for `move`/`integrate` when source and target have different
  types.
- Whether multi-server deployments need lock leases or commit-server forwarding
  only.
- Blob compression policy by type and per-depot quota defaults.
