# Security, stability and scale review — 2026-11-28

Scope: current server/client/GUI/proxy/broker tree, with emphasis on
authentication, workspace paths, durability, connection handling, metadata
scale and very large transfers. This records both what changed in this pass and
what remains.

## Fixed in this pass

### Security

- Empty protections no longer grant `super` to everyone. At security 0 they
  grant ordinary access (reference behaviour); the first registered account is
  a hidden bootstrap super, revoked when a real protections table is installed.
  Default bind is `127.0.0.1`.
- Server-side workspace reads/writes require loopback **and**
  `FORCECRAFT_ALLOW_LOCAL_WORKSPACE_IO=1`; a broker/Proxy on localhost does not
  count as local. Initial-password bootstrap is separately opt-in.
- Client ownership is enforced for workspaces, deletes, listings, opens,
  revert/reopen/lock/unlock, merge/integrate and reconcile. Reconcile cannot
  overwrite another client's open.
- Read gates cover diff, revert/release, populate, merge and grep/describe.
  Safe/source resolve paths are confined to the client Root.
- Optional mutual TLS verifies a client CA and maps SHA-256 leaf fingerprints
  to users. A mapped certificate authenticates without a ticket and is bound to
  the claimed user. A configured-but-unreadable map refuses startup.
- Pre-auth authentication frames cannot grow an unbounded deferred queue;
  extra frames are rejected. Monitor rows are removed by an RAII guard on every
  error/panic path. `crypto` is non-persistent, `fc-loadstate` audits only after
  its secret check, and successful logins persist their tickets.
- Server-side workspace paths are canonicalized and opened with `O_NOFOLLOW`;
  `..` and symlink escapes are rejected.
- Proxy submit cache deposits stream into a temporary object and publish only
  after size and MD5 verification; no body-sized buffer is used.
- Audit records distinguish state-changing requests from no-state-change
  requests with a per-request guard; the field covers early releases and errors.
- Replication frames are HMAC-SHA256 signed over a timestamp and the payload;
  signed requests do not carry the plain secret, and built-in pull/push sign
  and verify. A bounded clock window blocks stale replays.
- `Server/src/merge.rs` provides a line-preserving diff3 engine with conflict
  markers and chunk statistics; resolve wiring is the next step.
- Client downloads verify exact size and MD5 before replacing a file; concurrent
  handles and per-handle diff memory are bounded, and CheckFile uses streaming
  MD5. Audit files are opened `O_NOFOLLOW`, forced to regular files/0600, and
  capped. A bad client-cert map refuses startup. Client private keys that are
  readable by other users produce a warning.
- `sync` no longer overwrites a file the client has open. It reports "is opened
  and not being changed", records a resolve conflict with the opened base
  revision, and advances `have`/`have_rev` to the new head, matching the
  reference workflow. Safe resolve compares the workspace against that recorded
  base, not the head.
- Targeted `sync` patterns filter metadata under the state lock instead of
  cloning every file record first.
- Remote accept-source resolve streams the source revision to a client that
  advertises `resolveCallback=1` (fcc/GUI); the client writes it locally.
- `FORCECRAFT_AUDIT_LOG` records mutating command attempts (after
  authentication, before handler authorization) as JSON lines, mode 0600,
  without field values/passwords, and rotates at
  `FORCECRAFT_AUDIT_MAX_BYTES` into `FORCECRAFT_AUDIT_MAX_BACKUPS` files.
- 16 MiB frame cap on send and receive, 4,096-connection RAII caps plus
  per-IP caps in the server/proxy/broker, 1,800 s idle timeout, streamed proxy
  cache hits with a configurable 8 GiB per-object policy, TLS key permission
  warnings.
- Quotas: per-file, per-user and per-depot limits, optional global spool
  budget, persisted-part accounting and stale sweeps.
- Metadata fallback is fail-closed; a schema-only first-save crash is treated
  as fresh; a corrupt `state.json` with no verified snapshot refuses startup.
- Legacy opens with no client are attributed from `have`/client Root or dropped.

### Stability

- Submit/shelve persist before success and fail stop if persistence fails.
  Other mutating commands flush before `release` when the state lock is free;
  a non-blocking fallback leaves the coalescing writer responsible.
- Poisoned state/monitor locks recover instead of bricking later commands.
- Upload keys are serialized; stale spools are pruned hourly and at startup.
- Client downloads stream to a private temp file and rename; diffs are bounded
  by `FORCECRAFT_MAX_DIFF_BYTES` (default 256 MiB); reconcile uses streaming MD5
  so a large tracked file is not labelled missing/delete.
- Backup/restore bundles carry `metadata.db`, CAS blobs and manifests; the
  backup script checks every DB-referenced blob (with a Python fallback when
  `sqlite3` is absent) and uses private modes.

### Scale

- Save paths process dirty files/changes only; the blob manifest is generated
  on checkpoint/verify/backup instead of every command.
- `files`, `fstat`, `filelog`, `print`, `annotate`, `sizes`, `grep` and
  `describe` clone only matching metadata for targeted patterns.
- Quota projection returns immediately when all effective limits are zero.

## Measured acceptance

| Scenario | Result |
|---|---|
| 1,000 simultaneous read sessions | 0 errors, p99 0.19 ms, 992 threads, 46 MiB |
| 1,000 mixed read/add sessions | 0 errors, p50 104 ms, p99 254 ms, 56 MiB |
| Full 64-client profile (1 MiB seed) | 4.9k reads/s, 314 submits/s, 846 syncs/s, 63.8 MiB |
| 1M-file metadata, subdirectory `files` | 119 ms (was 698 ms) |
| 1M-file metadata, `add` / `submit` | 6 ms / 6 ms (was 196 ms / 2,123 ms) |
| 1M-file metadata, peak RSS | 780 MiB (was 1,381 MiB) |
| 4.5 GiB fcc submit/sync/print | 14 s / 1 s / 2 s, ~15 MiB server RSS, MD5 match |
| 300 MiB reference p4 transfer after 16 MiB cap | checksum match |
| Interrupted 800 MiB fcc upload | resumed from the stored offset, content match |

## Residual risks and limits

### Security

- `security=0` is unauthenticated by design; any client can claim a user name.
  The default loopback bind and `FORCECRAFT_SUPERUSER` warning are the guard.
- A non-loopback bind still allows the first connected user to become the
  bootstrap super at security 0. Set `FORCECRAFT_SUPERUSER` before exposing it.
- `FORCECRAFT_ALLOW_REMOTE_WORKSPACE_IO=1` intentionally restores remote
  server-side workspace reads/writes; treat it as a shared-filesystem trust
  decision, not a default.
- Per-IP caps exist for the server, proxy and broker
  (`FORCECRAFT_MAX_CONNECTIONS_PER_IP`, default 256, 0 disables). The global
  budget remains the hard bound.
- Audit logging rotates at a byte cap into numbered backups and can ship lines
  over UDP/TCP (`FORCECRAFT_AUDIT_SHIP`) through a bounded non-blocking queue.
  Delivery is best effort; tamper protection and retention are external.
- Client certificate mappings reload on new connections every few seconds when
  the map file changes, and a bad reload keeps the last good map. Revocation is
  removing the fingerprint; there is no CRL/OCSP workflow.
- Remote safe resolve (`-as`) is supported through the callback when the client
  can prove its workspace still matches the base revision; a source-is-base
  decision needs no workspace comparison. A client without the capability is
  still refused, and the exact reference merge chunk counts are unavailable
  because the workspace body stays client-side.
- Remote `-at` is two-phase: `fcc`/GUI acknowledge the local write, and the
  server marks the record resolved only on a successful acknowledgement. A
  client-side write failure leaves the conflict unresolved and submit blocked.
- Audit lines carry `state-changed`/`no-state-change`. Potential-write signals
  can report a change for an equal re-insert, and pre-dispatch refusals or
  failed logins are not audited. The field is not an authorization verdict.
  Shipped lines are queued in memory and can be lost on process exit; the
  collector owns tamper protection and retention.
- `resolve -am` is client-driven: the server fills in the source when the
  workspace is untouched, otherwise it accepts the workspace as the requested
  merge result. Local `-as`/`-am` now use the diff3 engine and print reference
  merge statistics; conflicting/skipped records remain unresolved.
- After repeated head moves on one open file, the preview lists one line per
  skipped revision, but accepting prints one `- vs`/action pair for the single
  record; the reference prints one pair per revision. The final content is the
  latest source.
- `resolve -af` is not parsed (pre-existing); binary resolve prints a
  conservative error instead of the reference `Non-text diff` lines.
- Repeated head moves still produce one resolve record where the reference
  prints one per skipped revision (tracked).
- Legacy-open normalization attributes exact `(client, depot)` have records
  first, then sorted client roots, and logs ambiguous choices. Unattributable
  opens are dropped with per-entry logging; normalized opens are persisted at
  load.
- Replication is signed with a bounded timestamp window, and the receiver
  records the newest applied timestamp so a strictly older snapshot is
  rejected even inside that window; equal-timestamp re-sends are idempotent.
  Legacy mode transmits the plain secret. `p4 pull` and `p4 push` hydrate
  missing blobs; push requires the master's advertised address to be reachable
  from the edge.

### Stability / availability

- Releases submit a group-commit ticket and wait up to 5 s; a busy state lock
  yields `Deferred` and the writer retries in the background. A crash after a
  deferred release can still lose that command; explicit submit/shelve are
  fail-stop.
- The proxy streams cache misses into a temp object and streams cache hits from
  disk, so object size is not a memory bound. The per-object policy is
  `FORCECRAFT_PROXY_MAX_CACHE_OBJECT_BYTES` (default 8 GiB, 0 unlimited).
- Thread-per-connection remains; the 4,096 cap bounds it and connection stacks
  are 1 MiB, so virtual growth is bounded but still linear.
- Audit logging rotates into numbered backups at its byte cap; shipping and
  tamper protection remain external responsibilities.
- Thread/persistence failure is fail-stop for submit/shelve; other mutations
  rely on the writer.

### Scale

- Loading 1M rows with realistic content ids/sizes/digests costs ~1.3 GiB
  before any bodies (the earlier 565 MiB seed was metadata-light). Bodies are
  not hydrated at startup; a bounded read-through cache (default 64 MiB) serves
  hot small bodies, so repository body size does not set baseline RSS. The next
  step is indexed/lazy revision metadata instead of whole-map loading.
- Group commit batches concurrent releases into one SQLite commit
  (`FORCECRAFT_GROUP_COMMIT_MS`, default 2). The 64-client full profile now
  reaches ~600 submits/s (was ~314–450). The global state write lock still
  bounds the critical section; `FORCECRAFT_SYNC=normal` trades recent-commit
  durability for WAL throughput.
- Full `files //depot/...` over 1M rows is inherently large (~3 s and a large
  response); targeted queries are fast.
- The read cache is per-process and unbounded in age (LRU by bytes/entries);
  cache tuning is via `FORCECRAFT_CONTENT_CACHE_*`.

### Very large transfers

- Downloads cannot resume: the reference protocol is a server push with no
  byte-range request. Uploads resume; interrupted downloads restart.
- Text print/diff materialization defaults to 256 MiB
  (`FORCECRAFT_MAX_TEXT_MATERIALIZE_BYTES`, 0 removes the ceiling). Binary
  transfers stream.
- The client diff buffer defaults to 256 MiB (`FORCECRAFT_MAX_DIFF_BYTES`, 0
  removes it); the GUI diff render remains capped at 8 MiB by design.
- A backup requires a fresh `admin checkpoint` so `blobs.manifest` is current;
  copying multi-GiB blobs is bounded by disk, not by server memory.

## Recommended next work

1. Optional group commit / WAL tuning for write-heavy deployments, with an
   explicit durability setting.
2. Run the mixed storm and full profile against a 1M-file repository.
