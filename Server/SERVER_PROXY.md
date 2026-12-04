# ForceCraft reference proxy — `forcecraft-proxy`

`forcecraft-proxy` is the ForceCraft clean-room implementation of the reference software
Proxy. It is a protocol-aware reverse proxy that sits between `p4`
clients and an upstream server, forwarding every request and caching file
bodies by their p4 digest.

It is **not** a depot server and keeps no version-control metadata. It can be
placed in front of the ForceCraft server or the official `p4d`; both are
supported by the same relay.

- Source: `Server/src/proxy.rs`, `Server/src/cache.rs`, `Server/src/relay.rs`
- Binary: `target/release/forcecraft-proxy`
- Reference behavior: 2025.2 reference proxy embedded help, the reference proxy
  administration documentation, black-box wire observation, and Ghidra
  confirmation of shipped reference proxy code paths (see [Reference confirmation](#reference-confirmation)).
  No proprietary source is used and no vendor code was copied.

## Quick start

```sh
cargo build --release -p forcecraft

./target/release/forcecraft-proxy \
  -p 1667 \
  -t ssl:reference.example.com:1666 \
  --ssl-ca /etc/forcecraft/ca.pem \
  -r /var/cache/forcecraft-proxy
```

Point clients at the proxy instead of the server:

```sh
p4 -p proxy.example.com:1667 info
p4 -p proxy.example.com:1667 sync //depot/...
```

The proxy accepts the same p4 wire protocol as the server. It decodes and
re-encodes frames while relaying them, which is what makes digest-based file
caching and transport compression possible.

## Command line

| Option | Meaning |
|---|---|
| `-p PORT` | Port the proxy listens on (default `$P4PORT`, then `1666`). `ssl:PORT` or `ssl:host:port` serves TLS. |
| `-t TARGET` | Upstream server (default `$P4TARGET`, then `reference:1666`). `ssl:host:port` uses TLS upstream. |
| `-r DIR` | Cache directory (default `$P4PCACHE`, then `./forcecraft-proxy-cache`). |
| `-R DIR` | Proxy database root (default `$P4PROOT`, otherwise the cache directory). Holds `serverid`, the case-mode marker, and the monitor snapshot. |
| `-e SIZE` | Cache only files at least this large. Default `$P4PFSIZE`, or zero (cache everything). |
| `-f` | Handle connections sequentially in one thread. |
| `-d` | Re-exec detached as a daemon. |
| `-i` | Run one session on stdin/stdout (inetd mode). |
| `-q` | Suppress startup messages. |
| `-S` | Disable cache fault coordination. |
| `-c` | Do not compress the proxy↔server link. Client↔proxy compression is unaffected. |
| `-u USER` | Proxy service user recorded in logs (authorization is still enforced by the upstream server). |
| `-v SETTING` | Debug/tunable setting; may be repeated. See [Tunables](#tunables). |
| `-L FILE` | Error/audit log file (default `$P4LOG`). |
| `-l` | One-shot query: list in-flight upstream file transfers, then exit. |
| `-l -s` | One-shot query: summarized in-flight transfer totals, then exit. |
| `-mN` | One-shot query: show active connections at detail level 1–3, then exit. |
| `-xD [ID]` | Display or set the proxy serverID stored under the database root, then exit. |
| `--cache-purge` | Purge cached objects inactive beyond `proxy.clearcachethresh` days, then exit. |
| `--ssl-cert FILE` | PEM certificate served to clients. |
| `--ssl-key FILE` | PEM private key for `--ssl-cert`. |
| `--ssl-ca FILE` | CA bundle used to verify an `ssl:` upstream. |
| `--ssl-insecure` | Accept any upstream certificate. Test/lab only. |
| `-Gc` | Generate a self-signed certificate/key with `openssl` and exit. |
| `-Gf` | Print the configured certificate SHA-256 fingerprint and exit. |
| `-h`, `-?` | Usage. |
| `-V` | Version. |

Options can also be supplied in `P4POPTIONS`. Command-line values are applied
after environment values, so they win.

### Tunables

| Tunable | Meaning |
|---|---|
| `proxy.monitor.level=N` | `0` disabled (default), `1` file transfers, `2` all operations, `3` all traffic. |
| `proxy.monitor.interval=N` | Refresh interval for the monitor snapshot, in whole seconds from `1` to `999` (default `10`). |
| `lbr.stat.interval=N` | Sampling interval for per-transfer and per-connection counters, in whole seconds (default `10`; values below `1` are rejected). |
| `proxy.clearcachethresh=N` | Purge threshold in days for `--cache-purge`; `0` disables. |
| `net.maxfaultpub=N` | Maximum megabytes of coordinated cache faults published for one sync (default `100`; `0` disables the limit). |
| `lbr.proxy.case=N` | `1` fold case always (default), `2` follow the upstream server, `3` never fold. |
| `proxy.maxcachesize=SIZE` | **Extension:** evict least-recently-used objects when the cache exceeds this size. |
| `proxy.maxfilesize=SIZE` | **Extension:** do not store a single body larger than this. |
| `proxy.compress=1` | **Extension:** compress the proxy↔server link like the reference proxy. |

The reference proxy does not impose a total cache size limit ("it does not
delete its cached files"); `proxy.maxcachesize` is an additive ForceCraft
safety policy. `P4PFSIZE` follows the official definition: it is the default
for `-e` (a *minimum* size), not a maximum.

### Environment

| Variable | Used for |
|---|---|
| `P4PORT` | Default listen endpoint. |
| `P4TARGET` | Default upstream endpoint. |
| `P4PCACHE` | Cache directory. |
| `P4PROOT` | Proxy database root / serverID directory. |
| `P4PFSIZE` | Default minimum file size to cache (same as `-e`). |
| `P4POPTIONS` | Extra command-line options. |
| `P4LOG` | Log file. |
| `P4DEBUG` | Initial debug setting. |
| `P4PCOMPRESS` | `1` enables proxy↔server compression (extension). |
| `P4PCACHEMAX` | Total cache size for eviction (extension). |
| `FORCECRAFT_SSL_CERT`, `FORCECRAFT_SSL_KEY` | Inbound TLS certificate/key defaults. |
| `FORCECRAFT_SSL_CA` | Upstream CA default. |
| `FORCECRAFT_DAEMONIZED` | Internal re-exec guard. |

Every p4-style variable also accepts the `FCC` alias (`FCCPORT`,
`FCCTARGET`, `FCCPOPTIONS`, `FCCPFSIZE`, `FCCPROOT`, …); the `FCC` spelling
wins when both are set.

## Cache model

- **Key:** the p4 digest from `client-OpenFile`. Only hexadecimal digests are
  accepted as cache keys. `lbr.proxy.case` controls whether the hex key is
  folded to lower case before use.
- **Layout:** `CACHE/objects/aa/bb/<digest>` (two-level sharding).
- **Write:** temporary file in the destination directory, `fsync`, then atomic
  rename. Cache files are created mode `0600`; the cache root is `0700` on Unix.
- **Hit:** the proxy forwards the upstream `client-OpenFile`, then sends the
  cached body as `client-WriteFile` frames (1 MiB chunks). It suppresses the
  upstream body frames for that handle. Metadata still comes from the server,
  so authorization, have-state, and revision selection remain authoritative.
- **Validation:** before serving, the stored length is compared with the
  `serverSize` advertised by the server. A mismatch is treated as a corrupt or
  representation-mismatched entry: it is deleted and the file is fetched again.
  Partial writes never reach the object path. Cache-on-submit additionally
  verifies `MD5(body) == digest` before storing, so a client cannot substitute
  content under another revision's digest. Hits trust the upstream metadata and
  stored size; they do not re-hash the object.
- **Miss:** the proxy forwards the body while assembling it, and stores it when
  `client-CloseFile` arrives. A body is cached only when its length matches the
  advertised `serverSize` and, for a raw (non-gzip) representation, its MD5
  matches the digest. Interrupted transfers are never committed. Hits above
  `proxy.maxfilesize` (1 GiB when unset) are discarded before reading.
- **Size policy:** files below `-e`/`P4PFSIZE` are not stored. The optional
  `proxy.maxfilesize` caps a single body. The cache keeps running byte/file
  accounting; `proxy.maxcachesize` evicts the oldest (by access time) objects
  until the cache fits. The object just written is retained when possible.
- **Fault coordination:** concurrent misses for the same digest are serialized;
  the second connection waits and then serves the completed object. `-S` turns
  this off. `net.maxfaultpub` bounds the bytes of coordinated faults published
  by one client connection (the reference description: "a single p4 sync will
  not publish more than N megabytes of faults into pdb.lbr"); once the budget is
  exhausted, further files are fetched without coordination.
- **Purge:** `--cache-purge` removes objects whose last *access* (falling back
  to modification time) is older than `proxy.clearcachethresh` days. Threshold
  `0` means disabled, matching the reference. In the reference proxy this is a
  manual/scheduled maintenance command; it is not an automatic daemon timer, so
  the ForceCraft proxy follows that model. Run it from cron or a service timer.
- **Case folding:** `lbr.proxy.case=1` folds cache keys to lower case, `3`
  keeps the server's original case, and `2` follows the upstream server. The
  handshake does not carry the server's case mode, so mode `2` starts
  case-sensitive (the p4d default) and switches after a `caseHandling` field is
  relayed (for example in `p4 info` output). The selected mode is recorded in
  `DATABASE_ROOT/case-mode`; changing it prints a warning because existing
  entries may no longer resolve. The official documentation also requires
  clearing the cache after changing `lbr.proxy.case`.
- **Cache-on-submit (opt-in):** disabled by default. With
  `-vproxy.submitcache=1`, the relay recognizes a submitted file body
  (`lbr-WriteFile` on handle `submit`) and stores the raw content only after the
  body matches the digest the client reports. It is served only when the server
  later advertises a transfer representation of exactly that size. That is safe
  only for upstreams that transfer the raw file; the reference server's binary
  representation is normally gzip-compressed and includes framing, so enabling
  this against such a server can produce a same-length mismatch and a corrupt
  client download. The default is off because representation equality cannot be
  established from size and digest alone.

Cache statistics (`hits`, `misses`, `stored`, `served`, `errors`, on-disk
bytes/files, evictions) are logged at debug level; they are not part of the
monitor snapshot.

Memory and coordination bounds: submit bodies are buffered only up to
`proxy.maxfilesize` (64 MiB when unset); bodies above that are relayed without
caching. Cache misses larger than `proxy.maxfilesize` (1 GiB when unset) are
relayed without being stored, and cached objects above that size are discarded.
Concurrent misses wait at most 10 seconds for the digest owner and then proceed
uncoordinated; a second OpenFile for a digest already pending on the same
connection never waits on itself. Monitor snapshots are written `0600` inside a
`0700` database root.

## Transport compression

The p4 protocol negotiates compression **per direction on a connection**:

1. A peer sends a frame whose only field is `func=compress1` (or
   `func=compress2`).
2. Every byte that peer sends afterwards is a raw DEFLATE (RFC 1951) stream.
   The decompressed bytes are ordinary p4 frames.
3. The sender emits a Z_SYNC_FLUSH-style empty stored block after each frame,
   so frames remain individually deliverable.

This was observed on the wire against `p4`/`p4d` 2025.2 and confirmed in the
shipped reference proxy: `FUN_004f6550` initializes a zlib deflate stream with
`windowBits = 0xfffffff1` (`-15`, raw DEFLATE), `FUN_004f6620` initializes the
matching inflate stream, and `FUN_004f2650` writes the `compress1` marker before
switching. Both `compress1` and `compress2` are accepted as "start decompressing
this direction"; the relay writes `compress1` when it initiates compression.

Policy in `forcecraft-proxy`:

- **Client ↔ proxy:** the proxy accepts a compressed client stream, and if the
  client sent `user-discover` (the reference client's compression handshake) it
  emits `compress1` after the upstream `release` frame and compresses everything
  it sends to the client, including cache hits. This works with the official
  client's `Options: compress` and needs no upstream support.
- **Proxy ↔ server:** the relay never compresses this link by default. The
  official proxy does, but the ForceCraft server currently has no `compress1`
  handler and rejects it; because the relay is not allowed to wait for a
  capability reply in isolation (official `p4d` batches its handshake), there is
  no safe automatic probe. Enable it explicitly with `-vproxy.compress=1`
  (or `P4PCOMPRESS=1`) when the upstream is an official `p4d` that supports the
  marker. `-c` always disables this direction and leaves client↔proxy
  compression intact.
- When the upstream enables compression on its own (official `p4d` does so
  after seeing the client's `user-discover`), the proxy decodes it and
  re-encodes toward the client as needed.
- Proxy-private server functions (`px-*`, for example `px-ClientCompress`) are
  consumed by the proxy and never forwarded to the client.

The DEFLATE implementation is self-contained (`std` only): a streaming decoder
for all block types plus a fixed-Huffman/LZ77 encoder. It has unit tests for
stored, fixed, and dynamic blocks and for the frame-stream switch.

## Monitoring

The reference proxy does not print periodic monitor lines. It records transfer
and connection state in its database; `-l`, `-l -s`, and `-m1..-m3` are
one-shot queries that read that state and exit. The ForceCraft proxy follows the
same model with `DATABASE_ROOT/monitor.json`:

- The daemon records data only when `proxy.monitor.level > 0`:
  - level 1: upstream file transfers;
  - level 2: connections and commands;
  - level 3: per-frame traffic counters as well.
- The snapshot is refreshed every `proxy.monitor.interval` seconds.
  `lbr.stat.interval` controls how often transfer/connection counters are
  sampled, matching the reference display.
- The daemon clears `monitor.json` when it starts and removes it when
  monitoring is disabled, so a query reports this process rather than a
  snapshot left by an earlier run.
- `-l` prints in-flight upstream fetches (cache hits are not server requests):

  ```text
  //depot/file 1.4 binary active add <digest> 5000000 4 <time> <time> <pid> <time>  0 0 0
  ```

  The depot path/revision/time come from the server's `haveRec` metadata when
  present; otherwise the proxy shows the `client-OpenFile` path and the current
  time.
- `-l -s` prints the reference-compatible transfer summary followed by a
  ForceCraft cache line:

  ```text
  File transfers: 1 active/2 total, bytes: 5001548 active/6000000 total.
  Cache: 3 hits/2 misses, 5001548 bytes served, 6000000 bytes stored, 7000000 bytes on disk in 2 files.
  ```

  Consumers that parse the first line see the same fields as the reference
  summary. The second line is a ForceCraft extension; drop it if a tool expects
  exactly one line.

- `-m1` shows `pid/thd start_tm func`; `-m2` adds client address and traffic
  counters; `-m3` adds faults, fault megabytes, last-update time, and the current
  file. The headers and column formats match the reference (`FUN_00430510` in
  the shipped binary). Connection records exist at level 2 and above; with level
  1 the query prints nothing because only file transfers are monitored.

Monitor output is written with `safe_eprintln!` only for diagnostics; the
daemon never panics on a closed stderr pipe. Query output uses `println!`
because those modes exit immediately. The reference proxy keeps this state in
`pdb.monitor`; the ForceCraft proxy uses a self-describing
`DATABASE_ROOT/monitor.json` snapshot (safe to delete while the daemon is
stopped).

### Admin and monitor parity

The query commands are one-shot reads of `DATABASE_ROOT/monitor.json`; they do
not start a listener. The focused tests in `Server/src/proxy.rs` cover the
`-l` field order, the `-l -s` transfer and cache totals, the `-m1`..`-m3`
headers and columns, empty-state behavior, interval bounds, and clearing state
left by an earlier process.

Compatibility notes:

- The reference-compatible part of `-l -s` is its `File transfers:` line.
  ForceCraft appends the `Cache:` line described above; tools that read only the
  first line are unaffected.
- `-m` prints nothing when there are no connection records. Monitoring level
  `1` records file transfers only, so `-m1`..`-m3` stay empty at that level;
  connection records begin at level `2`.
- `proxy.monitor.interval` accepts whole seconds from `1` to `999`.
  `lbr.stat.interval` accepts any whole second at or above `1`. Both default to
  `10`.
- On startup the daemon clears the previous run's snapshot; with monitoring
  level `0` no snapshot is kept. A later query is empty instead of reporting
  stopped transfers or connections.
- `--cache-purge` uses `proxy.clearcachethresh` (an explicit day count may
  override it). A threshold of `0` prints guidance and exits without deleting
  anything.

## TLS

The proxy supports TLS in both directions:

```sh
# TLS client -> plaintext upstream
forcecraft-proxy -p ssl:1667 --ssl-cert proxy.pem --ssl-key proxy-key.pem

# plaintext client -> TLS upstream
forcecraft-proxy -p 1667 -t ssl:reference.example.com:1666 --ssl-ca ca.pem

# TLS both ways
forcecraft-proxy -p ssl:1667 --ssl-cert proxy.pem --ssl-key proxy-key.pem \
  -t ssl:reference.example.com:1666 --ssl-ca ca.pem
```

`-Gc` uses the system `openssl` binary to create a self-signed certificate with
`DNS:localhost` and `IP:127.0.0.1` SANs, good for local testing. For production,
use a CA-signed certificate and the client's normal `p4 trust` flow. `p4`
pins the proxy certificate by fingerprint.

`--ssl-ca` accepts a normal CA bundle and also pins an exact self-signed
certificate supplied in that file, matching the p4 client's trust-by-
fingerprint model. `--ssl-insecure` remains a lab-only escape hatch.

## Deployment notes

- Put the cache on fast local disk. The proxy is useful on WAN links and remote
  offices where many clients request the same revisions.
- Set a finite `proxy.maxcachesize` and run `--cache-purge` from cron to bound
  disk use. The reference proxy leaves space management to the operator.
- Use `FORCECRAFT_ADVERTISE_ADDR`-style public addressing only at the server;
  the proxy simply listens on `-p`.
- Run under a service manager. Example:

```ini
[Unit]
Description=ForceCraft reference proxy
After=network-online.target

[Service]
ExecStart=/usr/local/bin/forcecraft-proxy -p 1667 -t ssl:p4.example.com:1666 \
  --ssl-ca /etc/forcecraft/ca.pem -r /var/cache/forcecraft-proxy \
  -L /var/log/forcecraft-proxy.log -q
ExecStartPre=/usr/local/bin/forcecraft-proxy --cache-purge \
  -vproxy.clearcachethresh=30 -R /var/cache/forcecraft-proxy
Restart=on-failure
User=forcecraft
Group=forcecraft

[Install]
WantedBy=multi-user.target
```

## Security

- The proxy never mints tickets or changes users. Authentication and
  authorization stay on the upstream server.
- Treat the cache as sensitive: it contains depot file content. Keep the cache
  root private and do not share it between trust domains.
- `--ssl-insecure` disables certificate verification and must not be used
  outside testing.
- The proxy does not execute user-controlled programs.

## Known limitations

- The proxy↔server compression path (`-vproxy.compress=1`) requires an upstream
  that understands `compress1`; the ForceCraft server currently does not, so it
  is off by default.
- `-e`/`P4PFSIZE` apply to stored bodies; total-size eviction is a ForceCraft
  extension. The reference proxy itself never deletes cached files.
- `-l` uses the `client-OpenFile` path when the server did not supply
  `haveRec`; the reference shows a depot path from its database in more cases.
- Cache-on-submit stores raw submitted content but cannot synthesize the
  reference server's gzip/framed transfer representation, so it only produces a
  hit when the upstream transfers the raw representation.
- The cache stores bodies by digest, not a full depot index, so it cannot answer
  a `sync` without the upstream metadata exchange. It removes the file-body
  transfer, not the metadata round trip.
- `-Gc` requires the `openssl` command-line tool.
- `-i` (inetd/stdio) is accepted but not reliable: stdio cannot be polled
  non-blockingly, so the relay can stop before the upstream response is read.
  Use a TCP listener.
- Inbound TLS is TLS 1.2 only, matching the `p4` client compatibility target;
  TLS 1.3 clients are refused.
- Memory bounds are per connection; a single frame can be as large as the
  protocol cap (256 MiB) before any policy limit applies. Use an OS-level
  connection/memory limit when exposing the proxy to untrusted clients.

## Reference confirmation

Primary references (accessed 2026-11-23):

- reference proxy chapter:
- Proxy options:
- Configurables reference:

Documented facts used here: `lbr.proxy.case` defaults to `1`; `net.maxfaultpub`
defaults to `100` MB and limits faults published per `p4 sync`; monitoring is
level `0` by default; `-l`/`-m` are queries; `lbr.stat.interval` and
`proxy.monitor.interval` default to 10 seconds; `--cache-purge` is a manual or
scheduled operation keyed on access time and `proxy.clearcachethresh`;
`P4PFSIZE` is the default for `-e`; the proxy stores revisions when a user
submits or syncs.

Ghidra (REA, 12.2) confirmation of the shipped reference proxy
(`sha256 74d4da61045ac3fb7495a8e87e62c6dd49ee2f6abc312fb849154c3e6b941a60`):

| Behavior | Evidence |
|---|---|
| Compression marker `compress1` is sent before switching the stream | `FUN_004f2650`; xrefs to the `compress1` string at `0xa612f0`; evidence `ev_5f1059c1bd0257c3013705a6dab2d027e7f306b054fb130ea5589e0b2defca7f` |
| Sender uses raw DEFLATE (`windowBits = -15`, zlib 1.2.11) | `FUN_004f6550`; evidence `ev_2bd26c5e676d60c8d9ea977a4a217fb8d9907578b71f8ef63c7faa06f5f5e196` |
| Receiver uses raw INFLATE (`windowBits = -15`) | `FUN_004f6620`; evidence `ev_4605386e5c6f984487b2565c6c1c5ca7fe814286981808e10c79316dd492aa60` |
| Monitor column formats for `-m1`, `-m2`, `-m3` | `FUN_00430510`; evidence `ev_0535791a4a8417e758236d954599de2063d2a2738ffe7cafda3bd825bc656090` |
| `lbr.proxy.case` accepts 1/2/3 and reports `Unexpected value of lbr.proxy.case: %d` otherwise; mode 2 depends on the server's case flag | `FUN_0042c1a0`; evidence `ev_6d8694444dfd452b3c2a8c772521818ad73c4f6456c554d9ca0d0a6aaab315bd` |
| Fault publication logging (`Initiated ... now own N faults totalling MB`) | same function; strings at `0x9ecee0` / `0xa11930` |
| `--cache-purge` uses `proxy.clearcachethresh`; `0` disables; missing threshold produces the guidance message | strings at `0x9ec528` and `0xa1bcb8`; evidence `ev_1f8edd6083cbd0cd384e5bb65343a8b6451dc7c58aa95beeb701bc4568bcafb0` |
| Cache-on-submit log sites (`Cache-on-submit ...`, `COMPLETE`, `FORSAKE`) | code references at `0x4a0848` / `0x4a0da2`; Ghidra did not recover the containing function boundary (recorded limitation), so the cache write behavior was also confirmed black-box against the official reference proxy |

All addresses are analysis addresses in the open Ghidra session. Evidence IDs
above are from the REA investigation; the executable is unchanged and was not
executed by the analysis. Behavior not covered by the tables (for example the
exact bytes of the server's gzip transfer representation) is treated as opaque
and is not synthesized.

## Tests

Unit coverage lives beside the implementation:

```sh
cargo test -p forcecraft
```

Covered: framing/TLS/env aliases, raw-DEFLATE decode for stored/dynamic blocks,
the proxy's fixed-Huffman/LZ77 encoder round-trip, a compressed frame-stream
switch, cache size accounting and eviction, case folding, atime purge,
corruption discard, option/tunable parsing, `-l`/`-l -s` field order,
`-m1`..`-m3` columns, interval bounds, and stale snapshot clearing.

Manual interoperability checks performed:

- ForceCraft server: `info`, client creation, add, submit (compressed client
  upload), forced sync, cache miss/hit, cache-on-submit entry, case modes,
  purge, eviction.
- Official `p4d` 2025.2: `info`, submit, forced sync, cache hit, binary
  integrity (SHA-256), compressed client upload with plain and compressed
  upstream links, `-c`, and monitor query output compared with the reference proxy.
