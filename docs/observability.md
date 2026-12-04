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
| `FORCECRAFT_METADATA_LAZY_REVISIONS` | off | Reserved for the lazy-revision workstream. |
| `FORCECRAFT_METADATA_STORE` | off | Reserved for the store read switch. |
| `FORCECRAFT_METADATA_SHADOW` | off | Runs the legacy-map shadow comparison at startup. |
| `FORCECRAFT_METADATA_SHADOW_SAMPLE` | 1000 | Rows sampled by the legacy shadow check. |
| `FORCECRAFT_METADATA_SHADOW_STORE` | off | Runs the `MetadataStore` shadow comparison. |
| `FORCECRAFT_METADATA_SHADOW_STORE_SAMPLE` | 1000 | Rows sampled by the store shadow check. |
| `FORCECRAFT_METADATA_STATS_SECS` | 0 (off) | Periodic metadata summary interval. |

`load_rows`/`load_revisions` describe the last load, not a running total.
`listings` and `listing_rows` are cumulative. `shadow_mismatches` is the count
of sampled rows that differed; it does not prove the whole database agrees.

## 2. Admission and connection counters

The server logs a periodic admission line:

```text
forcecraft: admission stats accepted=... rejected_global=... rejected_per_ip=...
  tls_failures=... auth_failures=... idle_timeouts=... disconnects=... active=...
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

Set `FORCECRAFT_ADMISSION_STATS_SECS` to another interval or `0` to disable the
line. Immediate per-rejection log messages still appear.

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
| `FORCECRAFT_AUDIT_SHIP` | off | `udp://host:port` or `tcp://host:port` collector. |
| `FORCECRAFT_AUDIT_SHIP_QUEUE` | 8192 | Bounded in-memory queue. |

Shipping counters are `enqueued`, `sent`, `dropped` and `errors`. A full queue
drops lines instead of blocking the request; TCP reconnects with a bounded
backoff. Lines queued at process exit can be lost. The collector owns tamper
protection, retention and clock correlation.

Audit records carry `result: state-changed|no-state-change`. This is a
best-effort signal, not proof that a failed or refused command changed nothing.

Local examples are in
[`examples/observability/`](../examples/observability/README.md): environment
files for the audit file and UDP/TCP shipping, a stdlib collector with
rotation and validation, a systemd unit, and a text/HTML summary script. They
bind to loopback, contain no credentials, and validate with
`examples/observability/check-examples.sh`.

## 5. Content cache and transfer limits

`FORCECRAFT_CONTENT_CACHE_BYTES` (default 64 MiB),
`FORCECRAFT_CONTENT_CACHE_ENTRIES` (default 100000) and
`FORCECRAFT_CONTENT_CACHE_ENTRY_BYTES` (default 1 MiB) bound the lazy-body read
cache. These are cache limits, not repository limits.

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
