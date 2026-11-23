# ForceCraft P4 Proxy — `forcecraft-p4p`

`forcecraft-p4p` is the ForceCraft clean-room implementation of the Perforce
Proxy (`p4p`). It is a protocol-aware reverse proxy that sits between `p4`
clients and an upstream server, forwarding every request and caching file
bodies by their p4 digest.

It is **not** a depot server and keeps no version-control metadata. It can be
placed in front of the ForceCraft server or the official `p4d`; both are
supported by the same relay.

- Source: `Server/src/proxy.rs`, `Server/src/cache.rs`, `Server/src/relay.rs`
- Binary: `target/release/forcecraft-p4p`
- Reference behavior: `p4p` 2025.2 embedded help, error strings, and black-box
  wire observation. No proprietary source is used.

## Quick start

```sh
cargo build --release -p forcecraft

./target/release/forcecraft-p4p \
  -p 1667 \
  -t ssl:perforce.example.com:1666 \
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
caching possible.

## Command line

| Option | Meaning |
|---|---|
| `-p PORT` | Port the proxy listens on (default `$P4PORT`, then `1666`). `ssl:PORT` or `ssl:host:port` serves TLS. |
| `-t TARGET` | Upstream server (default `$P4TARGET`, then `perforce:1666`). `ssl:host:port` uses TLS upstream. |
| `-r DIR` | Cache directory (default `$P4PCACHE`, then `./p4p-cache`). |
| `-R DIR` | Proxy database root (default `$P4PROOT`, otherwise the cache directory). Holds `serverid`. |
| `-e SIZE` | Minimum file size to cache. `K`, `M`, `G` suffixes accepted. |
| `-f` | Handle connections sequentially in one thread. |
| `-d` | Re-exec detached as a daemon. |
| `-i` | Run one session on stdin/stdout (inetd mode). |
| `-q` | Suppress startup messages. |
| `-S` | Disable cache fault coordination. |
| `-c` | Accepted for command-line compatibility; the relay does not recompress the upstream link. |
| `-u USER` | Proxy service user recorded in logs (authorization is still enforced by the upstream server). |
| `-v LEVEL` | Debug/tunable setting; may be repeated. Supports `proxy.clearcachethresh=N` and `proxy.monitor.interval=N`. |
| `-L FILE` | Error/audit log file (default `$P4LOG`). |
| `-l` | Print cache and connection statistics every monitor interval. |
| `-mN` | Set monitor detail level (1–3). |
| `-xD [ID]` | Display or set the proxy serverID stored under the database root, then exit. |
| `--cache-purge[=DAYS]` | Purge cached objects inactive for `DAYS` days, then exit. |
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

### Environment

| Variable | Used for |
|---|---|
| `P4PORT` | Default listen endpoint. |
| `P4TARGET` | Default upstream endpoint. |
| `P4PCACHE` | Cache directory. |
| `P4PROOT` | Proxy database root / serverID directory. |
| `P4PFSIZE` | Maximum file size to cache. |
| `P4POPTIONS` | Extra command-line options. |
| `P4LOG` | Log file. |
| `P4DEBUG` | Initial debug setting. |
| `FORCECRAFT_SSL_CERT`, `FORCECRAFT_SSL_KEY` | Inbound TLS certificate/key defaults. |
| `FORCECRAFT_SSL_CA` | Upstream CA default. |
| `FORCECRAFT_DAEMONIZED` | Internal re-exec guard. |

## Cache model

- **Key:** the p4 digest from `client-OpenFile`. Only hexadecimal digests are
  accepted as cache keys.
- **Layout:** `CACHE/objects/aa/bb/<digest>` (two-level sharding).
- **Write:** temporary file in the destination directory, `fsync`, then atomic
  rename. Cache files are created mode `0600`; the cache root is `0700` on Unix.
- **Hit:** the proxy forwards the upstream `client-OpenFile`, then sends the
  cached body as `client-WriteFile` frames (1 MiB chunks) followed by
  `client-CloseFile`. It suppresses the upstream body frames for that handle.
  Metadata still comes from the server, so authorization, have-state, and
  revision selection remain authoritative.
- **Miss:** the proxy forwards the body while assembling it, and stores it when
  `client-CloseFile` arrives. Interrupted transfers are never committed.
- **Size policy:** files below `-e SIZE` are not stored; `P4PFSIZE` caps the
  largest file. Existing larger objects can still be served.
- **Fault coordination:** concurrent misses for the same digest are serialized;
  the second connection waits and then serves the completed object. `-S` turns
  this off.
- **Purge:** `--cache-purge=DAYS` removes objects whose modification time is
  older than the threshold. Threshold `0` means disabled, matching
  `proxy.clearcachethresh`.

Cache statistics (`hits`, `misses`, `stored`, `served`, `errors`) are available
through `-l` and the log.

## TLS

The proxy supports TLS in both directions:

```sh
# TLS client -> plaintext upstream
forcecraft-p4p -p ssl:1667 --ssl-cert proxy.pem --ssl-key proxy-key.pem

# plaintext client -> TLS upstream
forcecraft-p4p -p 1667 -t ssl:perforce.example.com:1666 --ssl-ca ca.pem

# TLS both ways
forcecraft-p4p -p ssl:1667 --ssl-cert proxy.pem --ssl-key proxy-key.pem \
  -t ssl:perforce.example.com:1666 --ssl-ca ca.pem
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
- Set a finite `P4PFSIZE` and a purge threshold to bound disk use.
- Use `FORCECRAFT_ADVERTISE_ADDR`-style public addressing only at the server;
  the proxy simply listens on `-p`.
- Run under a service manager. Example:

```ini
[Unit]
Description=ForceCraft P4 Proxy
After=network-online.target

[Service]
ExecStart=/usr/local/bin/forcecraft-p4p -p 1667 -t ssl:p4.example.com:1666 \
  --ssl-ca /etc/forcecraft/ca.pem -r /var/cache/forcecraft-proxy \
  -L /var/log/forcecraft-proxy.log -q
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

- The relay requires frame-level access to the p4 stream. Transport-level
  compression of the client/proxy or proxy/server stream is not implemented;
  the `-c` flag is accepted for compatibility.
- `-e`/`P4PFSIZE` apply to stored bodies; the proxy does not evict by total
  cache size. Use `--cache-purge`.
- `-l`/`-mN` provide statistics; there is no interactive `p4p`-style admin
  query protocol.
- `-u` is recorded for operators but does not add a separate proxy
  authorization layer.
- The cache stores bodies by digest, not a full depot index, so it cannot answer
  a `sync` without the upstream metadata exchange. It removes the file-body
  transfer, not the metadata round trip.
- `-Gc` requires the `openssl` command-line tool.

## Tests

Unit coverage lives beside the implementation:

```sh
cargo test -p forcecraft
```

Manual interoperability checks performed against:

- ForceCraft server: `info`, client creation, add, submit, forced sync, cache
  hit, large-ish binary transfer.
- Official `p4d` 2025.2: `info`, client creation, add, submit, forced sync,
  cache hit.
- TLS client -> proxy, and TLS upstream, with `p4 trust`.
