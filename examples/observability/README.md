# Observability examples

Small, local examples for the signals described in
[`docs/observability.md`](../../docs/observability.md). They use loopback
addresses, contain no credentials, and require no hosted service.

| File | Purpose |
|---|---|
| `server-audit.env` | Server environment: local audit file only, metadata and admission lines. |
| `server-audit-udp.env` | Same, plus UDP audit shipping to `127.0.0.1:5514`. |
| `server-audit-tcp.env` | Same, plus TCP audit shipping to `127.0.0.1:5514`. |
| `proxy-observability.env` | Proxy `P4POPTIONS` for the monitor snapshot. |
| `audit-collector.json` | Collector listen address, output paths and retention. |
| `audit-collector.py` | Stdlib-only UDP/TCP collector with JSON validation and rotation. |
| `summarize-audit.py` | Text summary and self-contained local HTML dashboard. |
| `forcecraft-audit-collector.service` | Example systemd unit for the collector. |
| `check-examples.sh` | Syntax and loopback self-checks for every example. |

## Validate locally

```sh
examples/observability/check-examples.sh
```

The script compiles both Python files, parses the JSON config, runs `bash -n`
on each environment file, validates the collector config, and exercises both
the UDP and TCP collector paths on an ephemeral loopback port. It does not
start a server, bind the sample port, or write outside a temporary directory.

Expected final lines:

```text
audit-collector self-test: ok (protocol=udp)
audit-collector self-test: ok (protocol=tcp)
summarize-audit self-test: ok
observability examples: ok
```

## Audit file and shipping

The local file and the network shipper are independent; either or both can be
enabled. Start the collector before the server so the first lines have a
destination.

```sh
sudo install -d -m 0750 -o forcecraft -g forcecraft /var/lib/forcecraft/audit

# Pick one profile. The server reads this file on its next start.
sudo install -m 0600 -o root -g root \
  examples/observability/server-audit-tcp.env \
  /etc/forcecraft/forcecraft.env

# Collector configuration and optional service. The installer keeps
# /etc/forcecraft at 0700 root:root, so this example puts the collector
# config in the data directory where the collector account can read it.
sudo install -m 0600 -o forcecraft -g forcecraft \
  examples/observability/audit-collector.json \
  /var/lib/forcecraft/audit/collector.json
sudo install -m 0644 \
  examples/observability/forcecraft-audit-collector.service \
  /etc/systemd/system/forcecraft-audit-collector.service
sudo systemctl daemon-reload
sudo systemctl enable --now forcecraft-audit-collector
sudo systemctl restart forcecraft
```

The unit assumes the repository example is installed at
`/opt/forcecraft/examples/observability/audit-collector.py` and the collector
runs as the `forcecraft` account. Edit `ExecStart`, `User`, `Group` and
`ReadWritePaths` for the actual layout.

To run the collector in the foreground instead:

```sh
python3 examples/observability/audit-collector.py \
  --config examples/observability/audit-collector.json
```

### Ports and transport

- The examples use UDP and TCP port `5514` on `127.0.0.1`. UDP and TCP have
  separate port spaces, so the same number is safe when only one profile is
  active. Any free port works; keep the server's `FORCECRAFT_AUDIT_SHIP` and
  the collector's `listen` value identical.
- Bracketed IPv6 is accepted in both places, for example
  `FORCECRAFT_AUDIT_SHIP=udp://[::1]:5514` and `"listen": "[::1]:5514"`.
- UDP sends one datagram per audit line. It is lossy, unauthenticated and easy
  to spoof. Use it only on loopback or a trusted management network.
- TCP sends newline-delimited lines, connects lazily and reconnects with a
  short bounded backoff. It is also unauthenticated and unencrypted. For a
  remote collector, use a private network or a tunnel, or keep the local file
  as the authoritative copy.
- TLS is available as an explicit `tls://host:port` profile. It requires
  `FORCECRAFT_AUDIT_SHIP_CA=<ca.pem>` for chain and name validation or
  `FORCECRAFT_AUDIT_SHIP_PIN=<sha256>` for a leaf-certificate pin, never both.
  A bad or missing trust setting disables shipping; a failed handshake drops
  the line and is retried with the bounded backoff, never by sending plaintext.
  The stdlib collector in this directory listens on plain UDP/TCP only, so a
  `tls://` deployment needs a TLS-terminating collector in front of it or a
  collector that speaks TLS itself.
- The server never blocks a request on delivery. A full queue
  (`FORCECRAFT_AUDIT_SHIP_QUEUE`, default `8192`) drops the line and increments
  the shipper's `dropped` counter. Lines still queued at process exit are
  lost.
- If the collector is on another host, allow only the server's address to the
  collector port and do not expose it to the public network.

### Retention

The examples use these caps:

| Store | Setting | Effective size |
|---|---|---|
| Server audit file | `FORCECRAFT_AUDIT_MAX_BYTES=268435456` (256 MiB), `FORCECRAFT_AUDIT_MAX_BACKUPS=4` | About 1.25 GiB including the active file. |
| Collector accepted lines | `max_bytes=67108864` (64 MiB), `backups=7` | About 512 MiB. |
| Collector rejects | Same cap and backup count | About 512 MiB. |

Rotation is by size only. A quiet server produces one small file; a busy one
rotates sooner. Adjust the caps to the host's disk budget and the retention
policy, and copy important files off-host before pruning. The collector keeps
the reject file separate so malformed input does not hide valid records.

The audit file is created `0600`. The collector also creates its files `0600`;
the parent directory should be owned by the collector account and not
world-readable.

### Privacy and integrity

- A line contains `time`, `user`, `client`, `func`, `ip`, `args` and `result`.
  Field values and passwords are not logged, and `args` is truncated to
  4 KiB, but paths, client names, user names and peer addresses are still
  operational data. Treat the files as private.
- `result` is `state-changed` or `no-state-change` as a best-effort signal. It
  is not an authorization verdict and does not prove that a refused command
  changed nothing.
- Malformed input is copied to the reject file, truncated to 4 KiB. It can
  contain whatever the sender wrote, so protect that file too.
- Neither transport provides tamper evidence. Permissions, an append-only
  store, off-host copies or a real log service are separate deployment
  choices. The collector itself is an example, not a hardened audit system.
- The summary and HTML page contain the same user, client, function and peer
  address text. Do not publish them as-is.

## Metadata, admission and proxy lines

The server profiles enable the periodic metadata and admission lines every
60 seconds:

```sh
FORCECRAFT_METADATA_STATS_SECS=60
FORCECRAFT_ADMISSION_STATS_SECS=60
```

Read them from the service log:

```sh
journalctl -u forcecraft -f | grep -E 'forcecraft: (metadata|admission) '
```

Set either interval to `0` to disable that line. The startup metadata flags
line still appears. Typical periodic lines look like this (counts elided):

```text
forcecraft: metadata stats load_rows=... load_revisions=... load_ms=... listings=... listing_rows=... listing_ms=... shadow_checked=... shadow_mismatches=...
forcecraft: admission stats accepted=... rejected_global=... rejected_per_ip=... tls_failures=... auth_failures=... idle_timeouts=... disconnects=... active=...
```

The admission line reports `accepted`, `rejected_global`, `rejected_per_ip`,
`tls_failures`, `auth_failures`, `idle_timeouts`, `disconnects` and `active`;
the metadata line reports load, listing and shadow sample counters. These are
snapshots, not deltas. See
[`docs/observability.md`](../../docs/observability.md) for the field meanings
and the sampling caveats.

For the proxy, `proxy-observability.env` sets a 15-second monitor refresh and
per-file status throttle:

```sh
set -a
. examples/observability/proxy-observability.env
set +a
forcecraft-proxy -p 1667 -t 127.0.0.1:1666 -r /var/lib/forcecraft/proxy
```

`monitor.json` is written under the proxy database root. It carries `pid`,
`level`, `updated`, transfer and byte totals, connection/transfer records and
the cache counters. It is a live snapshot, not a time series:

```sh
python3 -m json.tool /var/lib/forcecraft/proxy/monitor.json
forcecraft-proxy -r /var/lib/forcecraft/proxy -l
```

The `-l` summary prints the transfer and cache lines. Poll the JSON on a
schedule if a history is needed; do not treat one snapshot as a trend.

## Local dashboard

Summarize one collector file, or several rotated files, into text and a
self-contained HTML page:

```sh
python3 examples/observability/summarize-audit.py \
  /var/lib/forcecraft/audit/collector.jsonl \
  --html /tmp/forcecraft-audit.html
```

Open `/tmp/forcecraft-audit.html` in a browser. The page has inline CSS only:
no external script, font, image or network request. It is written `0600`
because it repeats user, client and peer address text. Use `--top 0` to list
every value, or `--strict` to exit nonzero when the input contains malformed
lines.

A pipeline works when the input is already on stdin:

```sh
cat /var/lib/forcecraft/audit/collector.jsonl | \
  python3 examples/observability/summarize-audit.py - --top 5
```

The summary is a one-shot read of the lines provided. It does not follow the
file, deduplicate, prove delivery or replace a real metrics store.
