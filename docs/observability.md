# Observability reference

This page lists the counters, log lines and environment controls the server,
proxy and audit path expose. It is a map of what can be observed, not a promise
that every counter is an authorization verdict.

Use the narrowest signal that answers the question. Counters are process-local
unless the section says otherwise; they reset on restart.

## 1. Server start and metadata

The server prints one startup line and, when enabled, a periodic metadata line:

```text
forcecraft: listening on 127.0.0.1:1666 (root /var/lib/forcecraft)
forcecraft: metadata flags lazy_revisions=false store=false shadow=false ...
forcecraft: metadata stats load_rows=... load_revisions=... load_ms=...
  listings=... listing_rows=... listing_ms=... shadow_checked=... shadow_mismatches=...
```

| Variable | Default | Effect |
|---|---|---|
| `FORCECRAFT_METADATA_LAZY_REVISIONS` | off | Drops clean single-revision histories from the eager file map. Ignored in store mode (see below). |
| `FORCECRAFT_METADATA_STORE` | off | Answers reads from the metadata store and defers the whole-file map. |
| `FORCECRAFT_METADATA_SHADOW` | off | Runs the legacy-map shadow comparison at startup. |
| `FORCECRAFT_METADATA_SHADOW_SAMPLE` | 1000 | Rows sampled by the legacy shadow check. |
| `FORCECRAFT_METADATA_SHADOW_STORE` | off | Runs the `MetadataStore` shadow comparison. |
| `FORCECRAFT_METADATA_SHADOW_STORE_SAMPLE` | 1000 | Rows sampled by the store shadow check. |
| `FORCECRAFT_METADATA_STATS_SECS` | 0 (off) | Periodic metadata summary interval. |
| `FORCECRAFT_BLOB_GC_SECS` | 3600 | Automatic unreferenced-blob sweep interval; `0` disables the sweep. The sweep keeps the one-hour grace. |
| `FORCECRAFT_CHUNK_STORE` | on | New bodies at or above 1 MiB are stored as content-defined chunks plus a manifest; `0`/`off` keeps whole-body blobs for new writes. Existing whole blobs remain readable. |
| `FORCECRAFT_CHUNK_WORKERS` | 4 | Workers that hash and publish chunks for a large submit, clamped to 1-4. Boundaries stay a single content-defined scan; the workers only shorten the digest phase. |

`load_rows`/`load_revisions` describe the last load, not a running total.
`listings` and `listing_rows` are cumulative. `shadow_mismatches` is the count
of sampled rows that differed; it does not prove the whole database agrees.

`FORCECRAFT_METADATA_LAZY_REVISIONS` has no effect with
`FORCECRAFT_METADATA_STORE=1`. The store load defers the file map, so the eager
lazy pass has nothing to trim; the whole-map fallback that later materializes
the map does not re-run it. Setting both flags prints one startup notice and
the flag is ignored; the map keeps its full histories. Forcing the pass after
the fallback was measured with no resident gain and a worse post-sync idle
([`load-benchmarks.md`](load-benchmarks.md#resident-state-cache-and-allocator--20001-files--68001-revisions-2026-12-13-issue-670)).

## 2. Admission and connection counters

The server logs a periodic admission line:

```text
forcecraft: admission stats accepted=... rejected_global=... rejected_per_ip=...
  tls_failures=... auth_failures=... idle_timeouts=... disconnects=... active=...
  backoff_activations=... backoff_active=... backoff_max_remaining_secs=...
  backoff_resets=... strict_commits=...
```

| Field | Meaning |
|---|---|
| `accepted` | Sockets admitted past the global and per-IP caps. |
| `rejected_global` | Sockets refused by `FORCECRAFT_MAX_CONNECTIONS`. |
| `rejected_per_ip` | Sockets refused by `FORCECRAFT_MAX_CONNECTIONS_PER_IP`. |
| `tls_failures` | TLS setup/handshake failures before authentication. |
| `auth_failures` | Rejected password/ticket/crypto attempts. |
| `idle_timeouts` | Reads that ended at the idle timeout. |
| `disconnects` | Clean peer closes and reset/broken-pipe endings. |
| `active` | Current admitted connections. |
| `backoff_activations` | Login attempts refused because a backoff window was still open. |
| `backoff_active` | User/host failure records currently inside a backoff window. |
| `backoff_max_remaining_secs` | Longest remaining backoff window in seconds, or `0` when none is open. |
| `backoff_resets` | Active backoff records removed by a successful login. |
| `strict_commits` | Successful per-command commits while `FORCECRAFT_STRICT_WAL=1`; zero otherwise. |

Set `FORCECRAFT_ADMISSION_STATS_SECS` to another interval or `0` to disable the
line. Immediate per-rejection log messages still appear. The backoff fields are
aggregates only: the failure-map key (user name plus peer address) never reaches
the line or `admin sysinfo`. `backoff_active` and `backoff_max_remaining_secs`
are gauge values sampled when the line is written; `backoff_activations` and
`backoff_resets` are cumulative since process start.

`FORCECRAFT_STRICT_WAL=1` is an opt-in, off by default. It commits each
mutating command before its `release` and reports a commit failure to the
client instead of deferring to the coalescing writer. It forces SQLite
`synchronous=FULL` and is intended for low-throughput roots where per-command
durability matters more than group-commit throughput. See
[`server-security.md`](server-security.md#spools-quotas-and-submit-durability).

The caps are `FORCECRAFT_MAX_CONNECTIONS` (default 4096) and
`FORCECRAFT_MAX_CONNECTIONS_PER_IP` (default 256, 0 disables). Proxy and broker
use their own copies of the caps.

## 3. Proxy monitor and cache

The proxy writes `monitor.json` under its database root and refreshes it every
`proxy.monitor.interval` seconds. `proxy.monitor.level` (0-3) controls detail;
`lbr.stat.interval` throttles per-file transfer counters. The `-l` summary
prints a transfer line and a cache line:

```text
File transfers: N active/M total, bytes: A active/B total.
Cache: H hits/M misses, S bytes served, T bytes stored, D bytes on disk in F files.
```

Cache counters:

| Field | Meaning |
|---|---|
| `hits` / `misses` | Lookup outcomes for cacheable objects. |
| `bytes_served` | Bytes streamed from a cache hit. |
| `bytes_stored` | Bytes published into the cache. |
| `bytes_on_disk` / `files_on_disk` | Current cache footprint. |
| `files_evicted` / `bytes_evicted` | Objects removed to satisfy limits. |
| `errors` | Cache read/write/publish failures. |

The per-object ceiling is `FORCECRAFT_PROXY_MAX_CACHE_OBJECT_BYTES` (default
8 GiB, `0` unlimited). `P4PCACHEMAX` sets the total cache size. Transport
compression is controlled by `proxy.compress` / `P4PCOMPRESS` and `-c`.
Older `monitor.json` files load with zeroed cache fields.

## 4. Audit log and shipping

Local audit JSON lines are enabled with `FORCECRAFT_AUDIT_LOG`. Rotation uses
`FORCECRAFT_AUDIT_MAX_BYTES` and `FORCECRAFT_AUDIT_MAX_BACKUPS`; the file is
0600 and records command metadata without field values.

Network shipping is independent and best effort:

| Variable | Default | Effect |
|---|---|---|
| `FORCECRAFT_AUDIT_SHIP` | off | `udp://host:port`, `tcp://host:port` or `tls://host:port` collector. |
| `FORCECRAFT_AUDIT_SHIP_QUEUE` | 8192 | Bounded in-memory queue. |
| `FORCECRAFT_AUDIT_SHIP_CA` | unset | CA/anchor PEM for a `tls://` collector; verifies the chain and collector name. |
| `FORCECRAFT_AUDIT_SHIP_PIN` | unset | SHA-256 leaf-fingerprint pin for a `tls://` collector. |

Shipping counters are `enqueued`, `sent`, `dropped` and `errors`. A full queue
drops lines instead of blocking the request; TCP reconnects with a bounded
backoff. Lines queued at process exit can be lost. The collector owns tamper
protection, retention and clock correlation.

`tls://` is an explicit opt-in and requires exactly one of
`FORCECRAFT_AUDIT_SHIP_CA` (chain and name validation) or
`FORCECRAFT_AUDIT_SHIP_PIN` (SHA-256 fingerprint of the leaf certificate,
accepted with or without `:` separators). A missing, unreadable, malformed or
ambiguous setting disables shipping and logs why; local file auditing is
unaffected. A handshake or certificate failure drops the line and increments
`errors` and `dropped`, then retries with the bounded backoff. It never falls
back to plaintext `tcp://`. TLS options set without a `tls://` collector are
rejected for the same reason. UDP and plaintext TCP behaviour is unchanged
when no TLS setting is present.


Audit records carry `result: state-changed|no-state-change`. This is a
best-effort signal, not proof that a failed or refused command changed nothing.

### Optional tamper-evident chain

Set `FORCECRAFT_AUDIT_CHAIN=1` together with `FORCECRAFT_AUDIT_LOG` to link
local records. The setting is off by default; when it is off the record shape,
rotation and shipping behaviour are unchanged.

Each chained record adds three members to the existing object:

| Member | Meaning |
|---|---|
| `seq` | 1-based position in the current file segment. |
| `prev` | `hash` of the previous record, or 64 zeros for the segment's first record. |
| `hash` | Digest of this record, defined below. |

The digest is independent of whitespace and member order:

```text
body = compact JSON of the record with "prev" and "hash" removed (keys sorted)
hash = SHA-256("forcecraft-audit-chain-v1\n" + prev + "\n" + body)
```

`prev` is fed once, separately, and is removed from `body`; `seq` and every
other member stay in the canonical body. The first record in a segment uses the
genesis value `0000…0000` (64 zeros). A rotation starts a new segment: the new
active file begins again at `seq` 1 and genesis, and each rotated file is
verified on its own. The chain has no key and adds no field values: `prev`,
`hash` and `seq` are digests and a counter, not record content.

The writer also maintains `<log>.head`, a `0600` JSON anchor holding the newest
`hash` and record count. It is written after the log line is flushed and synced.
The anchor is what makes a shortened tail detectable: without it, the records
that remain can be internally consistent but the verifier cannot know that more
existed. At rotation the anchor moves with the file (`<log>.1.head` beside
`<log>.1`) and the new active file starts a fresh anchor, so each segment is
checked against its own anchor and a shortened rotated segment is rejected too.
If an older, unchained log is adopted in place, the first chained
record starts a new segment; earlier lines are ignored by the verifier.

Verify a log with the small standalone binary built beside the server:

```sh
target/release/forcecraft-audit-verify "$FORCECRAFT_AUDIT_LOG"
```

It prints `audit chain ok` with the record count and last hash, or the first
broken line and why (edited record, reordered records, sequence gap, truncated
tail, anchor mismatch). Exit status is `0` intact, `1` broken, `2` unreadable
input. When the anchor is absent it still validates the links and prints a note
that a shortened tail cannot be ruled out.

With shipping enabled, the collector receives the same line the local file
holds, including `prev`, `hash` and `seq`. Without a local file there is no
chain, because there is no durable state to link; the server warns once and
keeps shipping the base record.

Limits: SHA-256 is unkeyed, so the chain detects edits, reorders, gaps and
naive truncation; it is not a signature. An attacker who can rewrite the log
and the anchor can rebuild both, and one who can also delete the anchor removes
the tail check. Ship lines to a collector on another host when that attacker is
in scope, and keep the collector's copy as the external anchor.

Local examples are in
[`examples/observability/`](../examples/observability/README.md): environment
files for the audit file and UDP/TCP shipping, a stdlib collector with
rotation and validation, a systemd unit, and a text/HTML summary script. They
bind to loopback, contain no credentials, and validate with
`examples/observability/check-examples.sh`.

## 5. Content cache and transfer limits

`FORCECRAFT_CONTENT_CACHE_BYTES` (default 8 MiB),
`FORCECRAFT_CONTENT_CACHE_ENTRIES` (default 1024) and
`FORCECRAFT_CONTENT_CACHE_ENTRY_BYTES` (default 256 KiB) bound the lazy-body
read cache. These are cache limits, not repository limits. A body above the
per-entry cap is read from its blob on demand; text `print` streams its body in
bounded frames, so a 1 MiB file is not retained.

Related transfer limits:

- `FORCECRAFT_MAX_TEXT_MATERIALIZE_BYTES` (default 256 MiB, 0 unlimited)
- `FORCECRAFT_MAX_DIFF_BYTES` on the client (default 256 MiB, 0 unlimited)
- `FORCECRAFT_MAX_SPOOL_BYTES` for the global upload spool budget
- the 16 MiB wire-frame cap and the per-file quota limits

## 6. Reading the numbers

- Counters are diagnostic. A zero counter can mean "healthy", "not enabled" or
  "no traffic"; check the corresponding flag and interval.
- Rates need two samples. The periodic lines are snapshots, not deltas.
- A cache hit count does not prove the bytes were correct; digest and size
  checks are separate.
- Admission rejects do not include protocol errors after a connection is
  admitted; use the connection error log and audit record for those.
- Shadow mismatches are sampled. A clean sample is evidence, not a full audit.
- Never paste passwords, tickets, private keys or client file content into an
  observability report.

## 7. Retention and access

- Keep server/proxy logs according to the deployment policy; rotate them with
  the host tooling.
- Audit files rotate by byte cap and remain 0600. Ship them off-host if they
  must survive the process or host.
- Proxy `monitor.json` is a live snapshot, not a historical time series.
- Release evidence and test logs follow the release checklist retention rules.
