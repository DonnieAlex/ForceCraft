# Server usability, storage and typemap roadmap

Status: M0–M8 delivered. SQLite/WAL/CAS, streaming listings, strict-WAL
durability, replication and the scoped security work are delivered.
Last updated 2026-12-10.
Scope: ForceCraft server, client-facing behaviour, administration UI
Non-goal: reproducing or linking vendor code or its on-disk database format.
Compatibility target: `p4` wire protocol and command semantics only.

## Status as of 2026-12-08

Delivered:

- Metadata scale M0–M8: normalized SQLite `metadata.db` in WAL mode, dirty-row
  writes, group commit and the coalescing writer, CAS blobs, migration and
  `admin verifymeta`, store-backed read/write paths, a bounded cache and
  streaming listings with early `-m`. The 1M and 10M runs, the mixed
  300-session load and the 64-client profile are recorded (EV-010 124,
  133–135), and the client/server parity suite is green in both metadata modes
  (EV-010 760–761).
- Store-backed read and write paths beyond M7: wildcard, bare-basename and
  `//...` listings use an ordered store scan without cloning the whole map
  (#452); `print`, `grep` and `sizes` decode one head record at a time (#453);
  and the first add/submit/shelve primes only the depots the command can touch
  (#454). At 1,000,001 rows the measured peaks fall from roughly 1.3–2.1 GiB to
  8–11 MiB; see [`load-benchmarks.md`](load-benchmarks.md).
- Revision-suffix sync: `user-sync path#N`, `path#head` and `path#have` select
  the requested revision, hydrate a lazy history on demand and fail explicitly
  when the revision is absent (#457). Change, date, label and range selectors
  are still unsupported.
- Operational compatibility: the server accepts the documented startup options
  and checkpoint/journal modes, rejecting unknown arguments before binding
  (#506); filetype keywords, mode bits, auto-detection, aliases and retention
  are implemented (#507); case-insensitive mode, with collision refusal and
  restart persistence, is available (#511); and the administrative/observability
  surface covers journals/logs, database checks, lockstats, storage reads,
  identity renames, jobspec, log control and LDAP listing, with explicit
  refusals where the storage or HA model cannot support an operation (#510).
- Forwarding hardening: signed per-replica counters persisted on both sides
  (#516) and a bounded in-flight cap (#518) protect the metadata/lock relay.
- Durability: `FORCECRAFT_STRICT_WAL=1` commits each mutating command before
  its release and surfaces commit failure (EV-010 608–609); submit and shelve
  persist before the success message.
- Large assets and quotas: 64 KiB streaming frames, spooled/resumable uploads,
  lazy CAS hydration, archive hardlinks, and per-file, per-user and per-depot
  quotas. See [`transfer-resume.md`](transfer-resume.md) and
  [`server-quotas.md`](server-quotas.md).
- Replication, 4/4 scoped items plus bounded forwarding: read-only replica mode,
  signed replay-window and idempotent snapshots, replica blob pull/push,
  multi-GiB replica transfers, an authenticated in-server relay for a small
  metadata write/lock subset, and bounded single-file depot-content forwarding.
  A signed ordered journal follows those compact commits on an explicit
  follower; multi-frame journaling, failover and lock transfer remain out of
  scope. See [`server-replication.md`](server-replication.md) and EV-010
  1377–1386.
- Security/auth/TLS, 27/27 scoped items: LDAP simple bind, TOTP MFA, audit
  shipping over TLS, quota edge cases, client-certificate map reload and
  revocation, SIGTERM drain, login-backoff/admission diagnostics, mutual TLS
  and the earlier ownership/path/frame/protection hardening. See
  [`server-security.md`](server-security.md), [`server-ldap.md`](server-ldap.md),
  [`server-mfa.md`](server-mfa.md) and
  [`decisions/0001-crl-ocsp.md`](decisions/0001-crl-ocsp.md).

Remaining: journaling the ordinary multi-frame write family and automatic
failover or lock transfer (the bounded metadata/lock relay, single-file content
forwarding and the signed compact-commit journal are implemented, #594
`[PENDING]` until gated); the store+lazy read-path CPU and
peak-RSS regression recorded in the 2026-12-08 baseline; `fstat` match-set
materialization for wildcard and bare-basename inputs; hosted search/review and
OS association packaging in the GUI; Windows live service smoke (#235). The
persistent-session evaluation kept the current `RwLock` (no striped rewrite);
case-insensitive mode folds ASCII only: non-ASCII code points keep their exact
values, and the GUI preview uses the same boundary (#576). macOS is
unsupported (decision 0007).
The scoped deliveries above are not a claim of complete product parity.

The storage-v2 design and milestone checklists in §3–§7 are retained as the
plan of record; §2 records the current implementation and marks the pre-store
snapshot as historical.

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

## 2. Current implementation snapshot (2026-12-07)

### Metadata
- SQLite `metadata.db` in WAL mode holds normalized files/revisions, changes,
  change files, opened, have, labels/jobs/streams/depots and a generic specs
  table; `State` retains specs/scalars/configuration and a bounded cache.
- Mutations write through dirty-row tracking; a coalescing writer commits
  shortly after each mutating command, and submit/shelve persist before the
  success message. `admin verifymeta` checks the SQLite/JSON round-trip, and
  `FORCECRAFT_METADATA_STRICT` fails closed on a corrupt or stale store.
- Legacy `state.json` is importable and migratable; backup/restore bundles
  carry `metadata.db`, the CAS blobs and manifests.
- Full listings stream compact rows from an indexed query, apply `-m` during
  iteration and avoid cloning whole records; the 1M/10M runs are recorded in
  EV-010 124 and 134.

### Content and large assets
- Revision, shelf and archive bodies live in the CAS store
  `blobs/<aa>/<bb>/<sha256>`; metadata stores the content id and the
  p4-visible MD5.
- Uploads spool to resumable parts in 4 MiB chunks; downloads stream 64 KiB
  frames. Bodies above 64 KiB stay lazy; archive mirroring hardlinks immutable
  blobs. A 4.5 GiB submit/sync/print was verified at ~9 MiB server RSS.
- Wire frames remain capped at 256 MiB; per-file, per-user and per-depot
  64-bit quotas are enforced before mutation. Downloads restart from zero
  because the reference push protocol has no range request; see
  [`transfer-resume.md`](transfer-resume.md).
- A text body above the materialisation ceiling is not expanded into stdout.
  Printing a 1.6 GB text revision refuses with
  `//depot/data/fewbig/fewbig-0001.txt#1 is too large to print as text (1600000000 bytes); sync it or print a binary revision.`
  The headerless file-output path streams the same body with its exact size
  and digest; sync is the other supported transfer. Both boundaries are pinned
  in EV-010 1543–1548.
- `noallwrite` leaves submitted plain-text workspace bodies read-only. A local
  append is refused by the filesystem with `Permission denied`; checkout
  (`edit`) makes the file writable before the change. The download frame sends
  `perms=ro` for plain text and `perms=rw` for a `+w` type (EV-010 1543–1548).

### Shelving
- Private shelves remain owner-only. A ForceCraft extension,
  `shelve -c CHANGE -g` (or `--global`), marks an existing shelf global. The
  server then lists and unshelves it for other users who may read every
  shelved file; replacing or deleting it still requires the owner or a super
  user. The flag is stored in the change record, defaults to private for older
  records and survives the SQLite/metadata round-trip. The reference
  client/server does not expose this operation, so no cross-client parity is
  claimed.

### Concurrency and durability
- `Arc<RwLock<State>>` with shared read guards and exclusive write guards;
  guards are dropped before large I/O. 1,000 simultaneous connections (990
  threads, 42–44 MiB RSS, zero errors, p99 < 0.4 ms) and a mixed half-read /
  half-`user-add` 1,000-session storm (0 errors, p99 254 ms, 56 MiB) passed.
- `FORCECRAFT_STRICT_WAL=1` commits each mutating command on the connection
  thread before release and fails the command on a commit error; SIGKILL
  immediately after a submit ACK preserved the revision (EV-010 608–609).
  The default path uses the coalescing writer and a final connection-end save.

### Replication and security
- Read-only replica mode rejects writes and lock decisions before any handler
  and serves reads; replica pull/push verifies signed snapshots, a replay
  window, idempotency and CAS blob transport. One bounded in-server relay
  forwards locks, property writes and changelist deletes over that signed
  channel and relays the commit server's reply; a compact single-file content
  write is committed on the server that owns the depot. A signed ordered
  journal now lets an explicit follower apply those commits in sequence with a
  durable cursor and a rollback on save failure. Promoting a follower, taking
  over locks or registering a multi-server topology is not implemented.
  See [`server-replication.md`](server-replication.md).
- The scoped security/auth/TLS backlog is 27/27 delivered: LDAP simple bind,
  TOTP MFA, audit shipping over TLS, quota edge cases, client-certificate map
  reload and revocation, SIGTERM drain, backoff/admission diagnostics and the
  earlier ownership/path/frame/protection hardening. See
  [`server-security.md`](server-security.md), [`server-ldap.md`](server-ldap.md),
  [`server-mfa.md`](server-mfa.md) and
  [`server-quotas.md`](server-quotas.md).

### File types / locking and typemap
- Base type + modifiers are stored per revision/open and reported by `files`,
  `fstat`, `opened` and `filelog`; the server-side typemap is applied on add
  through `typemap_lookup`. A matched row is stored verbatim but applied with
  the reference's storage canonicalisation: text-storage bases gain `+C`
  unless the row selects another storage form, and `+C` on a binary-storage
  base is dropped. See §6.5 and EV-010 869–878.
- `+l` is enforced on **add**, **edit/open/delete**, **reopen -t**, **move**
  and **integrate**: opening sets an exclusive lock, a second client is
  refused with the reference-style message, and a `-t` request cannot drop
  `+l` while the head carries it. Submit preserves the head marker even if a
  stale open record has a plain type; the lock is released by the normal
  submit/revert/client-deletion/unload lifecycle.
- `opened` marks `+l` files as `*exclusive*`; `fstat` exposes
  `ourLock`/`otherLock`.
- `user-typemap -o/-i` and `dm-UpdateTypeMapSpec` implement the typemap,
  including comments, first-match order, line-number validation and a bounded
  audit history (`admin typemaphistory`). The GUI ships a full editor,
  validation, effective-type preview and import/export.
- An open for edit/delete is refused before any record is written when the
  path has no depot revision, no pending open or synced record and no
  workspace file visible to an opted-in local server. Remote clients keep
  their workspace opaque; their have record stands for the synced copy
  (EV-010 1497–1502).
- Remaining gaps: takeover of a live lock (orphaned-lock recovery is delivered
  and audited), replica lock semantics and full type/modifier validation. The
  journal follow path transfers submitted changes only, never opens or locks;
  a local open on a journaled path blocks its record (#594). The
  typemap `text` vs `text+C` canonicalisation and the case-matching rule are
  resolved in §6.5. Per-file Change Filetype exists in the GUI and feeds
  `reopen -t`.

### Historical pre-store snapshot (superseded; retained for context)

Until the M2–M3 cutover, the server kept one in-memory `State` guarded by
`Arc<Mutex<State>>`, snapshotted the full state to `state.json` (with
`state.json.prev` and MD5 sidecars), embedded revision bytes as `Vec<u8>` in
that JSON and wrote a current-content mirror under `root/archive/`. There was
no WAL, no per-record recovery and no functional index beyond in-memory
`HashMap`s; every command took the global lock, and a kill between release and
save could lose the last command. That description is historical, not the
current store.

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
- Deduplicate identical content automatically. The optional zstd/gzip
  compression idea in the original design note was never implemented; every
  blob is a whole, uncompressed body and a literal `+C` request is refused
  (§6.6).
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
- A move touches both paths: another client's exclusive lock on the source or
  the destination refuses the move before either open record changes.
- Integrate/copy and merge refuse a destination held by another client. An
  existing destination keeps its own type; a new destination inherits the
  source type, so `+l` is decided by the path being opened.
- Explicit `p4 lock`/`unlock` remains available for non-`+l` files.
- Submit, revert, client deletion, and unload release locks.
- Server restart preserves active locks.
- Stale/orphan locks from a deleted/recreated client must be recoverable by an
  administrator with an auditable action.

### 5.2 Implementation
- The active lock is the server-side `opened` row, keyed by the client-local
  path. It carries depot, client, open action, change, `locked` and file type,
  so no separate lock table or lock-record schema change is needed.
- Add, edit/open/delete, reopen, move/move-add, integrate/copy and merge consult
  that row before inserting the open. A move checks the source and destination;
  integrate/copy and merge check the destination and use the destination type
  (falling back to the source type for a new target).
- Administrative recovery is the explicit form
  `unlock -f -r <reason> <depot-or-client-path>`. It is super-user only, accepts
  a reason of 1–512 characters, and acts only on a lock record that meets the
  documented orphan criterion: the record names no client, or names a client
  that is absent from the active client map (an unloaded client's archived spec
  may still supply owner attribution). A lock owned by a live client is
  refused, even with `-f`; workspace connectivity is not an orphan criterion.
- A successful recovery removes the orphaned open row (and therefore its lock)
  and writes a `lock-recovery` JSON audit line to the configured local audit
  path. The line names the acting admin and client, previous user and client,
  depot path, reason, and `state-changed` result. Ordinary `unlock` and
  `unlock -f` without `-r` keep their previous ownership semantics.
- Replica/multi-server: locks are owned by the commit server; replicas must
  route lock/open decisions upstream rather than deciding locally. The bounded
  relay forwards only the documented metadata subset; everything else stays on
  the broker or the commit server.
- No time-based lease expiry by default (reference locks persist); leases only
  for orphan detection and admin recovery. The earlier M0 note that takeover
  was not implemented is superseded by the explicit recovery path above.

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
    `+E`, …), with a literal `+C`/`+D` request refused before mutation and
    the typemap's `+C` row marker kept only for display (§6.6);
  - pattern syntax (`//depot/...`, `//<depot>/path/....ext`, `....ext`, `*`, `%%`
    rules as supported); a scoped extension row applies under its own depot
    path, while an unscoped `....ext` row applies to every depot;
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

### 6.5 Observed canonicalisation and case handling

Verified against the reference server on 2026-12-08 (EV-010 869–878):

- `typemap -o` returns the stored rows verbatim. A bare `text` row stays
  `text`; the `+C` appears only in the type applied by `add` and reported by
  `opened`, `files` and `fstat`.
- Text-storage bases (`text`, `unicode`, `utf8`, `utf16`, `symlink`) are
  applied with `+C` when the row selects no other storage modifier. A `+D`
  delta row is reported without `+D` and does not gain `+C`; `+F` and `+X`
  are reported and suppress `+C`. A `+C` on a binary-storage base (`binary`,
  `apple`, `resource`) is dropped, while the remaining modifiers are kept.
  An explicit `add -t` keeps the requested type unchanged.
- On a case-sensitive server (`Case Handling: sensitive`) typemap patterns
  and depot paths match case-exactly: `....aaa` matches `file.aaa` but not
  `file.AAA`. On a reference server started with `-C1`
  (`Case Handling: insensitive`) the same fixture matches both spellings and
  `opened` reports the mapped type in canonical form (`text+CSw`,
  `unicode+C`, `binary+l`, …).
- ForceCraft reports `Case Handling: sensitive` by default and matches depot
  paths, typemap patterns and specification names exactly, so it keeps the
  exact-case behavior documented above. Starting the server with `-C1`, or
  setting `FORCECRAFT_CASE_HANDLING=insensitive`, selects an opt-in
  case-insensitive mode that reports `Case Handling: insensitive`; stored
  spellings are never rewritten. The selected mode is saved with the server
  state, so a restart without the option keeps it. `FORCECRAFT_CASE_INSENSITIVE`
  is accepted as an alias for the same switch.
- In the case-insensitive mode a new path or specification that differs only
  by case from an existing one is refused on add, move, branch, label, depot
  and stream save instead of merging or shadowing the stored entry. A
  case-only rename of the same path is the one allowed exception. Typemap rows
  whose patterns differ only by case are also refused on save. Job, repo and
  server specifications follow the same refusal rule.
- Every start with the mode enabled prints an inventory of case-only variants
  already present in depot paths, typemap patterns and specification names. A
  command that names one of those groups without spelling a listed name
  exactly is refused; the server does not choose a variant on the caller's
  behalf. The inventory is also emitted when the mode was persisted by an
  earlier start. Exact stored spellings keep their usual behavior.
- Deliberate exact-name exceptions remain in the authentication and
  protection namespaces: user and group identities, provisioned-account
  markers, passwords, tickets, MFA records and client-certificate mappings.
  They name credentials or admission rules rather than depot content or a
  specification, so the case rule does not fold them. Typemap patterns appear
  in the enable-time inventory but are not command operands, so they are not
  part of the per-command refusal.
- The per-command ambiguity preflight answers from a cached folded-name index
  instead of scanning every stored map. Each namespace keeps its own folded
  buckets, so exact spellings win, differently-cased names without an exact
  spelling are refused, and an exact name in one namespace cannot clear an
  ambiguity in another. The index is invalidated when a state write guard is
  released. In a 1M-row fixture the warm preflight median was 578 ns against a
  28.5 ms linear scan; the first preflight after a change still pays the full
  build (1.10 s in that fixture). See EV-010 1317–1326.
- Case folding is deliberately ASCII-only. `A-Z` folds; every non-ASCII code
  point keeps its exact value, so names that differ only outside ASCII remain
  distinct in lookups, inventories, typemap matching and the GUI preview.
  Locale tables and Unicode case folding are out of scope: they would make the
  stored spelling depend on locale and diverge between the server and the GUI.
- The GUI "test a path" preview reads `Case Handling` from the last server info
  reply. It folds ASCII when the server reports `insensitive`, compares exactly
  when it reports `sensitive`, and states explicitly that it is using exact
  case when no reply is available (offline or before refresh). The server stays
  authoritative; the preview does not choose a stored variant.
- A scoped extension row such as `text+l //proj/dev/....txt` matches files
  under `//proj/dev/...`, including nested directories, and never a file in a
  different depot. Exact rows still win by their line order, unscoped
  `....ext` rows keep applying everywhere, and the stored spelling and the
  `+C` display canonicalisation are unchanged (EV-010 1509–1514).
- ForceCraft additionally accepts `utf16be`, `utf16le`, `utf32`, `utf32be`
  and `utf32le` rows. The reference rejected those in the fixture, so they are
  not reference-verified and are not treated as text storage for `+C`; only
  the five confirmed bases above receive it. A later reference pass can either
  confirm or narrow the accepted set.

### 6.6 Storage-modifier decision (EV-010 1277–1286, 1533–1542)

Revision, shelf and archive bodies are stored as one whole blob per distinct
body under `blobs/<aa>/<bb>/<sha256>`. Identical bodies share that blob; the
p4-visible MD5 and byte size describe the uncompressed content. The store has
no compression codec, delta chain or archive trigger, so only storage forms it
can actually provide are accepted.

| Token | Decision | Testable effect |
|---|---|---|
| `+F` | accepted | keeps the token; the body is a full CAS blob at its exact byte size |
| `+S`, `+S1`–`+S3` | accepted | keeps the exact token on the submitted head and in `fstat`; a successful submit prunes older revision rows to the configured count while `head_rev` stays monotonic |
| `+C` | refused when written literally in `-t` or `reopen -t`; kept only as the server-assigned compatibility display marker of §6.5 and in the historical `ctext`/`cxtext` aliases | no compression; the body is still a full blob |
| `+D` | refused in client types and typemap rows | no delta encoding; no new file type carries `+D` |
| `+X`, `+E` | refused | the server runs no archive trigger |
| other letters, `+S0`, `+S4` and above | refused | explicit validation reason, no mutation |

A successful submit carries the retention token onto the head even when the
open type omitted it, then prunes only rows older than the configured window.
The head revision and any older row named by a pending resolve stay in place;
pruning waits while another client's open or a shelved file still names the
path. Pruning removes metadata rows only, never a blob: bodies remain whole CAS
objects, and blob collection keeps ids listed in checkpoint and backup
manifests, so a snapshot taken before pruning can still restore its history
(EV-010 1503–1508).

A literal storage request fails before an open or spec write with
`+C is refused: compressed storage is not implemented by this content-addressed store`
or `+D is refused: delta storage is not implemented by this content-addressed store`.
The typemap is the one compatibility exception: `typemap -o` echoes the row
text verbatim and the canonical applied type can carry the `+C` label so the
verified display and parity behavior in §6.5 is unchanged. That label never
changes physical storage, and it cannot be requested directly with `-t`.
Historical aliases keep their compatibility spelling for the same reason.
The exact refusal reasons are pinned by focused tests (EV-010 1533–1538):
`+D is refused: delta storage is not implemented by this content-addressed store`,
`+C is refused: compressed storage is not implemented by this content-addressed store`,
`storage modifier '+X' needs an archive trigger, which this server does not run`
(and the same sentence for `+E`), `retention '+S4' is outside the supported
range 1-3`, and `unknown base filetype 'bogus'`. A type-map row prefixes the
reason with its line number. None of these paths mutates state. A `binary+C`
type-map row is the narrow exception: it is saved and echoed verbatim and its
applied type drops the marker to plain `binary`, while a literal `-t binary+C`
is still refused (EV-010 1539–1542).

`+l` exclusive opens, `+k`/`+ko` keyword expansion and the client `+x`/`+w`/`+m`
handling are unaffected by this decision. Type validation, blob accounting and
the client help wording are covered by EV-010 1277–1286; `fcc help filetypes`
lists `+C` and `+D` as refused and describes the full-blob store.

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
- [x] CAS blob store for revisions/shelves/archives; streaming transfers
      delivered.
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
- [x] Bounded in-server forwarding for locks, property writes and changelist deletes over the signed replication channel, with a commit-server user allowlist and fail-closed transport errors (#464, EV-010 879–888).
- [x] Bounded single-file depot-content forwarding with signed digest/size verification and save rollback.
- [x] Signed ordered journal following for those commits: digest chain, durable cursor, two-server follow test and deterministic rollback (#594, EV-010 1377–1386; `[PENDING]` until gated).
- [ ] Multi-frame write forwarding, automatic failover, lock transfer and topology registration (no workspace exchange or conflict model; recorded non-goals in #594).

### M8 — acceptance status (2026-12-07)

M8 is delivered. The 1M and 10M store+lazy runs, the mixed 300-session load and
the 64-client full profile are recorded (EV-010
[124](gui-parity/evidence/EV-010/124-m7-1m.txt),
[133](gui-parity/evidence/EV-010/133-mixed-300-load.txt),
[134](gui-parity/evidence/EV-010/134-m8-10m.txt) and
[135](gui-parity/evidence/EV-010/135-64-client-load.txt)); restart,
backup/restore, quota and SIGKILL durability checks have evidence. The
client/server parity suite was rerun after the store/lazy changes on issue
#450: client 69/69 and server 81/81 with the flags off, and the same 69/69 and
81/81 with `FORCECRAFT_METADATA_STORE=1` and
`FORCECRAFT_METADATA_LAZY_REVISIONS=1` (EV-010
[760](gui-parity/evidence/EV-010/760-m8-parity-default.txt) and
[761](gui-parity/evidence/EV-010/761-m8-parity-store-lazy.txt)). Store+lazy
remains opt-in; the default path keeps the whole-map snapshot.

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

### Status after the hardening passes (2026-12-07)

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
- [x] Theming: Light/Dark/system, the view/dialog/diff/TLV palettes, icon
      scaling, application/content/log font pickers and the detail-tab
      item-count toggle are delivered and live-verified (#458, P2-7).
- [x] Native read-only administration panel (P2-6); writes stay CLI-only.
- [x] Update-check/analytics policy surface with disabled controls and visible
      reasons (P2-10); a live update service and analytics are out of scope
      under decision 0002, and MOTD is delivered under decision 0011.
- [ ] Language/charset localisation (the language picker and per-connection
      charset remain explicit limits under decision 0009), internal
      file-on-file drag, DVCS clone/fetch/push, hosted search/review and
      external update services. These are parked product scope, not
      correctness gaps.
- [x] M8 parity rerun: 1M/10M runs and load profiles are recorded, and the
      client/server matrices are green in both metadata modes (#450, EV-010
      760–761).
- [x] Bounded depot-content forwarding through the in-server relay and signed
      journal following of those commits (EV-010 1377–1386).
- [ ] Multi-frame write forwarding through the in-server relay, failover, lock
      transfer and topology registration (recorded non-goals in #594).
- [ ] Further striped/row locking only if a persistent-session harness shows
      server saturation; current benchmarks are client-process-bound.
- [x] Lazy bodies and a bounded LRU: revision, shelf and archive bodies are
      read through the CAS store on demand, and the cache is bounded at 64 MiB
      / 100,000 entries / 1 MiB per entry. The 1M small-body run added
      1,024,000,000 body bytes with no startup RSS growth (#451, EV-010 778).
      The whole-map metadata cost remains on the default (store off) path.
- [x] Per-IP connection caps in the server/proxy/broker and audit-log
      rotation/shipping (local rotation plus opt-in UDP/TCP/TLS shipping).
- [x] Broker identity enforcement (`service-user`, `ticket-file`, `checkauth`)
      and bounded external handlers with negative tests; proxy cache-on-submit
      gzip handling, size-based eviction metrics and the documented option
      matrix for `-u/-e/-xD/-l/-m` and `P4POPTIONS`/`P4BROKEROPTIONS` (#595,
      EV-010 1387-1396). Direct listeners stay TLS 1.2 under decision 0012.
- [x] CLI startup-help and error-text fidelity: the client `-b` default is 128
      with explicit `-b N` unchanged, the startup-help token matrix for server,
      proxy and broker lives in [`cli-flag-matrix.md`](cli-flag-matrix.md),
      unimplemented server flags have named refusals, and focused quota,
      frame-cap, banner and label comparisons are recorded in EV-010 1407–1416
      (#597, `[PENDING]` until gated). Embedded-library diagnostics are excluded
      from CLI error comparison.
- [ ] Windows live service smoke (#235) and macOS support; see
      [`windows-service-smoke.md`](windows-service-smoke.md) and
      [`os-integration.md`](os-integration.md).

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

- Case-insensitive server mode (`-C1`) is implemented and persisted, including
  the enable-time collision inventory, the refusal to guess among stored
  variants, a bounded preflight index and a GUI preview that follows the
  reported mode or says when it is unavailable. The settled boundary is
  ASCII-only folding with exact non-ASCII spelling (§6.5, EV-010 1139–1148,
  1267–1276, 1317–1326).
- Lock semantics for `move`/`integrate` when source and target have different
  types.
- Whether multi-server deployments need lock leases or commit-server forwarding
  only.
- Blob compression policy by type is closed for this server: there is no
  per-blob compression and a literal `+C` is refused (§6.6). Per-depot quota
  defaults remain open.
